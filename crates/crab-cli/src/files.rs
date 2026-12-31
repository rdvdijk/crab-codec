//! Choosing input and output files, and writing output safely.

use crate::{Inputs, Output, Result, terminal};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, IsTerminal, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

pub fn is_pipe(path: &Path) -> bool {
    path == Path::new("-")
}

pub struct Job {
    pub input: PathBuf,
    /// The same as `input` if nothing is written.
    pub output: PathBuf,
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
    path: PathBuf,
    /// The path that the output gets inside an output folder.
    relative: PathBuf,
    in_folder: bool,
}

impl Found {
    fn shown(&self, from: Option<&PathBuf>) -> PathBuf {
        if from.is_some() {
            self.relative.clone()
        } else {
            self.path.clone()
        }
    }
}

fn only_folder(inputs: &Inputs) -> Option<PathBuf> {
    match &inputs.files[..] {
        [folder] if inputs.recursive && !is_pipe(folder) && folder.is_dir() => Some(folder.clone()),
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
            input_bytes: size(&found.path),
            output: found.path.clone(),
            input: found.path,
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
    let target = output.output.as_deref();
    let to_folder = target.is_some_and(|target| {
        !is_pipe(target)
            && (target.is_dir()
                || inputs.files.len() > 1
                || inputs.files.iter().any(|file| file.is_dir())
                || target
                    .as_os_str()
                    .to_string_lossy()
                    .ends_with(['/', std::path::MAIN_SEPARATOR]))
    });
    if target.is_some_and(is_pipe) && found.len() > 1 {
        plan.problems
            .push("only one file can be written to standard output".into());
        return plan;
    }

    if to_folder {
        plan.to = target.map(Path::to_owned);
    }
    let mut outputs = HashSet::new();
    for found in found {
        let output_path = match target {
            Some(folder) if to_folder => folder.join(found.relative.with_extension(new_extension)),
            Some(file) => file.to_owned(),
            None if is_pipe(&found.path) => found.path.clone(),
            None => found.path.with_extension(new_extension),
        };
        let shown = output_path.display();
        if !is_pipe(&output_path) {
            if !outputs.insert(comparable(&output_path)) {
                plan.problems.push(format!(
                    "{}: another file is already converted to {shown}",
                    found.path.display()
                ));
                continue;
            }
            if is_same_file(&found.path, &output_path) {
                plan.problems
                    .push(format!("{shown}: the output would replace the input"));
                continue;
            }
            if output_path.exists() && !is_special(&output_path) && !output.force {
                if found.in_folder {
                    plan.skipped += 1;
                    if is_newer(&found.path, &output_path) {
                        plan.notes.push(format!(
                            "{}: skipped, although it is newer than {shown}. Use --force to \
                             convert it again",
                            found.path.display()
                        ));
                    }
                } else {
                    plan.problems.push(already_exists(&output_path));
                }
                continue;
            }
        }
        let shown_output = match output_path.file_name() {
            Some(name) if to_folder || target.is_none() => name.into(),
            _ => output_path.clone(),
        };
        plan.jobs.push(Job {
            shown_input: found.shown(plan.from.as_ref()),
            shown_output,
            input_bytes: size(&found.path),
            input: found.path,
            output: output_path,
        });
    }
    plan
}

/// The same for paths that lead to the same file on systems that usually ignore case.
fn comparable(path: &Path) -> PathBuf {
    if cfg!(any(windows, target_os = "macos")) {
        path.to_string_lossy().to_lowercase().into()
    } else {
        path.to_owned()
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

fn is_same_file(a: &Path, b: &Path) -> bool {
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

fn size(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |metadata| metadata.len())
}

fn find(inputs: &Inputs, extensions: &[&str], problems: &mut Vec<String>) -> Vec<Found> {
    let mut found = Vec::new();
    for path in &inputs.files {
        if !path.is_dir() || is_pipe(path) {
            found.push(Found {
                path: path.clone(),
                relative: path.file_name().unwrap_or_default().into(),
                in_folder: false,
            });
        } else if !inputs.recursive {
            problems.push(format!(
                "{} is a folder. Use --recursive to handle the files in it",
                path.display()
            ));
        } else if let Err(error) = find_in_folder(path, path, extensions, &mut found, problems) {
            problems.push(format!("{}: {error}", path.display()));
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
                path,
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
    _copy: Option<Temporary>,
}

impl InputFile {
    /// Standard input is copied to a temporary file first, because some formats need to be read
    /// more than once.
    pub fn open(path: &Path) -> io::Result<Self> {
        if !is_pipe(path) {
            return Ok(Self {
                file: File::open(path)?,
                _copy: None,
            });
        }
        let folder = std::env::temp_dir();
        let name = |number| folder.join(format!("crab-{}-{number}.tmp", std::process::id()));
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let (mut file, copy) = Temporary::create(name, &mut options)?;
        io::copy(&mut io::stdin().lock(), &mut file)?;
        file.rewind()?;
        Ok(Self {
            file,
            _copy: Some(copy),
        })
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
    pub fn create(path: &Path, force: bool) -> Result<Self> {
        if is_pipe(path) {
            let stdout = io::stdout();
            if stdout.is_terminal() {
                return Err(
                    "audio is not written to a terminal. Use --output to write a file".into(),
                );
            }
            return Ok(Self::Stream(Box::new(stdout)));
        }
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
        let name =
            |number| path.with_added_extension(format!("{}-{number}.tmp", std::process::id()));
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
    pub fn finish(mut self, input: Option<&File>) -> Result<()> {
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
        if let Some(modified) = input.and_then(|input| input.metadata().ok()?.modified().ok()) {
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
