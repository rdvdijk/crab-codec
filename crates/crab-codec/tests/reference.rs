//! Decodes the reference files of the format. They must stay readable, whatever the encoder does.
//!
//! `UPDATE_REFERENCE=1` adds files for new cases. It never changes existing files, because the
//! format is final.

mod common;

use common::{Random, decode, encode, read_flac, testdata};
use crab_codec::{AudioFormat, Decoder, EncoderOptions, Filter, MetadataBlock, Settings};
use std::{env, fs};

struct Case {
    name: &'static str,
    format: AudioFormat,
    options: EncoderOptions,
    samples: Vec<i32>,
}

fn case(
    name: &'static str,
    (rate, channels, bits): (u32, u8, u8),
    settings: Settings,
    frame_length: u32,
    samples: Vec<i32>,
) -> Case {
    let mut options = EncoderOptions::default();
    options.settings = settings;
    options.frame_length = Some(frame_length);
    Case {
        name,
        format: AudioFormat::new(rate, channels, bits),
        options,
        samples,
    }
}

fn filters(filters: &[(u16, u16)]) -> Settings {
    let filters = filters.iter().map(|&(taps, rate)| Filter { taps, rate });
    Settings {
        filters: filters.collect(),
    }
}

/// A piece of a real recording, starting after one second.
fn recording(file: &str, frames: usize) -> Vec<i32> {
    let (format, samples) = read_flac(&testdata().join("audio").join(file));
    let channels = usize::from(format.channels);
    let start = format.sample_rate as usize * channels;
    samples[start..start + frames * channels].to_vec()
}

fn cases() -> Vec<Case> {
    let random = |seed, bits, channels, frames| Random::new(seed).audio(bits, channels, frames);
    let (fast, normal, max) = (Settings::fast, Settings::normal, Settings::max);
    let cd = (44_100, 2, 16);

    let clicks = random(10, 3, 2, 3_000).into_iter().enumerate();
    let clicks = clicks.map(|(i, sample)| match i % 701 {
        0 => (1 << 23) - 1,
        350 => -(1 << 23),
        _ => sample,
    });
    let mut full_scale = Random::new(12);
    let full_scale = (0..1_200).map(|_| full_scale.below(1 << 16) as i32 - (1 << 15));
    let gaps = recording("violin-live-16bit.flac", 3_000);
    let gaps = gaps.iter().enumerate().map(|(i, &sample)| match i % 2 {
        0 => (sample / 8) * 3,
        _ => sample,
    });
    let constant = [5, -8_388_608, 0].repeat(300);

    let mut cases = vec![
        case("empty", cd, normal(), 100, vec![]),
        case("one-sample", (8_000, 1, 8), normal(), 100, vec![-128]),
        case("constant", (48_000, 3, 24), normal(), 200, constant),
        case("verbatim", cd, normal(), 250, full_scale.collect()),
        case("clicks", (48_000, 2, 24), normal(), 2_000, clicks.collect()),
        case("gaps-in-one-channel", cd, normal(), 3_000, gaps.collect()),
        case(
            "violin-normal",
            cd,
            normal(),
            2_500,
            recording("violin-live-16bit.flac", 6_000),
        ),
        case(
            "piano-max",
            (96_000, 2, 24),
            max(),
            2_500,
            recording("piano-24bit-96k.flac", 2_500),
        ),
        case(
            "unused-bits",
            (48_000, 2, 24),
            fast(),
            4_000,
            recording("piano-16bit-in-24bit.flac", 4_000),
        ),
        case(
            "speech-mono",
            (44_100, 1, 24),
            fast(),
            4_000,
            recording("speech-24bit-mono.flac", 6_000),
        ),
        case(
            "8-bit-3-channels",
            (22_050, 3, 8),
            fast(),
            1_000,
            random(1, 8, 3, 2_300),
        ),
        case(
            "12-bit-5-channels",
            (1, 5, 12),
            normal(),
            700,
            random(2, 12, 5, 1_000),
        ),
        case(
            "20-bit-8-channels",
            (768_000, 8, 20),
            fast(),
            900,
            random(3, 20, 8, 1_000),
        ),
        case(
            "24-bit-6-channels",
            (96_000, 6, 24),
            fast(),
            1_500,
            random(17, 24, 6, 1_500),
        ),
        case(
            "no-filters",
            cd,
            filters(&[]),
            2_000,
            random(5, 16, 2, 2_000),
        ),
        case(
            "eight-filters",
            cd,
            filters(&[(16, 0), (48, 1), (16, 65_535), (32, 2_000)].repeat(2)),
            1_500,
            random(6, 16, 2, 1_500),
        ),
        case(
            "longest-filter",
            (44_100, 1, 24),
            filters(&[(4_096, 65_535)]),
            5_000,
            recording("speech-24bit-mono.flac", 5_000),
        ),
        case("tiny-frames", cd, fast(), 17, random(7, 16, 2, 300)),
    ];
    let mut metadata = case("metadata", cd, fast(), 100, random(8, 16, 2, 150));
    metadata.format.channel_mask = 3;
    metadata.options.metadata = vec![
        MetadataBlock {
            kind: 200,
            data: b"Decoders skip kinds that they do not know.".to_vec(),
        },
        MetadataBlock {
            kind: 255,
            data: vec![],
        },
    ];
    cases.push(metadata);
    cases
}

fn add_reference_files() {
    let folder = testdata().join("reference");
    let mut table = fs::read_to_string(folder.join("expected.tsv")).unwrap();
    for case in cases() {
        let path = folder.join(case.name).with_extension("crab");
        if path.exists() {
            continue;
        }
        let file = encode(case.format, case.options, &case.samples);
        assert!(decode(&file) == case.samples, "{}", case.name);
        table.push_str(&describe(case.name, &file));
        fs::write(path, file).unwrap();
    }
    fs::write(folder.join("expected.tsv"), table).unwrap();
}

/// The row of a file in the table of expected results.
fn describe(name: &str, file: &[u8]) -> String {
    let format = Decoder::new(file).unwrap().format();
    let samples = decode(file);
    let bytes = usize::from(format.bits.div_ceil(8));
    let audio: Vec<u8> = samples
        .iter()
        .flat_map(|sample| sample.to_le_bytes().into_iter().take(bytes))
        .collect();
    format!(
        "{name}.crab\t{}\t{}\t{}\t{}\t{}\t{}\n",
        format.sample_rate,
        format.channels,
        format.bits,
        samples.len() / usize::from(format.channels),
        blake3::hash(file),
        blake3::hash(&audio),
    )
}

#[test]
fn reference_files_decode_as_expected() {
    if env::var_os("UPDATE_REFERENCE").is_some() {
        add_reference_files();
    }
    let folder = testdata().join("reference");
    let table = fs::read_to_string(folder.join("expected.tsv")).unwrap();
    let mut checked = 0;
    for row in table.lines().skip(1) {
        let file = row.split('\t').next().unwrap();
        let name = file.strip_suffix(".crab").unwrap();
        let bytes = fs::read(folder.join(file)).unwrap();
        assert_eq!(describe(name, &bytes).trim_end(), row);
        checked += 1;
    }
    let files = fs::read_dir(folder).unwrap();
    let is_audio = |name: std::ffi::OsString| name.to_string_lossy().ends_with(".crab");
    let present = files.filter(|file| is_audio(file.as_ref().unwrap().file_name()));
    assert_eq!(checked, present.count());
}
