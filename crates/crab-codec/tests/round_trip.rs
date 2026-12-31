//! Everything that is encoded has to come back exactly.

mod common;

use common::{Decoded, Random, START, decode, encode, for_each};
use crab_codec::{
    Adaptive, AudioFormat, ChannelChange, Decoder, Encoder, EncoderOptions, Error, Filter,
    FrameCoding, MetadataBlock, Settings, Solver, ThreadPool,
};
use crab_test_signals::{Signal, all};
use std::cell::Cell;
use std::io::{Cursor, Read};
use std::num::NonZero;

fn format(signal: &Signal) -> AudioFormat {
    AudioFormat::new(signal.sample_rate, signal.channels as u8, signal.bits as u8)
}

fn options(settings: Settings) -> EncoderOptions {
    let mut options = EncoderOptions::default();
    options.settings = settings;
    options
}

fn check(signal: &Signal, settings: &Settings) -> usize {
    let file = encode(format(signal), options(settings.clone()), &signal.samples);
    assert!(decode(&file) == signal.samples, "{}", signal.name);
    file.len()
}

#[test]
fn every_edge_case_survives() {
    const FILE_OVERHEAD: usize = START + 17 + 84;
    for_each(&all(), |signal| {
        let raw = signal.samples.len() * signal.bits.div_ceil(8) as usize;
        for settings in [Settings::fast(), Settings::normal(), Settings::max()] {
            let size = check(signal, &settings);
            let frames = signal.frames().div_ceil(1 << 14);
            let per_frame = 32 + 1 + 3 * signal.channels;
            assert!(
                size <= FILE_OVERHEAD + raw + frames * per_frame,
                "{}",
                signal.name
            );
        }
    });
}

#[test]
fn files_start_with_a_readable_line() {
    let samples = Random::new(5).audio(12, 2, 44_100);
    let encoder = |output| {
        let mut options = options(Settings::fast());
        options.total_samples = Some(44_100);
        let format = AudioFormat::new(44_100, 2, 16);
        let mut encoder = Encoder::with_options(output, format, options).unwrap();
        encoder.write(&samples).unwrap();
        encoder
    };
    let line = |file: &[u8]| {
        let end = file.iter().position(|&byte| byte == b'\n').unwrap();
        str::from_utf8(&file[..end]).unwrap().trim_end().to_owned()
    };
    let streamed = encoder(Cursor::new(Vec::new())).finish().unwrap();
    let streamed = streamed.into_inner();
    let short = line(&streamed);
    assert!(short.starts_with("CRAB "), "{short}");
    let known = " | fast | 44100 Hz, 16 bits, 2 channels | 0m01s, 44100 samples";
    assert!(short.ends_with(known), "{short}");

    // The file starts later in this output.
    let mut output = Cursor::new(b"before".to_vec());
    output.set_position(6);
    let output = encoder(output).finish_with_summary().unwrap();
    assert_eq!(output.position(), 6 + streamed.len() as u64);
    let output = output.into_inner();
    let file = output.strip_prefix(b"before").unwrap();
    assert!(file[128..] == streamed[128..]);
    assert!(decode(file) == samples);
    let long = line(file);
    let rest = long.strip_prefix(&short).unwrap();
    assert!(rest.contains("%, "), "{long}");
}

#[test]
fn unusual_settings_survive() {
    let signals = all();
    let solver = |(samples, block, memory)| Solver::new(samples, block, memory);
    for (taps, rate) in [(16, 0), (16, u16::MAX), (2048, u16::MAX), (48, 1)] {
        let filter = |other_taps| Filter::new(taps, other_taps, rate);
        let settings = Settings::Adaptive(Adaptive::new(
            vec![solver((16, 128, 3))],
            if taps == 2048 {
                vec![filter(2048)]
            } else {
                vec![filter(0), filter(taps)]
            },
        ));
        for_each(&signals, |signal| {
            if signal.bits == 24 {
                check(signal, &settings);
            }
        });
    }
    let solvers = [
        vec![(8, 16, 1)],
        vec![(32, 128, 7), (32, 16, 10), (8, 64, 8), (8, 64, 8)],
    ];
    for solvers in solvers {
        let settings = Settings::Adaptive(Adaptive::new(
            solvers.into_iter().map(solver).collect(),
            Vec::new(),
        ));
        for_each(&signals, |signal| {
            check(signal, &settings);
        });
    }
}

#[test]
fn random_audio_survives() {
    let seeds: Vec<u64> = (0..1_500).collect();
    for_each(&seeds, |&seed| {
        let mut random = Random::new(seed);
        let bits = 8 + random.below(17) as u8;
        let channels = 1 + random.below(8) as u8;
        let rate = random.pick(&[1, 8_000, 44_100, 48_000, 192_000, 768_000]);
        let frames = random.pick(&[0, 1, 2, 17, 100, 5_000, 20_000]);
        let frames = frames + random.below(3);
        let samples = random.audio(bits.into(), channels.into(), frames);

        let mut format = AudioFormat::new(rate, channels, bits);
        format.channel_mask = random.below(1 << 18) as u32;
        let mut options = options(random.pick(&[
            Settings::fast as fn() -> Settings,
            Settings::normal,
            Settings::max,
        ])());
        let frame_length = random.pick(&[1, 7, 16, 17, 64, 1_000, 4_096]);
        if frames / frame_length < 500 && random.below(4) > 0 {
            options.frame_length = Some(frame_length as u32);
        }

        let pool = ThreadPool::new(NonZero::new(1 + random.below(9)).unwrap()).unwrap();
        if random.below(2) == 0 {
            options.pool = Some(pool.clone());
        }
        let mut encoder = Encoder::with_options(Vec::new(), format, options).unwrap();
        let mut rest = &samples[..];
        while !rest.is_empty() {
            let count = 1 + random.below(rest.len().min(9_000));
            encoder.write(&rest[..count]).unwrap();
            rest = &rest[count..];
        }
        let file = encoder.finish().unwrap();

        let input = Cursor::new(&file);
        let mut decoder = match random.below(2) {
            0 => Decoder::new(input).unwrap(),
            _ => Decoder::with_pool(input, pool).unwrap(),
        };
        assert_eq!(decoder.format(), format, "seed {seed}");
        assert!(
            Decoded::read(&mut decoder).samples() == samples,
            "seed {seed}"
        );
        assert_eq!(decoder.total_samples().unwrap(), frames as u64);
        for _ in 0..5 {
            let start = random.below(frames + 1);
            decoder.seek(start as u64).unwrap();
            let mut expected = &samples[start * usize::from(channels)..];
            for _ in 0..3 {
                let Some(block) = decoder.read().unwrap() else {
                    break;
                };
                let done = samples.len() - expected.len();
                assert_eq!(block.position, (done / usize::from(channels)) as u64);
                assert!(expected.starts_with(&block.samples), "seed {seed}");
                expected = &expected[block.samples.len()..];
            }
        }
        let start = random.below(frames + 1);
        decoder.seek(start as u64).unwrap();
        let rest = Decoded::read(&mut decoder).samples();
        assert!(rest == samples[start * usize::from(channels)..]);
    });
}

#[test]
fn files_do_not_depend_on_the_number_of_threads() {
    let samples = Random::new(3).audio(16, 2, 400_000);
    let format = AudioFormat::new(44_100, 2, 16);
    let mut options = options(Settings::fast());
    options.frame_length = Some(4_096);
    let expected = encode(format, options.clone(), &samples);
    for threads in [1, 2, 3, 8, 33] {
        let pool = ThreadPool::new(NonZero::new(threads).unwrap()).unwrap();
        options.pool = Some(pool.clone());
        let file = encode(format, options.clone(), &samples);
        assert!(file == expected, "{threads} threads");
        let mut decoder = Decoder::with_pool(&file[..], pool).unwrap();
        assert!(Decoded::read(&mut decoder).samples() == samples);
    }
}

#[test]
fn reading_ahead_is_limited() {
    struct Counted<'a>(&'a [u8], &'a Cell<usize>);
    impl Read for Counted<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let count = self.0.read(buffer)?;
            self.1.set(self.1.get() + count);
            Ok(count)
        }
    }
    let samples = Random::new(4).audio(16, 1, 100_000);
    let mut options = EncoderOptions::default();
    options.frame_length = Some(1_000);
    let file = encode(AudioFormat::new(44_100, 1, 16), options, &samples);
    let read = Cell::new(0);
    let pool = ThreadPool::new(NonZero::new(2).unwrap()).unwrap();
    let mut decoder = Decoder::with_pool(Counted(&file, &read), pool).unwrap();
    decoder.read().unwrap();
    // Four frames of at most 2 bytes per sample, and some headers.
    assert!(read.get() < 9_000, "{}", read.get());
}

#[test]
fn skipped_values_cost_little() {
    let mut random = Random::new(1);
    let mut noise = || random.below(2_048) as i32 - 1_024;
    let dense: Vec<_> = (0..100_000).map(|_| noise() + noise()).collect();
    let sparse: Vec<_> = dense.iter().map(|sample| sample * 3).collect();
    let size = |samples: &[i32]| {
        let format = AudioFormat::new(44_100, 1, 16);
        encode(format, options(Settings::fast()), samples).len()
    };
    let (sparse, dense) = (size(&sparse), size(&dense));
    assert!(sparse < dense * 102 / 100, "{sparse} and {dense}");
}

#[test]
fn total_samples_does_not_change_the_position() {
    let samples = Random::new(2).audio(16, 2, 1_000);
    let mut options = EncoderOptions::default();
    options.frame_length = Some(100);
    let file = encode(AudioFormat::new(44_100, 2, 16), options, &samples);
    let mut decoder = Decoder::new(Cursor::new(file)).unwrap();
    let mut decoded = Vec::new();
    while let Some(block) = decoder.read().unwrap() {
        decoded.extend(block.samples);
        assert_eq!(decoder.total_samples().unwrap(), 1_000);
    }
    assert_eq!(decoded, samples);
}

#[test]
fn metadata_survives() {
    let block = |kind, data: &[u8]| MetadataBlock {
        kind,
        data: data.to_vec(),
    };
    let mut options = EncoderOptions::default();
    options.metadata = vec![block(1, b"title"), block(255, b""), block(1, &[7; 100_000])];
    let file = encode(AudioFormat::new(44_100, 1, 16), options.clone(), &[1, 2, 3]);
    let decoder = Decoder::new(&file[..]).unwrap();
    assert_eq!(decoder.metadata(), options.metadata);
    assert!(decoder.metadata_is_intact());
    assert_eq!(decode(&file), [1, 2, 3]);
}

#[test]
fn invalid_input_is_refused() {
    let refuses = |rate, channels, bits| {
        let format = AudioFormat::new(rate, channels, bits);
        matches!(
            Encoder::new(Vec::new(), format),
            Err(Error::UnsupportedAudio(_))
        )
    };
    assert!(refuses(0, 2, 16));
    assert!(refuses(768_001, 2, 16));
    assert!(refuses(44_100, 0, 16));
    assert!(refuses(44_100, 9, 16));
    assert!(refuses(44_100, 2, 7));
    assert!(refuses(44_100, 2, 32));

    let format = AudioFormat::new(44_100, 2, 16);
    let mut encoder = Encoder::new(Vec::new(), format).unwrap();
    assert!(matches!(
        encoder.write(&[0, 32_768]),
        Err(Error::InvalidInput(_))
    ));
    encoder.write(&[1, 2, 3]).unwrap();
    assert!(matches!(encoder.finish(), Err(Error::InvalidInput(_))));
}

#[test]
fn frames_are_described() {
    let mut random = Random::new(8);
    let noise: Vec<_> = (0..1_000)
        .map(|_| random.below(1 << 12) as i32 - (1 << 11))
        .collect();
    let stereo = |change: &dyn Fn(i32) -> [i32; 2]| noise.iter().flat_map(|&s| change(s)).collect();
    let parts: [Vec<i32>; 5] = [
        stereo(&|s| [s, s / 3]),
        vec![0; 2_000],
        stereo(&|s| [s * 16, s * 16]),
        stereo(&|s| [s / 64 * 1_000 + 1, s]),
        (0..2_000)
            .map(|_| random.below(1 << 16) as i32 - (1 << 15))
            .collect(),
    ];
    let samples = parts.concat();
    for settings in [Settings::fast(), Settings::normal()] {
        let mut options = EncoderOptions::default();
        options.settings = settings.clone();
        options.frame_length = Some(1_000);
        let file = encode(AudioFormat::new(44_100, 2, 16), options, &samples);
        let mut decoder = Decoder::new(Cursor::new(&file)).unwrap();
        let mut decoded = decoder.read().unwrap().unwrap().samples;
        let frames = decoder.frames().unwrap();
        // Reading continues where it was.
        decoded.extend(Decoded::read(&mut decoder).samples());
        assert!(decoded == samples);

        let positions: Vec<_> = frames.iter().map(|f| (f.position, f.samples)).collect();
        assert_eq!(positions, [0, 1, 2, 3, 4].map(|i| (i * 1_000, 1_000)));
        let predicted = FrameCoding::Predicted(settings);
        assert_eq!(frames[0].coding, predicted);
        assert_eq!(frames[0].changes, [ChannelChange::None; 2]);
        assert_eq!(frames[1].coding, FrameCoding::Constant);
        assert_eq!(frames[2].unused_bits, 4);
        assert_eq!(
            frames[2].changes,
            [ChannelChange::None, ChannelChange::Copied]
        );
        assert_eq!(frames[3].coding, predicted);
        assert_ne!(frames[3].changes[0], ChannelChange::None);
        assert_eq!(frames[4].coding, FrameCoding::Verbatim);
        assert_eq!(frames[4].changes, []);

        let start = file.len() - 80 - 4 * 5;
        let all: u32 = frames.iter().map(|f| f.bytes).sum();
        assert!(all as usize <= start - START);

        let mut damaged = file.clone();
        let third = START + 17 + (frames[0].bytes + frames[1].bytes) as usize + 100;
        damaged[third] ^= 1;
        let left = Decoder::new(Cursor::new(damaged))
            .unwrap()
            .frames()
            .unwrap();
        assert_eq!(left, [&frames[..2], &frames[3..]].concat());
    }
}
