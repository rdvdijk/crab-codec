//! Choosing input and output files, and writing output safely.

use crate::{Inputs, Output, Result, terminal};
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, IsTerminal, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

/// Where to read or write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Location {
    /// Standard input or output, written as `-`.
    Standard,
    File(PathBuf),
}

impl Location {
    pub fn file(&self) -> Option<&Path> {
        match self {
            Self::Standard => None,
            Self::File(path) => Some(path),
        }
    }

    /// `-` for standard input and output.
    fn shown(&self) -> &Path {
        self.file().unwrap_or(Path::new("-"))
    }

    fn is_folder(&self) -> bool {
        self.file().is_some_and(Path::is_dir)
    }
}

impl From<OsString> for Location {
    fn from(argument: OsString) -> Self {
        if argument == "-" {
            Self::Standard
        } else {
            Self::File(argument.into())
        }
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.shown().display().fmt(f)
    }
}

pub struct Job {
    pub input: Location,
    /// The same as `input` if nothing is written.
    pub output: Location,
    /// The input for messages, without the folder in `Plan::from`.
    pub shown_input: PathBuf,
    /// The output for messages, without a folder that is clear from the other messages.
    pub shown_output: PathBuf,
    pub input_bytes: u64,
}

#[derive(Default)]
pub struct Plan {
    pub jobs: Vec<Job>,
    /// Files in folders whose output already exists.
    pub skipped: usize,
    pub problems: Vec<String>,
    /// Not a problem, but good to know.
    pub notes: Vec<String>,
    /// The folder with all inputs, if only one was given.
    pub from: Option<PathBuf>,
    /// The folder for all outputs, if one was given.
    pub to: Option<PathBuf>,
}

struct Found {
    location: Location,
    /// The path that the output gets inside an output folder.
    relative: PathBuf,
    in_folder: bool,
}

impl Found {
    fn shown(&self, from: Option<&PathBuf>) -> PathBuf {
        if from.is_some() {
            self.relative.clone()
        } else {
            self.location.shown().to_owned()
        }
    }
}

fn only_folder(inputs: &Inputs) -> Option<PathBuf> {
    match &inputs.files[..] {
        [Location::File(folder)] if inputs.recursive && folder.is_dir() => Some(folder.clone()),
        _ => None,
    }
}

/// The files to read, without output.
pub fn find_inputs(inputs: &Inputs, extensions: &[&str]) -> Plan {
    let mut plan = Plan {
        from: only_folder(inputs),
        ..Plan::default()
    };
    for found in find(inputs, extensions, &mut plan.problems) {
        let shown = found.shown(plan.from.as_ref());
        plan.jobs.push(Job {
            shown_output: shown.clone(),
            shown_input: shown,
            input_bytes: size(&found.location),
            output: found.location.clone(),
            input: found.location,
        });
    }
    plan
}

/// The files to convert, with the files to write.
pub fn plan(inputs: &Inputs, output: &Output, extensions: &[&str], new_extension: &str) -> Plan {
    let mut plan = Plan {
        from: only_folder(inputs),
        ..Plan::default()
    };
    let found = find(inputs, extensions, &mut plan.problems);
    let target = output.output.as_ref();
    if target == Some(&Location::Standard) && found.len() > 1 {
        plan.problems
            .push("only one file can be written to standard output".into());
        return plan;
    }

    let is_folder = |target: &&Path| {
        target.is_dir()
            || inputs.files.len() > 1
            || inputs.files.iter().any(Location::is_folder)
            || target
                .as_os_str()
                .to_string_lossy()
                .ends_with(['/', std::path::MAIN_SEPARATOR])
    };
    let folder = target.and_then(Location::file).filter(is_folder);
    plan.to = folder.map(Path::to_owned);
    let mut outputs = HashSet::new();
    for found in found {
        let output_location = match (folder, target, &found.location) {
            (Some(folder), ..) => {
                Location::File(folder.join(found.relative.with_extension(new_extension)))
            }
            (None, Some(target), _) => target.clone(),
            (None, None, Location::Standard) => Location::Standard,
            (None, None, Location::File(path)) => {
                Location::File(path.with_extension(new_extension))
            }
        };
        if let Location::File(output_path) = &output_location {
            let input = &found.location;
            let shown = output_path.display();
            if !outputs.insert(comparable(output_path)) {
                plan.problems.push(format!(
                    "{input}: another file is already converted to {shown}"
                ));
                continue;
            }
            if input
                .file()
                .is_some_and(|input| is_same_file(input, output_path))
            {
                plan.problems
                    .push(format!("{shown}: the output would replace the input"));
                continue;
            }
            if output_path.exists() && !is_special(output_path) && !output.force {
                if found.in_folder {
                    plan.skipped += 1;
                    if input
                        .file()
                        .is_some_and(|input| is_newer(input, output_path))
                    {
                        plan.notes.push(format!(
                            "{input}: skipped, although it is newer than {shown}. Use --force to \
                             convert it again"
                        ));
                    }
                } else {
                    plan.problems.push(already_exists(output_path));
                }
                continue;
            }
        }
        let output_path = output_location.shown();
        let shown_output = match output_path.file_name() {
            Some(name) if folder.is_some() || target.is_none() => name.into(),
            _ => output_path.to_owned(),
        };
        plan.jobs.push(Job {
            shown_input: found.shown(plan.from.as_ref()),
            shown_output,
            input_bytes: size(&found.location),
            input: found.location,
            output: output_location,
        });
    }
    plan
}

/// The same for all paths that lead to the same file, which does not have to exist yet.
pub fn comparable(path: &Path) -> PathBuf {
    let path = resolved(path);
    // These systems usually ignore case.
    if cfg!(any(windows, target_os = "macos")) {
        path.to_string_lossy().to_lowercase().into()
    } else {
        path
    }
}

/// The path without links, as far as it exists.
fn resolved(path: &Path) -> PathBuf {
    if let Ok(path) = path.canonicalize() {
        return path;
    }
    match (path.parent(), path.file_name()) {
        (Some(folder), Some(name)) if folder.as_os_str().is_empty() => {
            resolved(Path::new(".")).join(name)
        }
        (Some(folder), Some(name)) => resolved(folder).join(name),
        _ => path.to_owned(),
    }
}

fn already_exists(path: &Path) -> String {
    format!(
        "{} already exists. Use --force to replace it",
        path.display()
    )
}

fn cannot_write(path: &Path, error: &io::Error) -> String {
    format!("cannot write {}: {error}", path.display())
}

pub fn is_same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// Whether this is a pipe or a device, such as `/dev/null`. Writing to it replaces nothing.
fn is_special(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| !metadata.is_file() && !metadata.is_dir())
}

/// An output gets the time of its input, but some file systems store it in steps of 2 seconds.
fn is_newer(input: &Path, output: &Path) -> bool {
    let modified = |path: &Path| fs::metadata(path)?.modified();
    match (modified(input), modified(output)) {
        (Ok(input), Ok(output)) => input
            .duration_since(output)
            .is_ok_and(|later| later > Duration::from_secs(2)),
        _ => false,
    }
}

/// 0 if it is not known.
fn size(location: &Location) -> u64 {
    let metadata = location.file().and_then(|path| fs::metadata(path).ok());
    metadata.map_or(0, |metadata| metadata.len())
}

fn find(inputs: &Inputs, extensions: &[&str], problems: &mut Vec<String>) -> Vec<Found> {
    let mut found = Vec::new();
    for location in &inputs.files {
        match location {
            Location::File(folder) if folder.is_dir() => {
                if !inputs.recursive {
                    problems.push(format!(
                        "{location} is a folder. Use --recursive to handle the files in it"
                    ));
                } else if let Err(error) =
                    find_in_folder(folder, folder, extensions, &mut found, problems)
                {
                    problems.push(format!("{location}: {error}"));
                }
            }
            _ => found.push(Found {
                location: location.clone(),
                relative: location.shown().file_name().unwrap_or_default().into(),
                in_folder: false,
            }),
        }
    }
    found
}

fn find_in_folder(
    folder: &Path,
    root: &Path,
    extensions: &[&str],
    found: &mut Vec<Found>,
    problems: &mut Vec<String>,
) -> io::Result<()> {
    let mut entries = fs::read_dir(folder)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        // Links to folders are not followed, because they can form a loop.
        if entry.file_type()?.is_dir() {
            if let Err(error) = find_in_folder(&path, root, extensions, found, problems) {
                problems.push(format!("{}: {error}", path.display()));
            }
        } else if path.is_file()
            && let Some(extension) = path.extension().and_then(OsStr::to_str)
            && extensions
                .iter()
                .any(|suitable| suitable.eq_ignore_ascii_case(extension))
        {
            let relative = path.strip_prefix(root).unwrap_or(&path).to_owned();
            found.push(Found {
                location: Location::File(path),
                relative,
                in_folder: true,
            });
        }
    }
    Ok(())
}

static TEMPORARY_FILES: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

pub fn remove_temporary_files_when_interrupted() {
    let result = ctrlc::set_handler(|| {
        // Holding the lock until the end keeps other threads from adding files.
        let files = TEMPORARY_FILES.lock().unwrap();
        for file in files.iter() {
            let _ = fs::remove_file(file);
        }
        terminal::show("\n");
        std::process::exit(130);
    });
    // Without the handler, only unfinished files may stay behind.
    drop(result);
}

fn temporary_name(number: u32) -> String {
    format!(".crab-{}-{number}.tmp", std::process::id())
}

/// A file that is removed when this is dropped.
pub struct Temporary(PathBuf);

impl Temporary {
    /// Uses the first name that does not exist yet. A program that was killed leaves its files behind.
    fn create(
        name: impl Fn(u32) -> PathBuf,
        options: &mut OpenOptions,
    ) -> io::Result<(File, Self)> {
        const ATTEMPTS: u32 = 1_000;
        options.read(true).write(true).create_new(true);
        let mut files = TEMPORARY_FILES.lock().unwrap();
        let mut number = 0;
        loop {
            let path = name(number);
            match options.open(&path) {
                Ok(file) => {
                    files.push(path.clone());
                    return Ok((file, Self(path)));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists && number < ATTEMPTS => {
                    number += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Like [`Temporary::rename`], but fails if `to` exists.
    fn rename_to_new(self, to: &Path) -> io::Result<()> {
        // Another program may create the file at any moment. A rename would replace it, but a link
        // never does. The first name is removed when `self` is dropped.
        match fs::hard_link(&self.0, to) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                // Some file systems have no links.
                if fs::symlink_metadata(to).is_ok() {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                self.rename(to)
            }
            result => result,
        }
    }

    fn rename(self, to: &Path) -> io::Result<()> {
        let mut files = TEMPORARY_FILES.lock().unwrap();
        fs::rename(&self.0, to)?;
        files.retain(|file| *file != self.0);
        Ok(())
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let mut files = TEMPORARY_FILES.lock().unwrap();
        if let Some(at) = files.iter().position(|file| *file == self.0) {
            files.swap_remove(at);
            let _ = fs::remove_file(&self.0);
        }
    }
}

/// A file to read from any position.
pub struct InputFile {
    pub file: File,
    /// Only for standard input and pipes.
    copy: Option<Temporary>,
}

impl InputFile {
    /// Standard input and pipes are copied to a temporary file first, because some formats need to
    /// be read more than once.
    pub fn open(location: &Location) -> io::Result<Self> {
        let mut input: Box<dyn Read> = match location {
            Location::Standard => Box::new(io::stdin().lock()),
            Location::File(path) => {
                let file = File::open(path)?;
                if !is_special(path) {
                    return Ok(Self { file, copy: None });
                }
                Box::new(file)
            }
        };
        let folder = std::env::temp_dir();
        let name = |number| folder.join(temporary_name(number));
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let (mut file, copy) = Temporary::create(name, &mut options)?;
        io::copy(&mut input, &mut file)?;
        file.rewind()?;
        Ok(Self {
            file,
            copy: Some(copy),
        })
    }

    /// `None` for standard input and pipes, and for file systems that do not store it.
    fn modified(&self) -> Option<SystemTime> {
        match self.copy {
            None => self.file.metadata().ok()?.modified().ok(),
            Some(_) => None,
        }
    }

    pub fn first_bytes(&mut self) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        (&self.file).take(4).read_to_end(&mut bytes)?;
        self.file.rewind()?;
        Ok(bytes)
    }
}

pub enum OutputFile {
    /// Standard output, a named pipe or a device. It cannot be read back.
    Stream(Box<dyn Write>),
    /// This only gets its final name when it is complete.
    File {
        file: File,
        temporary: Temporary,
        path: PathBuf,
        force: bool,
    },
}

impl OutputFile {
    pub fn create(location: &Location, force: bool) -> Result<Self> {
        let Location::File(path) = location else {
            let stdout = io::stdout();
            if stdout.is_terminal() {
                return Err(
                    "audio is not written to a terminal. Use --output to write a file".into(),
                );
            }
            return Ok(Self::Stream(Box::new(stdout)));
        };
        let failed = |error| cannot_write(path, &error);
        if is_special(path) {
            let output = OpenOptions::new().write(true).open(path).map_err(failed)?;
            return Ok(Self::Stream(Box::new(output)));
        }
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(failed)?;
        }
        // A symbolic link must stay a link.
        let path = if path.is_symlink() {
            path.canonicalize().map_err(failed)?
        } else {
            path.to_owned()
        };
        // Not based on the name of the output, which may already have the greatest length.
        let name = |number| path.with_file_name(temporary_name(number));
        let (file, temporary) = Temporary::create(name, &mut OpenOptions::new()).map_err(failed)?;
        Ok(Self::File {
            file,
            temporary,
            path,
            force,
        })
    }

    pub fn set_permissions(&self, permissions: fs::Permissions) -> io::Result<()> {
        match self {
            Self::Stream(_) => Ok(()),
            Self::File { file, .. } => file.set_permissions(permissions),
        }
    }

    /// Completes the file, with the same modification time as `input`.
    pub fn finish(mut self, input: Option<&InputFile>) -> Result<()> {
        self.flush()?;
        let Self::File {
            file,
            temporary,
            path,
            force,
        } = self
        else {
            return Ok(());
        };
        if let Some(modified) = input.and_then(InputFile::modified) {
            // Not every file system can store it.
            let _ = file.set_modified(modified);
        }
        file.sync_all()?;
        // Windows cannot rename open files.
        drop(file);
        let result = if force {
            temporary.rename(&path)
        } else {
            temporary.rename_to_new(&path)
        };
        result.map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => already_exists(&path).into(),
            _ => cannot_write(&path, &error).into(),
        })
    }
}

impl Write for OutputFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Stream(stream) => stream.write(bytes),
            Self::File { file, .. } => file.write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Stream(stream) => stream.flush(),
            Self::File { file, .. } => file.flush(),
        }
    }
}

impl Seek for OutputFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        match self {
            Self::Stream(_) => Err(io::ErrorKind::NotSeekable.into()),
            Self::File { file, .. } => file.seek(to),
        }
    }
}
