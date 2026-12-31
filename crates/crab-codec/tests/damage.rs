//! Damaged files must never crash the decoder or give wrong audio without an error.

mod common;

use common::{Decoded, Random, START, encode, for_each};
use crab_codec::{
    AudioFormat, Decoder, EncoderOptions, Error, MetadataBlock, Settings, ThreadPool,
};
use std::io::Cursor;
use std::num::NonZero;
use std::sync::LazyLock;

const CHANNELS: usize = 2;
const FRAME_LENGTH: usize = 100;
const FRAMES: usize = 10;
const SAMPLES: usize = FRAMES * FRAME_LENGTH - 50;

struct Example {
    samples: Vec<i32>,
    file: Vec<u8>,
}

impl Example {
    fn new() -> Self {
        let samples = Random::new(5).audio(12, CHANNELS, SAMPLES);
        let mut options = EncoderOptions::default();
        options.settings = Settings::fast();
        options.frame_length = Some(FRAME_LENGTH as u32);
        options.metadata = vec![
            MetadataBlock {
                kind: 1,
                data: b"some text".to_vec(),
            },
            MetadataBlock {
                kind: 2,
                data: vec![9; 40],
            },
        ];
        let file = encode(AudioFormat::new(44_100, 2, 16), options, &samples);
        Self { samples, file }
    }

    /// Decodes a changed file and checks that its audio is right and that every gap is reported.
    fn check(&self, file: &[u8]) -> Option<Decoded> {
        static POOL: LazyLock<ThreadPool> =
            LazyLock::new(|| ThreadPool::new(NonZero::new(3).unwrap()).unwrap());
        let input = Cursor::new(file);
        let mut decoder = if file.len().is_multiple_of(2) {
            Decoder::new(input).ok()?
        } else {
            Decoder::with_pool(input, POOL.clone()).ok()?
        };
        let decoded = Decoded::read(&mut decoder);
        let mut found = [false; SAMPLES];
        for (position, samples) in &decoded.blocks {
            let start = *position as usize;
            assert!(self.samples[start * CHANNELS..].starts_with(samples));
            found[start..start + samples.len() / CHANNELS].fill(true);
        }
        let mut incomplete = false;
        for error in &decoded.errors {
            match error {
                Error::DamagedAudio { start, end } => {
                    let gap = &mut found[*start as usize..*end as usize];
                    assert!(gap.iter().all(|found| !found));
                    gap.fill(true);
                }
                Error::Incomplete => incomplete = true,
                Error::DamagedEnd => {}
                _ => panic!("{error}"),
            }
        }
        assert!(incomplete || found.iter().all(|&found| found));

        let total = decoder.total_samples().unwrap();
        assert!(total <= SAMPLES as u64);
        for start in [0, 1, 99, 100, 555, 949, 950, u64::MAX] {
            decoder.seek(start).unwrap();
            for (position, samples) in Decoded::read(&mut decoder).blocks {
                assert!(position >= start);
                assert!(self.samples[position as usize * CHANNELS..].starts_with(&samples));
            }
        }
        Some(decoded)
    }

    fn lost_samples(&self, file: &[u8]) -> usize {
        let decoded = self.check(file).unwrap();
        let read: usize = decoded.blocks.iter().map(|(_, s)| s.len()).sum();
        SAMPLES - read / CHANNELS
    }

    fn positions(&self) -> Vec<usize> {
        (0..self.file.len()).collect()
    }
}

#[test]
fn one_changed_byte_loses_at_most_one_frame() {
    let example = Example::new();
    for_each(&example.positions(), |&at| {
        for flip in [0x01, 0x80, 0xFF] {
            let mut file = example.file.clone();
            file[at] ^= flip;
            if at < 128 {
                assert_eq!(example.lost_samples(&file), 0);
            } else if at < START {
                assert!(Decoder::new(&file[..]).is_err());
                let mut recovered = Decoder::recover(Cursor::new(&file)).unwrap();
                assert!(Decoded::read(&mut recovered).samples() == example.samples);
                recovered.seek(500).unwrap();
                let block = recovered.read().unwrap().unwrap();
                assert!(example.samples[500 * CHANNELS..].starts_with(&block.samples));
            } else {
                assert!(example.lost_samples(&file) <= FRAME_LENGTH, "byte {at}");
                let mut decoder = Decoder::new(&file[..]).unwrap();
                let metadata_is_intact = decoder.metadata_is_intact();
                let blocks = decoder.metadata().len();
                assert!(
                    blocks == 2 || blocks == 1 && !metadata_is_intact,
                    "byte {at}"
                );
                let errors = Decoded::read(&mut decoder).errors;
                assert!(!metadata_is_intact || !errors.is_empty(), "byte {at}");
            }
        }
    });
}

#[test]
fn a_damaged_header_is_replaced_if_the_end_of_the_file_changed_too() {
    let example = Example::new();
    let mut file = example.file.clone();
    file[128 + 8] ^= 1;
    let end = file.len();
    let mut other_end = file.clone();
    other_end[end - 1] ^= 1;
    let without_end = file[..end - 8].to_vec();
    // The added data looks like the end of another footer.
    let tail = file[end - 8..].to_vec();
    let longer = [&file[..], &[0; 100], &tail].concat();
    for file in [other_end, without_end, longer] {
        assert!(Decoder::new(&file[..]).is_err());
        let mut recovered = Decoder::recover(Cursor::new(&file)).unwrap();
        let blocks = Decoded::read(&mut recovered).blocks.into_iter();
        assert!(
            blocks
                .flat_map(|(_, samples)| samples)
                .eq(example.samples.iter().copied())
        );
    }
    let without_footer = &file[..end - 20];
    assert!(Decoder::recover(Cursor::new(without_footer)).is_err());
}

#[test]
fn a_removed_or_added_byte_loses_at_most_one_frame() {
    let example = Example::new();
    for_each(&example.positions()[START..], |&at| {
        let mut shorter = example.file.clone();
        shorter.remove(at);
        assert!(example.lost_samples(&shorter) <= FRAME_LENGTH, "byte {at}");
        let mut longer = example.file.clone();
        longer.insert(at, 0xCB);
        assert!(example.lost_samples(&longer) <= FRAME_LENGTH, "byte {at}");
    });
}

#[test]
fn a_file_that_ends_early_keeps_its_complete_frames() {
    let example = Example::new();
    for_each(&example.positions(), |&length| {
        let decoded = example.check(&example.file[..length]);
        let is_reported = decoded.is_none_or(|decoded| {
            if length + 8 >= example.file.len() {
                matches!(decoded.errors[..], [Error::DamagedEnd])
            } else {
                matches!(decoded.errors.last(), Some(Error::Incomplete))
            }
        });
        assert!(is_reported, "length {length}");
    });
}

#[test]
fn a_damaged_end_is_reported_after_other_problems() {
    let example = Example::new();
    let last_frame = b"\xCB\xA7\x5DF\x09\0\0\0";
    let at = example.file.windows(8).position(|w| w == last_frame);
    let mut file = example.file.clone();
    file[at.unwrap() + 30] ^= 1;
    *file.last_mut().unwrap() ^= 1;
    let mut decoder = Decoder::new(Cursor::new(&file)).unwrap();
    for _ in 0..2 {
        let decoded = Decoded::read(&mut decoder);
        assert!(matches!(
            decoded.errors[..],
            [
                Error::DamagedAudio {
                    start: 900,
                    end: 950
                },
                Error::DamagedEnd
            ]
        ));
        assert!(decoder.read().unwrap().is_none());
        decoder.seek(0).unwrap();
    }
}

#[test]
fn data_after_the_end_is_ignored() {
    let example = Example::new();
    let mut file = example.file.clone();
    file.extend([b'x'; 128]);
    assert_eq!(example.lost_samples(&file), 0);
    let twice = example.file.repeat(2);
    assert!(example.check(&twice[..]).unwrap().errors.is_empty());
}

#[test]
fn losing_every_frame_is_reported() {
    let example = Example::new();
    let first = [0xCB, 0xA7, 0x5D, b'F'];
    let mut file = example.file.clone();
    while let Some(at) = file.windows(4).position(|window| window == first) {
        file[at] = 0;
    }
    let decoded = example.check(&file).unwrap();
    assert!(decoded.blocks.is_empty());
    assert!(matches!(
        decoded.errors[..],
        [Error::DamagedAudio { start: 0, end }] if end == SAMPLES as u64
    ));
}

#[test]
fn damaged_metadata_is_reported_and_the_audio_survives() {
    let example = Example::new();
    let text = example.file.windows(4).position(|w| w == b"some").unwrap();
    let mut file = example.file.clone();
    file[text] ^= 1;
    let decoder = Decoder::new(&file[..]).unwrap();
    assert!(!decoder.metadata_is_intact());
    assert_eq!(decoder.metadata().len(), 1);
    assert_eq!(example.lost_samples(&file), 0);
}

#[test]
fn random_damage_never_panics() {
    let example = Example::new();
    let seeds: Vec<u64> = (0..5_000).collect();
    for_each(&seeds, |&seed| {
        let mut random = Random::new(seed);
        let mut file = example.file.clone();
        for _ in 0..1 + random.below(5) {
            let start = random.below(file.len());
            let end = (start + random.below(300)).min(file.len());
            match random.below(3) {
                0 => drop(file.drain(start..end)),
                1 => file[start..end].fill_with(|| random.below(256) as u8),
                _ => {
                    let copy = file[start..end].to_vec();
                    let at = random.below(file.len());
                    file.splice(at..at, copy);
                }
            }
            if file.is_empty() {
                return;
            }
        }
        example.check(&file);
    });
}

/// The start of a file with 8 channels of 24 bits and frames of the largest size, without frames.
fn start_of_large_file() -> Vec<u8> {
    let mut options = EncoderOptions::default();
    options.frame_length = Some(1 << 22);
    let file = encode(AudioFormat::new(48_000, 8, 24), options, &[]);
    // Without the footer.
    file[..file.len() - 84].to_vec()
}

fn frame_header(fields: [u32; 5]) -> Vec<u8> {
    let mut header = vec![0xCB, 0xA7, 0x5D, b'F'];
    for field in fields {
        header.extend(field.to_le_bytes());
    }
    header.extend(crc32fast::hash(&header).to_le_bytes());
    header
}

/// The payload of a constant frame. All bytes of its audio are 2 as well.
const CONSTANT: [u8; 25] = [2; 25];

fn frame(number: u32, samples: u32, payload: &[u8]) -> Vec<u8> {
    let audio = vec![2; samples as usize * 24];
    let checksums = [payload, &audio].map(crc32fast::hash);
    let length = payload.len() as u32;
    let mut frame = frame_header([number, samples, length, checksums[0], checksums[1]]);
    frame.extend(payload);
    frame
}

/// Checking everything that these files claim separately would take hours.
#[test]
fn false_headers_do_not_slow_the_search_down() {
    const COUNT: u32 = 500_000;
    let start = start_of_large_file();
    let real = frame(0, 10, &CONSTANT);

    let mut frames = start.clone();
    for number in 0..COUNT {
        // Some claims end inside the file and some after it.
        let claimed = if number % 2 == 0 {
            5_000_000
        } else {
            90_000_000
        };
        frames.extend(frame_header([number, 1 << 22, claimed, 12_345, 0]));
    }
    let mut footers = start.clone();
    for _ in 0..COUNT / 4 {
        let frames = 1_000_000_u32;
        footers.extend([0xCB, 0xA7, 0x5D, b'E']);
        footers.extend(&start[128..START]);
        footers.extend((u64::from(frames) << 22).to_le_bytes());
        footers.extend([0; 32]);
        footers.extend(frames.to_le_bytes());
    }
    for_each(&[frames, footers], |file| {
        let mut file = file.clone();
        file.extend(&real);
        file.resize(file.len() + 6_000_000, 0);
        let mut decoder = Decoder::new(Cursor::new(&file)).unwrap();
        let block = decoder.read().unwrap().unwrap();
        assert_eq!(block.samples, [0x0002_0202; 80]);
        assert!(matches!(decoder.read(), Err(Error::Incomplete)));
        assert_eq!(decoder.total_samples().unwrap(), 10);
    });
}

/// Every frame here claims 128 MiB of audio, so decoding all of them would take hours too.
#[test]
fn repeated_frames_are_decoded_once() {
    let mut file = start_of_large_file();
    let silence = frame(0, 1 << 22, &CONSTANT);
    file.extend(silence.repeat(200_000));
    let pool = ThreadPool::new(NonZero::new(2).unwrap()).unwrap();
    let mut decoder = Decoder::with_pool(&file[..], pool).unwrap();
    let block = decoder.read().unwrap().unwrap();
    assert_eq!(block.samples.len(), 8 << 22);
    assert!(matches!(decoder.read(), Err(Error::Incomplete)));
}

#[test]
fn a_repeated_frame_replaces_an_invalid_one() {
    let mut file = start_of_large_file();
    file.extend(frame(0, 10, &[99; 25]));
    file.extend(frame(0, 10, &CONSTANT));
    file.extend(frame(0, 10, &CONSTANT));
    file.extend(frame(1, 10, &CONSTANT));
    for threads in 1..4 {
        let pool = ThreadPool::new(NonZero::new(threads).unwrap()).unwrap();
        let decoded = Decoded::read(&mut Decoder::with_pool(&file[..], pool).unwrap());
        let positions: Vec<_> = decoded
            .blocks
            .iter()
            .map(|(position, _)| *position)
            .collect();
        assert_eq!(positions, [0, 1 << 22]);
        assert!(matches!(
            decoded.errors[..],
            [Error::DamagedAudio { start: 10, .. }, Error::Incomplete]
        ));
    }
}

#[test]
fn audio_that_differs_from_the_checksum_of_its_frame_is_left_out() {
    let mut wrong = frame(1, 10, &CONSTANT);
    wrong.truncate(20);
    wrong.extend([1, 2, 3, 4]);
    wrong.extend(crc32fast::hash(&wrong).to_le_bytes());
    wrong.extend(CONSTANT);
    let mut options = EncoderOptions::default();
    options.frame_length = Some(10);
    let mut file = encode(AudioFormat::new(48_000, 8, 24), options, &[]);
    file.truncate(file.len() - 84);
    file.extend(frame(0, 10, &CONSTANT));
    file.extend(wrong);
    file.extend(frame(2, 10, &CONSTANT));
    let decoded = Decoded::read(&mut Decoder::new(&file[..]).unwrap());
    let positions: Vec<_> = decoded.blocks.iter().map(|block| block.0).collect();
    assert_eq!(positions, [0, 20]);
    assert!(matches!(
        decoded.errors[..],
        [
            Error::DamagedAudio { start: 10, end: 20 },
            Error::Incomplete
        ]
    ));
}

#[test]
fn other_files_are_refused() {
    for file in [&b""[..], b"CRA", b"RIFF\0\0\0\0WAVEfmt ", b"fLaC\0\0\0\x22"] {
        assert!(matches!(Decoder::new(file), Err(Error::NotCrab)));
    }
    let mut newer = Example::new().file;
    newer[128 + 4] = 200;
    assert!(matches!(
        Decoder::new(&newer[..]),
        Err(Error::UnsupportedVersion(200))
    ));
    assert!(matches!(
        Decoder::new(&b"CRAB\x07\0\x10\x02"[..]),
        Err(Error::UnsupportedVersion(7))
    ));
}

#[test]
fn audio_that_differs_from_the_hash_is_reported() {
    let example = Example::new();
    let footer_marker = [0xCB, 0xA7, 0x5D, b'E'];
    let mut file = example.file.clone();
    let footer = file.windows(4).position(|w| w == footer_marker).unwrap();
    let checksum = file.len() - 12;
    file[footer + 4 + 24 + 8] ^= 1;
    let valid = crc32fast::hash(&file[footer..checksum]).to_le_bytes();
    file[checksum..checksum + 4].copy_from_slice(&valid);

    let mut decoder = Decoder::new(Cursor::new(&file)).unwrap();
    let from_start = Decoded::read(&mut decoder);
    assert!(matches!(from_start.errors[..], [Error::HashMismatch]));
    decoder.seek(1).unwrap();
    assert!(Decoded::read(&mut decoder).errors.is_empty());
    decoder.seek(0).unwrap();
    let again = Decoded::read(&mut decoder);
    assert!(matches!(again.errors[..], [Error::HashMismatch]));
}

#[test]
fn a_damaged_header_is_recovered_on_several_threads() {
    let example = Example::new();
    let mut file = example.file.clone();
    file[128 + 10] ^= 1;
    let pool = ThreadPool::new(NonZero::new(3).unwrap()).unwrap();
    let mut recovered = Decoder::recover_with_pool(Cursor::new(&file), pool).unwrap();
    assert!(Decoded::read(&mut recovered).samples() == example.samples);
}

#[test]
fn recovery_needs_an_intact_footer() {
    let example = Example::new();
    let intact = Decoder::recover(Cursor::new(&example.file)).unwrap();
    assert!(intact.metadata_is_intact());
    for file in [
        &example.file[..example.file.len() - 9],
        &example.file[..100],
        b"",
        b"\xFF\xFF\xFF\xFFBARC",
        b"\0\0\0\0BARC",
    ] {
        let recovered = Decoder::recover(Cursor::new(file));
        assert!(matches!(recovered, Err(Error::DamagedHeader)));
    }
}
