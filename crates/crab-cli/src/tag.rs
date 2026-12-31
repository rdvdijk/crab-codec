//! The command `tag`.

use crate::files::{Location, OutputFile, comparable, is_same_file};
use crate::info::print;
use crate::terminal::{printable, show_line};
use crate::{DEFAULT_PADDING, Result};
use clap::Args;
use crab_codec::{
    Decoder, MetadataBlock, Picture, Tags, copy_with_metadata, cue_sheet_text, replace_metadata,
};
use std::collections::HashSet;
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
    export_tags: Option<Location>,
    /// Write the front cover to a file, or the first picture if there is no front cover
    #[arg(long, value_name = "FILE")]
    export_picture: Option<Location>,
    /// Write the cue sheet to a text file, or - for standard output
    #[arg(long, value_name = "FILE")]
    export_cue_sheet: Option<Location>,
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
    check_exports(args)?;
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
            show_line(&format!("crab: {}: {error}", path.display()));
            went_well = false;
        }
    }
    Ok(went_well)
}

/// Fails if an export would replace the input or another export.
fn check_exports(args: &TagArgs) -> Result<()> {
    let targets = [
        &args.export_tags,
        &args.export_picture,
        &args.export_cue_sheet,
    ];
    let mut seen = HashSet::new();
    for path in targets.into_iter().flatten().filter_map(Location::file) {
        let shown = path.display();
        if args.files.iter().any(|input| is_same_file(input, path)) {
            return Err(format!("{shown}: the export would replace the input").into());
        }
        if !seen.insert(comparable(path)) {
            return Err(format!("{shown}: the exports would replace each other").into());
        }
    }
    Ok(())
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
    let mut output = OutputFile::create(&Location::File(path), true)?;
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

    let tags = match find(&blocks, MetadataBlock::TAGS) {
        Some(block) => Tags::parse(&block.data).ok_or("the tags are invalid")?,
        None => Tags::new(),
    };
    if !args.changes_something() && !args.exports_something() {
        return show_tags(path, &tags, args.files.len() > 1);
    }
    let mut left_out = Vec::new();
    if let Some(target) = &args.export_tags {
        left_out = export_tags(&tags, target, args.force)?;
    }
    if let Some(target) = &args.export_picture {
        export_picture(&blocks, target, args.force)?;
    }
    if let Some(target) = &args.export_cue_sheet {
        export_cue_sheet(&blocks, path, target, args.force)?;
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

fn find(blocks: &[MetadataBlock], kind: u8) -> Option<&MetadataBlock> {
    blocks.iter().find(|block| block.kind == kind)
}

fn show_tags(path: &Path, tags: &Tags, with_name: bool) -> Result<()> {
    let mut out = String::new();
    if with_name {
        out += &printable(&path.to_string_lossy());
        out.push('\n');
    }
    for (name, value) in tags.iter() {
        out += &printable(&format!("{name}={value}"));
        out.push('\n');
    }
    print(out.as_bytes())?;
    Ok(())
}

/// Returns the names of the tags that the file cannot hold.
fn export_tags<'a>(tags: &'a Tags, target: &Location, force: bool) -> Result<Vec<&'a str>> {
    let mut lines = String::new();
    let mut left_out = Vec::new();
    for (name, value) in tags.iter() {
        // A second line would be read as another tag.
        if value.contains(['\n', '\r']) {
            left_out.push(name);
        } else {
            lines += &format!("{name}={value}\n");
        }
    }
    export(target, lines.as_bytes(), force)?;
    Ok(left_out)
}

/// The front cover, or the first picture if there is none.
fn export_picture(blocks: &[MetadataBlock], target: &Location, force: bool) -> Result<()> {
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
    export(target, &picture.data, force)
}

fn export_cue_sheet(
    blocks: &[MetadataBlock],
    path: &Path,
    target: &Location,
    force: bool,
) -> Result<()> {
    let block = find(blocks, MetadataBlock::CUE_SHEET).ok_or("there is no cue sheet")?;
    let audio = path.with_extension("wav");
    let audio = audio.file_name().unwrap_or_default().to_string_lossy();
    let text = cue_sheet_text(&block.data, &audio).ok_or("the cue sheet is invalid")?;
    export(target, text.as_bytes(), force)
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

fn export(target: &Location, bytes: &[u8], force: bool) -> Result<()> {
    if *target == Location::Standard && io::stdout().is_terminal() {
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
