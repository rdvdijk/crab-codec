//! Pins the exact output for real recordings, so that no change to it goes unnoticed.
//!
//! After an intended change, run the test with `UPDATE_EXPECTED=1` and review the difference.

mod common;

use common::{decode, encode, for_each};
use crab_codec::{AudioFormat, EncoderOptions, Settings};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::{env, fs};

fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata")
}

/// Expected results by recording and preset.
type Expected = BTreeMap<(String, String), (usize, String)>;

fn read_expected(path: &Path) -> Expected {
    let text = fs::read_to_string(path).unwrap_or_default();
    let rows = text.lines().skip(1).map(|line| {
        let fields: Vec<_> = line.split('\t').map(str::to_owned).collect();
        let [file, preset, bytes, hash] = fields.try_into().expect("four columns");
        ((file, preset), (bytes.parse().unwrap(), hash))
    });
    rows.collect()
}

#[test]
fn recordings_encode_exactly_as_before() {
    let mut files: Vec<_> = fs::read_dir(testdata().join("audio"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    let results = Mutex::new(Expected::new());
    for_each(&files, |path| {
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        let mut flac = claxon::FlacReader::open(path).unwrap();
        let info = flac.streaminfo();
        let samples: Vec<_> = flac.samples().map(Result::unwrap).collect();
        let format = AudioFormat::new(
            info.sample_rate,
            info.channels as u8,
            info.bits_per_sample as u8,
        );
        for (preset, settings) in [
            ("fast", Settings::fast()),
            ("normal", Settings::normal()),
            ("max", Settings::max()),
        ] {
            let mut options = EncoderOptions::default();
            options.settings = settings;
            let file = encode(format, options, &samples);
            assert!(decode(&file) == samples, "{name} {preset}");
            let result = (file.len(), blake3::hash(&file).to_string());
            let key = (name.clone(), preset.to_owned());
            results.lock().unwrap().insert(key, result);
        }
    });

    let results = results.into_inner().unwrap();
    let path = testdata().join("expected.tsv");
    if env::var_os("UPDATE_EXPECTED").is_some() {
        let mut text = String::from("file\tpreset\tbytes\tblake3\n");
        for ((file, preset), (bytes, hash)) in &results {
            text.push_str(&format!("{file}\t{preset}\t{bytes}\t{hash}\n"));
        }
        fs::write(path, text).unwrap();
        return;
    }
    let expected = read_expected(&path);
    let mut changes = String::new();
    for (key, (bytes, hash)) in &results {
        let (old_bytes, old_hash) = expected.get(key).cloned().unwrap_or_default();
        if *hash != old_hash {
            let (file, preset) = key;
            changes.push_str(&format!("\n{file} {preset}: {old_bytes} → {bytes} bytes"));
        }
    }
    assert!(changes.is_empty(), "the encoded files changed:{changes}");
    assert_eq!(results.len(), expected.len(), "the recordings changed");
}
