//! CRAB: Completely Reversible Audio Bitstream, a lossless audio codec.
//!
//! [`Encoder`] writes a `.crab` file and [`Decoder`] reads one, both as a stream. Samples are
//! interleaved: one for each channel, then the next one for each channel, and so on.
//!
//! The format still changes without notice: files are only readable by the version that wrote them.
//!
//! ```
//! use crab_codec::{AudioFormat, Decoder, Encoder};
//!
//! let samples: Vec<i32> = (0..2_000).map(|i| i % 100).collect();
//! let mut encoder = Encoder::new(Vec::new(), AudioFormat::new(44_100, 2, 16))?;
//! encoder.write(&samples)?;
//! let file = encoder.finish()?;
//!
//! let mut decoder = Decoder::new(&file[..])?;
//! let mut decoded = Vec::new();
//! while let Some(block) = decoder.read()? {
//!     decoded.extend(block.samples);
//! }
//! assert_eq!(decoded, samples);
//! # Ok::<(), crab_codec::Error>(())
//! ```
//!
//! Everything that influences decoding uses integer arithmetic only, so that every platform
//! reconstructs exactly the same samples.

mod coder;
mod container;
mod decoder;
mod encoder;
mod error;
mod format;
mod frame;
mod least_squares;
mod lms;
mod predictor;
mod residual;
mod settings;
mod sparse;

pub use container::MetadataBlock;
pub use decoder::{Block, Decoder};
pub use encoder::{Encoder, EncoderOptions};
pub use error::Error;
pub use format::AudioFormat;
pub use settings::{Filter, Settings};
