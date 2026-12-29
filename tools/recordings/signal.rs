//! Measures raw signed samples from standard input, for scan.py, and prints one JSON object.
//!
//! Usage: signal BITS CHANNELS

use std::env;
use std::f64::consts::TAU;
use std::io::{self, Read};

const QUIET: i32 = 1 << 10;
const SPECTRUM: usize = 2048;
const BANDS: usize = 64;
/// Moments between two pieces that are used for the spectrum.
const EVERY: usize = 1 << 17;

struct Channel {
    or: i32,
    peak: u32,
    at_limit: u64,
    zeros: u64,
    repeats: u64,
    odd: u64,
    sum: i64,
    squares: f64,
    last: i32,
    /// How often each value around zero occurs.
    quiet: Vec<u64>,
    recent: Vec<f64>,
    bands: [f64; BANDS],
    pieces: u64,
}

fn main() -> io::Result<()> {
    let args: Vec<usize> = env::args().skip(1).map(|a| a.parse().unwrap()).collect();
    let (bits, count) = (args[0], args[1]);
    let bytes = bits.div_ceil(8);
    let limit = 1_i32 << (bits - 1);
    let new = || Channel {
        or: 0,
        peak: 0,
        at_limit: 0,
        zeros: 0,
        repeats: 0,
        odd: 0,
        sum: 0,
        squares: 0.0,
        last: 0,
        quiet: vec![0; 2 * QUIET as usize + 1],
        recent: Vec::with_capacity(SPECTRUM),
        bands: [0.0; BANDS],
        pieces: 0,
    };
    let mut channels: Vec<_> = (0..count).map(|_| new()).collect();
    let (mut moments, mut equal, mut opposite) = (0_u64, 0_u64, 0_u64);
    let mut input = io::stdin().lock();
    let moment_bytes = bytes * count;
    let mut buffer = vec![0; moment_bytes << 14];
    let mut filled = 0;
    let mut moment = vec![0; count];
    loop {
        let read = input.read(&mut buffer[filled..])?;
        filled += read;
        let whole = filled / moment_bytes * moment_bytes;
        for data in buffer[..whole].chunks_exact(moment_bytes) {
            for (value, data) in moment.iter_mut().zip(data.chunks_exact(bytes)) {
                let mut word = [0; 4];
                word[4 - bytes..].copy_from_slice(data);
                *value = i32::from_le_bytes(word) >> (32 - 8 * bytes);
            }
            let in_piece = moments as usize % EVERY < SPECTRUM;
            for (channel, &value) in channels.iter_mut().zip(&moment) {
                channel.add(value, limit, in_piece);
            }
            if count > 1 {
                equal += u64::from(moment[0] == moment[1]);
                opposite += u64::from(moment[0] == -moment[1]);
            }
            moments += 1;
        }
        buffer.copy_within(whole..filled, 0);
        filled -= whole;
        if read == 0 {
            break;
        }
    }
    let channels: Vec<_> = channels.iter().map(|c| c.json(moments, limit)).collect();
    println!(
        "{{\"moments\":{moments},\"equal\":{equal},\"opposite\":{opposite},\"channels\":[{}]}}",
        channels.join(",")
    );
    Ok(())
}

impl Channel {
    fn add(&mut self, value: i32, limit: i32, in_piece: bool) {
        self.or |= value;
        self.peak = self.peak.max(value.unsigned_abs());
        self.at_limit += u64::from(value == limit - 1 || value == -limit);
        self.zeros += u64::from(value == 0);
        self.repeats += u64::from(value == self.last);
        self.odd += u64::from(value & 1 == 1);
        self.sum += i64::from(value);
        self.squares += f64::from(value) * f64::from(value);
        self.last = value;
        if value.abs() <= QUIET {
            self.quiet[(value + QUIET) as usize] += 1;
        }
        if in_piece {
            self.recent.push(f64::from(value) / f64::from(limit));
            if self.recent.len() == SPECTRUM {
                self.add_piece();
            }
        }
    }

    fn add_piece(&mut self) {
        let window = |i| 0.5 - 0.5 * (TAU * i as f64 / SPECTRUM as f64).cos();
        let recent = self.recent.iter().enumerate();
        let mut re: Vec<_> = recent.map(|(i, x)| x * window(i)).collect();
        let mut im = vec![0.0; SPECTRUM];
        transform(&mut re, &mut im);
        for k in 0..SPECTRUM / 2 {
            self.bands[k * BANDS * 2 / SPECTRUM] += re[k] * re[k] + im[k] * im[k];
        }
        self.pieces += 1;
        self.recent.clear();
    }

    fn json(&self, moments: u64, limit: i32) -> String {
        let unused = if self.or == 0 {
            0
        } else {
            self.or.trailing_zeros()
        };
        let possible = (2 * QUIET >> unused) + 1;
        let used = self.quiet.iter().filter(|&&n| n > 0).count();
        let quiet: u64 = self.quiet.iter().sum();
        let scale = 1.0 / (self.pieces.max(1) as f64 * (SPECTRUM * SPECTRUM) as f64);
        let level = |power: &f64| format!("{:.1}", 10.0 * (power * scale + 1e-20).log10());
        let bands: Vec<_> = self.bands.iter().map(level).collect();
        let rms = (self.squares / moments.max(1) as f64).sqrt() / f64::from(limit);
        format!(
            "{{\"unused_bits\":{unused},\"peak\":{:.6},\"at_limit\":{},\"zeros\":{},\"repeats\":{},\
             \"odd\":{},\"mean\":{:.3},\"rms\":{rms:.8},\"quiet_samples\":{quiet},\
             \"quiet_used\":{:.5},\"bands_db\":[{}]}}",
            f64::from(self.peak) / f64::from(limit),
            self.at_limit,
            self.zeros,
            self.repeats,
            self.odd,
            self.sum as f64 / moments.max(1) as f64,
            used as f64 / f64::from(possible),
            bands.join(",")
        )
    }
}

/// A fast Fourier transform. The length must be a power of two.
fn transform(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    let shift = usize::BITS - n.ilog2();
    for i in 0..n {
        let j = i.reverse_bits() >> shift;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut half = 1;
    while half < n {
        for k in 0..half {
            let (sin, cos) = (-TAU * k as f64 / (2 * half) as f64).sin_cos();
            for a in (k..n).step_by(2 * half) {
                let b = a + half;
                let (x, y) = (re[b] * cos - im[b] * sin, re[b] * sin + im[b] * cos);
                (re[b], im[b]) = (re[a] - x, im[a] - y);
                (re[a], im[a]) = (re[a] + x, im[a] + y);
            }
        }
        half *= 2;
    }
}
