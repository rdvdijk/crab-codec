//! Cue sheets, which describe the tracks of a CD that is stored as one file.

/// Samples per channel in a CD frame, the unit of time in a cue sheet.
const CD_FRAME: u64 = 588;

/// Turns the data of a [`MetadataBlock::CUE_SHEET`](crate::MetadataBlock::CUE_SHEET) block into the
/// text of a `.cue` file, or returns `None` if it is invalid.
///
/// The text says that the audio is in the WAV file `file_name`.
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
    lines.push(format!("FILE \"{}\" WAVE", file_name.replace('"', "'")));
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

fn take<'a, const N: usize>(data: &mut &'a [u8]) -> Option<&'a [u8; N]> {
    let (taken, rest) = data.split_first_chunk()?;
    *data = rest;
    Some(taken)
}

/// The part before the zeros at the end, without characters that would break the lines.
fn text(bytes: &[u8]) -> String {
    let printable = bytes.iter().take_while(|&&byte| byte != 0);
    printable
        .filter(|byte| byte.is_ascii_graphic())
        .map(|&byte| char::from(byte))
        .collect()
}
