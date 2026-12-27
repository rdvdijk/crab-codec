//! CRAB: Completely Reversible Audio Bitstream, a lossless audio codec.
//!
//! This is a prototype of the frame codec. The bitstream still changes without notice, and there
//! is no file format yet.
//!
//! Everything that influences decoding uses integer arithmetic only, so that every platform
//! reconstructs exactly the same samples.

mod coder;
mod frame;
mod least_squares;
mod lms;
mod predictor;
mod residual;
mod settings;
mod sparse;

pub use frame::{DecodeError, decode_frame, encode_frame};
pub use settings::{Filter, Settings};
