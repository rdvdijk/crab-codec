//! The command `tag`.

use crate::files::{OutputFile, is_pipe};
use crate::info::{print, printable};
use crate::terminal::show;
use crate::{DEFAULT_PADDING, Result};
use clap::Args;
use crab_codec::{
    Decoder, MetadataBlock, Picture, Tags, copy_with_metadata, cue_sheet_text, replace_metadata,
};
use std::fs::{self, File, OpenOptions};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};

/// Without options, this shows the tags. Changes happen in the order of the options below.
#[derive(Args)]
pub struct TagArgs {
    /// CRAB files to show or change
    #[arg(required = true, value_name = "FILE")]
    files: Vec<PathBuf>,
    /// Remove all tags
    #[arg(long)]
    remove_all: bool,
    /// Remove all tags with this name
    #[arg(long, value_name = "NAME")]
    remove: Vec<String>,
    /// Set a tag, and remove others with the same name
    #[arg(long, value_name = "NAME=VALUE", value_parser = parse_tag)]
    set: Vec<(String, String)>,
    /// Add a tag, and keep others with the same name
    #[arg(long, value_name = "NAME=VALUE", value_parser = parse_tag)]
    add: Vec<(String, String)>,
    /// Add the tags in a text file with one NAME=VALUE on each line
    #[arg(long, value_name = "FILE")]
    import_tags: Option<PathBuf>,
    /// Remove all pictures
    #[arg(long)]
    remove_pictures: bool,
    /// Set the front cover to a PNG or JPEG file
    #[arg(long, value_name = "FILE")]
    import_picture: Option<PathBuf>,
    /// Write the tags to a text file that metaflac can import, or - for standard output
    #[arg(long, value_name = "FILE")]
    export_tags: Option<PathBuf>,
    /// Write the front cover to a file, or the first picture if there is no front cover
    #[arg(long, value_name = "FILE")]
    export_picture: Option<PathBuf>,
    /// Write the cue sheet to a text file, or - for standard output
    #[arg(long, value_name = "FILE")]
    export_cue_sheet: Option<PathBuf>,
    /// Replace files that already exist when exporting
    #[arg(short, long)]
    force: bool,
}

impl TagArgs {
    fn changes_something(&self) -> bool {
        self.remove_all
            || !self.remove.is_empty()
            || !self.set.is_empty()
            || !self.add.is_empty()
            || self.import_tags.is_some()
            || self.remove_pictures
            || self.import_picture.is_some()
    }

    fn exports_something(&self) -> bool {
        self.export_tags.is_some()
            || self.export_picture.is_some()
            || self.export_cue_sheet.is_some()
    }
}

fn parse_tag(text: &str) -> std::result::Result<(String, String), String> {
    let (name, value) = text.split_once('=').ok_or("expected NAME=VALUE")?;
    Tags::new()
        .add(name, value)
        .map_err(|error| error.to_string())?;
    Ok((name.into(), value.into()))
}

pub fn tag(args: &TagArgs) -> Result<bool> {
    if args.exports_something() && args.files.len() > 1 {
        return Err("only one file can be exported at a time".into());
    }
    // Read once, before anything changes.
    let imported = match &args.import_tags {
        Some(path) => read_tags(path).map_err(|error| in_file(path, &error))?,
        None => Vec::new(),
    };
    let cover = match &args.import_picture {
        Some(path) => {
            let picture = fs::read(path)
                .map_err(Into::into)
                .and_then(|data| Picture::from_image(Picture::FRONT_COVER, data))
                .and_then(|picture| picture.to_block())
                .map_err(|error| in_file(path, &error))?;
            Some(picture)
        }
        None => None,
    };

    let mut went_well = true;
    for path in &args.files {
        if let Err(error) = handle(path, args, &imported, cover.as_ref()) {
            show(&format!("crab: {}: {error}\n", path.display()));
            went_well = false;
        }
    }
    Ok(went_well)
}

fn in_file(path: &Path, error: &dyn std::fmt::Display) -> String {
    format!("{}: {error}", path.display())
}

fn read_tags(path: &Path) -> std::result::Result<Vec<(String, String)>, String> {
    let text = fs::read_to_string(path).map_err(|error| error.to_string())?;
    // Some Windows programs start text files with this mark.
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
    let lines = text.lines().filter(|line| !line.trim().is_empty());
    lines
        .map(|line| parse_tag(line).map_err(|error| format!("{line:?}: {error}")))
        .collect()
}

/// Like `update_metadata` of the library, but Ctrl+C removes the unfinished file.
fn write_metadata(path: &Path, blocks: &[MetadataBlock]) -> Result<()> {
    // A symbolic link must stay a link.
    let path = fs::canonicalize(path)?;
    let mut file = OpenOptions::new().read(true).write(true).open(&path)?;
    if replace_metadata(&mut file, blocks)? {
        return Ok(());
    }
    let mut output = OutputFile::create(&path, true)?;
    copy_with_metadata(&file, &mut output, blocks, DEFAULT_PADDING as usize)?;
    output.set_permissions(file.metadata()?.permissions())?;
    // Windows does not always allow replacing open files.
    drop(file);
    output.finish(None)
}

fn handle(
    path: &Path,
    args: &TagArgs,
    imported: &[(String, String)],
    cover: Option<&MetadataBlock>,
) -> Result<()> {
    let decoder = Decoder::new(File::open(path)?)?;
    let mut blocks = decoder.metadata().to_vec();
    if args.changes_something() {
        if !decoder.metadata_is_intact() {
            return Err("the metadata is damaged, so it cannot be changed".into());
        }
        drop(decoder);
        change_tags(&mut blocks, args, imported)?;
        change_pictures(&mut blocks, args, cover);
        write_metadata(path, &blocks)?;
    }

    let find = |kind| {
        let mut blocks = blocks.iter();
        blocks.find(move |block: &&MetadataBlock| block.kind == kind)
    };
    let tags = match find(MetadataBlock::TAGS) {
        Some(block) => Tags::parse(&block.data).ok_or("the tags are invalid")?,
        None => Tags::new(),
    };
    let mut left_out = Vec::new();
    if let Some(target) = &args.export_tags {
        let mut lines = String::new();
        for (name, value) in tags.iter() {
            // A second line would be read as another tag.
            if value.contains(['\n', '\r']) {
                left_out.push(name);
            } else {
                lines += &format!("{name}={value}\n");
            }
        }
        export(target, lines.as_bytes(), args.force)?;
    }
    if let Some(target) = &args.export_picture {
        let pictures = blocks
            .iter()
            .filter(|block| block.kind == MetadataBlock::PICTURE);
        let pictures: Vec<_> = pictures
            .filter_map(|block| Picture::parse(&block.data))
            .collect();
        let picture = pictures
            .iter()
            .find(|picture| picture.picture_type == Picture::FRONT_COVER)
            .or(pictures.first())
            .ok_or("there is no picture")?;
        export(target, &picture.data, args.force)?;
    }
    if let Some(target) = &args.export_cue_sheet {
        let block = find(MetadataBlock::CUE_SHEET).ok_or("there is no cue sheet")?;
        let audio = path.with_extension("wav");
        let audio = audio.file_name().unwrap_or_default().to_string_lossy();
        let text = cue_sheet_text(&block.data, &audio).ok_or("the cue sheet is invalid")?;
        export(target, text.as_bytes(), args.force)?;
    }
    if !args.changes_something() && !args.exports_something() {
        let mut out = String::new();
        if args.files.len() > 1 {
            out += &format!("{}\n", path.display());
        }
        for (name, value) in tags.iter() {
            out += &printable(&format!("{name}={value}"));
            out.push('\n');
        }
        print(out.as_bytes())?;
    }
    if !left_out.is_empty() {
        let names = left_out.join(", ");
        return Err(format!(
            "exported without {names}, because the text file cannot hold values of several lines"
        )
        .into());
    }
    Ok(())
}

fn change_tags(
    blocks: &mut Vec<MetadataBlock>,
    args: &TagArgs,
    imported: &[(String, String)],
) -> Result<()> {
    let at = blocks
        .iter()
        .position(|block| block.kind == MetadataBlock::TAGS);
    let mut tags = match at {
        Some(at) if !args.remove_all => {
            Tags::parse(&blocks[at].data).ok_or("the tags are invalid. Use --remove-all first")?
        }
        _ => Tags::new(),
    };
    for name in &args.remove {
        tags.remove(name);
    }
    for (name, _) in &args.set {
        tags.remove(name);
    }
    for (name, value) in args.set.iter().chain(&args.add).chain(imported) {
        tags.add(name, value)?;
    }
    let block = tags.to_block()?;
    match at {
        Some(at) => blocks[at] = block,
        None if tags.iter().next().is_some() => blocks.insert(0, block),
        None => {}
    }
    Ok(())
}

fn change_pictures(blocks: &mut Vec<MetadataBlock>, args: &TagArgs, cover: Option<&MetadataBlock>) {
    let is_picture = |block: &MetadataBlock| block.kind == MetadataBlock::PICTURE;
    if args.remove_pictures {
        blocks.retain(|block| !is_picture(block));
    }
    if let Some(cover) = cover {
        let is_cover = |block: &MetadataBlock| {
            is_picture(block)
                && Picture::parse(&block.data)
                    .is_some_and(|picture| picture.picture_type == Picture::FRONT_COVER)
        };
        blocks.retain(|block| !is_cover(block));
        blocks.push(cover.clone());
    }
}

fn export(target: &Path, bytes: &[u8], force: bool) -> Result<()> {
    if is_pipe(target) && io::stdout().is_terminal() {
        let text = String::from_utf8_lossy(bytes);
        for line in text.lines() {
            print(format!("{}\n", printable(line)).as_bytes())?;
        }
        return Ok(());
    }
    let mut output = OutputFile::create(target, force)?;
    output.write_all(bytes)?;
    output.finish(None)
}
