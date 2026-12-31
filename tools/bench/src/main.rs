//! Compares CRAB with other lossless codecs, and records the results.

mod codecs;
mod record;
mod report;
mod scaling;
mod wav;

use codecs::{CODECS, Codec, Task};
use report::{Sizes, Speed};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use std::{fs, thread};
use wav::Wav;

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

const USAGE: &str = "\
Compare lossless codecs on the test corpus.

Usage: cargo run --release -p crab-bench -- [options] [quick|tuning|heldout|independent]...

Sets:
  quick        25 seconds of every tuning recording, about 10 minutes (default)
  tuning       the recordings used to choose settings
  heldout      never for choosing settings, but no longer independent
  independent  only for checking goals at milestones, and never recorded

Record a run and draw the report:
  --record     measure everything with the given sets (default tuning), save the results in
               benchmarks/runs, and write benchmarks/report.html
  --fresh      also measure sizes again that an earlier run with the same program recorded
  --render     only write benchmarks/report.html again

Options:
  --codecs A,B only run codecs whose name contains A or B, and the baseline
  --speed      also measure speed on the quick set, one file and thread at a time
  --scaling    only measure how CRAB's speed grows with the number of threads
  --out DIR    write report.md and sizes.tsv to DIR (default target/bench)
  --help       show this text
";

const EXCERPT_SECONDS: usize = 25;
const SPEED_REPEATS: usize = 3;
/// The slowest codecs run far longer than timing noise lasts, so repeating them adds little.
const REPEAT_WITHIN: Duration = Duration::from_secs(60);

struct Options {
    sets: Vec<String>,
    codecs: Vec<String>,
    speed: bool,
    scaling: bool,
    record: bool,
    fresh: bool,
    render: bool,
    out: PathBuf,
}

struct Recording {
    set: String,
    group: String,
    file: String,
    path: PathBuf,
    bytes: u64,
}

fn main() -> ExitCode {
    let options = match parse_args(std::env::args().skip(1)) {
        Ok(Some(options)) => options,
        Ok(None) => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(message) => {
            eprintln!("{message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn parse_args(
    mut args: impl Iterator<Item = String>,
) -> std::result::Result<Option<Options>, String> {
    let mut options = Options {
        sets: Vec::new(),
        codecs: vec![String::new()],
        speed: false,
        scaling: false,
        record: false,
        fresh: false,
        render: false,
        out: project_root().join("target/bench"),
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "quick" | "tuning" | "heldout" | "independent" => options.sets.push(arg),
            "--codecs" => {
                let names = args.next().ok_or("--codecs needs a list of names")?;
                options.codecs = names.split(',').map(str::to_owned).collect();
            }
            "--speed" => options.speed = true,
            "--scaling" => options.scaling = true,
            "--record" => options.record = true,
            "--fresh" => options.fresh = true,
            "--render" => options.render = true,
            "--out" => options.out = args.next().ok_or("--out needs a directory")?.into(),
            "--help" => return Ok(None),
            _ => return Err(format!("unknown argument: {arg}")),
        }
    }
    if options.sets.is_empty() {
        let default = if options.record { "tuning" } else { "quick" };
        options.sets.push(default.to_owned());
    }
    if options.record && options.sets.iter().any(|set| set == "independent") {
        // Measuring it in every run is how the held-out set stopped being independent.
        return Err("the independent set is only for milestones, so it is not recorded".to_owned());
    }
    options.sets.sort();
    options.sets.dedup();
    Ok(Some(options))
}

/// The folder of the whole workspace.
pub fn project_root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

fn run(options: &Options) -> Result<()> {
    if options.scaling {
        return run_scaling();
    }
    if options.render {
        return record::render();
    }
    build_crab()?;
    let codecs = installed_codecs(&options.codecs)?;
    if options.record {
        return record::record(&codecs, &options.sets, options.fresh);
    }
    let names: Vec<_> = codecs.iter().map(|codec| codec.name).collect();
    let work = WorkDir::new()?;

    let sizes = measure_all_sizes(&options.sets, &codecs, &work.0, |_, _| None)?;

    let mut text = String::from("# Benchmark results\n\n");
    text.push_str(
        "Each codec used one thread. Every file was decoded and compared with the original.\n\n",
    );
    text.push_str("## Versions\n\n");
    let mut versions: Vec<_> = codecs.iter().map(|codec| codec.version()).collect();
    versions.dedup();
    for version in versions {
        text.push_str(&format!("- {version}\n"));
    }
    for set in &options.sets {
        let rows: Vec<_> = sizes.iter().filter(|row| row.set == *set).collect();
        let minutes = rows.iter().map(|row| row.seconds).sum::<f64>() / 60.0;
        text.push_str(&format!(
            "\n## Sizes: {set}\n\n{} files, {minutes:.0} minutes.\n\n{}\n{}",
            rows.len(),
            report::summary(&names, &rows),
            report::groups(&names, &rows)
        ));
    }
    if options.speed {
        let clips = speed_clips(&work.0)?;
        let speeds = measure_speeds(&codecs, &clips, 1, &work.0)?;
        text.push_str(&format!(
            "\n## Speed\n\nMultiples of real time on the quick set, one thread, best of up to {SPEED_REPEATS} runs, on {}.\n\n{}",
            processor(),
            report::speeds(&names, &speeds)
        ));
    }

    fs::create_dir_all(&options.out)?;
    fs::write(options.out.join("report.md"), &text)?;
    fs::write(options.out.join("sizes.tsv"), report::tsv(&names, &sizes))?;
    println!("{text}");
    Ok(())
}

/// The benchmark uses the real program, so it has to match the source code.
fn build_crab() -> Result<()> {
    let status = Command::new(env!("CARGO"))
        .args(["build", "--release", "--quiet", "-p", "crab-cli"])
        .current_dir(project_root())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err("the crab command does not compile".into())
    }
}

fn run_scaling() -> Result<()> {
    let recordings = find_recordings("tuning")?;
    let longest = recordings.iter().max_by_key(|recording| recording.bytes);
    let recording = longest.ok_or("the tuning set is empty")?;
    let work = WorkDir::new()?;
    let path = work.0.join("scaling.wav");
    prepare(recording, &path)?;
    println!(
        "{}/{} on {}\n",
        recording.group,
        recording.file,
        processor()
    );
    scaling::measure(&path)
}

fn installed_codecs(wanted: &[String]) -> Result<Vec<&'static Codec>> {
    let (installed, missing): (Vec<_>, Vec<_>) = CODECS
        .iter()
        .enumerate()
        .filter(|(i, codec)| *i == 0 || wanted.iter().any(|name| codec.name.contains(name)))
        .map(|(_, codec)| codec)
        .partition(|codec| codec.is_installed());
    for codec in missing {
        eprintln!("skipping {}: not installed", codec.name);
    }
    if installed.first().map(|codec| codec.name) != Some(CODECS[0].name) {
        return Err("flac is needed as the baseline and to read the corpus".into());
    }
    Ok(installed)
}

fn find_recordings(set: &str) -> Result<Vec<Recording>> {
    let source = if set == "quick" { "tuning" } else { set };
    let root = project_root().join("corpus").join(source);
    let mut recordings = Vec::new();
    for group in read_dir(&root)? {
        for path in read_dir(&group)? {
            if path.extension().is_some_and(|e| e == "part") {
                return Err(format!("{} is incomplete", path.display()).into());
            }
            recordings.push(Recording {
                set: set.to_owned(),
                group: file_name(&group),
                file: file_name(&path),
                bytes: fs::metadata(&path)?.len(),
                path,
            });
        }
    }
    Ok(recordings)
}

fn read_dir(path: &Path) -> Result<Vec<PathBuf>> {
    let entries = fs::read_dir(path).map_err(|error| {
        format!(
            "{}: {error} (run tools/corpus/fetch.sh first)",
            path.display()
        )
    })?;
    let mut paths = entries
        .map(|entry| Ok(entry?.path()))
        .collect::<Result<Vec<_>>>()?;
    paths.sort();
    Ok(paths)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// Writes the recording as a plain WAV file, so that every codec gets the same input.
fn prepare(recording: &Recording, output: &Path) -> Result<Wav> {
    let source = if recording.path.extension().is_some_and(|e| e == "flac") {
        let status = Command::new("flac")
            .args(["-d", "-s", "-f", "-o"])
            .args([output, &recording.path])
            .status()?;
        if !status.success() {
            return Err(format!("cannot decode {}", recording.path.display()).into());
        }
        Wav::read(output)?
    } else {
        Wav::read(&recording.path)?
    };
    let data = if recording.set == "quick" {
        source.excerpt(EXCERPT_SECONDS)
    } else {
        source.data()
    };
    wav::write(output, &source.format, data)?;
    Ok(Wav::read(output)?)
}

/// In the order of their names. `known` has sizes that do not have to be measured again.
fn measure_all_sizes(
    sets: &[String],
    codecs: &[&Codec],
    work: &Path,
    known: impl Fn(&Recording, &Codec) -> Option<u64> + Sync,
) -> Result<Vec<Sizes>> {
    let mut recordings = Vec::new();
    for set in sets {
        recordings.extend(find_recordings(set)?);
    }
    // Starting with the largest files keeps all cores busy until the end.
    recordings.sort_by_key(|recording| std::cmp::Reverse(recording.bytes));
    let mut sizes = in_parallel(&recordings, |i, recording| {
        measure_sizes(recording, codecs, work, i, |codec| known(recording, codec))
    })?;
    sizes.sort_by(|a, b| (&a.set, &a.group, &a.file).cmp(&(&b.set, &b.group, &b.file)));
    Ok(sizes)
}

fn measure_sizes(
    recording: &Recording,
    codecs: &[&Codec],
    work: &Path,
    index: usize,
    known: impl Fn(&Codec) -> Option<u64>,
) -> Result<Sizes> {
    let stem = index.to_string();
    let input = work.join(format!("{stem}.wav"));
    let decoded = work.join(format!("{stem}.decoded.wav"));
    let original = prepare(recording, &input)?;

    let mut encoded = Vec::new();
    for codec in codecs {
        if let Some(bytes) = known(codec) {
            encoded.push(bytes);
            continue;
        }
        let output = codec.encoded_path(work, &stem);
        let bits = original.format.bits;
        let encoding = Task {
            input: &input,
            output: &output,
            bits,
            threads: 1,
        };
        codec.encode(encoding)?;
        encoded.push(fs::metadata(&output)?.len());
        codec.decode(Task {
            input: &output,
            output: &decoded,
            ..encoding
        })?;
        let result = Wav::read(&decoded)?;
        if result.format != original.format || result.data() != original.data() {
            return Err(format!("{} is not lossless on {}", codec.name, recording.file).into());
        }
        fs::remove_file(output)?;
        fs::remove_file(&decoded)?;
    }
    let wav_bytes = fs::metadata(&input)?.len();
    fs::remove_file(input)?;
    eprintln!("measured {}/{}", recording.group, recording.file);
    Ok(Sizes {
        set: recording.set.clone(),
        group: recording.group.clone(),
        file: recording.file.clone(),
        wav_bytes,
        seconds: original.seconds(),
        encoded,
    })
}

/// A WAV file for measuring speed.
struct Clip {
    path: PathBuf,
    seconds: f64,
    bits: u16,
}

impl Clip {
    fn new(path: PathBuf, wav: &Wav) -> Self {
        Self {
            path,
            seconds: wav.seconds(),
            bits: wav.format.bits,
        }
    }
}

fn speed_clips(work: &Path) -> Result<Vec<Clip>> {
    let recordings = find_recordings("quick")?;
    in_parallel(&recordings, |i, recording| {
        let path = work.join(format!("speed-{i}.wav"));
        let wav = prepare(recording, &path)?;
        Ok(Clip::new(path, &wav))
    })
}

/// Runs one file at a time, because other running work would distort the results.
fn measure_speeds(
    codecs: &[&Codec],
    clips: &[Clip],
    threads: usize,
    work: &Path,
) -> Result<Vec<Speed>> {
    let audio: f64 = clips.iter().map(|clip| clip.seconds).sum();
    let decoded = work.join("speed-decoded.wav");

    codecs
        .iter()
        .map(|codec| {
            eprintln!("timing {} with {threads} threads", codec.name);
            let started = Instant::now();
            let mut encode = Duration::MAX;
            let mut decode = Duration::MAX;
            for _ in 0..SPEED_REPEATS {
                let mut encoding = Duration::ZERO;
                let mut decoding = Duration::ZERO;
                for clip in clips {
                    let output = codec.encoded_path(work, "speed");
                    let task = Task {
                        input: &clip.path,
                        output: &output,
                        bits: clip.bits,
                        threads,
                    };
                    let start = Instant::now();
                    codec.encode(task)?;
                    encoding += start.elapsed();
                    let task = Task {
                        input: &output,
                        output: &decoded,
                        ..task
                    };
                    let start = Instant::now();
                    codec.decode(task)?;
                    decoding += start.elapsed();
                    fs::remove_file(&output)?;
                    fs::remove_file(&decoded)?;
                }
                encode = encode.min(encoding);
                decode = decode.min(decoding);
                if started.elapsed() > REPEAT_WITHIN {
                    break;
                }
            }
            Ok(Speed {
                encode: audio / encode.as_secs_f64(),
                decode: audio / decode.as_secs_f64(),
            })
        })
        .collect()
}

/// Applies `work` to every item and returns the results in the original order.
fn in_parallel<T: Sync, R: Send>(
    items: &[T],
    work: impl Fn(usize, &T) -> Result<R> + Sync,
) -> Result<Vec<R>> {
    // Each worker may hold two copies of a long recording in memory.
    const MAX_WORKERS: usize = 12;
    let workers = thread::available_parallelism()?.get().min(MAX_WORKERS);
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let i = next.fetch_add(1, Ordering::Relaxed)
                    && let Some(item) = items.get(i)
                {
                    let result = work(i, item);
                    if result.is_err() {
                        next.store(items.len(), Ordering::Relaxed);
                    }
                    results.lock().unwrap().push((i, result));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(i, _)| *i);
    results.into_iter().map(|(_, result)| result).collect()
}

fn processor() -> String {
    fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|info| {
            let line = info.lines().find(|line| line.starts_with("model name"))?;
            Some(line.split_once(':')?.1.trim().to_owned())
        })
        .unwrap_or_else(|| "an unknown processor".to_owned())
}

/// A temporary directory that is removed even if the benchmark fails.
struct WorkDir(PathBuf);

impl WorkDir {
    fn new() -> Result<Self> {
        let path = project_root()
            .join("target")
            .join(format!("bench-work-{}", std::process::id()));
        fs::create_dir_all(&path)?;
        Ok(Self(path))
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
