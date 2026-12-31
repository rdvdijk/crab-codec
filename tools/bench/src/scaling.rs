//! Measures how the speed of the default preset grows with the number of threads.

use crate::Result;
use crab_codec::{AudioFormat, Decoder, Encoder, EncoderOptions, ThreadPool, WavReader};
use std::fs::File;
use std::hint::black_box;
use std::num::NonZero;
use std::path::Path;
use std::sync::Barrier;
use std::thread;
use std::time::{Duration, Instant};

const SECONDS: usize = 240;
const REPEATS: usize = 2;
const INDEPENDENT_SECONDS: usize = 12;
const INDEPENDENT_TIME: Duration = Duration::from_secs(3);

/// Compares a pool of threads with as many unrelated runs on one thread each. That is the best
/// that a pool can do, on a processor whose cores differ and slow down when more of them work.
pub fn measure(path: &Path) -> Result<()> {
    let mut reader = WavReader::new(File::open(path)?)?;
    let format = reader.format();
    let per_second = format.sample_rate as usize * usize::from(format.channels);
    let mut samples = Vec::new();
    while samples.len() < SECONDS * per_second
        && let Some(more) = reader.read()?
    {
        samples.extend(more);
    }
    samples.truncate(SECONDS * per_second);
    let audio = samples.len() as f64 / per_second as f64;
    let clip = &samples[..samples.len().min(INDEPENDENT_SECONDS * per_second)];
    let clip_audio = clip.len() as f64 / per_second as f64;

    println!("{audio:.0} seconds of audio. Speeds are multiples of real time.\n");
    println!("| Threads | Encoding | Of independent runs | Decoding | Of independent runs |");
    println!("| ---: | ---: | ---: | ---: | ---: |");
    let all = thread::available_parallelism()?.get();
    let counts = [1, 2, 4, 8, 14, 20, 32, 64].into_iter();
    for threads in counts.filter(|&count| count < all).chain([all]) {
        let pool = ThreadPool::new(NonZero::new(threads).ok_or("no threads")?)?;
        let file = encode(format, &samples, Some(pool.clone()))?;
        let mut encoding = Duration::MAX;
        let mut decoding = Duration::MAX;
        for _ in 0..REPEATS {
            let start = Instant::now();
            black_box(encode(format, &samples, Some(pool.clone()))?);
            encoding = encoding.min(start.elapsed());
            let start = Instant::now();
            decode(Decoder::with_pool(&file[..], pool.clone())?)?;
            decoding = decoding.min(start.elapsed());
        }
        let encoding = audio / encoding.as_secs_f64();
        let decoding = audio / decoding.as_secs_f64();

        let clip_file = encode(format, clip, None)?;
        let best_encoding = independent(threads, clip_audio, || {
            black_box(encode(format, clip, None)?);
            Ok(())
        })?;
        let best_decoding = independent(threads, clip_audio, || {
            decode(Decoder::new(&clip_file[..])?)
        })?;
        println!(
            "| {threads} | {encoding:.0}× | {:.0}% | {decoding:.0}× | {:.0}% |",
            100.0 * encoding / best_encoding,
            100.0 * decoding / best_decoding,
        );
    }
    Ok(())
}

fn encode(format: AudioFormat, samples: &[i32], pool: Option<ThreadPool>) -> Result<Vec<u8>> {
    let mut options = EncoderOptions::default();
    options.pool = pool;
    let mut encoder = Encoder::with_options(Vec::new(), format, options)?;
    encoder.write(samples)?;
    Ok(encoder.finish()?)
}

fn decode(mut decoder: Decoder<&[u8]>) -> Result<()> {
    while let Some(block) = decoder.read()? {
        black_box(block);
    }
    Ok(())
}

/// The total speed of threads that each repeat `work`, which handles `audio` seconds.
fn independent(threads: usize, audio: f64, work: impl Fn() -> Result<()> + Sync) -> Result<f64> {
    let barrier = Barrier::new(threads);
    let run = || -> Result<f64> {
        barrier.wait();
        let start = Instant::now();
        let mut done = 0.0;
        while start.elapsed() < INDEPENDENT_TIME {
            work()?;
            done += audio;
        }
        Ok(done / start.elapsed().as_secs_f64())
    };
    thread::scope(|scope| {
        let runs: Vec<_> = (0..threads).map(|_| scope.spawn(run)).collect();
        runs.into_iter().map(|run| run.join().unwrap()).sum()
    })
}
