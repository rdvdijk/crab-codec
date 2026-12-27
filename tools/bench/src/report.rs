use std::collections::BTreeMap;
use std::fmt::Write;

/// Encoded sizes of one recording, in the order of the codec list.
pub struct Sizes {
    pub set: String,
    pub group: String,
    pub file: String,
    pub wav_bytes: u64,
    pub seconds: f64,
    pub encoded: Vec<u64>,
}

/// Speeds as a multiple of real time.
pub struct Speed {
    pub encode: f64,
    pub decode: f64,
}

pub fn summary(codecs: &[&str], rows: &[&Sizes]) -> String {
    let wav: u64 = rows.iter().map(|row| row.wav_bytes).sum();
    let mut out = String::from(
        "| Codec | Size | Of WAV | Against baseline | Average per file | Files smaller than baseline |\n\
         | --- | ---: | ---: | ---: | ---: | ---: |\n",
    );
    for (i, codec) in codecs.iter().enumerate() {
        let total = total(rows, i);
        let change = percent(total, self::total(rows, 0));
        let average = rows
            .iter()
            .map(|row| percent(row.encoded[i], row.encoded[0]))
            .sum::<f64>()
            / rows.len() as f64;
        let smaller = rows
            .iter()
            .filter(|row| row.encoded[i] < row.encoded[0])
            .count();
        let (change, average, smaller) = if i == 0 {
            ("baseline".to_owned(), String::new(), String::new())
        } else {
            (
                format!("{change:+.2}%"),
                format!("{average:+.2}%"),
                format!("{smaller} of {}", rows.len()),
            )
        };
        writeln!(
            out,
            "| {codec} | {:.1} MB | {:.2}% | {change} | {average} | {smaller} |",
            total as f64 / 1e6,
            100.0 * total as f64 / wav as f64,
        )
        .unwrap();
    }
    out
}

/// Size change against the baseline for each group of recordings.
pub fn groups(codecs: &[&str], rows: &[&Sizes]) -> String {
    let mut groups = BTreeMap::<_, Vec<&Sizes>>::new();
    for row in rows {
        groups.entry(&row.group).or_default().push(row);
    }
    let mut out = format!("| Recordings | {} of WAV |", codecs[0]);
    for codec in &codecs[1..] {
        write!(out, " {codec} |").unwrap();
    }
    out.push_str("\n| --- |");
    out.push_str(&" ---: |".repeat(codecs.len()));
    out.push('\n');
    for (group, rows) in groups {
        let wav: u64 = rows.iter().map(|row| row.wav_bytes).sum();
        let baseline = total(&rows, 0);
        let ratio = 100.0 * baseline as f64 / wav as f64;
        write!(out, "| {group} | {ratio:.1}% |").unwrap();
        for i in 1..codecs.len() {
            write!(out, " {:+.2}% |", percent(total(&rows, i), baseline)).unwrap();
        }
        out.push('\n');
    }
    out
}

pub fn speeds(codecs: &[&str], speeds: &[Speed]) -> String {
    let mut out = String::from("| Codec | Encoding | Decoding |\n| --- | ---: | ---: |\n");
    for (codec, speed) in codecs.iter().zip(speeds) {
        writeln!(
            out,
            "| {codec} | {:.0}× | {:.0}× |",
            speed.encode, speed.decode
        )
        .unwrap();
    }
    out
}

pub fn tsv(codecs: &[&str], rows: &[Sizes]) -> String {
    let mut out = format!("set\tgroup\tfile\tseconds\twav\t{}\n", codecs.join("\t"));
    for row in rows {
        write!(
            out,
            "{}\t{}\t{}\t{:.1}\t{}",
            row.set, row.group, row.file, row.seconds, row.wav_bytes
        )
        .unwrap();
        for bytes in &row.encoded {
            write!(out, "\t{bytes}").unwrap();
        }
        out.push('\n');
    }
    out
}

fn total(rows: &[&Sizes], codec: usize) -> u64 {
    rows.iter().map(|row| row.encoded[codec]).sum()
}

fn percent(size: u64, baseline: u64) -> f64 {
    100.0 * (size as f64 / baseline as f64 - 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(group: &str, encoded: [u64; 2]) -> Sizes {
        Sizes {
            set: "tuning".to_owned(),
            group: group.to_owned(),
            file: "a".to_owned(),
            wav_bytes: 2_000_000,
            seconds: 1.0,
            encoded: encoded.to_vec(),
        }
    }

    #[test]
    fn summary_reports_total_and_per_file_change() {
        let rows = [row("x", [1_000_000, 900_000]), row("y", [500_000, 510_000])];
        let table = summary(&["base", "other"], &rows.iter().collect::<Vec<_>>());
        assert!(table.contains("| base | 1.5 MB | 37.50% | baseline |  |  |"));
        assert!(table.contains("| other | 1.4 MB | 35.25% | -6.00% | -4.00% | 1 of 2 |"));
    }

    #[test]
    fn groups_are_totalled_separately() {
        let rows = [row("x", [1_000_000, 900_000]), row("y", [500_000, 510_000])];
        let table = groups(&["base", "other"], &rows.iter().collect::<Vec<_>>());
        assert!(table.contains("| x | 50.0% | -10.00% |"));
        assert!(table.contains("| y | 25.0% | +2.00% |"));
    }
}
