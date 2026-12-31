//! Runs the `crab` command the way a user would.

use crab_test_signals::files::{self, moved_to, temporary_folder};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, SystemTime};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        Self(temporary_folder(env!("CARGO_TARGET_TMPDIR"), name))
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.path(name)).unwrap()
    }

    fn write(&self, name: &str, data: &[u8]) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }

    /// All files, with paths inside this folder.
    fn files(&self) -> Vec<String> {
        fn add(folder: &Path, root: &Path, files: &mut Vec<String>) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    add(&path, root, files);
                } else {
                    let name = path.strip_prefix(root).unwrap().to_str().unwrap();
                    files.push(name.replace('\\', "/"));
                }
            }
        }
        let mut files = Vec::new();
        add(&self.0, &self.0, &mut files);
        files.sort();
        files
    }

    /// The program, to run inside this folder.
    fn command(&self, args: &[&str]) -> Command {
        let program = moved_to().map_or_else(
            || env!("CARGO_BIN_EXE_crab").into(),
            |folder| folder.join("crab.exe"),
        );
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(&self.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(&self, args: &[&str], input: &[u8]) -> Output {
        let mut child = self.command(args).spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        // The program may stop before it has read everything.
        let _ = stdin.write_all(input);
        drop(stdin);
        child.wait_with_output().unwrap()
    }

    fn succeed(&self, args: &[&str]) -> String {
        let output = self.run(args, b"");
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{args:?}: {errors}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// Returns what the program wrote to standard error.
    fn fail(&self, args: &[&str]) -> String {
        let output = self.run(args, b"");
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        String::from_utf8(output.stderr).unwrap()
    }
}

fn testdata(name: &str) -> Vec<u8> {
    fs::read(files::testdata().join(name)).unwrap()
}

/// 16-bit stereo with a tag after the audio.
fn wav(samples: usize) -> Vec<u8> {
    let mut audio = Vec::new();
    for i in 0..samples as i32 {
        let left = i % 200 * 100 + (i % 997) * (i % 991) % 77;
        for sample in [left, left / 2 - i % 13] {
            audio.extend((sample as i16).to_le_bytes());
        }
    }
    let mut file = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0".to_vec();
    file.extend(44_100_u32.to_le_bytes());
    file.extend(176_400_u32.to_le_bytes());
    file.extend(b"\x04\0\x10\0data");
    file.extend((audio.len() as u32).to_le_bytes());
    file.extend(audio);
    file.extend(b"LIST\x12\0\0\0INFOINAM\x05\0\0\0Name\0\0");
    let size = file.len() as u32 - 8;
    file[4..8].copy_from_slice(&size.to_le_bytes());
    file
}

#[test]
fn a_wav_file_comes_back_unchanged() {
    let folder = Folder::new("round-trip");
    let original = wav(300_000);
    folder.write("song.wav", &original);
    let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    let file = fs::File::options()
        .write(true)
        .open(folder.path("song.wav"));
    file.unwrap().set_modified(modified).unwrap();

    folder.succeed(&["encode", "song.wav"]);
    folder.succeed(&["test", "song.crab"]);
    folder.succeed(&["decode", "song.crab", "-o", "back.wav"]);
    assert!(folder.read("back.wav") == original);
    assert!(folder.read("song.crab").len() < original.len() / 2);
    let metadata = fs::metadata(folder.path("back.wav")).unwrap();
    assert_eq!(metadata.modified().unwrap(), modified);
    assert_eq!(folder.succeed(&["tag", "song.crab"]), "TITLE=Name\n");

    for (preset, threads) in [("fast", "1"), ("max", "3")] {
        let (first, second) = (format!("{preset}.crab"), format!("{preset}-1.crab"));
        let args = ["encode", "song.wav", "-p", preset, "-o"];
        folder.succeed(&[&args[..], &[&first]].concat());
        folder.succeed(&[&args[..], &[&second, "--threads", threads]].concat());
        assert!(folder.read(&first) == folder.read(&second));
    }

    folder.succeed(&[
        "encode",
        "song.wav",
        "--discard-wav-data",
        "-o",
        "small.crab",
    ]);
    folder.succeed(&["decode", "small.crab"]);
    let new = folder.read("small.wav");
    assert!(new[44..] == original[44..original.len() - 26]);
}

#[test]
fn existing_files_are_kept_unless_forced() {
    let folder = Folder::new("existing");
    folder.write("song.wav", &wav(1_000));
    folder.write("song.crab", b"precious");
    let errors = folder.fail(&["encode", "song.wav"]);
    assert!(errors.contains("--force"), "{errors}");
    assert_eq!(folder.read("song.crab"), b"precious");
    folder.succeed(&["encode", "song.wav", "--force"]);
    folder.succeed(&["test", "song.crab"]);

    folder.fail(&["encode", "song.wav", "--force", "-o", "song.wav"]);
    folder.fail(&["encode", "song.crab", "-o", "other.crab"]);
    folder.fail(&["encode", "missing.wav"]);
    folder.write("text.wav", b"not audio");
    folder.fail(&["encode", "text.wav"]);
    assert_eq!(folder.read("song.wav"), wav(1_000));
    assert_eq!(folder.files(), ["song.crab", "song.wav", "text.wav"]);
}

#[test]
fn pipes_work() {
    let folder = Folder::new("pipes");
    let original = wav(5_000);
    let crab = folder.run(&["encode", "-"], &original);
    assert!(crab.status.success());
    let back = folder.run(&["decode", "-", "-o", "-"], &crab.stdout);
    assert!(back.status.success());
    assert!(back.stdout == original);

    let audio = &original[44..20_044];
    let format = ["--raw-format", "44100,2,16"];
    let crab = folder.run(&[&["encode", "-"], &format[..]].concat(), audio);
    let back = folder.run(&["decode", "--raw", "-"], &crab.stdout);
    assert!(back.stdout == audio);
    let odd = folder.run(&[&["encode", "-"], &format[..]].concat(), &audio[1..]);
    assert_eq!(odd.status.code(), Some(1));
    assert!(folder.files().is_empty());
}

#[test]
fn folders_keep_their_structure() {
    let folder = Folder::new("folders");
    folder.write("in/a/one.wav", &wav(1_000));
    folder.write("in/a/deep/two.WAV", &wav(2_000));
    folder.write("in/three.flac", &testdata("audio/violin-live-16bit.flac"));
    folder.write("in/notes.txt", b"text");

    folder.fail(&["encode", "in", "-o", "out"]);
    let output = folder.run(&["encode", "-r", "in", "-o", "out"], b"");
    assert!(output.status.success());
    let text = String::from_utf8(output.stderr).unwrap();
    let version = concat!("CRAB ", env!("CARGO_PKG_VERSION"));
    assert!(
        text.starts_with(&format!("{version}\nFrom: in\nTo:   out\n")),
        "{text}"
    );
    let two = Path::new("a").join("deep").join("two.WAV");
    let line = format!("\n{} -> two.crab: ", two.display());
    assert!(text.contains(&line), "{text}");
    assert!(text.contains("\n3 encoded in "), "{text}");
    assert!(text.trim_end().ends_with('%'), "{text}");
    let encoded = ["out/a/deep/two.crab", "out/a/one.crab", "out/three.crab"];
    let is_output = |file: &String| file.starts_with("out");
    let outputs = || folder.files().into_iter().filter(is_output);
    assert_eq!(outputs().collect::<Vec<_>>(), encoded);

    fs::remove_file(folder.path("out/a/one.crab")).unwrap();
    let again = folder.run(&["encode", "-r", "in", "-o", "out"], b"");
    let errors = String::from_utf8(again.stderr).unwrap();
    assert!(again.status.success());
    assert!(errors.contains("1 encoded, 2 skipped"), "{errors}");

    folder.succeed(&["test", "-r", "out"]);
    folder.succeed(&["decode", "-r", "out", "-o", "back"]);
    assert_eq!(folder.read("back/a/one.wav"), wav(1_000));
    assert_eq!(folder.read("back/a/deep/two.wav"), wav(2_000));

    // One bad file does not stop the others, and two files cannot have the same output.
    folder.write("in/bad.wav", b"RIFF");
    folder.write("in/three.wav", &wav(10));
    let errors = folder.fail(&["encode", "-r", "in", "-o", "new"]);
    assert!(errors.contains("3 encoded, 2 failed"), "{errors}");
    assert_eq!(
        folder
            .files()
            .iter()
            .filter(|f| f.starts_with("new"))
            .count(),
        3
    );
    folder.fail(&["test", "-r", "in"]);
}

#[test]
fn damage_is_found_and_the_rest_can_be_saved() {
    let folder = Folder::new("damage");
    let original = wav(600_000);
    folder.write("song.wav", &original);
    folder.succeed(&["encode", "song.wav"]);
    let intact = folder.read("song.crab");
    let mut damaged = intact.clone();
    let marker = |bytes: &[u8]| bytes == b"\xCB\xA7\x5DF\x01\0\0\0";
    let second_frame = intact.windows(8).position(marker).unwrap();
    damaged[second_frame + 100] ^= 1;
    folder.write("damaged.crab", &damaged);

    let errors = folder.fail(&["test", "song.crab", "damaged.crab"]);
    assert!(errors.contains("song.crab: ok"), "{errors}");
    assert!(errors.contains("samples 88200 to 176399"), "{errors}");
    let errors = folder.fail(&["decode", "damaged.crab"]);
    assert!(errors.contains("--salvage"), "{errors}");
    assert!(!folder.path("damaged.wav").exists());
    folder.fail(&["decode", "damaged.crab", "--salvage"]);
    let saved = folder.read("damaged.wav");
    let lost = 44 + 4 * 88_200..44 + 4 * 176_400;
    assert!(saved[44..lost.start] == original[44..lost.start]);
    assert!(saved[lost.clone()].iter().all(|&byte| byte == 0));
    assert!(saved[lost.end..] == original[lost.end..]);

    let mut without_header = intact.clone();
    without_header[..152].fill(0);
    folder.write("header.crab", &without_header);
    folder.fail(&["test", "header.crab"]);
    folder.fail(&["decode", "header.crab", "--salvage"]);
    assert!(folder.read("header.wav") == original);
    without_header.extend([0; 128]);
    folder.write("longer.crab", &without_header);
    folder.fail(&["decode", "longer.crab", "--salvage"]);
    assert!(folder.read("longer.wav") == original);

    let mut damaged_tag = intact.clone();
    let tag = intact.windows(10).position(|bytes| bytes == b"TITLE=Name");
    damaged_tag[tag.unwrap()] ^= 1;
    folder.write("tag.crab", &damaged_tag);
    let output = folder.run(&["decode", "tag.crab"], b"");
    assert!(output.status.success());
    let errors = String::from_utf8(output.stderr).unwrap();
    assert!(
        errors.contains("some of the metadata is damaged"),
        "{errors}"
    );
    let errors = folder.fail(&["decode", "tag.crab", "--salvage", "-o", "tag2.wav"]);
    assert!(
        errors.contains("the original WAV file is now in"),
        "{errors}"
    );
    for name in ["tag.wav", "tag2.wav"] {
        assert!(folder.read(name) == original);
    }

    for (name, more) in [("end", &[][..]), ("new", &["--discard-wav-data"])] {
        let file = format!("{name}.crab");
        let encode = [&["encode", "song.wav", "-o", &file], more].concat();
        folder.succeed(&encode);
        let whole = format!("{name}-whole.wav");
        folder.succeed(&["decode", &file, "-o", &whole]);
        let mut damaged_end = folder.read(&file);
        *damaged_end.last_mut().unwrap() ^= 1;
        folder.write(&file, &damaged_end);
        for command in [&["test", &file][..], &["decode", &file, "--salvage"]] {
            let errors = folder.fail(command);
            assert!(errors.contains("the last bytes of the file"), "{errors}");
        }
        assert!(folder.read(&format!("{name}.wav")) == folder.read(&whole));
    }

    folder.succeed(&["decode", "song.crab", "--salvage", "-o", "whole.wav"]);
    assert!(folder.read("whole.wav") == original);
}

#[test]
fn tags_and_pictures_can_be_changed() {
    let folder = Folder::new("tags");
    folder.write("song.wav", &wav(1_000));
    folder.succeed(&["encode", "song.wav"]);
    let size = folder.read("song.crab").len();
    folder.succeed(&[
        "tag",
        "song.crab",
        "--set",
        "title=Ünï=",
        "--add",
        "ARTIST=A",
        "--add",
        "ARTIST=B",
    ]);
    assert_eq!(folder.read("song.crab").len(), size);
    folder.succeed(&["tag", "song.crab", "--export-tags", "tags.txt"]);
    assert_eq!(
        folder.read("tags.txt"),
        "title=Ünï=\nARTIST=A\nARTIST=B\n".as_bytes()
    );
    folder.fail(&["tag", "song.crab", "--export-tags", "tags.txt"]);

    folder.succeed(&["tag", "song.crab", "--remove", "artist"]);
    assert_eq!(folder.succeed(&["tag", "song.crab"]), "title=Ünï=\n");
    folder.succeed(&[
        "tag",
        "song.crab",
        "--remove-all",
        "--import-tags",
        "tags.txt",
    ]);
    let tags = folder.succeed(&["tag", "song.crab", "--export-tags", "-"]);
    assert_eq!(tags.as_bytes(), folder.read("tags.txt"));
    folder.write("windows.txt", b"\xEF\xBB\xBFTITLE=From Windows\r\n");
    folder.succeed(&[
        "tag",
        "song.crab",
        "--remove-all",
        "--import-tags",
        "windows.txt",
    ]);
    assert_eq!(
        folder.succeed(&["tag", "song.crab"]),
        "TITLE=From Windows\n"
    );

    let mut picture = b"\xFF\xD8\xFF\xC0\0\x11\x08\0\x10\0\x20\x03".to_vec();
    picture.resize(10_000, 7);
    folder.write("cover.jpg", &picture);
    for _ in 0..2 {
        folder.succeed(&["tag", "song.crab", "--import-picture", "cover.jpg"]);
    }
    let info = folder.succeed(&["info", "song.crab"]);
    let line = "front cover, image/jpeg, 32 x 16, 10.0 kB";
    assert_eq!(info.matches(line).count(), 1, "{info}");
    folder.succeed(&["tag", "song.crab", "--export-picture", "out.jpg"]);
    assert!(folder.read("out.jpg") == picture);
    folder.fail(&["tag", "song.crab", "--export-cue-sheet", "-"]);
    folder.fail(&["tag", "song.crab", "--import-picture", "song.wav"]);
    folder.succeed(&["tag", "song.crab", "--remove-pictures"]);
    folder.fail(&["tag", "song.crab", "--export-picture", "-"]);

    folder.succeed(&["decode", "song.crab", "-o", "back.wav"]);
    assert!(folder.read("back.wav") == wav(1_000));
}

#[test]
fn info_shows_the_md5_hash_of_a_flac_file() {
    let folder = Folder::new("info");
    let flac = testdata("audio/piano-24bit-96k.flac");
    folder.write("piano.flac", &flac);
    folder.succeed(&["encode", "piano.flac", "--preset", "fast"]);
    let md5: String = flac[26..42]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let info = folder.succeed(&["info", "--md5", "piano.crab"]);
    assert!(info.contains(&md5), "{info}");
    assert!(info.contains("96000 Hz, 24 bits, 2 channels\n"), "{info}");
    assert!(!info.contains("Bitrate"));
    let info = folder.succeed(&["info", "--histogram", "piano.crab"]);
    assert!(info.contains("Preset        fast"), "{info}");
    assert!(info.contains("Bitrate"), "{info}");
    folder.fail(&["info", "piano.flac"]);
}

#[test]
fn mistakes_in_the_command_are_explained() {
    let folder = Folder::new("mistakes");
    for args in [
        &["encode"][..],
        &["unknown"],
        &["encode", "a.wav", "--preset", "slow"],
        &["encode", "a.wav", "--raw-format", "44100,2"],
        &["encode", "a.wav", "--threads", "0"],
        &["tag", "a.crab", "--set", "no separator"],
    ] {
        let output = folder.run(args, b"");
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(!output.stderr.is_empty());
    }
}

#[test]
fn problems_with_the_output_name_the_output() {
    let folder = Folder::new("unwritable");
    folder.write("a.wav", &wav(100));
    folder.write("file", b"");
    let errors = folder.fail(&["encode", "a.wav", "-o", "file/b.crab"]);
    assert!(errors.contains("cannot write file/b.crab"), "{errors}");
}

#[test]
fn files_start_with_a_summary() {
    let folder = Folder::new("summary");
    folder.write("song.wav", &wav(44_100));
    folder.succeed(&["encode", "song.wav", "-p", "fast"]);
    let file = folder.read("song.crab");
    let line = String::from_utf8(file[..128].to_vec()).unwrap();
    assert!(line.starts_with("CRAB "), "{line}");
    assert!(line.contains(" | fast | 44100 Hz, 16 bits, 2 channels | 0m01s, 44100 samples | "));
    assert!(line.contains(" kbit/s "), "{line}");

    folder.succeed(&["tag", "song.crab", "--set", "TITLE=x"]);
    assert!(folder.read("song.crab")[..128] == file[..128]);
}

/// The checksum of the file format, one bit at a time.
fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |sum, &byte| {
        (0..8).fold(sum ^ u32::from(byte), |sum, _| {
            sum >> 1 ^ (0xEDB8_8320 * (sum & 1))
        })
    })
}

#[test]
fn a_small_file_does_not_become_huge_without_permission() {
    let folder = Folder::new("huge");
    folder.write("song.wav", &wav(1_000));
    folder.succeed(&["encode", "song.wav", "--discard-wav-data"]);
    let mut file = folder.read("song.crab");
    let marker = |bytes: &[u8]| bytes == b"\xCB\xA7\x5DF\0\0\0\0";
    let frame = file.windows(8).position(marker).unwrap();
    let footer = file.windows(4).position(|bytes| bytes == b"\xCB\xA7\x5DE");
    file.truncate(footer.unwrap());
    // About 1.8 GB of audio before the only frame.
    file[frame + 4..frame + 8].copy_from_slice(&5_000_u32.to_le_bytes());
    let checksum = crc32(&file[frame..frame + 24]);
    file[frame + 24..frame + 28].copy_from_slice(&checksum.to_le_bytes());
    folder.write("huge.crab", &file);
    let errors = folder.fail(&["decode", "huge.crab", "--salvage"]);
    assert!(errors.contains("--allow-huge"), "{errors}");
    assert_eq!(folder.files(), ["huge.crab", "song.crab", "song.wav"]);
}

#[cfg(unix)]
#[test]
fn links_and_devices_are_not_replaced() {
    use std::os::unix::fs::{FileTypeExt, symlink};

    let folder = Folder::new("special");
    folder.write("song.wav", &wav(1_000));
    folder.succeed(&["encode", "song.wav"]);
    let original = folder.read("song.wav");

    folder.write("real/target.wav", b"old");
    symlink("real/target.wav", folder.path("link.wav")).unwrap();
    let decode = ["decode", "song.crab", "-o", "link.wav"];
    assert!(folder.fail(&decode).contains("--force"));
    folder.succeed(&["decode", "song.crab", "-o", "link.wav", "--force"]);
    assert!(folder.path("link.wav").is_symlink());
    assert!(folder.read("real/target.wav") == original);

    symlink("nowhere/file.wav", folder.path("broken.wav")).unwrap();
    folder.fail(&["decode", "song.crab", "-o", "broken.wav", "--force"]);
    assert!(folder.path("broken.wav").is_symlink());

    let pipe = folder.path("pipe");
    let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    for args in [&["decode", "song.crab"], &["encode", "song.wav"]] {
        let reader = std::thread::spawn({
            let pipe = pipe.clone();
            move || fs::read(pipe).unwrap()
        });
        folder.succeed(&[args, &["-o", "pipe", "--force"][..]].concat());
        assert!(fs::metadata(&pipe).unwrap().file_type().is_fifo());
        let written = reader.join().unwrap();
        if args[0] == "decode" {
            assert!(written == original);
        } else {
            folder.write("from-pipe.crab", &written);
            folder.succeed(&["test", "from-pipe.crab"]);
        }
    }
    folder.succeed(&["decode", "song.crab", "-o", "/dev/null"]);
    assert!(!folder.files().iter().any(|file| file.ends_with(".tmp")));
}

#[test]
fn two_inputs_never_share_an_output() {
    let folder = Folder::new("shared");
    folder.write("one.wav", &wav(1_000));
    folder.write("one.wave", &wav(2_000));
    fs::create_dir(folder.path("sub")).unwrap();
    for second in ["./one.wave", "sub/../one.wave"] {
        let errors = folder.fail(&["encode", "--force", "one.wav", second]);
        assert!(errors.contains("already converted"), "{errors}");
    }
    let folders = ["encode", "one.wav", "one.wave", "-o"];
    let errors = folder.fail(&[&folders, &["new/folder"][..]].concat());
    assert!(errors.contains("already converted"), "{errors}");
}

#[test]
fn exports_do_not_replace_the_audio_or_each_other() {
    let folder = Folder::new("export-over");
    folder.write("song.wav", &wav(1_000));
    folder.succeed(&["encode", "song.wav"]);
    let before = folder.read("song.crab");
    let tag = ["tag", "song.crab", "--set", "A=1", "--force"];
    for target in ["song.crab", "./song.crab"] {
        let errors = folder.fail(&[&tag, &["--export-tags", target][..]].concat());
        assert!(errors.contains("replace"), "{errors}");
    }
    let both = ["--export-tags", "out", "--export-picture", "./out"];
    folder.fail(&[&tag, &both[..]].concat());
    assert!(folder.read("song.crab") == before);
    assert_eq!(folder.files(), ["song.crab", "song.wav"]);
}

#[test]
fn names_can_be_as_long_as_the_system_allows() {
    let folder = Folder::new("long-names");
    let name = "n".repeat(250);
    let (input, output) = (format!("{name}.wav"), format!("{name}.crab"));
    folder.write(&input, &wav(1_000));
    folder.succeed(&["encode", &input]);
    let lyrics = format!("LYRICS={}", "la ".repeat(3_000));
    folder.succeed(&["tag", &output, "--set", &lyrics]);
    folder.succeed(&["decode", &output, "--force"]);
    assert!(folder.read(&input) == wav(1_000));
}

#[test]
fn raw_output_does_not_need_intact_metadata() {
    let folder = Folder::new("raw-metadata");
    folder.write("song.wav", &wav(1_000));
    folder.succeed(&["encode", "song.wav"]);
    folder.succeed(&["decode", "--raw", "song.crab"]);
    let audio = folder.read("song.raw");
    let mut file = folder.read("song.crab");
    file.drain(1_500..1_600);
    folder.write("song.crab", &file);
    folder.succeed(&["decode", "--raw", "song.crab", "--force"]);
    assert!(folder.read("song.raw") == audio);
}

#[cfg(unix)]
#[test]
fn input_can_be_a_named_pipe() {
    let folder = Folder::new("pipe-input");
    let made = Command::new("mkfifo").arg(folder.path("pipe")).status();
    assert!(made.unwrap().success());
    let send = |data: Vec<u8>| {
        let pipe = folder.path("pipe");
        std::thread::spawn(move || fs::write(pipe, data).unwrap())
    };
    let writer = send(wav(1_000));
    folder.succeed(&["encode", "pipe", "-o", "song.crab"]);
    writer.join().unwrap();
    let writer = send(folder.read("song.crab"));
    folder.succeed(&["decode", "pipe", "-o", "song.wav"]);
    writer.join().unwrap();
    assert!(folder.read("song.wav") == wav(1_000));
}

#[cfg(unix)]
#[test]
fn names_cannot_control_the_terminal() {
    let folder = Folder::new("control-codes");
    let name = "in/a\x1B[31m\nb.wav";
    folder.write(name, &wav(1_000));
    let mut messages = Vec::new();
    for args in [
        &["encode", name][..],
        &["encode", name],
        &["encode", "-r", "in", "-f"],
        &["info", "in/a\x1B[31m\nb.crab"],
        &["info", name],
        &["tag", name],
        &["tag", name, "--import-tags", name],
    ] {
        let output = folder.run(args, b"");
        messages.extend(output.stdout);
        messages.extend(output.stderr);
    }
    let messages = String::from_utf8(messages).unwrap();
    assert!(!messages.contains('\x1B'), "{messages}");
    assert!(!messages.contains("\nb."), "{messages}");
}

#[test]
fn the_number_of_threads_is_limited() {
    let folder = Folder::new("threads");
    for threads in ["0", "1025"] {
        let output = folder.run(&["test", "song.crab", "--threads", threads], b"");
        assert_eq!(output.status.code(), Some(2));
    }
}

#[test]
fn messages_that_nobody_reads_do_not_stop_the_work() {
    let folder = Folder::new("unread");
    for i in 0..20 {
        folder.write(&format!("in/{i}.wav"), &wav(1_000));
    }
    let mut child = folder
        .command(&["encode", "-r", "in", "-o", "out"])
        .spawn()
        .unwrap();
    drop(child.stderr.take());
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    let files = folder.files();
    assert_eq!(
        files.iter().filter(|file| file.ends_with(".crab")).count(),
        20
    );
    assert!(!files.iter().any(|file| file.ends_with(".tmp")));
}

#[test]
fn tags_of_several_lines_are_not_exported() {
    let folder = Folder::new("lines");
    folder.write("song.wav", &wav(1_000));
    folder.succeed(&["encode", "song.wav"]);
    let lyrics = "LYRICS=one\nARTIST=wrong";
    folder.succeed(&["tag", "song.crab", "--set", lyrics, "--set", "ALBUM=A"]);
    let errors = folder.fail(&["tag", "song.crab", "--export-tags", "tags.txt"]);
    assert!(errors.contains("without LYRICS"), "{errors}");
    assert_eq!(folder.read("tags.txt"), b"TITLE=Name\nALBUM=A\n");
}

#[test]
fn decoding_says_which_metadata_is_left_out() {
    let folder = Folder::new("left-out");
    folder.write("song.wav", &wav(1_000));
    let decode = |more: &[&str]| {
        folder.succeed(&[&["encode", "song.wav", "-f"], more].concat());
        let output = folder.run(&["decode", "song.crab", "-f", "-o", "new.wav"], b"");
        String::from_utf8(output.stderr).unwrap()
    };
    assert!(!decode(&[]).contains("without"));
    assert!(decode(&["--discard-wav-data"]).contains("without the tags"));
}

#[test]
fn folders_with_raw_audio_only_handle_raw_files() {
    let folder = Folder::new("raw-folder");
    folder.write("in/a.raw", &[1; 400]);
    folder.write("in/b.wav", &wav(1_000));
    folder.succeed(&[
        "encode",
        "-r",
        "in",
        "--raw-format",
        "44100,2,16",
        "-o",
        "out",
    ]);
    assert_eq!(folder.files(), ["in/a.raw", "in/b.wav", "out/a.crab"]);
    let errors = folder.fail(&["encode", "in/b.wav", "--raw-format", "44100,2,16"]);
    assert!(errors.contains("not raw audio"), "{errors}");
}

#[test]
fn skipping_a_file_that_changed_is_mentioned() {
    let folder = Folder::new("changed");
    folder.write("in/a.wav", &wav(1_000));
    let encode = || {
        let output = folder.run(&["encode", "-r", "in", "-o", "out"], b"");
        assert!(output.status.success());
        String::from_utf8(output.stderr).unwrap()
    };
    encode();
    let errors = encode();
    assert!(errors.contains("0 encoded, 1 skipped"), "{errors}");
    assert!(!errors.contains("newer"), "{errors}");
    let file = fs::File::options()
        .write(true)
        .open(folder.path("in/a.wav"))
        .unwrap();
    file.set_modified(SystemTime::now() + Duration::from_secs(60))
        .unwrap();
    let errors = encode();
    assert!(
        errors.contains("a.wav: skipped, although it is newer"),
        "{errors}"
    );
}
