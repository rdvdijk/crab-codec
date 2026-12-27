//! CRAB: Completely Reversible Audio Bitstream, a lossless audio codec.
//!
//! [`Encoder`] writes a `.crab` file and [`Decoder`] reads one, both as a stream. Samples are
//! interleaved: one for each channel, then the next one for each channel, and so on.
//!
//! Files use version 1 of the format, which is final. `SPEC.md` in the repository describes it.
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
//! [`WavReader`] and `FlacReader` read audio and metadata from other files. [`write_wav`] restores
//! an encoded WAV file byte for byte, if [`WavReader::original_file`] was stored with it.
//!
//! The encoder and decoder use only the calling thread, unless they get a [`ThreadPool`]. The encoded file does not
//! depend on the number of threads.
//!
//! Everything that influences decoding uses integer arithmetic only, so that every platform
//! reconstructs exactly the same samples.

mod coder;
mod container;
mod cue_sheet;
mod decoder;
mod encoder;
mod error;
#[cfg(feature = "flac")]
mod flac;
mod format;
mod frame;
mod least_squares;
mod lms;
mod metadata;
mod original;
mod pool;
mod predictor;
mod residual;
mod settings;
mod simd;
mod sparse;
mod update;
mod wav;

pub use container::MetadataBlock;
pub use cue_sheet::cue_sheet_text;
pub use decoder::{Block, Decoder};
pub use encoder::{Encoder, EncoderOptions};
pub use error::Error;
#[cfg(feature = "flac")]
pub use flac::FlacReader;
pub use format::AudioFormat;
pub use metadata::{Picture, Tags};
pub use pool::ThreadPool;
pub use settings::{Filter, Settings};
pub use update::update_metadata;
pub use wav::{WavOutput, WavReader, salvage_wav, write_wav};
