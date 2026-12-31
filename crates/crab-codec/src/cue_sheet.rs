//! Cue sheets, which describe the tracks of a CD that is stored as one file.

use crate::metadata::take_array as take;

/// Samples per channel in a CD frame, the unit of time in a cue sheet.
const CD_FRAME: u64 = 588;

/// Turns the data of a [`MetadataBlock::CUE_SHEET`](crate::MetadataBlock::CUE_SHEET) block into the
/// text of a `.cue` file, or returns `None` if it is invalid.
///
/// The text says that the audio is in the WAV file `file_name`.
#[must_use]
pub fn cue_sheet_text(mut data: &[u8], file_name: &str) -> Option<String> {
    let catalog = text(take::<128>(&mut data)?);
    let lead_in = u64::from_be_bytes(*take(&mut data)?);
    let [flags] = *take(&mut data)?;
    let is_cd = flags & 0x80 != 0;
    take::<258>(&mut data)?;
    let [tracks] = *take(&mut data)?;

    let time = |samples: u64| {
        if !is_cd {
            return samples.to_string();
        }
        let frames = samples / CD_FRAME;
        let (minutes, seconds) = (frames / 75 / 60, frames / 75 % 60);
        format!("{minutes:02}:{seconds:02}:{:02}", frames % 75)
    };
    let mut lines = Vec::new();
    if !catalog.is_empty() {
        lines.push(format!("CATALOG {catalog}"));
    }
    // Both would end the name too early.
    let file_name = file_name.replace('"', "'").replace(char::is_control, "_");
    lines.push(format!("FILE \"{file_name}\" WAVE"));
    for number in 1..=tracks {
        let offset = u64::from_be_bytes(*take(&mut data)?);
        let [track] = *take(&mut data)?;
        let isrc = text(take::<12>(&mut data)?);
        let [flags] = *take(&mut data)?;
        take::<13>(&mut data)?;
        let [indices] = *take(&mut data)?;
        if number == tracks {
            // The last entry only marks the end of the audio.
            lines.push(format!("REM FLAC__lead-in {lead_in}"));
            lines.push(format!("REM FLAC__lead-out {track} {offset}"));
            break;
        }
        let is_audio = flags & 0x80 == 0;
        let kind = if is_audio { "AUDIO" } else { "DATA" };
        lines.push(format!("  TRACK {track:02} {kind}"));
        if flags & 0x40 != 0 {
            lines.push("    FLAGS PRE".into());
        }
        if !isrc.is_empty() {
            lines.push(format!("    ISRC {isrc}"));
        }
        for _ in 0..indices {
            let start = offset.checked_add(u64::from_be_bytes(*take(&mut data)?))?;
            let [index, ..] = *take::<4>(&mut data)?;
            lines.push(format!("    INDEX {index:02} {}", time(start)));
        }
    }
    lines.push(String::new());
    Some(lines.join("\n"))
}

/// The part before the zeros at the end, without characters that would break the lines.
fn text(bytes: &[u8]) -> String {
    let printable = bytes.iter().take_while(|&&byte| byte != 0);
    printable
        .filter(|byte| byte.is_ascii_graphic())
        .map(|&byte| char::from(byte))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn padded(text: &str, size: usize) -> Vec<u8> {
        let mut bytes = text.as_bytes().to_vec();
        bytes.resize(size, 0);
        bytes
    }

    fn track(offset: u64, number: u8, isrc: &str, flags: u8, indices: &[(u64, u8)]) -> Vec<u8> {
        let mut data = offset.to_be_bytes().to_vec();
        data.push(number);
        data.extend(padded(isrc, 12));
        data.push(flags);
        data.extend([0; 13]);
        data.push(indices.len() as u8);
        for (offset, number) in indices {
            data.extend(offset.to_be_bytes());
            data.extend([*number, 0, 0, 0]);
        }
        data
    }

    fn sheet(catalog: &str, is_cd: bool, tracks: &[Vec<u8>]) -> Vec<u8> {
        let mut data = padded(catalog, 128);
        data.extend(88_200_u64.to_be_bytes());
        data.push(if is_cd { 0x80 } else { 0 });
        data.extend([0; 258]);
        data.push(tracks.len() as u8);
        data.extend(tracks.concat());
        data
    }

    #[test]
    fn a_cd_becomes_the_text_of_a_cue_file() {
        let second = 44_100;
        let tracks = [
            track(0, 1, "NLABC2600001", 0, &[(0, 1)]),
            track(61 * second, 2, "", 0x40, &[(0, 0), (2 * second + 588, 1)]),
            track(200 * second, 3, "", 0x80, &[(0, 1)]),
            track(300 * second, 170, "", 0, &[]),
        ];
        let text = cue_sheet_text(&sheet("1234567890123", true, &tracks), "a.wav");
        let expected = "\
CATALOG 1234567890123
FILE \"a.wav\" WAVE
  TRACK 01 AUDIO
    ISRC NLABC2600001
    INDEX 01 00:00:00
  TRACK 02 AUDIO
    FLAGS PRE
    INDEX 00 01:01:00
    INDEX 01 01:03:01
  TRACK 03 DATA
    INDEX 01 03:20:00
REM FLAC__lead-in 88200
REM FLAC__lead-out 170 13230000
";
        assert_eq!(text.as_deref(), Some(expected));
    }

    #[test]
    fn other_sheets_count_samples() {
        let tracks = [
            track(1_000, 1, "", 0, &[(5, 1)]),
            track(2_000, 255, "", 0, &[]),
        ];
        let text = cue_sheet_text(&sheet("", false, &tracks), "a.wav").unwrap();
        assert!(text.starts_with("FILE"), "{text}");
        assert!(text.contains("\n    INDEX 01 1005\n"), "{text}");
    }

    #[test]
    fn names_cannot_add_lines() {
        let tracks = [track(0, 170, "", 0, &[])];
        let data = sheet("12\n34", true, &tracks);
        let text = cue_sheet_text(&data, "a\"b\r\nTRACK\n.wav").unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(
            lines[..2],
            ["CATALOG 1234", "FILE \"a'b__TRACK_.wav\" WAVE"]
        );
        assert_eq!(lines.len(), 4);
    }

    #[test]
    fn incomplete_sheets_are_invalid() {
        let tracks = [track(0, 1, "", 0, &[(0, 1)]), track(100, 170, "", 0, &[])];
        let data = sheet("", true, &tracks);
        assert!(cue_sheet_text(&data, "a.wav").is_some());
        for length in 0..data.len() {
            assert_eq!(cue_sheet_text(&data[..length], "a.wav"), None);
        }
    }
}
