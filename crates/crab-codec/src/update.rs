//! Changing the metadata of a file without encoding it again.

use crate::container::{FileHeader, MetadataBlock};
use crate::decoder::Decoder;
use crate::error::Error;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// Replaces all metadata of a `.crab` file, except its padding.
///
/// This writes only the metadata if there is enough room for it. If not, it writes a new file with
/// `padding` bytes of room, and replaces the old one when it is complete. If the first way is
/// interrupted, tags may be lost, but not the audio.
///
/// Start from [`Decoder::metadata`] to keep the blocks that should not change.
pub fn update_metadata(path: &Path, blocks: &[MetadataBlock], padding: usize) -> Result<(), Error> {
    // A symbolic link must stay a link.
    let path = fs::canonicalize(path)?;
    let mut file = OpenOptions::new().read(true).write(true).open(&path)?;
    let decoder = Decoder::new(&mut file)?;
    if !decoder.metadata_is_intact() {
        return Err(Error::DamagedMetadata);
    }
    let audio_start = decoder.audio_start();
    drop(decoder);
    let mut blocks: Vec<_> = blocks
        .iter()
        .filter(|block| block.kind != MetadataBlock::PADDING)
        .cloned()
        .collect();

    let start = FileHeader::BYTES as u64;
    let room = (audio_start - start) as usize;
    let needed = MetadataBlock::write_all(&blocks)?.len();
    if let Some(left) = room.checked_sub(needed)
        && (left == 0 || left >= MetadataBlock::HEADER_BYTES)
    {
        if left > 0 {
            blocks.push(MetadataBlock::padding(left - MetadataBlock::HEADER_BYTES));
        }
        file.seek(SeekFrom::Start(start))?;
        file.write_all(&MetadataBlock::write_all(&blocks)?)?;
        file.sync_all()?;
        return Ok(());
    }

    blocks.push(MetadataBlock::padding(padding));
    let metadata = MetadataBlock::write_all(&blocks)?;
    let new_path = path.with_added_extension(format!("{}.tmp", std::process::id()));
    let mut new_file = File::create_new(&new_path)?;
    let result = rewrite(&mut file, &mut new_file, &metadata, audio_start);
    // Windows does not always allow replacing or renaming open files.
    drop((file, new_file));
    let result = result.and_then(|()| fs::rename(&new_path, &path));
    if result.is_err() {
        // The first error says more than one from this.
        let _ = fs::remove_file(&new_path);
    }
    Ok(result?)
}

fn rewrite(
    file: &mut File,
    new_file: &mut File,
    metadata: &[u8],
    audio_start: u64,
) -> io::Result<()> {
    let mut header = [0; FileHeader::BYTES];
    file.rewind()?;
    file.read_exact(&mut header)?;
    new_file.write_all(&header)?;
    new_file.write_all(metadata)?;
    file.seek(SeekFrom::Start(audio_start))?;
    io::copy(&mut BufReader::new(&mut *file), new_file)?;
    new_file.set_permissions(file.metadata()?.permissions())?;
    new_file.sync_all()
}
