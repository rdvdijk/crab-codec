//! The commands `encode`, `decode` and `test`.

use crate::files::{self, InputFile, Job, OutputFile, is_pipe};
use crate::input::{AudioReader, moment_bytes, sample_bytes, to_raw};
use crate::progress::{self, FileProgress, size};
use crate::{DecodeArgs, EncodeArgs, Result, TestArgs};
use crab_codec::{
    Decoder, Encoder, EncoderOptions, Error, MetadataBlock, ThreadPool, salvage_wav, write_wav,
};
use std::cell::Cell;
use std::fs::File;
use std::io::{self, Read, Seek, Write};

pub const CRAB: &[&str] = &["crab"];
const AUDIO: &[&str] = &["wav", "wave", "flac"];
/// The part of the time that encoding takes if the result is checked.
const ENCODING_PART: f64 = 0.55;

pub fn encode(args: &EncodeArgs) -> Result<bool> {
    let plan = files::plan(&args.inputs, &args.output, AUDIO, "crab");
    let pool = args.inputs.pool();
    let went_well = progress::run(&plan, &args.inputs, "encoded", |job, progress| {
        encode_file(job, args, pool.clone(), progress)
    });
    Ok(went_well)
}

fn encode_file(
    job: &Job,
    args: &EncodeArgs,
    pool: Option<ThreadPool>,
    progress: &FileProgress,
) -> Result<()> {
    let mut input = InputFile::open(&job.input)?;
    let mut reader = AudioReader::open(&mut input, args.raw_format)?;
    let format = reader.format();
    let mut options = EncoderOptions::default();
    options.settings = args.preset.settings();
    options.metadata = reader.metadata(!args.discard_wav_data)?;
    if args.padding > 0 {
        let padding = MetadataBlock::padding(args.padding as usize);
        options.metadata.push(padding);
    }
    options.pool.clone_from(&pool);

    let mut output = OutputFile::create(&job.output, args.output.force)?;
    let verify = !args.no_verify && !is_pipe(&job.output);
    let part = if verify { ENCODING_PART } else { 1.0 };
    let total_values = reader.total_samples().unwrap_or(0) * u64::from(format.channels);
    let mut values = 0;
    let written = Cell::new(0);
    let counting = Counting(&mut output, &written, |_| ());
    let mut encoder = Encoder::with_options(counting, format, options)?;
    while let Some(samples) = reader.read()? {
        encoder.write(&samples)?;
        values += samples.len() as u64;
        progress.set(part * values as f64 / total_values.max(1) as f64);
    }
    encoder.finish()?;

    if let AudioReader::Flac(flac) = &reader
        && flac.skipped_blocks() > 0
    {
        progress.reporter().note(&format!(
            "{}: left out data of other programs ({} blocks)",
            job.input.display(),
            flac.skipped_blocks()
        ));
    }
    drop(reader);
    if verify && let OutputFile::File { file, .. } = &mut output {
        file.rewind()?;
        let mut decoder = open(file, pool)?;
        check(&mut decoder, |done| {
            progress.set(part + (1.0 - part) * done);
        })
        .map_err(|error| format!("the result is wrong, which is a bug in CRAB: {error}"))?;
    }
    output.finish((!is_pipe(&job.input)).then_some(&input.file))?;

    let audio_bytes = values * sample_bytes(format);
    progress.reporter().note(&format!(
        "{} -> {}: {}, {:.1}% of the audio",
        job.input.display(),
        job.output.display(),
        size(written.get()),
        100.0 * written.get() as f64 / audio_bytes.max(1) as f64
    ));
    Ok(())
}

pub fn decode(args: &DecodeArgs) -> Result<bool> {
    let extension = if args.raw { "raw" } else { "wav" };
    let plan = files::plan(&args.inputs, &args.output, CRAB, extension);
    let pool = args.inputs.pool();
    let went_well = progress::run(&plan, &args.inputs, "decoded", |job, progress| {
        decode_file(job, args, pool.clone(), progress)
    });
    Ok(went_well)
}

fn decode_file(
    job: &Job,
    args: &DecodeArgs,
    pool: Option<ThreadPool>,
    progress: &FileProgress,
) -> Result<()> {
    let input = InputFile::open(&job.input)?;
    let mut problems = Vec::new();
    if args.salvage {
        problems = find_problems(&input.file, pool.clone(), |done| progress.set(done / 2.0))?;
        (&input.file).rewind()?;
    }
    let is_damaged = !problems.is_empty();
    let mut decoder = if is_damaged {
        open_or_recover(&input.file, pool)?.0
    } else {
        open(&input.file, pool)?
    };
    let total = audio_bytes(&mut decoder)?;
    let done = |written: u64| progress.set(written as f64 / total.max(1) as f64);
    let written = Cell::new(0);
    let mut output = OutputFile::create(&job.output, args.output.force)?;
    let mut counting = Counting(&mut output, &written, done);
    if is_damaged {
        // The same problems again.
        salvage_wav(&mut decoder, &mut counting, |_| ())?;
    } else if args.raw {
        let format = decoder.format();
        while let Some(block) = decoder.read()? {
            counting.write_all(&to_raw(&block.samples, format))?;
        }
    } else {
        let result = write_wav(&mut decoder, &mut counting);
        result.map_err(|error| match error {
            Error::Io(_) => error.to_string(),
            _ => format!("{error}. Use --salvage to decode what is intact"),
        })?;
    }
    output.finish((!is_pipe(&job.input)).then_some(&input.file))?;

    let shown = job.output.display();
    if is_damaged {
        return Err(format!(
            "damaged, but the intact audio is now in {shown}: {}",
            join(&problems)
        )
        .into());
    }
    let input = job.input.display();
    let size = size(written.get());
    progress
        .reporter()
        .note(&format!("{input} -> {shown}: {size}"));
    Ok(())
}

pub fn test(args: &TestArgs) -> Result<bool> {
    let plan = files::find_inputs(&args.inputs, CRAB);
    let pool = args.inputs.pool();
    let went_well = progress::run(&plan, &args.inputs, "intact", |job, progress| {
        let input = InputFile::open(&job.input)?;
        let problems = find_problems(&input.file, pool.clone(), |done| progress.set(done))?;
        if !problems.is_empty() {
            return Err(join(&problems).into());
        }
        progress
            .reporter()
            .note(&format!("{}: ok", job.input.display()));
        Ok(())
    });
    Ok(went_well)
}

fn join(problems: &[Error]) -> String {
    const SHOWN: usize = 10;
    let mut lines: Vec<_> = problems.iter().take(SHOWN).map(Error::to_string).collect();
    if problems.len() > SHOWN {
        lines.push(format!("{} more problems", problems.len() - SHOWN));
    }
    lines.join("; ")
}

pub fn open(file: &File, pool: Option<ThreadPool>) -> std::result::Result<Decoder<&File>, Error> {
    match pool {
        Some(pool) => Decoder::with_pool(file, pool),
        None => Decoder::new(file),
    }
}

/// Uses the copy of the file header if necessary, and also returns the problem in that case.
fn open_or_recover(
    mut file: &File,
    pool: Option<ThreadPool>,
) -> std::result::Result<(Decoder<&File>, Option<Error>), Error> {
    let error = match open(file, pool.clone()) {
        Ok(decoder) => return Ok((decoder, None)),
        Err(error) => error,
    };
    if matches!(error, Error::Io(_)) {
        return Err(error);
    }
    file.rewind()?;
    let recovered = match pool {
        Some(pool) => Decoder::recover_with_pool(file, pool),
        None => Decoder::recover(file),
    };
    match recovered {
        Ok(decoder) => Ok((decoder, Some(Error::DamagedHeader))),
        Err(_) => Err(error),
    }
}

/// Everything that is wrong with a file. Fails if nothing in it can be read.
fn find_problems(
    file: &File,
    pool: Option<ThreadPool>,
    done: impl Fn(f64),
) -> std::result::Result<Vec<Error>, Error> {
    let (mut decoder, problem) = open_or_recover(file, pool)?;
    let mut problems = Vec::from_iter(problem);
    if problems.is_empty() {
        match check(&mut decoder, &done) {
            Ok(()) => return Ok(problems),
            Err(error @ Error::Io(_)) => return Err(error),
            // The audio may be intact, and other parts of it may be damaged as well.
            Err(error @ (Error::DamagedMetadata | Error::OriginalMismatch)) => problems.push(error),
            Err(_) => {}
        }
    } else if !decoder.metadata_is_intact() {
        problems.push(Error::DamagedMetadata);
    }
    decoder.seek(0)?;
    loop {
        match decoder.read() {
            Ok(Some(_)) => {}
            Ok(None) => return Ok(problems),
            Err(error @ Error::Io(_)) => return Err(error),
            Err(error) => problems.push(error),
        }
    }
}

/// Decodes everything, and compares it with the hashes in the file.
fn check<R: Read + Seek>(
    decoder: &mut Decoder<R>,
    done: impl Fn(f64),
) -> std::result::Result<(), Error> {
    if !decoder.metadata_is_intact() {
        return Err(Error::DamagedMetadata);
    }
    let total = audio_bytes(decoder)?.max(1) as f64;
    if decoder
        .metadata_block(MetadataBlock::ORIGINAL_FILE)
        .is_some()
    {
        let written = Cell::new(0);
        let sink = Counting(io::sink(), &written, |bytes| done(bytes as f64 / total));
        write_wav(decoder, sink)?;
        return Ok(());
    }
    let sample_bytes = sample_bytes(decoder.format());
    let mut bytes = 0;
    while let Some(block) = decoder.read()? {
        bytes += block.samples.len() as u64 * sample_bytes;
        done(bytes as f64 / total);
    }
    Ok(())
}

pub fn audio_bytes<R: Read + Seek>(decoder: &mut Decoder<R>) -> std::result::Result<u64, Error> {
    let moment_bytes = moment_bytes(decoder.format());
    Ok(decoder.total_samples()?.saturating_mul(moment_bytes))
}

/// Counts the bytes that are written, and reports the total each time.
struct Counting<'a, W, F>(W, &'a Cell<u64>, F);

impl<W: Write, F: Fn(u64)> Write for Counting<'_, W, F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.0.write(bytes)?;
        self.1.set(self.1.get() + written as u64);
        self.2(self.1.get());
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
