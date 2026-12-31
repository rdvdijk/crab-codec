//! Input and output that fails once must not lead to wrong files or to reports of damage.

mod common;

use common::{Random, decode, encode};
use crab_codec::{AudioFormat, Decoder, Encoder, EncoderOptions, Error, Settings, ThreadPool};
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::num::NonZero;

fn format() -> AudioFormat {
    AudioFormat::new(44_100, 2, 16)
}

/// Fails at one call, and works before and after it.
struct FailsOnce<T> {
    inner: T,
    calls_before: Option<usize>,
}

impl<T> FailsOnce<T> {
    fn new(inner: T, calls_before: usize) -> Self {
        Self {
            inner,
            calls_before: Some(calls_before),
        }
    }

    fn call(&mut self) -> io::Result<()> {
        let left = self.calls_before;
        self.calls_before = left.and_then(|left| left.checked_sub(1));
        match left {
            Some(0) => Err(io::ErrorKind::StorageFull.into()),
            _ => Ok(()),
        }
    }

    fn has_failed(&self) -> bool {
        self.calls_before.is_none()
    }
}

impl<T: Read> Read for FailsOnce<T> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.call()?;
        self.inner.read(bytes)
    }
}

impl<T: Write> Write for FailsOnce<T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.call()?;
        self.inner.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.call()?;
        self.inner.flush()
    }
}

impl<T: Seek> Seek for FailsOnce<T> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.call()?;
        self.inner.seek(to)
    }
}

fn options(pool: Option<&ThreadPool>) -> EncoderOptions {
    let mut options = EncoderOptions::default();
    options.settings = Settings::fast();
    options.frame_length = Some(100);
    options.pool = pool.cloned();
    options
}

fn pool() -> ThreadPool {
    ThreadPool::new(NonZero::new(2).unwrap()).unwrap()
}

#[test]
fn a_file_with_a_failed_write_is_never_completed() {
    let samples = Random::new(3).audio(12, 2, 1_050);
    let pool = pool();
    for pool in [None, Some(&pool)] {
        let mut completed = false;
        for calls in 0.. {
            let mut output = FailsOnce::new(Cursor::new(Vec::new()), calls);
            let Ok(mut encoder) = Encoder::with_options(&mut output, format(), options(pool))
            else {
                continue;
            };
            let mut failed = false;
            for piece in samples.chunks(130) {
                let result = encoder.write(piece);
                assert!(result.is_err() || !failed, "a later write succeeds");
                failed |= result.is_err();
            }
            let result = encoder.finish_with_summary().map(|_| ());
            assert_eq!(result.is_err(), output.has_failed(), "call {calls}");
            if result.is_ok() {
                assert!(decode(output.inner.get_ref()) == samples);
                completed = true;
                break;
            }
        }
        assert!(completed);
    }
}

#[test]
fn a_refused_sample_does_not_end_the_file() {
    let mut encoder = Encoder::with_options(Vec::new(), format(), options(None)).unwrap();
    encoder.write(&[1, 2]).unwrap();
    assert!(matches!(
        encoder.write(&[3, 40_000]),
        Err(Error::InvalidInput(_))
    ));
    encoder.write(&[3, 4]).unwrap();
    assert_eq!(decode(&encoder.finish().unwrap()), [1, 2, 3, 4]);
}

#[test]
fn damage_without_a_length_can_be_shown() {
    let error = Error::DamagedAudio { start: 0, end: 0 };
    assert!(error.to_string().contains("damaged"));
}

/// Calls again after a failure of the input. Any other error is wrong here.
fn retry<T>(mut call: impl FnMut() -> Result<T, Error>) -> T {
    match call() {
        Ok(result) => result,
        Err(Error::Io(_)) => call().unwrap(),
        Err(error) => panic!("{error}"),
    }
}

#[test]
fn a_failed_read_is_not_reported_as_damage() {
    let samples = Random::new(4).audio(12, 2, 1_050);
    let intact = encode(format(), options(None), &samples);
    // Without the last bytes, the decoder has to read the whole file to find the length.
    let without_end = &intact[..intact.len() - 1];
    let pool = pool();
    for file in [&intact[..], without_end] {
        for pool in [None, Some(&pool)] {
            let mut completed = false;
            for calls in 0..10_000 {
                let mut input = FailsOnce::new(Cursor::new(file), calls);
                let decoder = match pool {
                    Some(pool) => Decoder::with_pool(&mut input, pool.clone()),
                    None => Decoder::new(&mut input),
                };
                let Ok(mut decoder) = decoder else {
                    continue;
                };
                let mut decoded = retry(|| decoder.read()).unwrap().samples;
                assert_eq!(retry(|| decoder.total_samples()), 1_050);
                decoded.extend(retry(|| decoder.read()).unwrap().samples);
                assert!(retry(|| decoder.audio_hash()).is_some());
                assert!(decoded == samples[..400]);

                retry(|| decoder.seek(530));
                let block = retry(|| decoder.read()).unwrap();
                assert_eq!(block.position, 530);
                assert!(samples[2 * 530..].starts_with(&block.samples));
                drop(decoder);
                if !input.has_failed() {
                    completed = true;
                    break;
                }
            }
            assert!(completed);
        }
    }
}

#[test]
fn reading_stops_until_the_position_is_restored() {
    let samples = Random::new(5).audio(12, 2, 1_050);
    let file = encode(format(), options(None), &samples);
    for calls in 0..10_000 {
        let mut input = FailsOnce::new(Cursor::new(&file), calls);
        let Ok(mut decoder) = Decoder::new(&mut input) else {
            continue;
        };
        // Reads without another try of the call that failed.
        let failed = decoder.total_samples().is_err();
        match decoder.read() {
            Ok(block) => assert_eq!(block.unwrap().position, 0),
            Err(error) => assert!(matches!(error, Error::Io(_)), "{error}"),
        }
        drop(decoder);
        if !failed && !input.has_failed() {
            return;
        }
    }
    panic!("the input always fails");
}

#[cfg(feature = "flac")]
#[test]
fn an_interrupted_flac_file_is_read_completely() {
    /// Every other call is interrupted, after which a program should just try again.
    struct Interrupted<T>(T, bool);

    impl<T: Read> Read for Interrupted<T> {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            self.1 = !self.1;
            if self.1 {
                return Err(io::ErrorKind::Interrupted.into());
            }
            self.0.read(bytes)
        }
    }

    let path = crab_test_signals::files::testdata().join("audio/rock-16bit.flac");
    let expected = common::read_flac(&path).1;
    let input = Interrupted(std::fs::File::open(path).unwrap(), false);
    let mut reader = crab_codec::FlacReader::new(input).unwrap();
    let mut samples = Vec::new();
    while let Some(piece) = reader.read().unwrap() {
        samples.extend(piece);
    }
    assert!(samples == expected);
}
