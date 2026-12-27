use std::{fmt, io};

#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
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
    /// The encoder was called with invalid arguments.
    InvalidInput(&'static str),
    /// Samples `start..end` of each channel could not be read. Decoding can continue after them.
    DamagedAudio {
        start: u64,
        end: u64,
    },
    /// The file ends too early, so an unknown amount of audio may be missing.
    Incomplete,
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
            Self::DamagedAudio { start, end } => {
                write!(f, "samples {start} to {} are damaged or missing", end - 1)
            }
            Self::Incomplete => f.write_str("the file is incomplete"),
            Self::HashMismatch => {
                f.write_str("the decoded audio does not match the hash stored in the file")
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
