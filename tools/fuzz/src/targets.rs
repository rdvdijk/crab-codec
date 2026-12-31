//! What is tested, and what has to be true for every input.

use crab_codec::{
    Adaptive, AudioFormat, Decoder, Encoder, EncoderOptions, Error, Filter, FlacReader,
    MetadataBlock, Picture, Settings, Solver, Tags, ThreadPool, WavOutput, WavReader,
    copy_with_metadata, cue_sheet_text, replace_metadata, salvage_wav, write_wav,
};
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Seek, Write};
use std::num::NonZero;
use std::sync::{LazyLock, Mutex};

pub struct Target {
    pub name: &'static str,
    pub run: fn(&[u8]),
    /// Turns the files in `testdata/reference` and others into input.
    pub seeds: fn() -> Vec<Vec<u8>>,
}

pub const TARGETS: &[Target] = &[
    Target {
        name: "file",
        run: file,
        seeds: file_seeds,
    },
    Target {
        name: "frame",
        run: frame,
        seeds: frame_seeds,
    },
    Target {
        name: "metadata",
        run: metadata,
        seeds: metadata_seeds,
    },
    Target {
        name: "tags",
        run: tags,
        seeds: tags_seeds,
    },
    Target {
        name: "wav",
        run: wav,
        seeds: wav_seeds,
    },
    Target {
        name: "flac",
        run: flac,
        seeds: flac_seeds,
    },
    Target {
        name: "round-trip",
        run: |input| round_trip(input, None),
        seeds: round_trip_seeds,
    },
    Target {
        name: "long",
        run: |input| round_trip(input, Some(LONG)),
        seeds: round_trip_seeds,
    },
];

/// Where the header starts, after the line of text, and where the metadata starts.
const HEADER: usize = 128;
const START: usize = HEADER + 24;
const METADATA_MARKER: [u8; 4] = [0xCB, 0xA7, 0x5D, b'M'];
const FRAME_MARKER: [u8; 4] = [0xCB, 0xA7, 0x5D, b'F'];
const FOOTER_MARKER: [u8; 4] = [0xCB, 0xA7, 0x5D, b'E'];
/// Longer frames only take more time. The tests of the library cover the largest ones.
const MAX_FRAME_LENGTH: u32 = 1 << 10;
/// In frames of at least 16 parts of 4,096 samples, the encoder compares only some of the parts.
const LONG: usize = 16 << 12;

static POOL: LazyLock<ThreadPool> =
    LazyLock::new(|| ThreadPool::new(NonZero::new(2).unwrap()).unwrap());

fn with_checksum(mut bytes: Vec<u8>) -> Vec<u8> {
    bytes.extend(crc32fast::hash(&bytes).to_le_bytes());
    bytes
}

fn file_header(bits: u8, channels: u8, frame_length: u32) -> Vec<u8> {
    let mut header = Vec::from(*b"CRAB\x08\0");
    header.extend([bits, channels]);
    for field in [48_000, 0, frame_length] {
        header.extend(field.to_le_bytes());
    }
    [vec![b' '; HEADER], with_checksum(header)].concat()
}

fn metadata_block(kind: u8, data: &[u8]) -> Vec<u8> {
    let mut block = METADATA_MARKER.to_vec();
    block.push(kind);
    block.extend((data.len() as u32).to_le_bytes());
    let checksum = if kind == 0 { 0 } else { crc32fast::hash(data) };
    block.extend(checksum.to_le_bytes());
    let mut block = with_checksum(block);
    block.extend(data);
    block
}

fn whole_frame(number: u32, samples: u32, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::from(FRAME_MARKER);
    for field in [
        number,
        samples,
        payload.len() as u32,
        crc32fast::hash(payload),
        // Not checked while fuzzing.
        0,
    ] {
        frame.extend(field.to_le_bytes());
    }
    let mut frame = with_checksum(frame);
    frame.extend(payload);
    frame
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn put(bytes: &mut [u8], at: usize, value: u32) {
    if let Some(field) = bytes.get_mut(at..at + 4) {
        field.copy_from_slice(&value.to_le_bytes());
    }
}

/// Makes the checksum at `end` right again for the bytes from `start`.
fn repair(bytes: &mut [u8], start: usize, end: usize) {
    if let Some(covered) = bytes.get(start..end) {
        let checksum = crc32fast::hash(covered);
        put(bytes, end, checksum);
    }
}

/// Corrects the checksums, because nearly all changed files would be refused by the first one.
///
/// The bits of `keep` choose which kinds stay as they are.
fn repair_file(bytes: &mut [u8], keep: u8) {
    if let Some(length) = u32_at(bytes, HEADER + 16) {
        put(bytes, HEADER + 16, length % (MAX_FRAME_LENGTH + 1));
    }
    if keep & 1 == 0 {
        repair(bytes, HEADER, HEADER + 20);
    }
    let header = bytes.get(HEADER..START).map(<[u8]>::to_vec);
    let mut at = START;
    while let Some(&kind) = bytes.get(at + 4) {
        let Some(size) = u32_at(bytes, at + 5) else {
            break;
        };
        let end = (at + 17).saturating_add(size as usize);
        if keep & 2 == 0
            && let Some(data) = bytes.get(at + 17..end)
        {
            let checksum = crc32fast::hash(data);
            put(bytes, at + 9, checksum);
        }
        if keep & 4 == 0 {
            repair(bytes, at, at + 13);
        }
        at = end;
        if kind == 0 {
            break;
        }
    }
    let mut at = 0;
    while at + 4 <= bytes.len() {
        if bytes[at..].starts_with(&FRAME_MARKER) {
            if let Some(size) = u32_at(bytes, at + 12)
                && let Some(payload) = bytes.get(at + 28..(at + 28).saturating_add(size as usize))
                && keep & 8 == 0
            {
                let checksum = crc32fast::hash(payload);
                put(bytes, at + 16, checksum);
            }
            if keep & 16 == 0 {
                repair(bytes, at, at + 24);
            }
        } else if bytes[at..].starts_with(&FOOTER_MARKER)
            && let Some(frames) = u32_at(bytes, at + 68)
        {
            if keep & 32 == 0
                && let (Some(copy), Some(header)) = (bytes.get_mut(at + 4..at + 28), &header)
            {
                copy.copy_from_slice(header);
            }
            let end = (at + 72).saturating_add(4 * frames as usize);
            if keep & 64 == 0 {
                repair(bytes, at, end);
            }
        }
        at += 1;
    }
}

type Decoded = (Vec<(u64, Vec<i32>)>, Vec<String>);

fn decode(decoder: &mut Decoder<Cursor<&[u8]>>) -> Decoded {
    let mut blocks = Vec::new();
    let mut errors = Vec::new();
    let mut position = 0;
    loop {
        match decoder.read() {
            Ok(Some(block)) => {
                assert!(block.position >= position, "a block goes back in time");
                assert!(!block.samples.is_empty());
                let limit = 1 << (decoder.format().bits - 1);
                assert!(block.samples.iter().all(|s| (-limit..limit).contains(s)));
                let channels = usize::from(decoder.format().channels);
                position = block.position + (block.samples.len() / channels) as u64;
                blocks.push((block.position, block.samples));
            }
            Ok(None) => return (blocks, errors),
            Err(error) => {
                if let Error::DamagedAudio { start, end } = error {
                    assert!(start < end && start >= position);
                }
                errors.push(error.to_string());
            }
        }
    }
}

/// A whole file. The first byte says which checksums are repaired.
fn file(input: &[u8]) {
    let Some((&keep, bytes)) = input.split_first() else {
        return;
    };
    let mut bytes = bytes.to_vec();
    repair_file(&mut bytes, keep);
    let bytes = &bytes[..];
    let opened = Decoder::new(Cursor::new(bytes));
    if let Ok(mut recovered) = Decoder::recover(Cursor::new(bytes)) {
        decode(&mut recovered);
    }
    let Ok(mut decoder) = opened else {
        return;
    };
    for block in decoder.metadata() {
        parse_block(block);
    }
    let decoded = decode(&mut decoder);
    let mut parallel = Decoder::with_pool(Cursor::new(bytes), POOL.clone()).unwrap();
    assert!(
        decode(&mut parallel) == decoded,
        "threads change the result"
    );

    let total = decoder.total_samples().unwrap();
    decoder.audio_hash().unwrap();
    let mut end = 0;
    for frame in decoder.frames().unwrap() {
        assert!(frame.position >= end && frame.samples > 0 && frame.bytes > 0);
        end = frame.position + u64::from(frame.samples);
    }
    for sample in [0, 1, total / 2, total.saturating_sub(1), u64::MAX] {
        decoder.seek(sample).unwrap();
        while let Ok(Some(block)) = decoder.read() {
            assert!(block.position >= sample.min(total));
        }
    }
    let _ = write_wav(&mut decoder, io::sink());
    // The missing parts become silence, of which a file can claim any amount.
    if total < 1 << 20 {
        salvage_wav(&mut decoder, io::sink(), |_| ()).unwrap();
    }
}

fn file_seeds() -> Vec<Vec<u8>> {
    reference_files()
        .iter()
        .map(|file| [&[0][..], file].concat())
        .collect()
}

fn reference_files() -> Vec<Vec<u8>> {
    read_folder("testdata/reference", "crab")
}

fn read_folder(folder: &str, extension: &str) -> Vec<Vec<u8>> {
    let folder = crate::project_root().join(folder);
    let entries = std::fs::read_dir(folder).into_iter().flatten();
    let mut paths: Vec<_> = entries.map(|entry| entry.unwrap().path()).collect();
    paths.retain(|path| path.extension().is_some_and(|e| e == extension));
    paths.sort();
    paths
        .iter()
        .map(|path| std::fs::read(path).unwrap())
        .collect()
}

/// The payload of a frame, after bytes for its format and length.
fn frame(input: &[u8]) {
    let Some((&[bits, channels, low, high], payload)) = input.split_first_chunk() else {
        return;
    };
    let bits = 8 + bits % 17;
    let channels = 1 + channels % 8;
    let samples = u32::from(u16::from_le_bytes([low, high])) % MAX_FRAME_LENGTH + 1;
    let mut file = file_header(bits, channels, samples);
    file.extend(metadata_block(0, &[]));
    file.extend(whole_frame(0, samples, payload));
    let mut decoder = Decoder::new(Cursor::new(&file[..])).unwrap();
    let (blocks, errors) = decode(&mut decoder);
    assert_eq!(errors.last().unwrap(), "the file is incomplete");
    assert!(blocks.len() <= 1);
    for (_, block) in &blocks {
        assert_eq!(block.len(), samples as usize * usize::from(channels));
    }
}

fn frame_seeds() -> Vec<Vec<u8>> {
    let mut seeds = Vec::new();
    for file in reference_files() {
        let (bits, channels) = (file[HEADER + 6], file[HEADER + 7]);
        let mut at = 0;
        while at + 28 <= file.len() {
            if file[at..].starts_with(&FRAME_MARKER) {
                let samples = u32_at(&file, at + 8).unwrap().min(MAX_FRAME_LENGTH) as u16 - 1;
                let size = u32_at(&file, at + 12).unwrap() as usize;
                let mut seed = vec![bits - 8, channels - 1];
                seed.extend(samples.to_le_bytes());
                seed.extend(&file[at + 28..at + 28 + size]);
                seeds.push(seed);
                at += size;
            }
            at += 1;
        }
    }
    seeds
}

fn parse_block(block: &MetadataBlock) {
    match block.kind {
        MetadataBlock::TAGS => {
            if let Some(mut tags) = Tags::parse(&block.data) {
                assert_eq!(
                    Tags::parse(&tags.to_block().unwrap().data).as_ref(),
                    Some(&tags)
                );
                // The same name can occur many times.
                loop {
                    let first = tags.iter().next().map(|(name, _)| name.to_owned());
                    let Some(name) = first else { break };
                    let before = tags.iter().count();
                    let equal = tags.get(&name).count();
                    tags.remove(&name);
                    assert!(equal > 0 && tags.iter().count() == before - equal);
                }
            }
        }
        MetadataBlock::PICTURE => {
            if let Some(picture) = Picture::parse(&block.data) {
                let again = Picture::parse(&picture.to_block().unwrap().data);
                assert_eq!(again, Some(picture));
            }
        }
        MetadataBlock::CUE_SHEET => drop(cue_sheet_text(&block.data, "a \"file\".wav")),
        _ => {}
    }
}

/// The data of a metadata block, after its kind.
fn metadata(input: &[u8]) {
    let Some((&kind, data)) = input.split_first() else {
        return;
    };
    let kind = kind % 6;
    if kind == 0 {
        let _ = Picture::from_image(Picture::FRONT_COVER, data.to_vec());
        return;
    }
    let mut file = file_header(16, 2, 100);
    file.extend(metadata_block(kind, data));
    file.extend(metadata_block(0, &[]));
    let mut decoder = Decoder::new(Cursor::new(&file[..])).unwrap();
    assert!(decoder.metadata_is_intact());
    assert_eq!(decoder.metadata()[0].data, data);
    parse_block(&decoder.metadata()[0]);
    if kind == MetadataBlock::ORIGINAL_FILE {
        let result = write_wav(&mut decoder, io::sink());
        assert!(result.is_err(), "the file is incomplete");
    }
}

fn metadata_seeds() -> Vec<Vec<u8>> {
    let mut seeds = vec![
        b"\0\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x01\0\0\0\0\x03\x08\x03\0\0\0crc.\0\0\0\x06PLTE012345crc."
            .to_vec(),
        b"\0\xFF\xD8\xFF\xE0\0\x04ab\xFF\xFF\xC2\0\x11\x08\x01\x02\x03\x04\x03rest".to_vec(),
    ];
    for file in reference_files() {
        let decoder = Decoder::new(&file[..]).unwrap();
        for block in decoder.metadata() {
            seeds.push([&[block.kind][..], &block.data].concat());
        }
    }
    let mut cue_sheet = vec![MetadataBlock::CUE_SHEET];
    cue_sheet.extend([b'1'; 13]);
    cue_sheet.extend([0; 115 + 8]);
    cue_sheet.push(0x80);
    cue_sheet.extend([0; 258]);
    cue_sheet.push(2);
    for (track, indices) in [(1, 1), (170, 0)] {
        cue_sheet.extend(588_u64.to_be_bytes());
        cue_sheet.push(track);
        cue_sheet.extend([0; 12 + 1 + 13]);
        cue_sheet.push(indices);
        cue_sheet.extend(vec![0; 12 * usize::from(indices)]);
    }
    seeds.push(cue_sheet);
    seeds
}

/// Metadata blocks, each after its kind and size. The data is not checked here.
fn blocks_of(input: &[u8]) -> Vec<MetadataBlock> {
    const KINDS: [u8; 6] = [
        MetadataBlock::TAGS,
        MetadataBlock::PICTURE,
        MetadataBlock::CUE_SHEET,
        MetadataBlock::ORIGINAL_FILE,
        MetadataBlock::PADDING,
        99,
    ];
    let mut blocks = Vec::new();
    let mut rest = input;
    while let Some((&[kind, size], after)) = rest.split_first_chunk() {
        let (data, after) = after.split_at(usize::from(size).min(after.len()));
        rest = after;
        blocks.push(MetadataBlock {
            kind: KINDS[usize::from(kind) % KINDS.len()],
            data: data.to_vec(),
        });
    }
    blocks
}

const SONG: [i32; 200] = [7; 200];

fn song_with(blocks: &[MetadataBlock]) -> Vec<u8> {
    let mut options = EncoderOptions::default();
    options.settings = Settings::fast();
    options.metadata = blocks.to_vec();
    let format = AudioFormat::new(44_100, 2, 16);
    let mut encoder = Encoder::with_options(Vec::new(), format, options).unwrap();
    encoder.write(&SONG).unwrap();
    encoder.finish().unwrap()
}

/// The metadata without padding, after a check of the audio.
fn song_metadata(file: &[u8]) -> (bool, Vec<MetadataBlock>) {
    let mut decoder = Decoder::new(Cursor::new(file)).unwrap();
    let mut blocks = decoder.metadata().to_vec();
    blocks.retain(|block| block.kind != MetadataBlock::PADDING);
    let (audio, errors) = decode(&mut decoder);
    assert!(errors.is_empty(), "{errors:?}");
    assert!(audio == [(0, SONG.to_vec())], "the audio changed");
    (decoder.metadata_is_intact(), blocks)
}

/// Changing the metadata of a file, also if that is interrupted halfway.
///
/// The input has the place of the interruption, the size of the old blocks, and all blocks.
fn tags(input: &[u8]) {
    /// Has no name, so it disappears with the process.
    static FILE: LazyLock<Mutex<File>> = LazyLock::new(|| {
        let folder = crate::project_root().join("target/fuzz/current");
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join(format!("tags-{}", std::process::id()));
        let mut options = File::options();
        let options = options.read(true).write(true).create_new(true);
        let file = options.open(&path).unwrap();
        fs::remove_file(path).unwrap();
        Mutex::new(file)
    });

    let Some((&[low, high, size], blocks)) = input.split_first_chunk() else {
        return;
    };
    let (old, new) = blocks.split_at(blocks.len().min(4 * usize::from(size)));
    let (old, new) = (blocks_of(old), blocks_of(new));
    let mut expected = new.clone();
    expected.retain(|block| block.kind != MetadataBlock::PADDING);
    expected.sort_by_key(|block| block.kind != MetadataBlock::ORIGINAL_FILE);
    let original = |blocks: &[MetadataBlock]| {
        let mut blocks = blocks.iter();
        blocks
            .find(|block| block.kind == MetadataBlock::ORIGINAL_FILE)
            .cloned()
    };

    let before = song_with(&old);
    let mut file = FILE.lock().unwrap();
    file.set_len(0).unwrap();
    file.rewind().unwrap();
    file.write_all(&before).unwrap();
    let replaced = replace_metadata(&mut file, &new).unwrap();
    let mut after = Vec::new();
    file.rewind().unwrap();
    file.read_to_end(&mut after).unwrap();
    if replaced {
        assert_eq!(after.len(), before.len());
        assert!(song_metadata(&after) == (true, expected.clone()));
        let interrupted = usize::from(u16::from_le_bytes([low, high])) % after.len();
        let halfway = [&after[..interrupted], &before[interrupted..]].concat();
        let (_, blocks) = song_metadata(&halfway);
        if original(&old).is_some() && original(&new).is_some() {
            assert!(original(&blocks) == original(&old), "the original is lost");
        }
    } else {
        assert!(after == before, "the file changed");
    }

    let mut copy = Vec::new();
    copy_with_metadata(Cursor::new(&before), &mut copy, &new, usize::from(low)).unwrap();
    assert!(song_metadata(&copy) == (true, expected));
}

fn tags_seeds() -> Vec<Vec<u8>> {
    // Each block has 6 bytes of data, except the padding.
    let block = |kind: u8, byte: u8| [&[kind, 6][..], &[byte; 6]].concat();
    let padding = || [&[4, 98][..], &[0; 98]].concat();
    let original = || block(3, 1);
    let old = [original(), block(0, 2), padding()].concat();
    let news = [
        [original(), block(0, 3)].concat(),
        [block(0, 3), block(1, 4), original()].concat(),
        block(5, 5),
        Vec::new(),
    ];
    news.iter()
        .map(|new| [&[200, 0, (old.len() / 4) as u8][..], &old, new].concat())
        .collect()
}

/// A WAV file. If it can be encoded, it must come back exactly.
fn wav(input: &[u8]) {
    let Ok(mut reader) = WavReader::new(Cursor::new(input)) else {
        return;
    };
    let mut options = EncoderOptions::default();
    options.settings = Settings::fast();
    options.frame_length = Some(MAX_FRAME_LENGTH);
    options.metadata = vec![reader.original_file()];
    options
        .metadata
        .extend(reader.tags().map(|tags| tags.to_block().unwrap()));
    let mut encoder = Encoder::with_options(Vec::new(), reader.format(), options).unwrap();
    let mut samples = 0;
    while let Some(block) = reader.read().unwrap() {
        samples += block.len();
        encoder.write(&block).unwrap();
    }
    let channels = u64::from(reader.format().channels);
    assert_eq!(samples as u64, reader.total_samples() * channels);
    let file = encoder.finish().unwrap();
    let mut decoder = Decoder::new(Cursor::new(file)).unwrap();
    let mut restored = Vec::new();
    let output = write_wav(&mut decoder, &mut restored).unwrap();
    assert_eq!(output, WavOutput::Original);
    assert!(restored == input, "the file changed");
}

fn wav_seeds() -> Vec<Vec<u8>> {
    let mut seeds = Vec::new();
    for file in reference_files()
        .into_iter()
        .filter(|file| file.len() < 5_000)
    {
        let mut wav = Vec::new();
        write_wav(&mut Decoder::new(Cursor::new(file)).unwrap(), &mut wav).unwrap();
        wav.truncate(3_000);
        let mut with_tags = wav.clone();
        with_tags.extend(b"LIST\x14\0\0\0INFOINAM\x05\0\0\0name\0\0");
        let mut large = wav.clone();
        large[..4].copy_from_slice(b"RF64");
        large.splice(
            12..12,
            *b"ds64\x1c\0\0\0\0\x10\0\0\0\0\0\0\0\x08\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0",
        );
        seeds.extend([wav, with_tags, large]);
    }
    seeds
}

fn flac(input: &[u8]) {
    let Ok(mut reader) = FlacReader::new(input) else {
        return;
    };
    for block in reader.metadata() {
        parse_block(block);
    }
    let channels = usize::from(reader.format().channels);
    while let Ok(Some(samples)) = reader.read() {
        assert!(samples.len().is_multiple_of(channels));
    }
}

fn flac_seeds() -> Vec<Vec<u8>> {
    // The test bench is only there after a download.
    let mut seeds: Vec<_> = ["subset", "uncommon", "faulty"]
        .into_iter()
        .map(|folder| format!("corpus/testbench/{folder}"))
        .chain(["testdata/audio".into()])
        .flat_map(|folder| read_folder(&folder, "flac"))
        .map(|mut file| {
            file.truncate(20_000);
            file
        })
        .collect();
    let mut small = Vec::from(*b"fLaC\x80\0\0\x22\0\x10\0\x10\0\0\0\0\0\0\x0A\xC4\x42\xF0\0\0\0\0");
    small.extend([0; 16]);
    seeds.push(small);
    seeds
}

/// Any audio with any settings has to survive, and threads must not change the file.
///
/// If `long` is given, the audio is repeated until one frame has that many samples.
fn round_trip(input: &[u8], long: Option<usize>) {
    let Some((&[bits, channels, length, parts, ref options @ ..], data)) =
        input.split_first_chunk::<24>()
    else {
        return;
    };
    let most_channels = if long.is_some() { 2 } else { 8 };
    let format = AudioFormat::new(44_100, 1 + channels % most_channels, 8 + bits % 17);
    let factor = 1.0 + f64::from(parts / 5) / 8.0;
    // Long audio would otherwise take seconds.
    let most_parts = if long.is_some() { 1 } else { 4 };
    let count = usize::from(parts % 5).min(most_parts);
    let (parts, _) = options.as_chunks::<5>().0.split_at(count);
    let filter = |&[taps, other_taps, rate_low, rate_high, _]: &[u8; 5]| {
        Filter::new(
            16 * (u16::from(taps % 32) + 1),
            16 * u16::from(other_taps % 32),
            u16::from_le_bytes([rate_low, rate_high]),
        )
    };
    let solver = |&[size, .., memory]: &[u8; 5]| {
        let block = 4 + size / 4 % 4;
        Solver::new(8 << (size % 3), 1 << block, 1 + memory % (14 - block))
    };
    let settings = if parts.is_empty() {
        Settings::Stored
    } else {
        Settings::Adaptive(Adaptive::new(
            parts.iter().map(solver).collect(),
            parts.iter().map(filter).collect(),
        ))
    };
    let shift = 32 - u32::from(format.bits);
    let limit = 1_i32 << (format.bits - 1);
    let mut samples: Vec<_> = data
        .as_chunks()
        .0
        .iter()
        .map(|&[low, high]| (i32::from(i16::from_le_bytes([low, high])) << 16) >> shift)
        .map(|sample| ((f64::from(sample) * factor) as i32).clamp(-limit, limit - 1))
        .collect();
    samples.truncate(samples.len() / usize::from(format.channels) * usize::from(format.channels));
    if let Some(long) = long {
        let count = long * usize::from(format.channels);
        samples = samples.iter().copied().cycle().take(count).collect();
    }

    let encode = |pool| {
        let mut options = EncoderOptions::default();
        options.settings = settings.clone();
        options.frame_length = Some(long.map_or(1 + 16 * u32::from(length), |long| long as u32));
        options.pool = pool;
        let mut encoder = Encoder::with_options(Vec::new(), format, options).ok()?;
        encoder.write(&samples).unwrap();
        Some(encoder.finish().unwrap())
    };
    let Some(file) = encode(None) else {
        return;
    };
    assert!(encode(Some(POOL.clone())).unwrap() == file);
    let (blocks, errors) = decode(&mut Decoder::new(Cursor::new(&file[..])).unwrap());
    assert!(errors.is_empty(), "{errors:?}");
    let decoded: Vec<_> = blocks
        .into_iter()
        .flat_map(|(_, samples)| samples)
        .collect();
    assert!(decoded == samples, "the audio changed");
}

fn round_trip_seeds() -> Vec<Vec<u8>> {
    let audio: Vec<u8> = (0..300)
        .flat_map(|i: i32| ((i * i % 9_001 - 4_500) as i16).to_le_bytes())
        .collect();
    let long_audio: Vec<u8> = (0..4_000)
        .flat_map(|i: i32| ((i * i % 9_001 - 4_500) as i16).to_le_bytes())
        .collect();
    let mut seeds = Vec::new();
    for (bits, channels, length, parts, audio) in [
        (8, 1, 7, 3, &audio),
        (0, 0, 7, 3, &audio),
        (16, 1, 7, 3, &audio),
        (12, 4, 7, 3, &audio),
        // Amplified, and with frames that are long enough to notice.
        (16, 0, 250, 5 * 17 + 1, &long_audio),
        (16, 0, 250, 5 * 17, &long_audio),
    ] {
        let mut seed = vec![bits, channels, length, parts];
        for (taps, other_taps, rate, memory) in [
            (15, 1, 500_u16, 5),
            (1, 0, 1_000, 2),
            (0, 31, 65_535, 9),
            (0, 0, 0, 0),
        ] {
            seed.extend([taps, other_taps]);
            seed.extend(rate.to_le_bytes());
            seed.push(memory);
        }
        seed.extend(audio);
        seeds.push(seed);
    }
    seeds
}
