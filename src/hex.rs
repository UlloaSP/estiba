//! The bytes of a file as lines of offset, hex and text, read a piece at a
//! time.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    ops::Range,
    path::Path,
};

/// How much one read takes in: many screens, and a small part of a large
/// file. Every width of a line divides it, so a line never lies across two.
pub const PIECE: u64 = 16 * 1024;

/// The widths a line can have, in bytes, widest first.
const WIDTHS: [usize; 3] = [16, 8, 4];

/// Reads the piece with that number, counted from zero. The last one of a
/// file is shorter, and one past the end is empty.
pub fn read_piece(path: &Path, piece: u64) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(piece * PIECE))?;
    let mut bytes = Vec::with_capacity(PIECE as usize);
    file.take(PIECE).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// How many hex digits the offsets of a file of `size` bytes are written
/// with: eight, and more only from 4 GB up.
pub fn offset_digits(size: u64) -> usize {
    let last = size.saturating_sub(1);
    let digits = (64 - last.leading_zeros() as usize).div_ceil(4);
    digits.max(8).next_multiple_of(2)
}

/// How many characters a line of `bytes` bytes takes.
fn line_length(bytes: usize, digits: usize) -> usize {
    // Two spaces between the columns, one between bytes, and one more in
    // the middle of sixteen.
    digits + 2 + bytes * 3 - 1 + usize::from(bytes == 16) + 2 + bytes
}

/// How many bytes go on a line that has room for `columns` characters.
pub fn bytes_per_line(columns: usize, digits: usize) -> usize {
    WIDTHS
        .into_iter()
        .find(|&bytes| line_length(bytes, digits) <= columns)
        .unwrap_or(WIDTHS[WIDTHS.len() - 1])
}

/// One line of the view, and where its parts are in it.
pub struct Line {
    pub text: String,
    pub offset: Range<usize>,
    /// The bytes that are zero, which are most of many files.
    pub zeros: Vec<Range<usize>>,
    /// The bytes as characters.
    pub characters: Range<usize>,
}

/// Writes the line that starts at `offset`. `bytes` may be fewer than
/// `per_line`, at the end of a file.
pub fn line(offset: u64, bytes: &[u8], per_line: usize, digits: usize) -> Line {
    use std::fmt::Write;
    let mut text = String::with_capacity(line_length(per_line, digits));
    let _ = write!(text, "{offset:0digits$X}  ");
    let mut zeros = Vec::new();
    for place in 0..per_line {
        if place > 0 {
            text.push(' ');
        }
        if place == 8 {
            text.push(' ');
        }
        match bytes.get(place) {
            Some(&byte) => {
                if byte == 0 {
                    zeros.push(text.len()..text.len() + 2);
                }
                let _ = write!(text, "{byte:02X}");
            }
            None => text.push_str("  "),
        }
    }
    text.push_str("  ");
    let start = text.len();
    text.extend(bytes.iter().take(per_line).map(|&byte| {
        if byte.is_ascii_graphic() || byte == b' ' {
            byte as char
        } else {
            '.'
        }
    }));
    Line {
        offset: 0..digits,
        zeros,
        characters: start..text.len(),
        text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_has_offset_hex_and_text() {
        let line = line(0x1F0, b"MZ\x90\x00\x03\x00\x00\x00", 8, 8);
        assert_eq!(line.text, "000001F0  4D 5A 90 00 03 00 00 00  MZ......");
        assert_eq!(&line.text[line.offset.clone()], "000001F0");
        assert_eq!(&line.text[line.characters.clone()], "MZ......");
        assert_eq!(line.zeros.len(), 4);
        assert!(
            line.zeros
                .iter()
                .all(|zero| &line.text[zero.clone()] == "00")
        );
    }

    #[test]
    fn sixteen_bytes_split_in_the_middle() {
        let bytes: Vec<u8> = (0x41..0x51).collect();
        let line = line(0, &bytes, 16, 8);
        assert_eq!(
            line.text,
            "00000000  41 42 43 44 45 46 47 48  49 4A 4B 4C 4D 4E 4F 50  ABCDEFGHIJKLMNOP"
        );
        assert_eq!(line.text.len(), line_length(16, 8));
    }

    #[test]
    fn a_short_last_line_keeps_its_text_in_place() {
        let short = line(8, b"ab", 4, 8);
        let full = line(8, b"abcd", 4, 8);
        assert_eq!(short.text, "00000008  61 62        ab");
        assert_eq!(short.characters.start, full.characters.start);
    }

    #[test]
    fn offsets_grow_only_for_files_past_4_gb() {
        assert_eq!(offset_digits(0), 8);
        assert_eq!(offset_digits(1 << 32), 8);
        assert_eq!(offset_digits((1 << 32) + 1), 10);
        assert_eq!(offset_digits(1 << 41), 12);
    }

    #[test]
    fn a_line_is_as_wide_as_the_room_allows() {
        assert_eq!(bytes_per_line(200, 8), 16);
        assert_eq!(bytes_per_line(76, 8), 16);
        assert_eq!(bytes_per_line(75, 8), 8);
        assert_eq!(bytes_per_line(43, 8), 8);
        assert_eq!(bytes_per_line(42, 8), 4);
        assert_eq!(bytes_per_line(10, 8), 4);
    }

    #[test]
    fn pieces_are_read_where_they_are() {
        let path = std::env::temp_dir().join(format!("estiba-hex-{}", std::process::id()));
        let bytes: Vec<u8> = (0..PIECE as usize + 100).map(|n| (n % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let first = read_piece(&path, 0).unwrap();
        let second = read_piece(&path, 1).unwrap();
        let third = read_piece(&path, 2).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(first, bytes[..PIECE as usize]);
        assert_eq!(second, bytes[PIECE as usize..]);
        assert!(third.is_empty());
    }
}
