//! Handling several files at once, and reporting on them.

use crate::files::{Job, Plan};
use crate::{Inputs, Result, terminal};
use std::io::{self, IsTerminal};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// Reading and checking files uses one thread for each file, so a single file cannot always keep
/// all processors busy. More files at once would mostly use more memory.
const FILES_AT_ONCE: usize = 4;

const INTERVAL: Duration = Duration::from_millis(200);

pub struct Reporter {
    quiet: bool,
    /// `None` if no progress is shown.
    style: Option<Style>,
    start: Instant,
    total_bytes: u64,
    total_files: usize,
    name_width: usize,
    state: Mutex<State>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    /// One line for each file. The terminal has to understand the usual codes.
    Lines,
    /// Only the total, on one line.
    Total,
}

impl Style {
    fn of_terminal() -> Self {
        if terminal::understands_codes() {
            Self::Lines
        } else {
            Self::Total
        }
    }
}

#[derive(Default)]
struct State {
    /// The files that are being handled, in the order in which they started.
    files: Vec<ActiveFile>,
    finished_files: usize,
    /// Of the files that were finished without problems.
    finished: Option<Compression>,
    done_bytes: u64,
    /// `None` if there is nothing on the screen.
    last_shown: Option<Instant>,
    /// Lines of progress on the screen, with the cursor below them.
    lines: usize,
}

/// How large encoded audio is.
#[derive(Clone, Copy)]
struct Compression {
    /// The size as a part of the audio.
    part: f64,
    /// The size of that audio.
    audio_bytes: u64,
}

impl Compression {
    fn total(files: impl Iterator<Item = Self> + Clone) -> Option<Self> {
        let audio_bytes: u64 = files.clone().map(|file| file.audio_bytes).sum();
        let encoded_bytes: f64 = files.map(|file| file.part * file.audio_bytes as f64).sum();
        (audio_bytes > 0).then_some(Self {
            part: encoded_bytes / audio_bytes as f64,
            audio_bytes,
        })
    }

    fn shown(self) -> String {
        format!("size {:.1}%", 100.0 * self.part)
    }
}

struct ActiveFile {
    /// The position in the plan.
    number: usize,
    name: String,
    stage: &'static str,
    /// From 0 to 1.
    part: f64,
    compression: Option<Compression>,
    start: Instant,
}

impl Reporter {
    fn new(plan: &Plan, quiet: bool) -> Self {
        let names = plan.jobs.iter().map(|job| short_name(job).chars().count());
        Self {
            quiet,
            style: (!quiet && io::stderr().is_terminal()).then(Style::of_terminal),
            start: Instant::now(),
            total_bytes: plan.jobs.iter().map(|job| job.input_bytes).sum(),
            total_files: plan.jobs.len(),
            name_width: names.max().unwrap_or(0),
            state: Mutex::default(),
        }
    }

    pub fn note(&self, line: &str) {
        if !self.quiet {
            self.problem(line);
        }
    }

    pub fn problem(&self, line: &str) {
        let mut state = self.state.lock().unwrap();
        let is_shown = state.last_shown.is_some();
        let mut text = state.clear(self.style);
        text += &terminal::printable(line);
        text.push('\n');
        if is_shown {
            text += &self.draw(&mut state);
        }
        terminal::show(&text);
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state.lock().unwrap();
        change(&mut state);
        if self.total_bytes > 0
            && state
                .last_shown
                .is_none_or(|last| last.elapsed() >= INTERVAL)
        {
            let text = state.clear(self.style) + &self.draw(&mut state);
            terminal::show(&text);
        }
    }

    /// The codes and text that show the progress where the cursor is.
    fn draw(&self, state: &mut State) -> String {
        let Some(style) = self.style else {
            return String::new();
        };
        state.last_shown = Some(Instant::now());
        let part = (state.done_bytes as f64 / self.total_bytes.max(1) as f64).min(1.0);
        let percentage = 100.0 * part;
        let left = time_left(self.start.elapsed(), part);
        if style == Style::Total {
            let left = left.map(|left| format!(", {left}")).unwrap_or_default();
            return format!("{percentage:3.0}%{left}");
        }
        let files = state.files.iter();
        let mut lines: Vec<_> = files.map(|file| file.line(self.name_width)).collect();
        if self.total_files > 1 {
            let compression = state.compression().map(Compression::shown);
            let line = format!(
                "Total: {} of {} files  {percentage:3.0}%  {:11}  {}",
                state.finished_files,
                self.total_files,
                compression.unwrap_or_default(),
                left.unwrap_or_default()
            );
            lines.push(line.trim_end().to_owned());
        }
        state.lines = lines.len();
        // Lines that are too long are cut off, because the next update could not find them otherwise.
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        format!("\x1B[?7l{text}\x1B[?7h")
    }
}

impl State {
    fn compression(&self) -> Option<Compression> {
        let active = self.files.iter().filter_map(|file| file.compression);
        Compression::total(active.chain(self.finished))
    }

    /// The codes that remove the progress from the screen.
    fn clear(&mut self, style: Option<Style>) -> String {
        const LONGEST: usize = "100%, 1000h00m00s left".len();
        let lines = std::mem::take(&mut self.lines);
        if self.last_shown.take().is_none() {
            String::new()
        } else if style == Some(Style::Total) {
            format!("\r{:LONGEST$}\r", "")
        } else if lines == 0 {
            String::new()
        } else {
            format!("\r\x1B[{lines}A\x1B[J")
        }
    }
}

impl ActiveFile {
    fn line(&self, name_width: usize) -> String {
        let compression = self.compression.map(Compression::shown);
        let left = time_left(self.start.elapsed(), self.part);
        let line = format!(
            "{:name_width$}  {}  {:3.0}%  {:11}  {}",
            self.name,
            self.stage,
            100.0 * self.part,
            compression.unwrap_or_default(),
            left.unwrap_or_default()
        );
        line.trim_end().to_owned()
    }
}

/// `None` if it is too early to tell.
fn time_left(elapsed: Duration, part: f64) -> Option<String> {
    let elapsed = elapsed.as_secs_f64();
    (elapsed > 1.0 && part > 0.01).then(|| {
        let seconds = (elapsed / part - elapsed).ceil() as u64;
        format!("{} left", clock(seconds))
    })
}

/// The name of the input, short enough to leave room for the rest in a terminal of 80 columns.
fn short_name(job: &Job) -> String {
    const LONGEST: usize = 36;
    let mut name = job.shown_input.to_string_lossy();
    if name.chars().count() > LONGEST
        && let Some(without_folder) = job.shown_input.file_name()
    {
        name = without_folder.to_string_lossy();
    }
    // Codes for the terminal in a name would disturb the lines.
    let mut name: Vec<_> = name
        .chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect();
    if name.len() > LONGEST {
        name.truncate(LONGEST - 1);
        name.push('…');
    }
    name.into_iter().collect()
}

/// The progress of one file.
pub struct FileProgress<'a> {
    reporter: &'a Reporter,
    number: usize,
    bytes: u64,
}

impl<'a> FileProgress<'a> {
    fn new(reporter: &'a Reporter, number: usize, job: &Job) -> Self {
        reporter.state.lock().unwrap().files.push(ActiveFile {
            number,
            name: short_name(job),
            stage: "",
            part: 0.0,
            compression: None,
            start: Instant::now(),
        });
        Self {
            reporter,
            number,
            bytes: job.input_bytes,
        }
    }

    /// Says how much is done, from 0 to 1. Less than before is ignored.
    pub fn set(&self, part: f64) {
        self.update(|file| file.part = file.part.max(part.min(1.0)));
    }

    /// Says what happens to the file now, in a word of 8 letters.
    pub fn stage(&self, stage: &'static str) {
        self.update(|file| file.stage = stage);
    }

    /// Says how large the encoded file is as a part of the audio, and the size of that audio.
    pub fn compression(&self, part: f64, audio_bytes: u64) {
        self.update(|file| file.compression = Some(Compression { part, audio_bytes }));
    }

    fn failed(&self) {
        self.update(|file| file.compression = None);
    }

    fn update(&self, change: impl FnOnce(&mut ActiveFile)) {
        self.reporter.update(|state| {
            let mut files = state.files.iter_mut();
            if let Some(file) = files.find(|file| file.number == self.number) {
                let bytes = |part| (self.bytes as f64 * part) as u64;
                let before = bytes(file.part);
                change(file);
                state.done_bytes += bytes(file.part) - before;
            }
        });
    }

    pub fn reporter(&self) -> &Reporter {
        self.reporter
    }
}

impl Drop for FileProgress<'_> {
    fn drop(&mut self) {
        self.set(1.0);
        self.reporter.update(|state| {
            let mut files = state.files.iter();
            if let Some(at) = files.position(|file| file.number == self.number) {
                let file = state.files.remove(at);
                let both = file.compression.into_iter().chain(state.finished);
                state.finished = Compression::total(both);
            }
            state.finished_files += 1;
        });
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
    let reporter = Reporter::new(plan, inputs.quiet);
    if let Some(folder) = &plan.from {
        reporter.note(&format!("From: {}", folder.display()));
    }
    if let Some(folder) = &plan.to {
        reporter.note(&format!("To:   {}", folder.display()));
    }
    for problem in &plan.problems {
        reporter.problem(&format!("crab: {problem}"));
    }
    for note in &plan.notes {
        reporter.note(note);
    }
    let next = AtomicUsize::new(0);
    let failed = AtomicUsize::new(plan.problems.len());
    thread::scope(|scope| {
        for _ in 0..FILES_AT_ONCE
            .min(inputs.thread_count())
            .min(plan.jobs.len())
        {
            scope.spawn(|| {
                loop {
                    let number = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = plan.jobs.get(number) else {
                        break;
                    };
                    let progress = FileProgress::new(&reporter, number, job);
                    if let Err(error) = handle(job, &progress) {
                        progress.failed();
                        failed.fetch_add(1, Ordering::Relaxed);
                        reporter.problem(&format!("crab: {}: {error}", job.input));
                    }
                }
            });
        }
    });

    let compression = {
        let mut state = reporter.state.lock().unwrap();
        terminal::show(&state.clear(reporter.style));
        state.compression()
    };
    let failed = failed.into_inner();
    let succeeded = plan.jobs.len() + plan.problems.len() - failed;
    if succeeded + failed > 1 || plan.skipped > 0 {
        let mut summary = format!("{succeeded} {verb}");
        if plan.skipped > 0 {
            summary += &format!(", {} skipped because the output exists", plan.skipped);
        }
        if failed > 0 {
            summary += &format!(", {failed} failed");
        }
        let seconds = reporter.start.elapsed().as_secs();
        summary += &format!(" in {}", clock(seconds));
        if let Some(compression) = compression {
            summary += &format!(", {}", compression.shown());
        }
        reporter.note(&summary);
    } else if succeeded + failed + plan.skipped == 0 {
        reporter.problem("crab: no suitable files found");
        return false;
    }
    failed == 0
}

pub fn clock(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}h{minutes:02}m{seconds:02}s")
    } else {
        format!("{minutes}m{seconds:02}s")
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::Location;
    use std::path::PathBuf;

    fn plan(names: &[&str]) -> Plan {
        let job = |name: &&str| Job {
            input: Location::File(PathBuf::from("folder").join(name)),
            shown_input: name.into(),
            shown_output: PathBuf::new(),
            output: Location::Standard,
            input_bytes: 1_000,
        };
        Plan {
            jobs: names.iter().map(job).collect(),
            ..Plan::default()
        }
    }

    fn reporter(plan: &Plan, style: Style) -> Reporter {
        let mut reporter = Reporter::new(plan, false);
        reporter.style = Some(style);
        // Nothing is drawn while a test changes the state.
        reporter.state.lock().unwrap().last_shown = Some(Instant::now() + Duration::from_secs(60));
        reporter
    }

    #[test]
    fn every_file_has_a_line() {
        let long = "a name that is much too long to show all of it.flac";
        let plan = plan(&["1.wav", long, "3.wav"]);
        let reporter = reporter(&plan, Style::Lines);
        let files = [0, 1, 2].map(|i| FileProgress::new(&reporter, i, &plan.jobs[i]));
        files[0].stage("encoding");
        files[0].compression(0.5, 1_000);
        files[0].set(0.25);
        files[0].set(0.2);
        files[1].stage("checking");
        files[2].compression(0.8, 500);
        let [_first, _second, third] = files;
        drop(third);
        let mut state = reporter.state.lock().unwrap();
        let text = reporter.draw(&mut state);
        let text = text.strip_prefix("\x1B[?7l").unwrap();
        let lines: Vec<_> = text.strip_suffix("\x1B[?7h").unwrap().lines().collect();
        let first = format!("{:36}  encoding   25%  size 50.0%", "1.wav");
        assert_eq!(
            lines,
            [
                &first[..],
                "a name that is much too long to sho…  checking    0%",
                "Total: 1 of 3 files   42%  size 60.0%"
            ]
        );
        assert_eq!(state.clear(reporter.style), "\r\x1B[3A\x1B[J");
        assert_eq!(state.clear(reporter.style), "");
        drop(state);
    }

    #[test]
    fn simple_terminals_get_only_the_total() {
        let plan = plan(&["1.wav", "2.wav"]);
        let reporter = reporter(&plan, Style::Total);
        let file = FileProgress::new(&reporter, 0, &plan.jobs[0]);
        file.set(0.5);
        assert_eq!(reporter.draw(&mut reporter.state.lock().unwrap()), " 25%");
    }

    #[test]
    fn the_time_left_is_only_shown_when_it_is_known() {
        assert_eq!(time_left(Duration::from_millis(900), 0.5), None);
        assert_eq!(time_left(Duration::from_secs(60), 0.001), None);
        let left = time_left(Duration::from_secs(60), 0.2);
        assert_eq!(left.as_deref(), Some("4m00s left"));
    }
}
