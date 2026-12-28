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
///
/// If the program is stopped, the unfinished new file stays behind. To prevent that, use
/// [`replace_metadata`] and [`copy_with_metadata`] with a file of your own.
pub fn update_metadata(path: &Path, blocks: &[MetadataBlock], padding: usize) -> Result<(), Error> {
    // A symbolic link must stay a link.
    let path = fs::canonicalize(path)?;
    let mut file = OpenOptions::new().read(true).write(true).open(&path)?;
    if replace_metadata(&mut file, blocks)? {
        return Ok(());
    }

    let new_path = path.with_added_extension(format!("{}.tmp", std::process::id()));
    let mut new_file = File::create_new(&new_path)?;
    let result = rewrite(&mut file, &mut new_file, blocks, padding);
    // Windows does not always allow replacing or renaming open files.
    drop((file, new_file));
    let result = result.and_then(|()| Ok(fs::rename(&new_path, &path)?));
    if result.is_err() {
        // The first error says more than one from this.
        let _ = fs::remove_file(&new_path);
    }
    result
}

fn rewrite(
    file: &mut File,
    new_file: &mut File,
    blocks: &[MetadataBlock],
    padding: usize,
) -> Result<(), Error> {
    copy_with_metadata(&mut *file, &mut *new_file, blocks, padding)?;
    new_file.set_permissions(file.metadata()?.permissions())?;
    new_file.sync_all()?;
    Ok(())
}

/// Replaces all metadata in the file itself, except its padding, if there is enough room for it.
///
/// Returns whether there was. If not, the file is unchanged, and [`copy_with_metadata`] can make a
/// new one. The file must be open for reading and writing.
pub fn replace_metadata(file: &mut File, blocks: &[MetadataBlock]) -> Result<bool, Error> {
    let room = audio_start(&mut *file)? - FileHeader::BYTES as u64;
    let mut blocks = without_padding(blocks);
    let needed = MetadataBlock::write_all(&blocks)?.len() as u64;
    let Some(left) = room.checked_sub(needed) else {
        return Ok(false);
    };
    if left > 0 {
        let Some(padding) = left.checked_sub(MetadataBlock::HEADER_BYTES as u64) else {
            return Ok(false);
        };
        blocks.push(MetadataBlock::padding(padding as usize));
    }
    file.seek(SeekFrom::Start(FileHeader::BYTES as u64))?;
    file.write_all(&MetadataBlock::write_all(&blocks)?)?;
    file.sync_all()?;
    Ok(true)
}

/// Copies a `.crab` file with other metadata, and with `padding` bytes of room for later changes.
pub fn copy_with_metadata(
    mut input: impl Read + Seek,
    mut output: impl Write,
    blocks: &[MetadataBlock],
    padding: usize,
) -> Result<(), Error> {
    let audio_start = audio_start(&mut input)?;
    let mut blocks = without_padding(blocks);
    blocks.push(MetadataBlock::padding(padding));
    let metadata = MetadataBlock::write_all(&blocks)?;

    let mut header = [0; FileHeader::BYTES];
    input.rewind()?;
    input.read_exact(&mut header)?;
    output.write_all(&header)?;
    output.write_all(&metadata)?;
    input.seek(SeekFrom::Start(audio_start))?;
    io::copy(&mut BufReader::new(input), &mut output)?;
    output.flush()?;
    Ok(())
}

/// Fails if the metadata is damaged, because what is left of it would be lost.
fn audio_start(mut input: impl Read + Seek) -> Result<u64, Error> {
    input.rewind()?;
    let decoder = Decoder::new(input)?;
    if !decoder.metadata_is_intact() {
        return Err(Error::DamagedMetadata);
    }
    Ok(decoder.audio_start())
}

fn without_padding(blocks: &[MetadataBlock]) -> Vec<MetadataBlock> {
    let blocks = blocks.iter();
    blocks
        .filter(|block| block.kind != MetadataBlock::PADDING)
        .cloned()
        .collect()
}
