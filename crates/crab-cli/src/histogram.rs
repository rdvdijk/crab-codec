//! Shows how the bitrate varies in a file, and how its audio is compressed.

use crate::progress::clock;
use crab_codec::{AudioFormat, ChannelChange, FrameCoding, FrameInfo, Settings};
use std::fmt::Write;

/// Characters for the longest bar.
const BAR: usize = 40;
/// Characters for the whole length of the file.
const COLUMNS: usize = 64;
/// Lines of the graph over time.
const LINES: usize = 6;

/// The first is empty and the last is full.
const VERTICAL: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
const HORIZONTAL: [char; 9] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];

/// Lines of text for a file with this number of samples per channel.
pub fn histogram(frames: &[FrameInfo], format: AudioFormat, samples: u64) -> String {
    let mut out = String::new();
    if frames.is_empty() {
        return out;
    }
    let bitrates = Bitrates {
        frames,
        rate: format.sample_rate.into(),
    };
    describe(&mut out, &bitrates, format, samples);
    if frames.len() > 1 {
        let bars = Bars::new(&bitrates);
        bars.draw(&mut out, &bitrates);
        draw_over_time(&mut out, &bitrates, &bars, samples);
        out.push('\n');
    }
    out
}

/// In kbit/s.
struct Bitrates<'a> {
    frames: &'a [FrameInfo],
    /// Samples per second.
    rate: f64,
}

impl Bitrates<'_> {
    fn of(&self, frame: &FrameInfo) -> f64 {
        self.average(frame.bytes.into(), frame.samples.into())
    }

    fn average(&self, bytes: u64, samples: u64) -> f64 {
        8.0 * bytes as f64 * self.rate / samples as f64 / 1000.0
    }

    /// Of all frames together.
    fn samples(&self) -> u64 {
        self.frames
            .iter()
            .map(|frame| u64::from(frame.samples))
            .sum()
    }
}

fn line(out: &mut String, name: &str, value: &str) {
    writeln!(out, "  {name:<14}{value}").expect("writing to a string cannot fail");
}

fn describe(out: &mut String, bitrates: &Bitrates, format: AudioFormat, samples: u64) {
    let frames = bitrates.frames;
    let longest = frames.iter().map(|frame| frame.samples).max().unwrap_or(0);
    let seconds = f64::from(longest) / bitrates.rate;
    line(
        out,
        "Frames",
        &format!("{} of {longest} samples, {seconds:.1} s", frames.len()),
    );
    let missing = samples.saturating_sub(bitrates.samples());
    if missing > 0 {
        line(
            out,
            "Missing",
            &format!("{missing} samples, because of damage"),
        );
    }
    let bytes = frames.iter().map(|frame| u64::from(frame.bytes)).sum();
    let average = bitrates.average(bytes, bitrates.samples());
    let uncompressed = bitrates.rate * f64::from(format.bits) * f64::from(format.channels) / 1000.0;
    line(
        out,
        "Bitrate",
        &format!("{average:.0} kbit/s on average, {uncompressed:.0} without compression"),
    );
    let by_bitrate = |a: &&FrameInfo, b: &&FrameInfo| bitrates.of(a).total_cmp(&bitrates.of(b));
    if frames.len() > 1 {
        for (name, frame) in [
            ("Lowest", frames.iter().min_by(by_bitrate)),
            ("Highest", frames.iter().max_by(by_bitrate)),
        ] {
            let Some(frame) = frame else { continue };
            let at = clock((frame.position as f64 / bitrates.rate) as u64);
            line(
                out,
                name,
                &format!("{:.0} kbit/s at {at}", bitrates.of(frame)),
            );
        }
    }

    // Encoders use the same settings for the whole file.
    let settings = frames.iter().find_map(|frame| match &frame.coding {
        FrameCoding::Predicted(settings) => Some(settings),
        _ => None,
    });
    if let Some(settings) = settings {
        line(out, "Preset", settings.name());
        if let Settings::Adaptive(adaptive) = settings {
            let solvers = adaptive.solvers.iter().map(|solver| solver.samples.into());
            line(out, "Solvers", &format!("{} samples", list(solvers)));
            let filters = adaptive.filters.iter().map(|filter| filter.taps);
            line(out, "Filters", &format!("{} samples", list(filters)));
        }
    }

    let mut count = |name, is_counted: &dyn Fn(&FrameInfo) -> bool| {
        let count = frames.iter().filter(|frame| is_counted(frame)).count();
        if count > 0 {
            line(out, name, &in_frames(count, frames.len()));
        }
    };
    count("Constant", &|frame| frame.coding == FrameCoding::Constant);
    count("Uncompressed", &|frame| {
        frame.coding == FrameCoding::Verbatim
    });
    count("Unused bits", &|frame| frame.unused_bits > 0);
    count("Unused values", &|frame| {
        frame.changes.contains(&ChannelChange::Renumbered)
    });
    count("Equal channels", &|frame| {
        frame.changes.contains(&ChannelChange::Copied)
    });
    describe_amplification(out, frames);
}

fn describe_amplification(out: &mut String, frames: &[FrameInfo]) {
    let decibels = |frame: &FrameInfo| {
        let changes = frame.changes.iter();
        let decibels = changes.filter_map(|change| match change {
            ChannelChange::Amplified { factor } => Some(20.0 * factor.log10()),
            _ => None,
        });
        decibels.collect::<Vec<_>>()
    };
    let amplified: Vec<_> = frames
        .iter()
        .map(decibels)
        .filter(|decibels| !decibels.is_empty())
        .collect();
    let all = || amplified.iter().flatten().copied();
    let (Some(least), Some(most)) = (all().min_by(f64::total_cmp), all().max_by(f64::total_cmp))
    else {
        return;
    };
    let range = if most - least < 0.1 {
        format!("{most:+.1} dB")
    } else {
        format!("{least:+.1} to {most:+.1} dB")
    };
    let count = in_frames(amplified.len(), frames.len());
    line(out, "Amplified", &format!("{count}, by {range}"));
}

fn in_frames(count: usize, all: usize) -> String {
    if count == all {
        "in all frames".into()
    } else if count == 1 {
        "in 1 frame".into()
    } else {
        format!("in {count} frames")
    }
}

fn list(numbers: impl Iterator<Item = u16>) -> String {
    let numbers: Vec<_> = numbers.map(|number| number.to_string()).collect();
    match &numbers[..] {
        [] => "0".into(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// The ranges of bitrates that get a bar.
struct Bars {
    /// The lowest bitrate of the first range, in units of `step`.
    first: u64,
    count: usize,
    /// How many kbit/s each range covers.
    step: u64,
}

impl Bars {
    fn new(bitrates: &Bitrates) -> Self {
        const MOST: f64 = 14.0;
        let mut sorted: Vec<_> = bitrates
            .frames
            .iter()
            .map(|frame| (bitrates.of(frame), u64::from(frame.samples)))
            .collect();
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
        let all = bitrates.samples();
        // The bitrate that this part of the audio does not exceed.
        let quantile = |part: f64| {
            let mut before = 0;
            let reached = sorted.iter().find(|(_, samples)| {
                before += samples;
                before as f64 >= part * all as f64
            });
            reached.or(sorted.last()).map_or(0.0, |found| found.0)
        };
        // A few frames of silence would otherwise leave no room for the rest.
        let (low, high) = (quantile(0.01), quantile(0.99));
        let step = round_step((high - low) / MOST);
        let first = low as u64 / step;
        Self {
            first,
            count: (high as u64 / step - first) as usize + 1,
            step,
        }
    }

    fn low(&self) -> u64 {
        self.first * self.step
    }

    fn high(&self) -> u64 {
        (self.first + self.count as u64) * self.step
    }

    fn draw(&self, out: &mut String, bitrates: &Bitrates) {
        // One more on each side for what is outside.
        let mut samples = vec![0; self.count + 2];
        for frame in bitrates.frames {
            let step = bitrates.of(frame) as u64 / self.step;
            let bar = (step + 1).saturating_sub(self.first) as usize;
            samples[bar.min(self.count + 1)] += u64::from(frame.samples);
        }
        let most = samples.iter().copied().max().unwrap_or(1).max(1);
        let all = bitrates.samples() as f64;

        out.push_str("\n  kbit/s       Part of the audio\n");
        for (bar, &samples) in samples.iter().enumerate() {
            let name = if bar == 0 {
                format!("below {}", self.low())
            } else if bar > self.count {
                format!("above {}", self.high())
            } else {
                let from = self.low() + (bar as u64 - 1) * self.step;
                match self.step {
                    1 => from.to_string(),
                    step => format!("{from}-{}", from + step - 1),
                }
            };
            if samples == 0 && (bar == 0 || bar > self.count) {
                continue;
            }
            let length = samples as f64 / most as f64;
            let drawn = draw_bar(length);
            let time = clock((samples as f64 / bitrates.rate).round() as u64);
            let percentage = 100.0 * samples as f64 / all;
            writeln!(
                out,
                "  {name:>11}  {drawn:BAR$} {percentage:5.1}%  {time:>9}"
            )
            .expect("writing to a string cannot fail");
        }
    }
}

/// The smallest of 1, 2, 5, 10, 20, 50 and so on that is not less than `least`.
fn round_step(least: f64) -> u64 {
    let mut unit = 1;
    loop {
        for step in [unit, 2 * unit, 5 * unit] {
            if step as f64 >= least {
                return step;
            }
        }
        unit *= 10;
    }
}

/// `length` is from 0 to 1. Only an empty bar has no length.
fn draw_bar(length: f64) -> String {
    let mut eighths = (length * 8.0 * BAR as f64).round() as usize;
    if length > 0.0 {
        eighths = eighths.max(1);
    }
    let mut bar = String::from(HORIZONTAL[8]).repeat(eighths / 8);
    if !eighths.is_multiple_of(8) {
        bar.push(HORIZONTAL[eighths % 8]);
    }
    bar
}

fn draw_over_time(out: &mut String, bitrates: &Bitrates, bars: &Bars, samples: u64) {
    // Frames get equal numbers of columns, unless there are too many of them. Missing ones count.
    let longest = bitrates.frames.iter().map(|frame| frame.samples).max();
    let frames = samples.div_ceil(longest.unwrap_or(1).into()) as usize;
    let columns = if frames < COLUMNS {
        COLUMNS / frames * frames
    } else {
        COLUMNS
    };
    let heights = over_time(bitrates, samples, columns);
    let (low, high) = (bars.low() as f64, bars.high() as f64);
    let eighths = |bitrate: f64| {
        let height = (bitrate - low) / (high - low) * (8 * LINES) as f64;
        // At least a thin line, so that only missing audio is empty.
        height.round().clamp(1.0, (8 * LINES) as f64) as usize
    };

    out.push_str("\n  kbit/s       Over time\n");
    for line in (0..LINES).rev() {
        let label = if line == LINES - 1 {
            bars.high().to_string()
        } else if line == 0 {
            bars.low().to_string()
        } else {
            String::new()
        };
        let row = heights.iter().map(|bitrate| {
            let eighths = bitrate.map_or(0, eighths);
            VERTICAL[eighths.saturating_sub(8 * line).min(8)]
        });
        let row: String = row.collect();
        writeln!(out, "  {label:>11}  {}", row.trim_end())
            .expect("writing to a string cannot fail");
    }
    let end = clock((samples as f64 / bitrates.rate) as u64);
    let start = clock(0);
    let room = columns.saturating_sub(start.len() + 1);
    writeln!(out, "  {:11}  {start} {end:>room$}", "").expect("writing to a string cannot fail");
}

/// The average bitrate in equal parts of the file. `None` where audio is missing.
fn over_time(bitrates: &Bitrates, samples: u64, columns: usize) -> Vec<Option<f64>> {
    let width = samples as f64 / columns as f64;
    // The bytes and the samples in each part.
    let mut sums = vec![(0.0, 0.0); columns];
    for frame in bitrates.frames {
        let start = frame.position as f64;
        let end = start + f64::from(frame.samples);
        let bytes = f64::from(frame.bytes) / f64::from(frame.samples);
        let first = (start / width) as usize;
        for (column, sum) in sums.iter_mut().enumerate().skip(first) {
            let from = start.max(column as f64 * width);
            let to = end.min((column + 1) as f64 * width);
            if to <= from {
                break;
            }
            sum.0 += bytes * (to - from);
            sum.1 += to - from;
        }
    }
    sums.into_iter()
        .map(|(bytes, samples)| {
            (samples > 0.0).then_some(8.0 * bytes * bitrates.rate / samples / 1000.0)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crab_codec::{Decoder, Encoder, EncoderOptions};
    use std::io::Cursor;

    const FRAME: usize = 1_000;

    /// Frames with noise of these sizes, in bits, and what `histogram` makes of them.
    fn example(sizes: &[u32]) -> (Vec<FrameInfo>, String) {
        let mut noise = crab_test_signals::Noise::new(1);
        let samples: Vec<_> = sizes
            .iter()
            .flat_map(|&size| [size; FRAME])
            .map(|size| if size == 0 { 0 } else { noise.sample(size) })
            .collect();
        let format = AudioFormat::new(1_000, 1, 16);
        let mut options = EncoderOptions::default();
        options.settings = Settings::fast();
        options.frame_length = Some(FRAME as u32);
        let mut encoder = Encoder::with_options(Vec::new(), format, options).unwrap();
        encoder.write(&samples).unwrap();
        let file = encoder.finish().unwrap();
        let frames = Decoder::new(Cursor::new(file)).unwrap().frames().unwrap();
        let shown = histogram(&frames, format, samples.len() as u64);
        (frames, shown)
    }

    #[test]
    fn every_second_is_in_one_bar() {
        let sizes: Vec<_> = (0..200).map(|i| 4 + i % 9).collect();
        let (_, shown) = example(&sizes);
        let bars = shown.lines().skip_while(|line| !line.contains("Part of"));
        let bars: Vec<_> = bars.skip(1).take_while(|line| !line.is_empty()).collect();
        let seconds = bars.iter().map(|bar| {
            let (minutes, seconds) = bar.rsplit_once(' ').unwrap().1.split_once('m').unwrap();
            let seconds: u32 = seconds.trim_end_matches('s').parse().unwrap();
            60 * minutes.parse::<u32>().unwrap() + seconds
        });
        assert_eq!(seconds.sum::<u32>(), 200);
        assert!((5..=17).contains(&bars.len()), "{shown}");
        assert!(
            shown.lines().all(|line| line.chars().count() <= 80),
            "{shown}"
        );
    }

    #[test]
    fn a_little_silence_does_not_hide_the_differences() {
        let mut sizes: Vec<_> = (0..300).map(|i| 10 + i % 2).collect();
        sizes[7] = 0;
        let (_, shown) = example(&sizes);
        assert!(shown.contains(" below "), "{shown}");
        assert!(shown.contains("Constant      in 1 frame\n"), "{shown}");
    }

    #[test]
    fn missing_audio_is_empty_over_time() {
        let (mut frames, _) = example(&[8; 32]);
        frames.drain(8..16);
        let shown = histogram(&frames, AudioFormat::new(1_000, 1, 16), 32_000);
        assert!(shown.contains("Missing       8000 samples"), "{shown}");
        let (_, over_time) = shown.split_once("Over time").unwrap();
        let lowest = over_time.lines().nth(LINES).unwrap();
        let columns: Vec<_> = lowest.chars().skip(15).collect();
        assert_eq!(columns.len(), 64);
        for (column, character) in columns.iter().enumerate() {
            assert_eq!(*character == ' ', (16..32).contains(&column), "{shown}");
        }
    }

    #[test]
    fn few_frames_are_enough() {
        assert_eq!(histogram(&[], AudioFormat::new(1_000, 1, 16), 0), "");
        assert!(!example(&[8]).1.contains("Over time"));
        for sizes in [&[0, 0][..], &[8, 0], &[8; 3]] {
            assert!(example(sizes).1.contains("Over time"));
        }
    }

    #[test]
    fn steps_are_round() {
        for (least, step) in [
            (0.0, 1),
            (1.0, 1),
            (1.1, 2),
            (3.0, 5),
            (6.0, 10),
            (201.0, 500),
        ] {
            assert_eq!(round_step(least), step);
        }
    }
}
