//! CRAB: Completely Reversible Audio Bitstream, a lossless audio codec.
//!
//! [`Encoder`] writes a `.crab` file and [`Decoder`] reads one, both as a stream. Samples are
//! interleaved: one for each channel, then the next one for each channel, and so on.
//!
//! This is an experiment that will not be released. Files use version 8 of the format, which can
//! change at any time, and then newer versions of this library cannot read older files.
//! `SPEC.md` in the repository describes it.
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
//! The encoder and decoder use only the calling thread, unless they get a [`ThreadPool`]. The
//! encoded file does not depend on the number of threads.
//!
//! [`WavReader`] and `FlacReader` read audio and metadata from other files. [`write_wav`] restores
//! an encoded WAV file byte for byte, if [`WavReader::original_file`] was stored with it:
//!
//! ```
//! use crab_codec::{Decoder, Encoder, EncoderOptions, ThreadPool, WavReader, write_wav};
//! use std::io::Cursor;
//!
//! # let mut wav = b"RIFF\x2C\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
//! # wav.extend(b"\x44\xAC\0\0\x88\x58\x01\0\x02\0\x10\0data\x08\0\0\0\x01\0\x02\0\x03\0\x04\0");
//! let pool = ThreadPool::with_all_processors()?;
//! // In a real program, `wav` and the result are files.
//! let mut reader = WavReader::new(Cursor::new(&wav))?;
//! let mut options = EncoderOptions::default();
//! options.pool = Some(pool.clone());
//! options.metadata = vec![reader.original_file()];
//! let mut encoder = Encoder::with_options(Vec::new(), reader.format(), options)?;
//! while let Some(samples) = reader.read()? {
//!     encoder.write(&samples)?;
//! }
//! let file = encoder.finish()?;
//!
//! let mut restored = Vec::new();
//! write_wav(&mut Decoder::with_pool(Cursor::new(file), pool)?, &mut restored)?;
//! assert_eq!(restored, wav);
//! # Ok::<(), crab_codec::Error>(())
//! ```
//!
//! Every file starts with a line of text about the audio, for people who look at it without CRAB.
//! [`Encoder::finish_with_summary`] completes it with the size.
//!
//! Tags and pictures are stored as [`MetadataBlock`]s. [`Tags`] and [`Picture`] read and write
//! these, and [`update_metadata`] changes them in an existing file.
//!
//! Everything that influences decoding uses only operations with exactly defined results, so that
//! every platform reconstructs exactly the same samples.

mod adaptive;
mod amplified;
mod ans;
mod buffers;
mod candidates;
mod changes;
mod checksum;
mod choice;
mod coder;
mod container;
mod cue_sheet;
mod decoder;
mod encoder;
mod error;
mod filter;
mod fit;
#[cfg(feature = "flac")]
mod flac;
mod format;
mod frame;
mod frame_info;
mod gain;
mod lanes;
mod least_squares;
mod metadata;
mod original;
mod packed;
mod pool;
mod predictor;
mod probability;
mod residual;
mod settings;
mod simd;
mod sparse;
mod stored;
mod summary;
mod tables;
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
pub use frame_info::{ChannelChange, FrameCoding, FrameInfo};
pub use metadata::{Picture, Tags};
pub use pool::ThreadPool;
pub use settings::{Adaptive, Filter, Settings, Solver};
pub use update::{copy_with_metadata, replace_metadata, update_metadata};
pub use wav::{WavOutput, WavReader, salvage_wav, write_wav};
