//! Saves complete runs, so that later versions can be compared with earlier ones.
//!
//! A run is a folder in `benchmarks/runs` with three tables: `run.tsv` describes the machine,
//! `codecs.tsv` has the speed and memory use of each codec, and `sizes.tsv` the encoded sizes.

use crate::codecs::{Codec, Task, Tool};
use crate::report::{self, Sizes};
use crate::{
    Clip, Result, WorkDir, find_recordings, in_parallel, measure_sizes, measure_speeds, prepare,
    processor, project_root, speed_clips,
};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

/// Long enough to give every thread several frames to work on.
const LONG_CLIP_SECONDS: usize = 180;
const MEBIBYTE: f64 = 1024.0 * 1024.0;

pub fn record(codecs: &[&Codec], sets: &[String], fresh: bool) -> Result<()> {
    let commit = commit()?;
    let known = if fresh {
        Known::default()
    } else {
        Known::load(codecs)?
    };
    let work = WorkDir::new()?;
    let threads = thread::available_parallelism()?.get();

    // Speeds first, while the processor is still cool.
    let clips = speed_clips(&work.0)?;
    let single = measure_speeds(codecs, &clips, 1, &work.0)?;
    let long_clips = long_clips(&work.0)?;
    let parallel = measure_speeds(codecs, &long_clips, threads, &work.0)?;
    let memory = |threads| {
        let codecs = codecs.iter();
        let memory = codecs.map(|codec| measure_memory(codec, &long_clips[0], threads, &work.0));
        memory.collect::<Result<Vec<_>>>()
    };
    let (single_memory, parallel_memory) = (memory(1)?, memory(threads)?);

    let mut recordings = Vec::new();
    for set in sets {
        recordings.extend(find_recordings(set)?);
    }
    recordings.sort_by_key(|recording| std::cmp::Reverse(recording.bytes));
    let mut sizes = in_parallel(&recordings, |i, recording| {
        let key = |codec: &Codec| {
            let file = [&recording.set, &recording.group, &recording.file].map(String::clone);
            (codec.name.to_owned(), file)
        };
        measure_sizes(recording, codecs, &work.0, i, |codec| {
            known.sizes.get(&key(codec)).copied()
        })
    })?;
    sizes.sort_by(|a, b| (&a.set, &a.group, &a.file).cmp(&(&b.set, &b.group, &b.file)));

    let date = output("date", &["+%F %H:%M"])?;
    let mut run = String::from("key\tvalue\n");
    for (key, value) in [
        ("date", &date),
        ("commit", &commit),
        ("processor", &processor()),
        ("threads", &threads.to_string()),
        ("system", &output("uname", &["-sr"])?),
        ("sets", &sets.join(" ")),
    ] {
        writeln!(run, "{key}\t{value}")?;
    }
    let mut table = String::from(
        "name\tfamily\tversion\tencoder\tdecoder\tencode_1\tdecode_1\tencode_all\tdecode_all\t\
         encode_mib\tdecode_mib\tencode_mib_1\tdecode_mib_1\n",
    );
    for (i, codec) in codecs.iter().enumerate() {
        writeln!(
            table,
            "{}\t{}\t{}\t{}\t{}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.1}\t{:.1}\t{:.1}\t{:.1}",
            codec.name,
            codec.family,
            codec.version(),
            codec.encoder().description(),
            codec.decoder().description(),
            single[i].encode,
            single[i].decode,
            parallel[i].encode,
            parallel[i].decode,
            parallel_memory[i].0,
            parallel_memory[i].1,
            single_memory[i].0,
            single_memory[i].1,
        )?;
    }

    let name = format!("{}-{commit}", date.replace(' ', "-").replace(':', ""));
    let folder = runs_folder().join(&name);
    fs::create_dir_all(&folder)?;
    let names: Vec<_> = codecs.iter().map(|codec| codec.name).collect();
    fs::write(folder.join("run.tsv"), run)?;
    fs::write(folder.join("codecs.tsv"), table)?;
    fs::write(folder.join("sizes.tsv"), report::tsv(&names, &sizes))?;
    for set in sets {
        let rows: Vec<&Sizes> = sizes.iter().filter(|row| row.set == *set).collect();
        println!("\n{set}\n\n{}", report::summary(&names, &rows));
    }
    println!("One thread\n\n{}", report::speeds(&names, &single));
    println!("{threads} threads\n\n{}", report::speeds(&names, &parallel));
    println!("Saved in benchmarks/runs/{name}");
    render()
}

/// Writes the report about all recorded runs.
pub fn render() -> Result<()> {
    const TEMPLATE: &str = include_str!("report.html");
    let mut runs = Vec::new();
    for folder in folders(&runs_folder())? {
        let mut tables = Vec::new();
        for name in ["run", "codecs", "sizes"] {
            let text = fs::read_to_string(folder.join(format!("{name}.tsv")))?;
            tables.push(format!("\"{name}\":{}", json_string(&text)));
        }
        runs.push(format!("{{{}}}", tables.join(",")));
    }
    let data = format!("[{}]", runs.join(",\n"));
    let path = project_root().join("benchmarks/report.html");
    fs::write(&path, TEMPLATE.replace("\"RUNS\"", &data))?;
    println!("Wrote benchmarks/report.html");
    Ok(())
}

/// Escapes `<` too, so that the text cannot end the script that contains it.
fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            character if character.is_control() || character == '<' => {
                write!(out, "\\u{:04x}", u32::from(character)).unwrap();
            }
            character => out.push(character),
        }
    }
    out.push('"');
    out
}

/// The commit of the source code, marked if anything changed since.
fn commit() -> Result<String> {
    let commit = output("git", &["rev-parse", "--short", "HEAD"])?;
    let codec = ["status", "--porcelain", "--", "crates", "Cargo.lock"];
    let changed = !output("git", &codec)?.is_empty();
    Ok(if changed {
        format!("{commit}-changed")
    } else {
        commit
    })
}

fn output(program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .args(args)
        .current_dir(project_root())
        .output()?;
    if !output.status.success() {
        return Err(format!("{program} failed").into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

fn runs_folder() -> PathBuf {
    project_root().join("benchmarks/runs")
}

fn folders(path: &Path) -> Result<Vec<PathBuf>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let entries = fs::read_dir(path)?.collect::<std::io::Result<Vec<_>>>()?;
    let mut folders: Vec<_> = entries
        .iter()
        .map(fs::DirEntry::path)
        .filter(|path| path.is_dir())
        .collect();
    folders.sort();
    Ok(folders)
}

/// The start of the largest recording in each group of the tuning set.
fn long_clips(work: &Path) -> Result<Vec<Clip>> {
    let mut largest = BTreeMap::new();
    for recording in find_recordings("tuning")? {
        let group = recording.group.clone();
        let entry = largest.entry(group);
        let current = entry.or_insert_with(|| None);
        if current
            .as_ref()
            .is_none_or(|other: &crate::Recording| other.bytes < recording.bytes)
        {
            *current = Some(recording);
        }
    }
    let recordings: Vec<_> = largest.into_values().flatten().collect();
    in_parallel(&recordings, |i, recording| {
        let path = work.join(format!("long-{i}.wav"));
        let wav = prepare(recording, &path)?;
        crate::wav::write(&path, &wav.format, wav.start(LONG_CLIP_SECONDS))?;
        let wav = crate::wav::Wav::read(&path)?;
        Ok(Clip {
            seconds: wav.seconds(),
            bits: wav.format.bits,
            path,
        })
    })
}

/// The most memory in use while encoding and decoding, in MiB.
fn measure_memory(codec: &Codec, clip: &Clip, threads: usize, work: &Path) -> Result<(f64, f64)> {
    let encoded = codec.encoded_path(work, "memory");
    let decoded = work.join("memory.wav");
    let task = Task {
        input: &clip.path,
        output: &encoded,
        bits: clip.bits,
        threads,
    };
    let encoding = peak_memory(codec.encoder(), task)?;
    let task = Task {
        input: &encoded,
        output: &decoded,
        ..task
    };
    let decoding = peak_memory(codec.decoder(), task)?;
    fs::remove_file(encoded)?;
    fs::remove_file(decoded)?;
    Ok((encoding, decoding))
}

fn peak_memory(tool: &Tool, task: Task) -> Result<f64> {
    let mut child = tool.spawn(task)?;
    let status = format!("/proc/{}/status", child.id());
    let mut peak = 0.0;
    while child.try_wait()?.is_none() {
        // The kernel keeps the highest value, so only the very last moments can be missed.
        let text = fs::read_to_string(&status).unwrap_or_default();
        let line = text.lines().find_map(|line| line.strip_prefix("VmHWM:"));
        let kibibytes = line.and_then(|line| line.split_whitespace().next()?.parse::<f64>().ok());
        peak = kibibytes.unwrap_or(peak);
        thread::sleep(Duration::from_millis(1));
    }
    if !child.wait()?.success() {
        return Err(format!("{} failed", tool.description()).into());
    }
    Ok(peak * 1024.0 / MEBIBYTE)
}

/// Sizes from earlier runs of the same programs with the same options. They cannot change, and
/// each one was checked by decoding when it was recorded.
#[derive(Default)]
struct Known {
    /// By codec, and by set, group and file.
    sizes: HashMap<(String, [String; 3]), u64>,
}

impl Known {
    fn load(codecs: &[&Codec]) -> Result<Self> {
        let current: HashMap<_, _> = codecs
            .iter()
            .filter(|codec| !codec.is_crab())
            .map(|codec| (codec.name, (codec.version(), codec.encoder().description())))
            .collect();
        let mut known = Self::default();
        let mut runs = vec![project_root().join("benchmarks/baseline")];
        runs.extend(folders(&runs_folder())?);
        for run in runs {
            let codecs = fs::read_to_string(run.join("codecs.tsv"))?;
            let same: Vec<_> = rows(&codecs)
                .filter(|row| {
                    current.get(row["name"]).is_some_and(|(version, encoder)| {
                        version == row["version"] && encoder == row["encoder"]
                    })
                })
                .map(|row| row["name"])
                .collect();
            let sizes = fs::read_to_string(run.join("sizes.tsv"))?;
            for row in rows(&sizes) {
                let file = ["set", "group", "file"].map(|field| row[field].to_owned());
                for name in &same {
                    if let Some(bytes) = row.get(name) {
                        let key = ((*name).to_owned(), file.clone());
                        known.sizes.insert(key, bytes.parse()?);
                    }
                }
            }
        }
        Ok(known)
    }
}

/// The rows of a table with a header, by column name.
fn rows(table: &str) -> impl Iterator<Item = HashMap<&str, &str>> {
    let mut lines = table.lines();
    let header: Vec<_> = lines.next().unwrap_or_default().split('\t').collect();
    lines.map(move |line| header.iter().copied().zip(line.split('\t')).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_embedded_safely() {
        assert_eq!(
            json_string("a\tb\n\"\\</script>é"),
            r#""a\tb\n\"\\\u003c/script>é""#
        );
    }

    #[test]
    fn rows_are_found_by_column_name() {
        let rows: Vec<_> = rows("name\tsize\nx\t1\ny\t2\n").collect();
        assert_eq!(
            (rows.len(), rows[1]["name"], rows[1]["size"]),
            (2, "y", "2")
        );
    }
}
