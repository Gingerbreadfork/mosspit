//! Images and text files attached to a person's message: what can be attached, and the text
//! a model receives for them.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::AttachmentId;

pub const MAX_ATTACHMENTS: usize = 10;
pub const MAX_IMAGE_BYTES: u64 = 1_500_000;
/// All the images on one message together.
pub const MAX_IMAGES_BYTES: u64 = 6_000_000;
pub const MAX_TEXT_BYTES: u64 = 200_000;
const MAX_NAME_CHARS: usize = 200;

pub const TOO_MANY: &str = "A message can carry up to 10 attachments.";
pub const TOO_LARGE_TOGETHER: &str =
    "These images are too large to send together. Remove one and try again.";
pub const TOO_LARGE_WAITING: &str =
    "These messages are too large to send together. Remove an attachment and try again.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AttachmentKind {
    /// A PNG or JPEG image, sent to the model as an image.
    Image,
    /// A UTF-8 text file, sent to the model as text after the person's words.
    Text,
}

/// An attachment as it is stored with a message and shown. Its bytes are kept apart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Attachment {
    pub id: AttachmentId,
    pub kind: AttachmentKind,
    pub name: String,
    pub media_type: String,
    /// In bytes.
    pub size: u64,
    /// In pixels, for an image.
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// What checking a file found it to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    pub kind: AttachmentKind,
    pub name: String,
    pub media_type: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Decides whether a file can be attached and what it is, from its bytes. `media_type` is the
/// type the file came with and only tells an image that failed to read from other files.
/// The error is the sentence the person reads.
pub fn check(name: &str, media_type: &str, bytes: &[u8]) -> Result<Checked, String> {
    let name = tidy_name(name);
    let size = bytes.len() as u64;
    if let Some((found, width, height)) = image_info(bytes) {
        if size > MAX_IMAGE_BYTES {
            return Err(format!(
                "{name} is too large to attach. Images can be up to 1.5 MB."
            ));
        }
        return Ok(Checked {
            kind: AttachmentKind::Image,
            name,
            media_type: found.to_owned(),
            width: Some(width),
            height: Some(height),
        });
    }
    let declared = media_type.trim().to_ascii_lowercase();
    if matches!(declared.as_str(), "image/png" | "image/jpeg" | "image/jpg") {
        return Err(format!("{name} couldn't be read as an image."));
    }
    // Other image types are turned into PNG or JPEG before they reach the core.
    if declared.starts_with("image/") && declared != "image/svg+xml" {
        return Err(unsupported(&name));
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Err(unsupported(&name));
    };
    if text.contains('\0') {
        return Err(unsupported(&name));
    }
    if size > MAX_TEXT_BYTES {
        return Err(format!(
            "{name} is too long to attach. Text files can be up to 200 KB."
        ));
    }
    let media_type = if declared.is_empty() {
        "text/plain".to_owned()
    } else {
        declared
    };
    Ok(Checked {
        kind: AttachmentKind::Text,
        name,
        media_type,
        width: None,
        height: None,
    })
}

fn unsupported(name: &str) -> String {
    format!("{name} can't be attached. Mosspit sends images and text files.")
}

/// Checks the limits that apply to a message's attachments together.
pub fn check_set(attachments: &[Attachment]) -> Result<(), String> {
    if attachments.len() > MAX_ATTACHMENTS {
        return Err(TOO_MANY.to_owned());
    }
    if image_bytes(attachments) > MAX_IMAGES_BYTES {
        return Err(TOO_LARGE_TOGETHER.to_owned());
    }
    Ok(())
}

/// The size of all the images among `attachments`.
pub fn image_bytes(attachments: &[Attachment]) -> u64 {
    attachments
        .iter()
        .filter(|a| a.kind == AttachmentKind::Image)
        .map(|a| a.size)
        .sum()
}

pub fn has_images(attachments: &[Attachment]) -> bool {
    attachments.iter().any(|a| a.kind == AttachmentKind::Image)
}

/// A file's own name without any folders, on one line and not too long.
fn tidy_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let one_line: String = base
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = one_line.trim();
    if trimmed.is_empty() {
        return "file".to_owned();
    }
    trimmed.chars().take(MAX_NAME_CHARS).collect()
}

/// The type and size of a PNG or JPEG image, read from its header.
fn image_info(bytes: &[u8]) -> Option<(&'static str, u32, u32)> {
    if let Some((width, height)) = png_size(bytes) {
        return Some(("image/png", width, height));
    }
    jpeg_size(bytes).map(|(width, height)| ("image/jpeg", width, height))
}

fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || !bytes.starts_with(SIGNATURE) || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    (width > 0 && height > 0).then_some((width, height))
}

/// Walks a JPEG's segments to the frame header, which holds the size.
fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut at = 2;
    loop {
        while *bytes.get(at)? != 0xFF {
            at += 1;
        }
        while *bytes.get(at)? == 0xFF {
            at += 1;
        }
        let marker = *bytes.get(at)?;
        at += 1;
        // Markers without a length.
        if marker == 0x01 || (0xD0..=0xD9).contains(&marker) {
            continue;
        }
        let length = usize::from(u16::from_be_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]));
        let frame = (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if frame {
            let height = u16::from_be_bytes([*bytes.get(at + 3)?, *bytes.get(at + 4)?]);
            let width = u16::from_be_bytes([*bytes.get(at + 5)?, *bytes.get(at + 6)?]);
            return (width > 0 && height > 0).then_some((u32::from(width), u32::from(height)));
        }
        if length < 2 {
            return None;
        }
        at += length;
    }
}

/// The text a model receives for a message: the person's words, then one block per text
/// file, each fenced with more backticks than the file holds in a row.
pub fn compose(text: &str, files: &[(&str, &str)]) -> String {
    let mut out = text.to_owned();
    for (name, content) in files {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        let fence = "`".repeat(longest_backtick_run(content).max(2) + 1);
        out.push_str("Attached file: ");
        out.push_str(name);
        out.push('\n');
        out.push_str(&fence);
        out.push('\n');
        out.push_str(content);
        if !content.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&fence);
    }
    out
}

fn longest_backtick_run(text: &str) -> usize {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    longest
}

/// Standard base64 with padding.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> (18 - 6 * i)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A valid PNG header of the given size, which is all the check reads.
    pub(crate) fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend(width.to_be_bytes());
        bytes.extend(height.to_be_bytes());
        bytes.extend([8, 6, 0, 0, 0]);
        bytes
    }

    /// A JPEG with an application segment before its frame header.
    pub(crate) fn jpeg(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x4A, 0x46];
        bytes.extend([0xFF, 0xC0, 0x00, 0x11, 0x08]);
        bytes.extend(height.to_be_bytes());
        bytes.extend(width.to_be_bytes());
        bytes.extend([0x03, 0x01, 0x22, 0x00]);
        bytes
    }

    #[test]
    fn png_and_jpeg_are_images_with_their_size() {
        let png = check("shot.png", "image/png", &png(800, 600)).unwrap();
        assert_eq!(
            (png.kind, png.media_type.as_str(), png.width, png.height),
            (AttachmentKind::Image, "image/png", Some(800), Some(600))
        );
        let jpeg = check("photo", "", &jpeg(1024, 768)).unwrap();
        assert_eq!(
            (jpeg.kind, jpeg.media_type.as_str(), jpeg.width, jpeg.height),
            (AttachmentKind::Image, "image/jpeg", Some(1024), Some(768))
        );
    }

    #[test]
    fn an_image_that_does_not_read_is_refused() {
        assert_eq!(
            check("shot.png", "image/png", b"not a png").unwrap_err(),
            "shot.png couldn't be read as an image."
        );
        assert_eq!(
            check("cut.jpg", "image/jpeg", &[0xFF, 0xD8, 0xFF]).unwrap_err(),
            "cut.jpg couldn't be read as an image."
        );
    }

    #[test]
    fn a_large_image_is_refused() {
        let mut bytes = png(10, 10);
        bytes.resize(MAX_IMAGE_BYTES as usize + 1, 0);
        assert_eq!(
            check("big.png", "image/png", &bytes).unwrap_err(),
            "big.png is too large to attach. Images can be up to 1.5 MB."
        );
        bytes.truncate(MAX_IMAGE_BYTES as usize);
        assert!(check("big.png", "image/png", &bytes).is_ok());
    }

    #[test]
    fn text_files_are_utf8_without_nul_and_not_too_long() {
        let log = check("build.log", "", "line one\nline two\n".as_bytes()).unwrap();
        assert_eq!(
            (log.kind, log.media_type.as_str()),
            (AttachmentKind::Text, "text/plain")
        );
        let svg = check("logo.svg", "image/svg+xml", b"<svg/>").unwrap();
        assert_eq!(
            (svg.kind, svg.media_type.as_str()),
            (AttachmentKind::Text, "image/svg+xml")
        );
        assert_eq!(
            check("data.bin", "application/octet-stream", &[0, 159, 146, 150]).unwrap_err(),
            "data.bin can't be attached. Mosspit sends images and text files."
        );
        assert_eq!(
            check("nul.txt", "text/plain", b"a\0b").unwrap_err(),
            "nul.txt can't be attached. Mosspit sends images and text files."
        );
        let long = "a".repeat(MAX_TEXT_BYTES as usize + 1);
        assert_eq!(
            check("long.txt", "text/plain", long.as_bytes()).unwrap_err(),
            "long.txt is too long to attach. Text files can be up to 200 KB."
        );
        assert!(check("long.txt", "text/plain", &long.as_bytes()[1..]).is_ok());
    }

    #[test]
    fn a_gif_or_webp_that_reached_the_core_is_refused() {
        assert_eq!(
            check("cat.gif", "image/gif", b"GIF89a\x01\x00\x01\x00\x80\xff").unwrap_err(),
            "cat.gif can't be attached. Mosspit sends images and text files."
        );
    }

    #[test]
    fn names_lose_folders_and_line_breaks() {
        let checked = check("/home/me/logs/build\n1.log", "", b"x").unwrap();
        assert_eq!(checked.name, "build 1.log");
        assert_eq!(check("  ", "", b"x").unwrap().name, "file");
    }

    fn attachment(kind: AttachmentKind, size: u64) -> Attachment {
        Attachment {
            id: AttachmentId::new("a"),
            kind,
            name: "f".into(),
            media_type: "image/png".into(),
            size,
            width: None,
            height: None,
        }
    }

    #[test]
    fn a_message_takes_ten_attachments_and_six_megabytes_of_images() {
        let ten = vec![attachment(AttachmentKind::Text, 1); 10];
        assert!(check_set(&ten).is_ok());
        let eleven = vec![attachment(AttachmentKind::Text, 1); 11];
        assert_eq!(check_set(&eleven).unwrap_err(), TOO_MANY);
        let four = vec![attachment(AttachmentKind::Image, 1_500_000); 4];
        assert!(check_set(&four).is_ok());
        let mut five = four.clone();
        five.push(attachment(AttachmentKind::Image, 1));
        assert_eq!(check_set(&five).unwrap_err(), TOO_LARGE_TOGETHER);
        // Text files don't count toward the images' total.
        let mut mixed = four;
        mixed.push(attachment(AttachmentKind::Text, 200_000));
        assert!(check_set(&mixed).is_ok());
    }

    #[test]
    fn files_follow_the_words_in_fenced_blocks() {
        assert_eq!(
            compose("Why does it fail?", &[("build.log", "error: one\n")]),
            "Why does it fail?\n\nAttached file: build.log\n```\nerror: one\n```"
        );
        assert_eq!(
            compose("", &[("a.txt", "A"), ("b.txt", "B")]),
            "Attached file: a.txt\n```\nA\n```\n\nAttached file: b.txt\n```\nB\n```"
        );
        assert_eq!(compose("Just words", &[]), "Just words");
    }

    #[test]
    fn the_fence_is_longer_than_any_run_of_backticks_in_the_file() {
        let readme = "Run:\n```sh\nmake\n```\nand ````four````";
        assert_eq!(
            compose("", &[("README.md", readme)]),
            format!("Attached file: README.md\n`````\n{readme}\n`````")
        );
    }

    #[test]
    fn base64_matches_the_standard_alphabet_and_padding() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xFB, 0xFF]), "+/8=");
    }
}
