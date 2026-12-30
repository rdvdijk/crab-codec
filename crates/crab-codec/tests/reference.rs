//! Decodes the reference files of the format. They must stay readable, whatever the encoder does.
//!
//! `UPDATE_REFERENCE=1` adds files for new cases. It never changes existing files. After a change
//! of the format, which is possible only before its first release, delete the old ones first.

mod common;

use common::{Random, decode, encode, read_flac};
use crab_codec::{
    Adaptive, AudioFormat, Decoder, EncoderOptions, Filter, MetadataBlock, Settings, Solver,
    WavOutput, WavReader, write_wav,
};
use crab_test_signals::files::testdata;
use std::io::Cursor;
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

fn adaptive(solvers: &[(u8, u8, u8)], filters: &[(u16, u16, u16)]) -> Settings {
    let solver = |&(samples, block, memory)| Solver::new(samples, block, memory);
    let filter = |&(taps, other_taps, rate)| Filter::new(taps, other_taps, rate);
    Settings::Adaptive(Adaptive::new(
        solvers.iter().map(solver).collect(),
        filters.iter().map(filter).collect(),
    ))
}

fn filters(filters: &[(u16, u16, u16)]) -> Settings {
    adaptive(&[(16, 128, 3)], filters)
}

fn solvers(solvers: &[(u8, u8, u8)]) -> Settings {
    adaptive(solvers, &[(32, 0, 2_949), (16, 0, 2_949)])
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
    let clicks: Vec<_> = clicks.collect();
    let mut full_scale = Random::new(12);
    let full_scale = (0..1_200).map(|_| full_scale.below(1 << 16) as i32 - (1 << 15));
    let gaps = recording("violin-live-16bit.flac", 3_000);
    let gaps = gaps.iter().enumerate().map(|(i, &sample)| match i % 2 {
        // With growing distances, because a regular grid would be taken for an amplification.
        0 => {
            let small = sample / 32;
            small * 3 + small * small.abs() / 20
        }
        _ => sample,
    });
    let gaps: Vec<_> = gaps.collect();
    // Louder in three ways, with peaks that are cut off and a few samples that were changed.
    let amplified = recording("speech-24bit-mono.flac", 5_000);
    let amplified = amplified.iter().enumerate().flat_map(|(i, &sample)| {
        let sample = if i % 1_000 < 3 {
            6_000_000
        } else {
            sample / 40
        };
        let full_scale = 8_388_608.0;
        let changed = f64::from(u8::from(i % 501 == 0)) * 3.0;
        let (single, double) = (sample as f32, f64::from(sample));
        let towards_zero = (single / full_scale * 3.162_277_7 * (full_scale - 1.0)).trunc();
        [
            f64::from(towards_zero),
            (double * 12.3).round(),
            (double * 5.623_413_251_903_491).floor() + changed,
        ]
        .map(|sample| sample.clamp(-8_388_608.0, 8_388_607.0) as i32)
    });
    let amplified: Vec<_> = amplified.collect();
    // The second and fourth channel are copies.
    let copies = recording("speech-24bit-mono.flac", 5_000);
    let copies = copies.iter().flat_map(|&sample| {
        let quiet = f64::from(sample / 8);
        let shifted = (quiet * 4.3 + 1.37).round() as i32;
        [sample, sample, shifted, shifted, sample / 3]
    });
    let copies: Vec<_> = copies.collect();
    let constant = [5, -8_388_608, 0].repeat(300);
    let mut pulses = Random::new(18);
    let pulses = (0..6_000).map(|_| match pulses.below(24) {
        0 => (1 << 23) - 1,
        1 => -(1 << 23),
        small => small as i32 % 3,
    });

    let mut cases = vec![
        case("empty", cd, normal(), 100, vec![]),
        case("one-sample", (8_000, 1, 8), normal(), 100, vec![-128]),
        case("constant", (48_000, 3, 24), normal(), 200, constant),
        case("verbatim", cd, normal(), 250, full_scale.collect()),
        case("clicks", (48_000, 2, 24), normal(), 2_000, clicks.clone()),
        case("clicks-fast", (48_000, 2, 24), fast(), 2_000, clicks),
        case("gaps-in-one-channel", cd, normal(), 3_000, gaps.clone()),
        case("gaps-fast", cd, fast(), 3_000, gaps),
        case(
            "amplified",
            (48_000, 3, 24),
            normal(),
            5_000,
            amplified.clone(),
        ),
        case("amplified-fast", (48_000, 3, 24), fast(), 5_000, amplified),
        case("copies", (48_000, 5, 24), normal(), 5_000, copies.clone()),
        case("copies-fast", (48_000, 5, 24), fast(), 5_000, copies),
        case(
            "violin-normal",
            cd,
            normal(),
            2_500,
            recording("violin-live-16bit.flac", 6_000),
        ),
        case(
            "violin-fast",
            cd,
            fast(),
            40_000,
            recording("violin-live-16bit.flac", 40_000),
        ),
        case(
            "silence-in-one-channel",
            cd,
            fast(),
            20_000,
            recording("violin-live-16bit.flac", 20_000)
                .into_iter()
                .enumerate()
                .map(|(i, sample)| sample * i32::from(i % 2 == 0 || i > 38_000))
                .collect(),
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
            filters(&[(16, 16, 0), (48, 0, 1), (16, 0, 65_535), (32, 48, 2_000)].repeat(2)),
            1_500,
            random(6, 16, 2, 1_500),
        ),
        case(
            "fade-to-silence",
            cd,
            solvers(&[(8, 16, 1), (16, 128, 1)]),
            12_000,
            [
                random(21, 16, 2, 300),
                vec![0; 22_000],
                random(22, 8, 2, 300),
            ]
            .concat(),
        ),
        case(
            "four-solvers",
            (44_100, 1, 16),
            solvers(&[(8, 16, 10), (32, 128, 7), (8, 64, 1), (16, 32, 4)]),
            2_000,
            recording("electronic-16bit.flac", 1_000),
        ),
        case(
            "longest-filter",
            (44_100, 1, 24),
            filters(&[(3_072, 1_024, 65_535)]),
            5_000,
            recording("speech-24bit-mono.flac", 5_000),
        ),
        // Predictions so large that they are replaced by 0.
        case(
            "excessive-predictions",
            (48_000, 2, 24),
            filters(&[(16, 0, 65_535), (32, 0, 65_535)]),
            3_000,
            pulses.collect(),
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
    cases.extend(files_with_originals());
    cases
}

/// Encoded WAV files: one that is stored as it is, and one that is compressed.
fn files_with_originals() -> [Case; 2] {
    let mut random = Random::new(9);
    let mut wav = |name, sample_bytes: u16, junk: usize, frames: usize| {
        let channels = 2;
        let moment_bytes = channels * sample_bytes;
        let mut file = b"RIFF\0\0\0\0WAVEJUNK".to_vec();
        file.extend((junk as u32).to_le_bytes());
        file.resize(file.len() + junk, 0);
        file.extend(b"fmt \x10\0\0\0\x01\0");
        file.extend(channels.to_le_bytes());
        file.extend(48_000_u32.to_le_bytes());
        file.extend((48_000 * u32::from(moment_bytes)).to_le_bytes());
        file.extend(moment_bytes.to_le_bytes());
        file.extend((8 * sample_bytes).to_le_bytes());
        file.extend(b"data");
        file.extend((frames as u32 * u32::from(moment_bytes)).to_le_bytes());
        for _ in 0..frames * usize::from(channels) {
            // The first of 4 bytes has to be 0, because only 24 bits are supported.
            let sample = (random.below(1 << 8) as u32) << (8 * sample_bytes - 8);
            file.extend(&sample.to_le_bytes()[..sample_bytes.into()]);
        }
        file.extend(b"LIST\x12\0\0\0INFOINAM\x06\0\0\0Title\0");
        let size = file.len() as u32 - 8;
        file[4..8].copy_from_slice(&size.to_le_bytes());

        let mut reader = WavReader::new(Cursor::new(file)).unwrap();
        let mut samples = Vec::new();
        while let Some(more) = reader.read().unwrap() {
            samples.extend(more);
        }
        let mut case = case(name, (48_000, 2, 16), Settings::fast(), 1_000, samples);
        case.format = reader.format();
        case.options.metadata = vec![
            reader.tags().unwrap().to_block().unwrap(),
            reader.original_file(),
            MetadataBlock::padding(20),
        ];
        case
    };
    [
        wav("wav-8-bit", 1, 0, 700),
        wav("wav-24-bit-in-4-bytes", 4, 3_000, 500),
    ]
}

fn add_reference_files() {
    let folder = testdata().join("reference");
    let old_table = fs::read_to_string(folder.join("expected.tsv")).unwrap();
    let header = old_table.lines().next().unwrap();
    let mut table = format!("{header}\n");
    for case in cases() {
        let path = folder.join(case.name).with_extension("crab");
        if path.exists() {
            let row = format!("{}.crab\t", case.name);
            let row = old_table.lines().find(|line| line.starts_with(&row));
            table.push_str(&format!("{}\n", row.expect("a row for every file")));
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
        if name.starts_with("wav-") {
            let mut decoder = Decoder::new(Cursor::new(&bytes)).unwrap();
            let output = write_wav(&mut decoder, std::io::sink()).unwrap();
            assert_eq!(output, WavOutput::Original);
        }
        checked += 1;
    }
    let files = fs::read_dir(folder).unwrap();
    let is_audio = |name: std::ffi::OsString| name.to_string_lossy().ends_with(".crab");
    let present = files.filter(|file| is_audio(file.as_ref().unwrap().file_name()));
    assert_eq!(checked, present.count());
}
