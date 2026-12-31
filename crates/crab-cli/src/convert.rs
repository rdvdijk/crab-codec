//! The commands `encode`, `decode` and `test`.

use crate::files::{self, InputFile, Job, OutputFile};
use crate::input::{AudioReader, moment_bytes, sample_bytes, to_raw};
use crate::progress::{self, FileProgress, size};
use crate::{DecodeArgs, EncodeArgs, Result, TestArgs};
use crab_codec::{
    Decoder, Encoder, EncoderOptions, Error, MetadataBlock, Tags, ThreadPool, WavOutput,
    salvage_wav, write_wav,
};
use std::cell::Cell;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};

pub const CRAB: &[&str] = &["crab"];
const AUDIO: &[&str] = &["wav", "wave", "flac"];
const RAW_AUDIO: &[&str] = &["raw"];

pub fn encode(args: &EncodeArgs) -> Result<bool> {
    let extensions = if args.raw_format.is_some() {
        RAW_AUDIO
    } else {
        AUDIO
    };
    let plan = files::plan(&args.inputs, &args.output, extensions, "crab");
    let pool = args.inputs.pool()?;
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
    options.total_samples = reader.total_samples();

    let mut output = OutputFile::create(&job.output, args.output.force)?;
    let is_stream = matches!(output, OutputFile::Stream(_));
    let verify = !args.no_verify && !is_stream;
    let part = if verify {
        args.preset.encoding_part()
    } else {
        1.0
    };
    progress.stage("encoding");
    let total_values = reader.total_samples().unwrap_or(0) * u64::from(format.channels);
    let mut values = 0;
    let written = Cell::new(0);
    let counting = Counting::new(&mut output, &written, |_| ());
    let mut encoder = Encoder::with_options(counting, format, options)?;
    while let Some(samples) = reader.read()? {
        encoder.write(&samples)?;
        values += samples.len() as u64;
        if let Some(compression) = encoder.compression() {
            progress.compression(compression, values * sample_bytes(format));
        }
        progress.set(part * values as f64 / total_values.max(1) as f64);
    }
    if is_stream {
        encoder.finish()?;
    } else {
        encoder.finish_with_summary()?;
    }

    if let AudioReader::Flac(flac) = &reader
        && flac.skipped_blocks() > 0
    {
        progress.reporter().note(&format!(
            "{}: left out data of other programs ({} blocks)",
            job.shown_input.display(),
            flac.skipped_blocks()
        ));
    }
    drop(reader);
    let audio_bytes = values * sample_bytes(format);
    let compression = written.get() as f64 / audio_bytes.max(1) as f64;
    progress.compression(compression, audio_bytes);
    if verify && let OutputFile::File { file, .. } = &mut output {
        progress.stage("checking");
        file.rewind()?;
        let mut decoder = open(file, pool)?;
        check(&mut decoder, |done| {
            progress.set(part + (1.0 - part) * done);
        })
        .map_err(|error| format!("the result is wrong, which is a bug in CRAB: {error}"))?;
    }
    output.finish(Some(&input))?;

    progress.reporter().note(&format!(
        "{} -> {}: {}, {:.1}%",
        job.shown_input.display(),
        job.shown_output.display(),
        size(written.get()),
        100.0 * compression
    ));
    Ok(())
}

pub fn decode(args: &DecodeArgs) -> Result<bool> {
    let extension = if args.raw { "raw" } else { "wav" };
    let plan = files::plan(&args.inputs, &args.output, CRAB, extension);
    let pool = args.inputs.pool()?;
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
    let mut damaged = None;
    let mut checked = 0.0;
    if args.salvage {
        progress.stage("checking");
        checked = 0.5;
        damaged = find_damage(&input.file, pool.clone(), |done| {
            progress.set(done * checked);
        })?;
        (&input.file).rewind()?;
    }
    if let Some(damaged) = damaged {
        let (result, problems) = salvage(job, args, damaged, &input, progress)?;
        let saved = match result {
            WavOutput::Original => "the original WAV file",
            WavOutput::New => "the intact audio",
        };
        // An error, because something can be missing.
        return Err(format!(
            "damaged, but {saved} is now in {}: {}",
            job.output,
            join(&problems)
        )
        .into());
    }
    progress.stage("decoding");
    let mut decoder = open(&input.file, pool)?;
    let bytes = audio_bytes(&mut decoder)?;
    let total = bytes.max(1) as f64;
    progress.compression(input.file.metadata()?.len() as f64 / total, bytes);
    let done = |written| progress.set(checked + (1.0 - checked) * written as f64 / total);
    let written = Cell::new(0);
    let mut output = OutputFile::create(&job.output, args.output.force)?;
    let mut counting = Counting::new(&mut output, &written, done);
    let mut is_original = false;
    if args.raw {
        // With damaged metadata, reading on from there can miss the start of the audio.
        decoder.seek(0)?;
        let format = decoder.format();
        while let Some(block) = decoder.read()? {
            counting.write_all(&to_raw(&block.samples, format))?;
        }
    } else {
        let result = write_wav(&mut decoder, &mut counting);
        let result = result.map_err(|error| match error {
            Error::Io(_) => error.to_string(),
            _ => format!("{error}. Use --salvage to decode what is intact"),
        })?;
        is_original = result == WavOutput::Original;
    }
    output.finish(Some(&input))?;

    let shown = job.shown_output.display();
    let input = job.shown_input.display();
    let size = size(written.get());
    let left_out = if is_original { "" } else { left_out(&decoder) };
    progress
        .reporter()
        .note(&format!("{input} -> {shown}: {size}{left_out}"));
    if !decoder.metadata_is_intact() {
        progress.reporter().problem(&format!(
            "crab: {input}: some of the metadata is damaged, but the output is right"
        ));
    }
    Ok(())
}

/// What the output cannot hold, for the message about it.
fn left_out<R: Read>(decoder: &Decoder<R>) -> &'static str {
    let has_tags = decoder
        .metadata_block(MetadataBlock::TAGS)
        .and_then(|block| Tags::parse(&block.data))
        .is_some_and(|tags| tags.iter().next().is_some());
    let has_pictures = decoder.metadata_block(MetadataBlock::PICTURE).is_some();
    match (has_tags, has_pictures) {
        (true, true) => ", without the tags and pictures",
        (true, false) => ", without the tags",
        (false, true) => ", without the pictures",
        (false, false) => "",
    }
}

/// Damaged positions can claim years of silence, which would fill the disk.
fn check_size(audio_bytes: u64, file_bytes: u64) -> Result<()> {
    const LARGE: u64 = 1_000_000_000;
    const MUCH_LARGER: u64 = 100;
    if audio_bytes > LARGE && audio_bytes / MUCH_LARGER > file_bytes {
        return Err(format!(
            "the result would be {}, which is mostly silence. Use --allow-huge if that is right",
            size(audio_bytes)
        )
        .into());
    }
    Ok(())
}

/// Returns what the output contains, and everything that is wrong with the input.
fn salvage(
    job: &Job,
    args: &DecodeArgs,
    mut damaged: Damaged,
    input: &InputFile,
    progress: &FileProgress,
) -> Result<(WavOutput, Vec<Error>)> {
    progress.stage("decoding");
    let audio_bytes = audio_bytes(&mut damaged.decoder)?;
    if !args.allow_huge {
        check_size(audio_bytes, input.file.metadata()?.len())?;
    }
    let total = audio_bytes.max(1) as f64;
    let done = |written| progress.set(0.5 + 0.5 * written as f64 / total);
    let written = Cell::new(0);
    let mut output = OutputFile::create(&job.output, args.output.force)?;
    let counting = Counting::new(&mut output, &written, done);
    let mut result = WavOutput::New;
    let problems = damaged.problems(|decoder, report| {
        result = salvage_wav(decoder, counting, report)?;
        Ok(())
    })?;
    output.finish(Some(input))?;
    Ok((result, problems))
}

pub fn test(args: &TestArgs) -> Result<bool> {
    let plan = files::find_inputs(&args.inputs, CRAB);
    let pool = args.inputs.pool()?;
    let went_well = progress::run(&plan, &args.inputs, "intact", |job, progress| {
        progress.stage("checking");
        let input = InputFile::open(&job.input)?;
        let problems = find_problems(&input.file, pool.clone(), |done| progress.set(done))?;
        if !problems.is_empty() {
            return Err(join(&problems).into());
        }
        progress
            .reporter()
            .note(&format!("{}: ok", job.shown_input.display()));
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
    let Some(damaged) = find_damage(file, pool, done)? else {
        return Ok(Vec::new());
    };
    damaged.problems(|decoder, report| {
        decoder.seek(0)?;
        loop {
            match decoder.read() {
                Ok(Some(_)) => {}
                Ok(None) => return Ok(()),
                Err(error @ Error::Io(_)) => return Err(error),
                Err(error) => report(error),
            }
        }
    })
}

/// A file that needs another pass to find everything that is wrong with it.
struct Damaged<'a> {
    decoder: Decoder<&'a File>,
    /// Problems that decoding does not report.
    found: Vec<Error>,
    /// The problem that ended the check. Decoding normally reports it again.
    first: Option<Error>,
}

impl<'a> Damaged<'a> {
    /// `decode` must decode everything, and report each problem.
    fn problems(
        mut self,
        decode: impl FnOnce(
            &mut Decoder<&'a File>,
            &mut dyn FnMut(Error),
        ) -> std::result::Result<(), Error>,
    ) -> std::result::Result<Vec<Error>, Error> {
        let is_mismatch = |error: &Error| matches!(error, Error::OriginalMismatch);
        decode(&mut self.decoder, &mut |error| {
            // The check may have found this one already.
            if !is_mismatch(&error) || !self.found.iter().any(is_mismatch) {
                self.found.push(error);
            }
        })?;
        if self.found.is_empty() {
            self.found.extend(self.first);
        }
        Ok(self.found)
    }
}

/// Decodes a file up to the first problem. Fails if nothing in it can be read.
fn find_damage(
    file: &File,
    pool: Option<ThreadPool>,
    done: impl Fn(f64),
) -> std::result::Result<Option<Damaged<'_>>, Error> {
    let (mut decoder, problem) = open_or_recover(file, pool)?;
    let mut found = Vec::from_iter(problem);
    let mut first = None;
    if found.is_empty() {
        match check(&mut decoder, &done) {
            Ok(()) => return Ok(None),
            Err(error @ Error::Io(_)) => return Err(error),
            // The audio may be intact, and other parts of it may be damaged as well.
            Err(error @ (Error::DamagedMetadata | Error::OriginalMismatch)) => found.push(error),
            Err(error) => first = Some(error),
        }
    } else if !decoder.metadata_is_intact() {
        found.push(Error::DamagedMetadata);
    }
    Ok(Some(Damaged {
        decoder,
        found,
        first,
    }))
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
        let sink = Counting::new(io::sink(), &written, |bytes| done(bytes as f64 / total));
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

/// Keeps the position in the output, which is the number of bytes written, and reports it each time.
struct Counting<'a, W, F> {
    inner: W,
    position: &'a Cell<u64>,
    report: F,
}

impl<'a, W, F: Fn(u64)> Counting<'a, W, F> {
    fn new(inner: W, position: &'a Cell<u64>, report: F) -> Self {
        Self {
            inner,
            position,
            report,
        }
    }
}

impl<W: Write, F: Fn(u64)> Write for Counting<'_, W, F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(bytes)?;
        self.position.set(self.position.get() + written as u64);
        (self.report)(self.position.get());
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl<W: Seek, F> Seek for Counting<'_, W, F> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let position = self.inner.seek(to)?;
        self.position.set(position);
        Ok(position)
    }
}
