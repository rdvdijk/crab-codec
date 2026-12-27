//! Handling several files at once, and reporting on them.

use crate::files::{Job, Plan};
use crate::{Inputs, Result};
use std::cell::Cell;
use std::io::{self, IsTerminal, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// Reading and checking files uses one thread for each file, so a single file cannot always keep
/// all processors busy. More files at once would mostly use more memory.
const FILES_AT_ONCE: usize = 4;

pub struct Reporter {
    quiet: bool,
    show_progress: bool,
    start: Instant,
    total_bytes: u64,
    done_bytes: AtomicU64,
    last_shown: Mutex<Option<Instant>>,
}

impl Reporter {
    fn new(quiet: bool, total_bytes: u64) -> Self {
        Self {
            quiet,
            show_progress: !quiet && io::stderr().is_terminal(),
            start: Instant::now(),
            total_bytes,
            done_bytes: AtomicU64::new(0),
            last_shown: Mutex::new(None),
        }
    }

    pub fn note(&self, line: &str) {
        if !self.quiet {
            self.problem(line);
        }
    }

    pub fn problem(&self, line: &str) {
        let mut last_shown = self.last_shown.lock().unwrap();
        if last_shown.take().is_some() {
            eprint!("{}", clear());
        }
        eprintln!("{line}");
    }

    fn show(&self) {
        const INTERVAL: Duration = Duration::from_millis(200);
        if !self.show_progress || self.total_bytes == 0 {
            return;
        }
        let mut last_shown = self.last_shown.lock().unwrap();
        if last_shown.is_some_and(|last| last.elapsed() < INTERVAL) {
            return;
        }
        *last_shown = Some(Instant::now());
        let done = self.done_bytes.load(Ordering::Relaxed) as f64 / self.total_bytes as f64;
        let elapsed = self.start.elapsed().as_secs_f64();
        let left = if elapsed > 1.0 && done > 0.01 {
            let seconds = (elapsed / done - elapsed).ceil() as u64;
            format!(", {} left", clock(seconds))
        } else {
            String::new()
        };
        eprint!("{}{:3.0}%{left}", clear(), 100.0 * done.min(1.0));
        let _ = io::stderr().flush();
    }
}

/// The part of one file that is done.
pub struct FileProgress<'a> {
    reporter: &'a Reporter,
    bytes: u64,
    reported: Cell<u64>,
}

impl FileProgress<'_> {
    pub fn set(&self, part: f64) {
        let now = (self.bytes as f64 * part.clamp(0.0, 1.0)) as u64;
        let before = self.reported.get();
        if now > before {
            self.reported.set(now);
            let new = now - before;
            self.reporter.done_bytes.fetch_add(new, Ordering::Relaxed);
            self.reporter.show();
        }
    }

    pub fn reporter(&self) -> &Reporter {
        self.reporter
    }
}

impl Drop for FileProgress<'_> {
    fn drop(&mut self) {
        self.set(1.0);
    }
}

/// Handles all files, and returns whether everything went well.
///
/// Problems with one file do not stop the others.
pub fn run(
    plan: &Plan,
    inputs: &Inputs,
    verb: &str,
    handle: impl Fn(&Job, &FileProgress) -> Result<()> + Sync,
) -> bool {
    let total = plan.jobs.iter().map(|job| job.input_bytes).sum();
    let reporter = Reporter::new(inputs.quiet, total);
    for problem in &plan.problems {
        reporter.problem(&format!("crab: {problem}"));
    }
    let next = AtomicUsize::new(0);
    let failed = AtomicUsize::new(plan.problems.len());
    thread::scope(|scope| {
        for _ in 0..FILES_AT_ONCE
            .min(inputs.thread_count())
            .min(plan.jobs.len())
        {
            scope.spawn(|| {
                while let Some(job) = plan.jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let progress = FileProgress {
                        reporter: &reporter,
                        bytes: job.input_bytes,
                        reported: Cell::new(0),
                    };
                    if let Err(error) = handle(job, &progress) {
                        failed.fetch_add(1, Ordering::Relaxed);
                        reporter.problem(&format!("crab: {}: {error}", job.input.display()));
                    }
                }
            });
        }
    });

    let failed = failed.into_inner();
    let succeeded = plan.jobs.len() + plan.problems.len() - failed;
    if succeeded + failed + plan.skipped > 1 {
        let mut summary = format!("{succeeded} {verb}");
        if plan.skipped > 0 {
            summary += &format!(", {} skipped because the output exists", plan.skipped);
        }
        if failed > 0 {
            summary += &format!(", {failed} failed");
        }
        let seconds = reporter.start.elapsed().as_secs();
        reporter.note(&format!("{summary} in {}", clock(seconds)));
    } else if succeeded + failed + plan.skipped == 0 {
        reporter.problem("crab: no suitable files found");
        return false;
    } else {
        reporter.clear();
    }
    failed == 0
}

impl Reporter {
    fn clear(&self) {
        if self.last_shown.lock().unwrap().take().is_some() {
            eprint!("{}", clear());
        }
    }
}

/// Removes the progress line. Not every Windows terminal understands the usual codes for this.
fn clear() -> String {
    const LONGEST: usize = "100%, 1000:00:00 left".len();
    format!("\r{:LONGEST$}\r", "")
}

pub fn clock(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

pub fn size(bytes: u64) -> String {
    let bytes = bytes as f64;
    for (unit, name) in [(1e9, "GB"), (1e6, "MB"), (1e3, "kB")] {
        if bytes >= unit {
            return format!("{:.1} {name}", bytes / unit);
        }
    }
    format!("{bytes} bytes")
}
