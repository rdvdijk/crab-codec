//! What is needed to restore the file that was encoded, besides the audio.

use crate::coder::{Coder, RangeDecoder, RangeEncoder};
use crate::container::MetadataBlock;
use crate::probability::Probability;

const WAV: u8 = 1;
const PLAIN: u8 = 0;
const COMPRESSED: u8 = 1;
/// A small damaged block can claim a lot of data if it is compressed. What programs add to WAV files is
/// much smaller than this, or cannot be compressed.
const MAX_COMPRESSED: usize = 1 << 20;

/// Everything in a WAV file outside the audio.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OriginalWav {
    pub sample_bytes: usize,
    /// Of the whole file.
    pub hash: [u8; 32],
    pub before_audio: Vec<u8>,
    pub after_audio: Vec<u8>,
}

impl OriginalWav {
    /// The two parts together must be smaller than 2^32 - 43 bytes.
    pub fn to_block(&self) -> MetadataBlock {
        let parts = [&self.before_audio[..], &self.after_audio].concat();
        let compressed = (parts.len() <= MAX_COMPRESSED).then(|| compress(&parts));
        let (storage, stored) = match compressed {
            Some(compressed) if compressed.len() < parts.len() => (COMPRESSED, compressed),
            _ => (PLAIN, parts),
        };
        let mut data = vec![WAV, self.sample_bytes as u8];
        data.extend(self.hash);
        data.extend((self.before_audio.len() as u32).to_le_bytes());
        data.extend((self.after_audio.len() as u32).to_le_bytes());
        data.push(storage);
        data.extend(stored);
        MetadataBlock {
            kind: MetadataBlock::ORIGINAL_FILE,
            data,
        }
    }

    /// Returns `None` if the block is invalid or describes another type of file.
    pub fn parse(data: &[u8], bits: u8) -> Option<Self> {
        let (&[WAV, sample_bytes], data) = data.split_first_chunk()? else {
            return None;
        };
        let sample_bytes = usize::from(sample_bytes);
        if !(usize::from(bits.div_ceil(8))..=4).contains(&sample_bytes) {
            return None;
        }
        let (hash, data) = data.split_first_chunk()?;
        let (before, data) = data.split_first_chunk()?;
        let (after, data) = data.split_first_chunk()?;
        let (&storage, data) = data.split_first()?;
        let before = u32::from_le_bytes(*before) as usize;
        let total = before.checked_add(u32::from_le_bytes(*after) as usize)?;
        let mut before_audio = match storage {
            PLAIN => data.get(..total)?.to_vec(),
            COMPRESSED if total <= MAX_COMPRESSED => decompress(data, total)?,
            _ => return None,
        };
        let after_audio = before_audio.split_off(before);
        Some(Self {
            sample_bytes,
            hash: *hash,
            before_audio,
            after_audio,
        })
    }
}

fn compress(bytes: &[u8]) -> Vec<u8> {
    let mut coder = RangeEncoder::new(Vec::new());
    code_bytes(&mut coder, bytes.iter().copied(), |_| ());
    coder.finish()
}

fn decompress(data: &[u8], count: usize) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let unknown = std::iter::repeat_n(0, count);
    let mut coder = RangeDecoder::new(data);
    code_bytes(&mut coder, unknown, |byte| {
        bytes.push(byte);
    });
    coder.finish()?;
    Some(bytes)
}

/// Predicts each byte from the one before it.
fn code_bytes(coder: &mut impl Coder, bytes: impl Iterator<Item = u8>, mut coded: impl FnMut(u8)) {
    let mut models = vec![[Probability::EVEN; 256]; 256];
    let mut previous = 0;
    for byte in bytes {
        let models = &mut models[usize::from(previous)];
        let mut node = 1;
        for shift in (0..8).rev() {
            let bit = models[node].code(coder, byte >> shift & 1 == 1);
            node = node * 2 + usize::from(bit);
        }
        previous = (node - 256) as u8;
        coded(previous);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn original(before_audio: &[u8], after_audio: &[u8]) -> OriginalWav {
        OriginalWav {
            sample_bytes: 3,
            hash: [7; 32],
            before_audio: before_audio.to_vec(),
            after_audio: after_audio.to_vec(),
        }
    }

    #[test]
    fn blocks_round_trip() {
        let mut random = vec![0; 1_000];
        blake3::Hasher::new().finalize_xof().fill(&mut random);
        for (before, after, compresses) in [
            (&b""[..], &b""[..], false),
            (b"a", b"", false),
            (&random, b"after", false),
            (&[0; 50_000], b"after", true),
            (&[0; MAX_COMPRESSED], b"", true),
            (&[0; MAX_COMPRESSED], b"a", false),
        ] {
            let original = original(before, after);
            let block = original.to_block();
            assert_eq!(block.data.len() < before.len() + after.len(), compresses);
            assert_eq!(OriginalWav::parse(&block.data, 20), Some(original));
        }
    }

    #[test]
    fn invalid_blocks_are_refused() {
        let data = original(b"RIFF", b"end").to_block().data;
        assert!(OriginalWav::parse(&data, 24).is_some());
        assert!((0..data.len()).all(|end| OriginalWav::parse(&data[..end], 24).is_none()));
        // File type, bytes per sample, size and storage.
        for (at, value) in [(0, 2), (1, 2), (1, 5), (37, 1), (42, 2)] {
            let mut data = data.clone();
            data[at] = value;
            assert_eq!(OriginalWav::parse(&data, 24), None);
        }
        let mut compressed = original(&[b'a'; 1_000], b"").to_block().data;
        assert!(OriginalWav::parse(&compressed, 24).is_some());
        compressed.extend([0; 8]);
        assert_eq!(OriginalWav::parse(&compressed, 24), None);
        assert_eq!(OriginalWav::parse(&compressed[..43], 24), None);

        let mut huge = data[..42].to_vec();
        huge[37] = 0xFF;
        huge.push(COMPRESSED);
        assert_eq!(OriginalWav::parse(&huge, 24), None);
    }
}
