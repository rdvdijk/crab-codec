use std::{fmt, io};

/// Why something could not be read or written.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// Reading the input or writing the output failed.
    Io(io::Error),
    /// The input does not start like a CRAB file.
    NotCrab,
    /// The file header is damaged. [`Decoder::recover`](crate::Decoder::recover) may still open the
    /// file.
    DamagedHeader,
    /// The file has a format version that this library does not know.
    UnsupportedVersion(u8),
    /// The audio has properties that CRAB does not support.
    UnsupportedAudio(&'static str),
    /// The input is not a WAV file that can be read, for this reason.
    InvalidWav(&'static str),
    /// The input is not a FLAC file that can be read, for this reason.
    InvalidFlac(String),
    /// The metadata of the file is damaged.
    DamagedMetadata,
    /// The restored file differs from the one that was encoded.
    OriginalMismatch,
    /// A function was called with invalid arguments.
    InvalidInput(&'static str),
    /// Samples `start..end` of each channel could not be read. Decoding can continue after them.
    DamagedAudio {
        /// The first missing sample.
        start: u64,
        /// The first sample after the missing ones.
        end: u64,
    },
    /// The file ends too early, so an unknown amount of audio may be missing.
    Incomplete,
    /// The last 8 bytes of the file are damaged or missing. They only help to find the index, so no
    /// audio is lost.
    DamagedEnd,
    /// All audio was decoded, but it differs from what was encoded.
    HashMismatch,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::NotCrab => f.write_str("not a CRAB file"),
            Self::DamagedHeader => f.write_str("the file header is damaged"),
            Self::UnsupportedVersion(version) => {
                write!(f, "format version {version} is not supported")
            }
            Self::UnsupportedAudio(reason) | Self::InvalidInput(reason) => f.write_str(reason),
            Self::InvalidWav(reason) => write!(f, "invalid WAV file: {reason}"),
            Self::InvalidFlac(reason) => write!(f, "invalid FLAC file: {reason}"),
            Self::DamagedMetadata => f.write_str("the metadata is damaged"),
            Self::OriginalMismatch => {
                f.write_str("the restored file differs from the one that was encoded")
            }
            Self::DamagedAudio { start, end } => {
                write!(
                    f,
                    "samples {start} to {} are damaged or missing",
                    end.saturating_sub(1)
                )
            }
            Self::Incomplete => f.write_str("the file is incomplete"),
            Self::DamagedEnd => f.write_str("the last bytes of the file are damaged or missing"),
            Self::HashMismatch => {
                f.write_str("the decoded audio does not match the hash stored in the file")
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            // The text of this error is already that of `error`.
            Self::Io(error) => error.source(),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
