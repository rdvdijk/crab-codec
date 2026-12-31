//! Tags and pictures, stored in the same form as in FLAC files.

use crate::container::MetadataBlock;
use crate::error::Error;

/// Tags such as `TITLE=Clair de lune`.
///
/// Names are not case-sensitive and can occur more than once. The order is kept, and so are entries
/// that are not valid tags, which some programs write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tags {
    /// The program that wrote the tags or the audio.
    vendor: Vec<u8>,
    entries: Vec<Vec<u8>>,
}

impl Default for Tags {
    fn default() -> Self {
        Self::new()
    }
}

impl Tags {
    /// No tags, written by this library.
    #[must_use]
    pub fn new() -> Self {
        Self {
            vendor: concat!("crab-codec ", env!("CARGO_PKG_VERSION")).into(),
            entries: Vec::new(),
        }
    }

    /// Reads the data of a [`MetadataBlock::TAGS`] block, or returns `None` if it is invalid.
    pub fn parse(data: &[u8]) -> Option<Self> {
        let mut data = data;
        let vendor = take(&mut data, u32::from_le_bytes)?.to_vec();
        let count;
        (count, data) = data.split_first_chunk()?;
        let mut text = || take(&mut data, u32::from_le_bytes).map(<[u8]>::to_vec);
        let entries = (0..u32::from_le_bytes(*count))
            .map(|_| text())
            .collect::<Option<_>>()?;
        Some(Self { vendor, entries })
    }

    /// The tags in the form that a file stores.
    ///
    /// # Errors
    ///
    /// If they take 4 GiB or more.
    pub fn to_block(&self) -> Result<MetadataBlock, Error> {
        let mut data = Vec::new();
        put(&mut data, &self.vendor, u32::to_le_bytes)?;
        data.extend(length(self.entries.len())?.to_le_bytes());
        for entry in &self.entries {
            put(&mut data, entry, u32::to_le_bytes)?;
        }
        Ok(MetadataBlock {
            kind: MetadataBlock::TAGS,
            data,
        })
    }

    /// The name and value of every valid tag.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries.iter().filter_map(|entry| split(entry))
    }

    /// The values of all tags with a name.
    pub fn get<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.iter()
            .filter(move |(other, _)| other.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    }

    /// Adds a tag after the others.
    ///
    /// # Errors
    ///
    /// If the name is empty, or has other characters than printable ASCII without `=` and `~`.
    pub fn add(&mut self, name: &str, value: &str) -> Result<(), Error> {
        let is_allowed = |byte| matches!(byte, b' '..=b'}') && byte != b'=';
        if name.is_empty() || !name.bytes().all(is_allowed) {
            return Err(Error::InvalidInput(
                "a tag name must have printable ASCII characters other than = and ~",
            ));
        }
        self.entries.push(format!("{name}={value}").into_bytes());
        Ok(())
    }

    /// Removes all tags with a name.
    pub fn remove(&mut self, name: &str) {
        self.entries.retain(|entry| {
            split(entry).is_none_or(|(other, _)| !other.eq_ignore_ascii_case(name))
        });
    }
}

fn split(entry: &[u8]) -> Option<(&str, &str)> {
    str::from_utf8(entry).ok()?.split_once('=')
}

/// A picture, such as the cover of an album.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Picture {
    /// What the picture shows, with the numbers that FLAC and ID3 use. 3 is the front cover.
    pub picture_type: u32,
    /// Such as `image/png`.
    pub mime_type: String,
    /// Free text.
    pub description: String,
    /// In pixels. 0 if unknown, like the other numbers below.
    pub width: u32,
    /// In pixels.
    pub height: u32,
    /// Of all colors together.
    pub bits_per_pixel: u32,
    /// The size of the palette, for pictures that have one.
    pub colors: u32,
    /// The contents of the image file.
    pub data: Vec<u8>,
}

impl Picture {
    /// The `picture_type` of the front cover.
    pub const FRONT_COVER: u32 = 3;

    /// Takes the contents of a PNG or JPEG file.
    ///
    /// # Errors
    ///
    /// If it is another kind of file.
    pub fn from_image(picture_type: u32, data: Vec<u8>) -> Result<Self, Error> {
        let image = png(&data)
            .or_else(|| jpeg(&data))
            .ok_or(Error::InvalidInput("the picture is not a PNG or JPEG file"))?;
        Ok(Self {
            picture_type,
            mime_type: image.mime_type.into(),
            description: String::new(),
            width: image.width,
            height: image.height,
            bits_per_pixel: image.bits_per_pixel,
            colors: image.colors,
            data,
        })
    }

    /// Reads the data of a [`MetadataBlock::PICTURE`] block, or returns `None` if it is invalid.
    pub fn parse(data: &[u8]) -> Option<Self> {
        let mut data = data;
        let picture_type = number(&mut data)?;
        let mut text = || {
            let bytes = take(&mut data, u32::from_be_bytes)?;
            Some(String::from_utf8_lossy(bytes).into_owned())
        };
        Some(Self {
            picture_type,
            mime_type: text()?,
            description: text()?,
            width: number(&mut data)?,
            height: number(&mut data)?,
            bits_per_pixel: number(&mut data)?,
            colors: number(&mut data)?,
            data: take(&mut data, u32::from_be_bytes)?.to_vec(),
        })
    }

    /// The picture in the form that a file stores.
    ///
    /// # Errors
    ///
    /// If it takes 4 GiB or more.
    pub fn to_block(&self) -> Result<MetadataBlock, Error> {
        let mut data = self.picture_type.to_be_bytes().to_vec();
        put(&mut data, self.mime_type.as_bytes(), u32::to_be_bytes)?;
        put(&mut data, self.description.as_bytes(), u32::to_be_bytes)?;
        for number in [self.width, self.height, self.bits_per_pixel, self.colors] {
            data.extend(number.to_be_bytes());
        }
        put(&mut data, &self.data, u32::to_be_bytes)?;
        Ok(MetadataBlock {
            kind: MetadataBlock::PICTURE,
            data,
        })
    }
}

struct Image {
    mime_type: &'static str,
    width: u32,
    height: u32,
    bits_per_pixel: u32,
    colors: u32,
}

fn png(data: &[u8]) -> Option<Image> {
    const PALETTE: u8 = 3;
    let mut rest = data.strip_prefix(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")?;
    let width = number(&mut rest)?;
    let height = number(&mut rest)?;
    let &[depth, color_type, ..] = rest else {
        return None;
    };
    let (samples, colors) = match color_type {
        PALETTE => (1, palette_size(rest.get(9..)?)),
        2 => (3, 0),
        4 => (2, 0),
        6 => (4, 0),
        _ => (1, 0),
    };
    // Entries of a palette always have 8 bits for each of 3 colours.
    let bits_per_pixel = match color_type {
        PALETTE => 24,
        _ => u32::from(depth) * samples,
    };
    Some(Image {
        mime_type: "image/png",
        width,
        height,
        bits_per_pixel,
        colors,
    })
}

/// `chunks` starts after the contents and the checksum of the first PNG chunk.
fn palette_size(mut chunks: &[u8]) -> u32 {
    while let Some(length) = number(&mut chunks) {
        if chunks.starts_with(b"PLTE") {
            return length / 3;
        }
        let Some(rest) = chunks.get(8_usize.saturating_add(length as usize)..) else {
            break;
        };
        chunks = rest;
    }
    0
}

fn jpeg(data: &[u8]) -> Option<Image> {
    let mut rest = data.strip_prefix(&[0xFF, 0xD8])?;
    loop {
        let (&[0xFF, marker], segment) = rest.split_first_chunk()? else {
            return None;
        };
        match marker {
            // Any marker can have extra FF bytes before it.
            0xFF => rest = &rest[1..],
            // Start of frame. C4, C8 and CC in this range have another meaning.
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => {
                let &[_, _, depth, h1, h2, w1, w2, components, ..] = segment else {
                    return None;
                };
                return Some(Image {
                    mime_type: "image/jpeg",
                    width: u16::from_be_bytes([w1, w2]).into(),
                    height: u16::from_be_bytes([h1, h2]).into(),
                    bits_per_pixel: u32::from(depth) * u32::from(components),
                    colors: 0,
                });
            }
            _ => {
                let length = u16::from_be_bytes(*segment.first_chunk()?);
                rest = segment.get(usize::from(length)..)?;
                if length < 2 {
                    return None;
                }
            }
        }
    }
}

fn number(data: &mut &[u8]) -> Option<u32> {
    take_array(data).map(|bytes| u32::from_be_bytes(*bytes))
}

pub fn take_array<'a, const N: usize>(data: &mut &'a [u8]) -> Option<&'a [u8; N]> {
    let (taken, rest) = data.split_first_chunk()?;
    *data = rest;
    Some(taken)
}

/// Takes bytes that follow their own length.
fn take<'a>(data: &mut &'a [u8], length: fn([u8; 4]) -> u32) -> Option<&'a [u8]> {
    let (count, rest) = data.split_first_chunk()?;
    let (taken, rest) = rest.split_at_checked(length(*count) as usize)?;
    *data = rest;
    Some(taken)
}

fn put(out: &mut Vec<u8>, bytes: &[u8], to_bytes: fn(u32) -> [u8; 4]) -> Result<(), Error> {
    out.extend(to_bytes(length(bytes.len())?));
    out.extend(bytes);
    Ok(())
}

/// The length of a metadata block or a part of it.
pub fn length(length: usize) -> Result<u32, Error> {
    u32::try_from(length).map_err(|_| Error::InvalidInput("a metadata block is too large"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_can_be_edited() {
        let mut tags = Tags::new();
        tags.add("ARTIST", "First").unwrap();
        tags.add("Title", "a=b, é").unwrap();
        tags.add("artist", "").unwrap();
        tags.entries.push(b"no separator".to_vec());
        tags.entries.push(b"BAD=\xFF".to_vec());
        for name in ["", "A=B", "A\nB", "é", "~"] {
            assert!(tags.add(name, "x").is_err());
        }

        let mut tags = Tags::parse(&tags.to_block().unwrap().data).unwrap();
        assert_eq!(tags.get("Artist").collect::<Vec<_>>(), ["First", ""]);
        assert_eq!(tags.get("TITLE").collect::<Vec<_>>(), ["a=b, é"]);
        tags.remove("aRTIST");
        assert_eq!(tags.iter().collect::<Vec<_>>(), [("Title", "a=b, é")]);
        assert_eq!(tags.entries.len(), 3);
    }

    #[test]
    fn damaged_blocks_are_refused() {
        let mut tags = Tags::new();
        tags.add("TITLE", "x").unwrap();
        let mut picture = Vec::from(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x02\0\0\0\x03\x08\x06");
        picture.extend([0; 7]);
        let picture = Picture::from_image(Picture::FRONT_COVER, picture).unwrap();
        assert_eq!((picture.width, picture.height), (2, 3));
        assert_eq!((picture.bits_per_pixel, picture.colors), (32, 0));

        let tags = tags.to_block().unwrap().data;
        let picture = picture.to_block().unwrap().data;
        assert!(Tags::parse(&tags).is_some() && Picture::parse(&picture).is_some());
        assert!((0..tags.len()).all(|end| Tags::parse(&tags[..end]).is_none()));
        assert!((0..picture.len()).all(|end| Picture::parse(&picture[..end]).is_none()));
        assert!(Tags::parse(&[0xFF; 100]).is_none());
        assert!(Tags::parse(&[0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF]).is_none());
    }

    #[test]
    fn images_are_measured() {
        let mut png = Vec::from(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x01\0\0\0\0\x03\x08\x03\0\0\0");
        png.extend(b"crc.\0\0\0\x01gAMAxcrc.\0\0\0\x06PLTE012345crc.");
        let image = Picture::from_image(0, png).unwrap();
        assert_eq!((image.width, image.height), (256, 3));
        assert_eq!((image.bits_per_pixel, image.colors), (24, 2));

        let jpeg = b"\xFF\xD8\xFF\xE0\0\x04ab\xFF\xFF\xC2\0\x11\x08\x01\x02\x03\x04\x03rest";
        let image = Picture::from_image(0, jpeg.to_vec()).unwrap();
        assert_eq!((image.width, image.height), (0x304, 0x102));
        assert_eq!(image.mime_type, "image/jpeg");
        for end in 0..19 {
            assert!(Picture::from_image(0, jpeg[..end].to_vec()).is_err());
        }
    }
}
