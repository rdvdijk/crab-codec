//! The line of text that starts a file, for people who look at it without CRAB.
//!
//! Decoders ignore it, so it can only be wrong, never harmful. It has no tags, because those can
//! change later, and can contain codes that do something to a terminal.

use crate::container::VERSION;
use crate::format::AudioFormat;
use crate::packed::Packing;

/// Always the same size, so that the encoder can complete it after the audio.
pub const BYTES: usize = 128;

#[derive(Clone, Debug)]
pub struct Summary {
    pub format: AudioFormat,
    pub preset: &'static str,
    /// Samples per channel, if known.
    pub samples: Option<u64>,
    /// The size of all frames, if known. It is shown as a percentage of the audio without compression. Metadata does not count, because it can change later.
    pub frame_bytes: Option<u64>,
}

impl Summary {
    pub fn to_bytes(&self) -> [u8; BYTES] {
        let mut line = format!("CRAB {VERSION} ({})", env!("CARGO_PKG_VERSION"));
        for part in self.parts() {
            // Only recordings of absurd lengths need more room.
            if line.len() + 3 + part.len() < BYTES {
                line.push_str(" | ");
                line.push_str(&part);
            }
        }
        let mut out = [b' '; BYTES];
        out[..line.len()].copy_from_slice(line.as_bytes());
        out[BYTES - 1] = b'\n';
        out
    }

    fn parts(&self) -> Vec<String> {
        let AudioFormat {
            sample_rate,
            channels,
            bits,
            ..
        } = self.format;
        let plural = if channels == 1 { "" } else { "s" };
        let mut parts = vec![
            self.preset.to_owned(),
            format!("{sample_rate} Hz, {bits} bits, {channels} channel{plural}"),
        ];
        if let Some(samples) = self.samples {
            let seconds = samples / u64::from(sample_rate);
            parts.push(format!("{}, {samples} samples", duration(seconds)));
        }
        if let (Some(samples @ 1..), Some(bytes)) = (self.samples, self.frame_bytes) {
            let audio_bytes = samples as f64 * Packing::new(&self.format).moment_bytes() as f64;
            let percentage = 100.0 * bytes as f64 / audio_bytes;
            let seconds = samples as f64 / f64::from(sample_rate);
            let rate = bytes as f64 * 8.0 / 1000.0 / seconds;
            parts.push(format!("{percentage:.1}%, {rate:.0} kbit/s"));
        }
        parts
    }
}

fn duration(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}h{minutes:02}m{seconds:02}s")
    } else {
        format!("{minutes}m{seconds:02}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::VERSION;

    #[test]
    fn the_library_version_names_the_format() {
        assert_eq!(env!("CARGO_PKG_VERSION_MAJOR"), "0");
        assert_eq!(env!("CARGO_PKG_VERSION_MINOR"), VERSION.to_string());
    }

    fn text(samples: Option<u64>, frame_bytes: Option<u64>, format: AudioFormat) -> String {
        let summary = Summary {
            format,
            preset: "normal",
            samples,
            frame_bytes,
        };
        let bytes = summary.to_bytes();
        assert_eq!(bytes.iter().position(|&byte| byte == b'\n'), Some(127));
        assert!(bytes[..127].iter().all(|byte| matches!(byte, b' '..=b'~')));
        let line = str::from_utf8(&bytes).unwrap().trim_end();
        let start = format!("CRAB {VERSION} ({}) | normal | ", env!("CARGO_PKG_VERSION"));
        line.strip_prefix(&start).unwrap().to_owned()
    }

    #[test]
    fn only_known_values_are_shown() {
        let stereo = AudioFormat::new(44_100, 2, 16);
        assert_eq!(text(None, None, stereo), "44100 Hz, 16 bits, 2 channels");
        assert_eq!(
            text(Some(44_100 * 3_665), None, stereo),
            "44100 Hz, 16 bits, 2 channels | 1h01m05s, 161626500 samples"
        );
        assert_eq!(
            text(Some(441_000), Some(882_000), stereo),
            "44100 Hz, 16 bits, 2 channels | 0m10s, 441000 samples | 50.0%, 706 kbit/s"
        );
        let mono = AudioFormat::new(8_000, 1, 8);
        assert_eq!(
            text(Some(0), Some(0), mono),
            "8000 Hz, 8 bits, 1 channel | 0m00s, 0 samples"
        );
    }

    #[test]
    fn a_part_without_room_is_left_out() {
        let format = AudioFormat::new(768_000, 8, 24);
        let line = text(Some(1), Some(u64::MAX), format);
        assert_eq!(line, "768000 Hz, 24 bits, 8 channels | 0m00s, 1 samples");
    }
}
