//! Converts files of other formats, and changes the metadata of `.crab` files.

mod common;

use common::{Random, START, decode, encode, for_each};
use crab_codec::{
    AudioFormat, Decoder, Encoder, EncoderOptions, Error, MetadataBlock, Settings, WavOutput,
    WavReader, copy_with_metadata, salvage_wav, update_metadata, write_wav,
};
use crab_test_signals::files::temporary_folder;
use std::fs;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};

fn fast(metadata: Vec<MetadataBlock>) -> EncoderOptions {
    let mut options = EncoderOptions::default();
    options.settings = Settings::fast();
    options.metadata = metadata;
    options
}

fn encode_wav(wav: impl Read + Seek, keep_original: bool) -> Result<Vec<u8>, Error> {
    let mut reader = WavReader::new(wav)?;
    let mut metadata = Vec::new();
    if let Some(tags) = reader.tags() {
        metadata.push(tags.to_block()?);
    }
    if keep_original {
        metadata.push(reader.original_file());
    }
    let mut encoder = Encoder::with_options(Vec::new(), reader.format(), fast(metadata))?;
    while let Some(samples) = reader.read()? {
        encoder.write(&samples)?;
    }
    encoder.finish()
}

fn decode_wav(crab: &[u8]) -> (WavOutput, Vec<u8>) {
    let mut wav = Vec::new();
    let mut decoder = Decoder::new(Cursor::new(crab)).unwrap();
    let output = write_wav(&mut decoder, &mut wav).unwrap();
    (output, wav)
}

fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = id.to_vec();
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out.resize(out.len().next_multiple_of(2), 0);
    out
}

fn wave_format(tag: u16, channels: u16, sample_bytes: u16, bits: u16) -> Vec<u8> {
    let mut out = tag.to_le_bytes().to_vec();
    out.extend(channels.to_le_bytes());
    out.extend(44_100_u32.to_le_bytes());
    out.extend((44_100 * u32::from(channels * sample_bytes)).to_le_bytes());
    out.extend((channels * sample_bytes).to_le_bytes());
    out.extend(bits.to_le_bytes());
    out
}

fn extensible(channels: u16, sample_bytes: u16, bits: u16, mask: u32, tag: u16) -> Vec<u8> {
    let mut out = wave_format(0xFFFE, channels, sample_bytes, 8 * sample_bytes);
    out.extend(22_u16.to_le_bytes());
    out.extend(bits.to_le_bytes());
    out.extend(mask.to_le_bytes());
    out.extend(tag.to_le_bytes());
    out.extend(b"\0\0\0\0\x10\0\x80\0\0\xAA\0\x38\x9B\x71");
    out
}

fn wav(chunks: &[Vec<u8>]) -> Vec<u8> {
    let body = chunks.concat();
    let mut out = b"RIFF".to_vec();
    out.extend((body.len() as u32 + 4).to_le_bytes());
    out.extend(b"WAVE");
    out.extend(body);
    out
}

fn noise(count: usize) -> Vec<u8> {
    let mut random = Random::new(1);
    (0..count).map(|_| random.below(256) as u8).collect()
}

fn info(tags: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut list = b"INFO".to_vec();
    for (id, text) in tags {
        list.extend(chunk(id, text));
    }
    chunk(b"LIST", &list)
}

/// WAV files that must be restored byte for byte, with the samples per channel that they hold.
fn unusual_wavs() -> Vec<(&'static str, Vec<u8>, u64)> {
    let format = chunk(b"fmt ", &wave_format(1, 2, 2, 16));
    let audio = noise(4_000);
    let data = chunk(b"data", &audio);
    let usual = wav(&[format.clone(), data.clone()]);

    let mut padded_24 = Vec::new();
    for bytes in audio.as_chunks::<3>().0 {
        padded_24.push(0);
        padded_24.extend(bytes);
    }
    let sizes = |riff: u32, data: u32| {
        let mut file = usual.clone();
        file[4..8].copy_from_slice(&riff.to_le_bytes());
        file[40..44].copy_from_slice(&data.to_le_bytes());
        file
    };
    let rf64 = |name: &[u8; 4], riff_size: u64, data_size: u64| {
        let mut ds64 = riff_size.to_le_bytes().to_vec();
        ds64.extend(data_size.to_le_bytes());
        ds64.extend([0; 12]);
        let mut file = wav(&[chunk(b"ds64", &ds64), format.clone(), data.clone()]);
        file[..4].copy_from_slice(name);
        file[4..8].fill(0xFF);
        let size_at = file.len() - 4_004;
        file[size_at..][..4].fill(0xFF);
        file.extend(chunk(b"junk", b"after"));
        file
    };
    let mut odd_junk = chunk(b"junk", b"odd");
    *odd_junk.last_mut().unwrap() = 0x55;

    vec![
        ("usual", usual.clone(), 1_000),
        ("no samples", wav(&[format.clone(), chunk(b"data", b"")]), 0),
        (
            "8 bits, odd size, padding that is not zero",
            {
                let mono = chunk(b"fmt ", &wave_format(1, 1, 1, 8));
                let mut file = wav(&[mono, chunk(b"data", &audio[..999])]);
                *file.last_mut().unwrap() = 0x77;
                file
            },
            999,
        ),
        (
            "8 bits, odd size, no padding",
            {
                let mono = chunk(b"fmt ", &wave_format(1, 1, 1, 8));
                let mut file = wav(&[mono, chunk(b"data", &audio[..999])]);
                file.pop();
                file
            },
            999,
        ),
        (
            "20 bits with the lowest bits in use",
            wav(&[
                chunk(b"fmt ", &extensible(2, 3, 20, 3, 1)),
                chunk(b"data", &audio[..3_000]),
            ]),
            500,
        ),
        (
            "24 bits in 4 bytes",
            wav(&[
                chunk(b"fmt ", &extensible(1, 4, 24, 0, 1)),
                chunk(b"data", &padded_24),
            ]),
            1_333,
        ),
        (
            "6 channels",
            wav(&[
                chunk(b"fmt ", &extensible(6, 2, 16, 0x3F, 1)),
                chunk(b"data", &audio[..3_600]),
            ]),
            300,
        ),
        (
            "chunks everywhere",
            wav(&[
                chunk(b"JUNK", &[0; 5_000]),
                odd_junk.clone(),
                format.clone(),
                chunk(b"fmt ", b"another"),
                data.clone(),
                odd_junk,
                chunk(b"data", b"more"),
            ]),
            1_000,
        ),
        (
            "data after the end",
            [&usual[..], b"not a chunk"].concat(),
            1_000,
        ),
        (
            "incomplete last sample",
            {
                let mut file = usual.clone();
                file.truncate(usual.len() - 3);
                file
            },
            999,
        ),
        (
            "size of the audio not a multiple",
            {
                let mut file = sizes(4_036, 3_998);
                file.extend(b"tail");
                file
            },
            999,
        ),
        ("unfinished", sizes(0, 0), 1_000),
        ("unknown sizes", sizes(u32::MAX, u32::MAX), 1_000),
        ("RF64", rf64(b"RF64", 4_100, 4_000), 1_000),
        ("BW64", rf64(b"BW64", 4_100, 4_000), 1_000),
        (
            "RF64 with a size that is too large",
            rf64(b"RF64", 9_000, 9_000),
            1_003,
        ),
    ]
}

#[test]
fn wav_files_are_restored_byte_for_byte() {
    for (name, file, samples) in unusual_wavs() {
        let reader = WavReader::new(Cursor::new(&file)).unwrap();
        assert_eq!(reader.total_samples(), samples, "{name}");

        let crab = encode_wav(Cursor::new(&file), true).unwrap();
        let (output, restored) = decode_wav(&crab);
        assert_eq!(output, WavOutput::Original, "{name}");
        assert!(restored == file, "{name}");
    }
}

#[test]
fn wav_files_without_the_original_have_the_same_audio() {
    for (name, file, samples) in unusual_wavs() {
        let crab = encode_wav(Cursor::new(&file), false).unwrap();
        let (output, new) = decode_wav(&crab);
        assert_eq!(output, WavOutput::New, "{name}");
        let reader = WavReader::new(Cursor::new(&new)).unwrap();
        let mut old = Decoder::new(&crab[..]).unwrap().format();
        if old.channels <= 2 && old.bits <= 16 {
            // Simple files do not mention the usual speakers.
            old.channel_mask = 0;
        }
        assert_eq!(reader.format(), old, "{name}");
        assert_eq!(reader.total_samples(), samples, "{name}");
        let again = encode_wav(Cursor::new(&new), false).unwrap();
        assert!(decode(&again) == decode(&crab), "{name}");
    }
}

#[test]
fn cut_off_wav_files_are_restored_or_refused() {
    let (_, file, _) = unusual_wavs().swap_remove(7);
    let ends: Vec<_> = (0..file.len()).step_by(7).collect();
    for_each(&ends, |&end| {
        match encode_wav(Cursor::new(&file[..end]), true) {
            Ok(crab) => assert!(decode_wav(&crab).1 == file[..end], "{end}"),
            Err(error) => assert!(matches!(error, Error::InvalidWav(_)), "{end}: {error}"),
        }
    });
}

#[test]
fn unsupported_wav_files_are_refused() {
    let data = chunk(b"data", &noise(4_000));
    let with = |format: &[u8]| wav(&[chunk(b"fmt ", format), data.clone()]);
    for file in [
        with(&wave_format(3, 2, 4, 32)),
        with(&wave_format(1, 2, 4, 32)),
        with(&extensible(2, 4, 32, 3, 3)),
        with(&wave_format(1, 9, 2, 16)),
        with(&wave_format(1, 0, 2, 16)),
    ] {
        let error = encode_wav(Cursor::new(file), true).unwrap_err();
        assert!(matches!(error, Error::UnsupportedAudio(_)), "{error}");
    }
    let mut odd_size = wave_format(1, 2, 2, 16);
    odd_size[12] = 5;
    for file in [
        with(&odd_size),
        with(b"short"),
        wav(std::slice::from_ref(&data)),
        wav(&[]),
        b"RIFX\0\0\0\0WAVE".to_vec(),
        vec![],
    ] {
        let error = encode_wav(Cursor::new(file), true).unwrap_err();
        assert!(matches!(error, Error::InvalidWav(_)), "{error}");
    }
}

#[test]
fn tags_are_read_from_wav_files() {
    let file = wav(&[
        chunk(b"fmt ", &wave_format(1, 1, 1, 8)),
        info(&[(b"INAM", b"Caf\xE9\0\0"), (b"IART", "Zoë".as_bytes())]),
        chunk(b"data", &noise(9)),
        info(&[
            (b"ICMT", b"after"),
            (b"ISFT", b"skipped"),
            (b"IGNR", b" \0"),
        ]),
    ]);
    let tags = WavReader::new(Cursor::new(file)).unwrap().tags().unwrap();
    let expected = [("TITLE", "Café"), ("ARTIST", "Zoë"), ("COMMENT", "after")];
    assert_eq!(tags.iter().collect::<Vec<_>>(), expected);
}

#[test]
fn a_wrong_restoration_is_reported() {
    let (_, file, _) = unusual_wavs().swap_remove(0);
    let reader = WavReader::new(Cursor::new(&file)).unwrap();
    let mut block = reader.original_file();
    let audio = decode(&encode_wav(Cursor::new(&file), false).unwrap());
    let write = |block: &MetadataBlock| {
        let crab = encode(reader.format(), fast(vec![block.clone()]), &audio);
        write_wav(&mut Decoder::new(Cursor::new(crab)).unwrap(), Vec::new())
    };
    assert!(write(&block).is_ok());
    block.data[2] ^= 1;
    assert!(matches!(write(&block), Err(Error::OriginalMismatch)));
    block.data[0] = 9;
    assert!(matches!(write(&block), Err(Error::DamagedMetadata)));
}

#[test]
fn damaged_audio_becomes_silence() {
    for (bits, silence) in [(8, 0x80), (16, 0)] {
        let samples = Random::new(3).audio(bits, 1, 1_001);
        let mut options = fast(vec![]);
        options.frame_length = Some(100);
        let format = AudioFormat::new(8_000, 1, bits as u8);
        let mut file = encode(format, options, &samples);
        let intact = decode_wav(&file).1;
        let frame_5 = file
            .windows(8)
            .position(|bytes| bytes == b"\xCB\xA7\x5DF\x05\0\0\0")
            .unwrap();
        file[frame_5 + 30] ^= 1;

        let mut decoder = Decoder::new(Cursor::new(&file)).unwrap();
        let (mut wav, mut errors) = (Vec::new(), Vec::new());
        salvage_wav(&mut decoder, &mut wav, |error| errors.push(error)).unwrap();
        assert!(matches!(
            errors[..],
            [Error::DamagedAudio {
                start: 500,
                end: 600
            }]
        ));
        let mut expected = intact;
        let bytes = bits as usize / 8;
        expected[44 + 500 * bytes..44 + 600 * bytes].fill(silence);
        assert!(wav == expected);

        // Without the end of the file, only the frames say how long the audio is.
        file.truncate(file.len() - 30);
        let mut decoder = Decoder::new(Cursor::new(&file)).unwrap();
        assert_eq!(decoder.audio_hash().unwrap(), None);
        let (mut wav, mut errors) = (Vec::new(), Vec::new());
        salvage_wav(&mut decoder, &mut wav, |error| errors.push(error)).unwrap();
        assert!(matches!(errors[1], Error::Incomplete));
        assert!(wav == expected);
    }
}

#[test]
fn salvaging_keeps_the_other_data_of_the_original() {
    for (name, wav, _) in unusual_wavs() {
        let reader = WavReader::new(Cursor::new(&wav)).unwrap();
        let samples = reader.total_samples();
        let mut file = encode_wav(Cursor::new(&wav), true).unwrap();
        let salvage = |file: &[u8]| {
            let mut decoder = Decoder::new(Cursor::new(file)).unwrap();
            let (mut wav, mut errors) = (Vec::new(), Vec::new());
            let result = salvage_wav(&mut decoder, &mut wav, |error| errors.push(error)).unwrap();
            (result, wav, errors)
        };
        let (result, saved, errors) = salvage(&file);
        assert!(
            errors.is_empty() && result == WavOutput::Original && saved == wav,
            "{name}"
        );
        if samples == 0 {
            continue;
        }

        let frame = file
            .windows(8)
            .position(|bytes| bytes == b"\xCB\xA7\x5DF\0\0\0\0");
        file[frame.unwrap() + 28] ^= 1;
        let (result, saved, errors) = salvage(&file);
        assert!(matches!(errors[..], [Error::DamagedAudio { .. }]), "{name}");
        assert_eq!(result, WavOutput::New, "{name}");
        assert_eq!(saved.len(), wav.len(), "{name}");
    }
}

#[cfg(feature = "flac")]
mod flac {
    use super::*;
    use crab_codec::{FlacReader, Picture, Tags};
    use crab_test_signals::files::testdata;

    /// A FLAC file from the test audio, with other metadata before the audio.
    fn flac_with(blocks: &[(u8, &[u8])]) -> Vec<u8> {
        let file = fs::read(testdata().join("audio/violin-live-16bit.flac")).unwrap();
        let mut audio_start = 4;
        loop {
            let header = &file[audio_start..][..4];
            audio_start += 4 + u32::from_be_bytes([0, header[1], header[2], header[3]]) as usize;
            if header[0] & 0x80 != 0 {
                break;
            }
        }
        let mut out = file[..42].to_vec();
        out[4] &= 0x7F;
        for (kind, data) in blocks {
            out.push(*kind);
            out.extend(&(data.len() as u32).to_be_bytes()[1..]);
            out.extend(*data);
        }
        out.extend([0x81, 0, 0, 0]);
        out.extend(&file[audio_start..]);
        out
    }

    fn read_all(reader: &mut FlacReader<impl Read>) -> Result<Vec<i32>, Error> {
        let mut samples = Vec::new();
        while let Some(more) = reader.read()? {
            samples.extend(more);
        }
        Ok(samples)
    }

    #[test]
    fn flac_metadata_is_kept_unchanged() {
        let mut tags = Tags::new();
        tags.add("Title", "Première").unwrap();
        tags.add("WAVEFORMATEXTENSIBLE_CHANNEL_MASK", "0x0600")
            .unwrap();
        let tags = tags.to_block().unwrap().data;
        let image = b"\xFF\xD8\xFF\xC0\0\x11\x08\0\x10\0\x20\x03".to_vec();
        let picture = Picture::from_image(Picture::FRONT_COVER, image).unwrap();
        let picture = picture.to_block().unwrap().data;
        let cue_sheet = noise(500);
        let blocks = [
            (6, &picture[..]),
            (2, b"riffdata"),
            (4, &tags),
            (3, &[0; 18]),
            (5, &cue_sheet),
            (6, &picture),
        ];
        let flac = flac_with(&blocks);
        let with_id3 = [&b"ID3\x04\0\0\0\0\x01\x02"[..], &[9; 130], &flac].concat();
        let with_tail = [&flac[..], b"TAG", &[0; 125]].concat();

        for file in [flac, with_id3, with_tail] {
            let mut reader = FlacReader::new(&file[..]).unwrap();
            assert_eq!(reader.format().channel_mask, 0x600);
            assert_eq!(reader.skipped_blocks(), 1);
            let samples = read_all(&mut reader).unwrap();
            assert_eq!(Some(samples.len() as u64 / 2), reader.total_samples());

            let options = fast(reader.metadata().to_vec());
            let crab = encode(reader.format(), options, &samples);
            let stored = Decoder::new(&crab[..]).unwrap();
            let stored: Vec<_> = stored
                .metadata()
                .iter()
                .map(|block| (block.kind, &block.data[..]))
                .collect();
            let expected = [
                (2, &picture[..]),
                (1, &tags),
                (3, &cue_sheet),
                (2, &picture),
            ];
            assert_eq!(stored, expected);
            assert!(decode(&crab) == samples);
        }
    }

    #[test]
    fn damaged_flac_files_are_refused() {
        let file = flac_with(&[]);
        let read = |file: &[u8]| read_all(&mut FlacReader::new(file)?);
        assert!(read(&file).is_ok());
        let mut other_hash = file.clone();
        other_hash[41] ^= 1;
        let mut damaged_audio = file.clone();
        damaged_audio[file.len() / 2] ^= 1;
        for file in [
            &other_hash,
            &damaged_audio,
            &file[..file.len() - 1],
            &file[..file.len() / 2],
            &file[..20],
            b"OggS",
            b"",
        ] {
            assert!(matches!(read(file), Err(Error::InvalidFlac(_))));
        }
    }
}

#[test]
fn metadata_can_be_changed_in_place() {
    let samples = Random::new(5).audio(16, 2, 20_000);
    let unknown = MetadataBlock {
        kind: 99,
        data: b"unknown".to_vec(),
    };
    let options = fast(vec![unknown.clone(), MetadataBlock::padding(100)]);
    let file = encode(AudioFormat::new(44_100, 2, 16), options, &samples);
    let path = temporary_folder(env!("CARGO_TARGET_TMPDIR"), "update");
    // As long as the system allows.
    let path = path.join(format!("{}.crab", "n".repeat(250)));
    fs::write(&path, &file).unwrap();
    // 7 bytes of data, the header of the padding and its contents.
    let room = 7 + 17 + 100;
    let mut length = file.len();
    let mut rewrites = 0;

    for size in [
        50,
        0,
        room - 34,
        room - 17,
        room - 18,
        1,
        room - 16,
        60,
        2_000,
        0,
    ] {
        let tags = MetadataBlock {
            kind: MetadataBlock::TAGS,
            data: noise(size),
        };
        let blocks = [unknown.clone(), tags];
        update_metadata(&path, &blocks, 100).unwrap();

        let file = fs::read(&path).unwrap();
        let mut decoder = Decoder::new(Cursor::new(&file)).unwrap();
        assert!(decoder.metadata_is_intact());
        assert!(decoder.metadata().starts_with(&blocks));
        assert_eq!(decoder.total_samples().unwrap(), 20_000);
        assert!(decode(&file) == samples);
        rewrites += usize::from(file.len() != length);
        length = file.len();
    }
    assert!((2..6).contains(&rewrites), "{rewrites}");
    let folder = path.parent().unwrap();
    assert_eq!(fs::read_dir(folder).unwrap().count(), 1);
}

#[test]
fn an_interrupted_change_in_place_keeps_the_original_file() {
    let folder = temporary_folder(env!("CARGO_TARGET_TMPDIR"), "interrupted");
    let (_, wav, _) = unusual_wavs().swap_remove(0);
    let reader = WavReader::new(Cursor::new(&wav)).unwrap();
    let audio = decode(&encode_wav(Cursor::new(&wav), false).unwrap());
    let tags = |byte| MetadataBlock {
        kind: MetadataBlock::TAGS,
        data: vec![byte; 60],
    };
    let path = folder.join("audio.crab");
    // Tags before the original file, as earlier versions wrote them.
    let blocks = vec![tags(1), reader.original_file(), MetadataBlock::padding(200)];
    fs::write(&path, encode(reader.format(), fast(blocks), &audio)).unwrap();

    let change = |byte| {
        let blocks = [tags(byte), tags(byte), reader.original_file()];
        update_metadata(&path, &blocks, 200).unwrap();
        fs::read(&path).unwrap()
    };
    let before = change(2);
    let after = change(3);
    assert_eq!(before.len(), after.len());
    let changed = (0..before.len()).filter(|&at| before[at] != after[at]);
    let changed: Vec<_> = changed.collect();
    assert!(!changed.is_empty());
    for at in changed {
        let halfway = [&after[..at], &before[at..]].concat();
        let (result, restored) = decode_wav(&halfway);
        assert!(result == WavOutput::Original && restored == wav);
    }

    // Without the original file, its place can be used.
    update_metadata(&path, &[tags(4)], 200).unwrap();
    let (result, _) = decode_wav(&fs::read(&path).unwrap());
    assert_eq!(result, WavOutput::New);
}

#[test]
fn damaged_metadata_is_not_replaced() {
    let options = fast(vec![MetadataBlock::padding(50)]);
    let mut file = encode(AudioFormat::new(44_100, 2, 16), options, &[1; 100]);
    file[START + 17 + 5] ^= 1;
    let path = temporary_folder(env!("CARGO_TARGET_TMPDIR"), "damaged").join("audio.crab");
    fs::write(&path, &file).unwrap();
    let result = update_metadata(&path, &[], 0);
    assert!(matches!(result, Err(Error::DamagedMetadata)));
    let result = copy_with_metadata(Cursor::new(&file), &mut Vec::new(), &[], 0);
    assert!(matches!(result, Err(Error::DamagedMetadata)));
    assert_eq!(fs::read(&path).unwrap(), file);
}

/// A WAV file of more than 4 GB that takes no memory: silence with some data around it.
struct Huge {
    start: Vec<u8>,
    end: Vec<u8>,
    length: u64,
    position: u64,
}

impl Read for Huge {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let count = (out.len() as u64).min(self.length.saturating_sub(self.position)) as usize;
        let out = &mut out[..count];
        out.fill(0);
        let end_start = self.length - self.end.len() as u64;
        for (offset, part) in [(0, &self.start), (end_start, &self.end)] {
            let from = self.position.max(offset);
            let to = (self.position + count as u64).min(offset + part.len() as u64);
            if from < to {
                let part = &part[(from - offset) as usize..(to - offset) as usize];
                out[(from - self.position) as usize..][..part.len()].copy_from_slice(part);
            }
        }
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for Huge {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.position = match to {
            SeekFrom::Start(position) => position,
            SeekFrom::End(offset) => self.length.checked_add_signed(offset).unwrap(),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset).unwrap(),
        };
        Ok(self.position)
    }
}

struct HashingWriter {
    hasher: blake3::Hasher,
    start: Vec<u8>,
    length: u64,
}

impl Write for HashingWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.hasher.update(bytes);
        self.length += bytes.len() as u64;
        if self.start.len() < 200 {
            self.start.extend(bytes);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
#[ignore = "takes long: it handles more than 4 GB four times"]
fn rf64_files_over_4_gb_are_restored() {
    let audio_bytes = (1_u64 << 32) + 48_000;
    let mut ds64 = (audio_bytes + 200).to_le_bytes().to_vec();
    ds64.extend(audio_bytes.to_le_bytes());
    ds64.extend([0; 12]);
    let format = chunk(b"fmt ", &wave_format(1, 8, 3, 24));
    let mut start = wav(&[
        chunk(b"ds64", &ds64),
        format,
        b"data\xFF\xFF\xFF\xFF".to_vec(),
    ]);
    start[..4].copy_from_slice(b"RF64");
    start[4..8].fill(0xFF);
    let end = chunk(b"note", b"the end");
    let audio_bytes = audio_bytes - audio_bytes % 24;
    let length = (start.len() + end.len()) as u64 + audio_bytes;
    let huge = || Huge {
        start: start.clone(),
        end: end.clone(),
        length,
        position: 0,
    };
    for_each(&[true, false], |&keep_original| {
        let crab = encode_wav(huge(), keep_original).unwrap();
        let mut output = HashingWriter {
            hasher: blake3::Hasher::new(),
            start: Vec::new(),
            length: 0,
        };
        write_wav(&mut Decoder::new(Cursor::new(crab)).unwrap(), &mut output).unwrap();
        if keep_original {
            let mut hasher = blake3::Hasher::new();
            hasher.update_reader(huge()).unwrap();
            assert_eq!(output.length, length);
            assert_eq!(output.hasher.finalize(), hasher.finalize());
        } else {
            assert_eq!(output.length, 12 + 36 + 48 + 8 + audio_bytes);
            assert_eq!(output.start[..4], *b"RF64");
            assert_eq!(output.start[28..36], audio_bytes.to_le_bytes());
        }
    });
}
