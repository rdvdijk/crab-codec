use crab_codec::{Filter, Settings, decode_frame, encode_frame};
use crab_test_signals::{Signal, all};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

fn split(signal: &Signal) -> Vec<Vec<i32>> {
    (0..signal.channels)
        .map(|channel| {
            let samples = signal.samples.iter().skip(channel);
            samples.step_by(signal.channels).copied().collect()
        })
        .collect()
}

fn for_each(signals: &[Signal], test: impl Fn(&Signal) + Sync) {
    let next = AtomicUsize::new(0);
    let workers = thread::available_parallelism().map_or(1, |count| count.get().min(8));
    thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some(signal) = signals.get(next.fetch_add(1, Ordering::Relaxed)) {
                    test(signal);
                }
            });
        }
    });
}

fn check(signal: &Signal, settings: &Settings) -> usize {
    let channels = split(signal);
    let slices: Vec<_> = channels.iter().map(Vec::as_slice).collect();
    let frame = encode_frame(&slices, signal.bits, settings);
    let decoded = decode_frame(&frame, signal.channels, signal.frames(), signal.bits);
    assert!(decoded.as_ref() == Ok(&channels), "{}", signal.name);
    frame.len()
}

#[test]
fn every_edge_case_survives() {
    for_each(&all(), |signal| {
        let raw = signal.samples.len() * signal.bits.div_ceil(8) as usize;
        for settings in [Settings::fast(), Settings::normal(), Settings::max()] {
            let size = check(signal, &settings);
            assert!(size <= raw + 1 + 3 * signal.channels, "{}", signal.name);
        }
    });
}

#[test]
fn unusual_settings_survive() {
    let signals = all();
    for (taps, rate) in [(16, 0), (16, u16::MAX), (4096, u16::MAX), (48, 1)] {
        let settings = Settings {
            filters: vec![Filter { taps, rate }; 2],
        };
        for_each(&signals, |signal| {
            if signal.bits == 24 {
                check(signal, &settings);
            }
        });
    }
    let settings = Settings {
        filters: Vec::new(),
    };
    for_each(&signals, |signal| {
        check(signal, &settings);
    });
}

#[test]
fn damaged_frames_never_panic() {
    let signal = all()
        .into_iter()
        .find(|signal| signal.name == "stereo-independent-16bit")
        .unwrap();
    let dense = |sample: i32| sample >> 3;
    let sparse = |sample: i32| (sample >> 9) * 3;
    damage(&signal, dense);
    damage(&signal, sparse);
}

fn damage(signal: &Signal, change: impl Fn(i32) -> i32) {
    let channels: Vec<Vec<_>> = split(signal)
        .into_iter()
        .map(|channel| channel.iter().take(500).map(|&s| change(s)).collect())
        .collect();
    let slices: Vec<_> = channels.iter().map(Vec::as_slice).collect();
    let frame = encode_frame(&slices, 16, &Settings::fast());
    for length in 0..frame.len().min(100) {
        let _ = decode_frame(&frame[..length], 2, 500, 16);
    }
    for at in 0..frame.len().min(300) {
        for flip in [0x01, 0x80, 0xFF] {
            let mut damaged = frame.clone();
            damaged[at] ^= flip;
            let _ = decode_frame(&damaged, 2, 500, 16);
        }
    }
}

#[test]
fn skipped_values_cost_little() {
    let mut state = 1_u32;
    let mut noise = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        state as i32 >> 21
    };
    let dense: Vec<_> = (0..100_000).map(|_| noise() + noise()).collect();
    let sparse: Vec<_> = dense.iter().map(|sample| sample * 3).collect();
    let size = |samples: &[i32]| encode_frame(&[samples], 16, &Settings::fast()).len();
    assert!(size(&sparse) < size(&dense) * 101 / 100);
}
