//! Changes input at random and keeps what reaches new code, as a start for further changes.
//!
//! Start it with `tools/fuzz/run.sh`, which adds the flags that make this possible.

mod coverage;
mod memory;
mod mutate;
mod targets;

use coverage::Coverage;
use memory::Measured;
use mutate::{Random, mutate};
use std::collections::HashSet;
use std::error::Error;
use std::fs::{self, File};
use std::io::{Seek, Write};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use std::{env, process, thread};
use targets::{TARGETS, Target};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[global_allocator]
static ALLOCATOR: Measured = Measured;

const USAGE: &str = "\
Usage: tools/fuzz/run.sh [--seconds N] [--workers N] [TARGET]...
       tools/fuzz/run.sh --repeat TARGET FILE...

Each target runs for N seconds (default 60) in a number of processes (default 2).
Input that breaks something is saved in target/fuzz/findings. --repeat runs such a file again.
The inputs that reach different code stay in target/fuzz/corpus for the next time.

Targets: file, frame, metadata, tags, wav, flac, round-trip, long (default: all, at the same time)
";

const MAX_INPUT: usize = 20_000;
/// All inputs are small, so nothing needs more. Restoring a WAV file may expand 64 MiB.
const MAX_MEMORY: usize = 400 << 20;
/// Most take milliseconds. Expanding 64 MiB takes a few seconds, and longer on a busy computer.
const SLOW: Duration = Duration::from_secs(30);
const HANGS: Duration = Duration::from_secs(60);
const SYNC_INTERVAL: Duration = Duration::from_secs(10);

fn project_root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

fn folder(kind: &str, target: &str) -> Result<PathBuf> {
    let path = project_root().join("target/fuzz").join(kind).join(target);
    fs::create_dir_all(&path)?;
    Ok(path)
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("error: {error}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<bool> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--help") => {
            print!("{USAGE}");
            return Ok(true);
        }
        Some("--worker") => {
            let [_, target, number, seconds] = &args[..] else {
                return Err("--worker is only for internal use".into());
            };
            work(find(target)?, number.parse()?, seconds.parse()?)?;
            return Ok(true);
        }
        Some("--repeat") => {
            let target = find(args.get(1).ok_or("--repeat needs a target")?)?;
            for file in &args[2..] {
                let input = fs::read(file)?;
                let start = Instant::now();
                let memory = memory::measure(|| (target.run)(&input));
                println!("{file}: {:?}, {} KiB", start.elapsed(), memory >> 10);
            }
            return Ok(true);
        }
        _ => {}
    }

    let mut seconds = 60;
    let mut workers = 2;
    let mut names = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--seconds" => seconds = args.next().ok_or("--seconds needs a number")?.parse()?,
            "--workers" => workers = args.next().ok_or("--workers needs a number")?.parse()?,
            _ => names.push(find(&arg)?.name),
        }
    }
    if names.is_empty() {
        names = TARGETS.iter().map(|target| target.name).collect();
    }
    start_workers(&names, seconds, workers)
}

fn find(name: &str) -> Result<&'static Target> {
    let target = TARGETS.iter().find(|target| target.name == name);
    Ok(target.ok_or_else(|| format!("unknown target: {name}"))?)
}

/// Runs each worker as a process, because some errors end a process.
fn start_workers(names: &[&str], seconds: u64, workers: usize) -> Result<bool> {
    let end = Instant::now() + Duration::from_secs(seconds);
    // Looked up once, because the answer changes if the program is compiled again meanwhile.
    let program = env::current_exe()?;
    let start = |name: &str, number: usize| -> Result<Child> {
        let left = end.saturating_duration_since(Instant::now()).as_secs();
        Ok(Command::new(&program)
            .args(["--worker", name, &number.to_string(), &left.to_string()])
            .spawn()?)
    };
    let mut running = Vec::new();
    for &name in names {
        for number in 0..workers {
            running.push((name, number, start(name, number)?));
        }
    }
    let mut failures = 0;
    while let Some((name, number, mut child)) = running.pop() {
        let Some(status) = child.try_wait()? else {
            running.insert(0, (name, number, child));
            thread::sleep(Duration::from_millis(50));
            continue;
        };
        if status.success() {
            continue;
        }
        failures += 1;
        let current = current_input(name, number)?;
        let saved = folder("findings", name)?.join(format!("{}-{failures}", process::id()));
        fs::copy(current, &saved)?;
        println!("{name}: {status}, input saved as {}", saved.display());
        // One bug is often found again and again.
        if failures < 20 && Instant::now() < end {
            running.push((name, number, start(name, number)?));
        }
    }
    println!("{failures} problems found");
    Ok(failures == 0)
}

/// Where a worker leaves its input before running it.
fn current_input(target: &str, number: usize) -> Result<PathBuf> {
    Ok(folder("current", target)?.join(number.to_string()))
}

fn work(target: &Target, number: usize, seconds: u64) -> Result<()> {
    let started = Instant::now();
    let seconds = Duration::from_secs(seconds);
    let folder = folder("corpus", target.name)?;
    let mut current = File::create(current_input(target.name, number)?)?;
    let mut coverage = Coverage::new();
    let mut corpus = Vec::<Vec<u8>>::new();
    let mut runs = 0_u64;
    let mut slowest = Duration::ZERO;
    let mut most_memory = 0;
    watch_for_hangs(started);

    let mut try_input = |input: &[u8], coverage: &mut Coverage| -> Result<bool> {
        current.rewind()?;
        current.write_all(input)?;
        current.set_len(input.len() as u64)?;
        RUNNING_SINCE.store(started.elapsed().as_millis() as u64 + 1, Ordering::Relaxed);
        coverage.start();
        let start = Instant::now();
        let mut result = Ok(());
        let memory = memory::measure(|| {
            result = panic::catch_unwind(AssertUnwindSafe(|| (target.run)(input)));
        });
        let elapsed = start.elapsed();
        RUNNING_SINCE.store(0, Ordering::Relaxed);
        let is_new = coverage.finish();
        runs += 1;
        slowest = slowest.max(elapsed);
        most_memory = most_memory.max(memory);
        if result.is_err() {
            process::exit(101);
        }
        if elapsed > SLOW || memory > MAX_MEMORY {
            eprintln!("{}: {elapsed:?}, {} MiB", target.name, memory >> 20);
            process::exit(102);
        }
        Ok(is_new)
    };

    for seed in (target.seeds)() {
        if started.elapsed() >= seconds && !corpus.is_empty() {
            break;
        }
        if try_input(&seed, &mut coverage)? {
            corpus.push(seed);
        }
    }
    let mut known = HashSet::new();
    let mut last_sync = None::<Instant>;
    let mut random = Random::new(number as u64 + 1 + u64::from(process::id()) * 1_000);
    while started.elapsed() < seconds {
        if last_sync.is_none_or(|last| last.elapsed() > SYNC_INTERVAL) {
            let paths = fs::read_dir(&folder)?.map(|entry| Ok(entry?.path()));
            let mut paths = paths.collect::<Result<Vec<_>>>()?;
            paths.retain(|path| !known.contains(path));
            // There can be thousands, so each worker starts with other ones, and leaves time for
            // new input.
            let first = random.below(paths.len().max(1));
            paths.rotate_left(first);
            let until = started.elapsed() + seconds.saturating_sub(started.elapsed()) / 2;
            for path in paths {
                if started.elapsed() >= until {
                    break;
                }
                let input = fs::read(&path)?;
                if try_input(&input, &mut coverage)? {
                    corpus.push(input);
                }
                known.insert(path);
            }
            last_sync = Some(Instant::now());
        }
        // Recent finds are the least explored.
        let recent = corpus.len().min(20);
        let chosen = if random.below(3) == 0 {
            corpus.len() - 1 - random.below(recent)
        } else {
            random.below(corpus.len())
        };
        let mut input = corpus[chosen].clone();
        let other = random.below(corpus.len());
        mutate(&mut input, &corpus[other], MAX_INPUT, &mut random);
        if try_input(&input, &mut coverage)? {
            let path = folder.join(format!("{:08x}-{}", crc32fast::hash(&input), input.len()));
            // Another worker must not read half a file.
            let unfinished = current_input(target.name, number)?.with_extension("new");
            fs::write(&unfinished, &input)?;
            fs::rename(unfinished, &path)?;
            known.insert(path);
            corpus.push(input);
        }
    }
    println!(
        "{} {number}: {runs} runs, {} inputs, {} places in the code, slowest {} ms, at most {} MiB",
        target.name,
        corpus.len(),
        coverage.places(),
        slowest.as_millis(),
        most_memory >> 20
    );
    Ok(())
}

/// Milliseconds after the start of the worker, or 0 between two inputs.
static RUNNING_SINCE: AtomicU64 = AtomicU64::new(0);

fn watch_for_hangs(started: Instant) {
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(1));
            let since = RUNNING_SINCE.load(Ordering::Relaxed);
            let elapsed = started.elapsed().as_millis() as u64;
            if since != 0 && elapsed.saturating_sub(since) > HANGS.as_millis() as u64 {
                eprintln!("no result after {} seconds", HANGS.as_secs());
                process::exit(103);
            }
        }
    });
}
