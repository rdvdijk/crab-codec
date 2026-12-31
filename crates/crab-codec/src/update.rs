//! Changing the metadata of a file without encoding it again.

use crate::container::{METADATA_START, MetadataBlock};
use crate::decoder::Decoder;
use crate::error::Error;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Replaces all metadata of a `.crab` file, except its padding.
///
/// This writes only the metadata if there is enough room for it. If not, it writes a new file with
/// `padding` bytes of room, and replaces the old one when it is complete. If the first way is
/// interrupted, tags may be lost, but not the audio or the data that restores the original file.
///
/// Start from [`Decoder::metadata`] to keep the blocks that should not change.
///
/// If the program is stopped, the unfinished new file stays behind. To prevent that, use
/// [`replace_metadata`] and [`copy_with_metadata`] with a file of your own.
///
/// # Errors
///
/// If reading or writing fails, or if the file header, the present metadata or `blocks` is invalid.
pub fn update_metadata(path: &Path, blocks: &[MetadataBlock], padding: usize) -> Result<(), Error> {
    // A symbolic link must stay a link.
    let path = fs::canonicalize(path)?;
    let mut file = OpenOptions::new().read(true).write(true).open(&path)?;
    if replace_metadata(&mut file, blocks)? {
        return Ok(());
    }

    let (new_path, mut new_file) = create_near(&path)?;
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

/// Creates a file in the same folder, with a name that does not exist yet.
fn create_near(path: &Path) -> io::Result<(PathBuf, File)> {
    const ATTEMPTS: u32 = 1_000;
    let mut number = 0;
    loop {
        // Not based on the name of the file, which may already have the greatest length.
        let new_path = path.with_file_name(format!(".crab-{}-{number}.tmp", std::process::id()));
        match File::create_new(&new_path) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && number < ATTEMPTS => {
                number += 1;
            }
            result => return Ok((new_path, result?)),
        }
    }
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
///
/// # Errors
///
/// The same as for [`update_metadata`].
pub fn replace_metadata(file: &mut File, blocks: &[MetadataBlock]) -> Result<bool, Error> {
    let room = audio_start(&mut *file)? - METADATA_START as u64;
    let mut blocks = in_safe_order(blocks);
    let Some(kept) = original_file_bytes(file, &blocks)? else {
        return Ok(false);
    };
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
    file.seek(SeekFrom::Start((METADATA_START + kept) as u64))?;
    file.write_all(&MetadataBlock::write_all(&blocks)?[kept..])?;
    file.sync_all()?;
    Ok(true)
}

/// The number of bytes of metadata to leave alone, because they restore the original file.
///
/// `None` if that data is not at the start of the metadata yet, or changes. Writing it in place
/// could lose it if the computer stops halfway.
fn original_file_bytes(file: &mut File, blocks: &[MetadataBlock]) -> Result<Option<usize>, Error> {
    let is_original = |block: &&MetadataBlock| block.kind == MetadataBlock::ORIGINAL_FILE;
    file.rewind()?;
    let before = Decoder::new(&mut *file)?;
    let had_original = before
        .metadata_block(MetadataBlock::ORIGINAL_FILE)
        .is_some();
    let Some(original) = blocks.first().filter(is_original) else {
        return Ok((!had_original).then_some(0));
    };
    let mut expected = MetadataBlock::write_all(std::slice::from_ref(original))?;
    expected.truncate(MetadataBlock::HEADER_BYTES + original.data.len());
    let mut present = vec![0; expected.len()];
    file.seek(SeekFrom::Start(METADATA_START as u64))?;
    let is_same = file.read_exact(&mut present).is_ok() && present == expected;
    Ok(is_same.then_some(expected.len()))
}

/// Copies a `.crab` file with other metadata, and with `padding` bytes of room for later changes.
///
/// # Errors
///
/// The same as for [`update_metadata`].
pub fn copy_with_metadata(
    mut input: impl Read + Seek,
    mut output: impl Write,
    blocks: &[MetadataBlock],
    padding: usize,
) -> Result<(), Error> {
    let audio_start = audio_start(&mut input)?;
    let mut blocks = in_safe_order(blocks);
    blocks.push(MetadataBlock::padding(padding));
    let metadata = MetadataBlock::write_all(&blocks)?;

    let mut start = [0; METADATA_START];
    input.rewind()?;
    input.read_exact(&mut start)?;
    output.write_all(&start)?;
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

/// All blocks except padding, with the original file first, where later changes do not move it.
fn in_safe_order(blocks: &[MetadataBlock]) -> Vec<MetadataBlock> {
    let blocks = blocks.iter();
    let mut blocks: Vec<_> = blocks
        .filter(|block| block.kind != MetadataBlock::PADDING)
        .cloned()
        .collect();
    blocks.sort_by_key(|block| block.kind != MetadataBlock::ORIGINAL_FILE);
    blocks
}
