//! CCITT two-dimensional fax decoding for TIFF plans: compression 3 with Group3Options bit 0
//! (ITU-T T.4 two-dimensional coding, each row tagged as one- or two-dimensional after its
//! end-of-line code) and compression 4 (ITU-T T.6, Group 4, every row two-dimensional and no
//! end-of-line codes). Plan import file types: OST-03-011, OST-03-016.
//!
//! Each two-dimensional row is coded against the row above it (the reference row; the row
//! above the first row of a strip is all white) with three modes:
//! - pass: the reference row has a run that ends before the current run changes color, so
//!   the current color runs on to the end of that reference run (b2);
//! - vertical: the next change on this row sits within three pixels of the matching change
//!   on the reference row (b1), so only the offset is sent;
//! - horizontal: two run lengths, the current color then the other, coded as in one
//!   dimensional modified Huffman.
//!
//! The mode and run-length code tables come from the `fax` crate; the row logic is ours so
//! both TIFF flavors and FillOrder 2 share one path.
//! shortcut: uncompressed mode (the extension code) is reported as unsupported, upgrade if a
//! real plan uses it.

use fax::maps::{mode, Mode};
use fax::{BitReader, ByteReader};

use crate::ccitt_g3::{run_length, skip_eol};
use crate::Error;

/// Which two-dimensional coding a strip uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TwoD {
    /// Compression 3, T.4 two-dimensional: an optional end-of-line code before each row,
    /// then a tag bit, 1 for a one-dimensional row and 0 for a two-dimensional row.
    Group3,
    /// Compression 4, T.6: every row two-dimensional, no end-of-line codes.
    Group4,
}

fn bad(what: &str) -> Error {
    Error::Unsupported(format!("damaged CCITT fax data: {what}"))
}

/// Decodes `rows` rows of `width` pixels from one strip. Each output byte is 0 for a pixel
/// coded white and 1 for one coded black (the TIFF sample value before photometric
/// interpretation). `lsb_first` is FillOrder 2.
pub(crate) fn decode_strip(
    strip: &[u8],
    width: usize,
    rows: usize,
    kind: TwoD,
    lsb_first: bool,
) -> Result<Vec<u8>, Error> {
    if width == 0 || width > usize::from(u16::MAX) {
        return Err(bad("row width out of range"));
    }
    // Two zero bytes on the end so the code tables can always peek their full width.
    let mut data: Vec<u8> = strip
        .iter()
        .map(|&b| if lsb_first { b.reverse_bits() } else { b })
        .collect();
    data.extend_from_slice(&[0, 0]);
    let mut reader = ByteReader::new(data.into_iter().map(Ok::<u8, std::convert::Infallible>))
        .map_err(|_| bad("empty strip"))?;
    let mut out = Vec::with_capacity(width * rows);
    // The imaginary row above the first one is white: no changes.
    let mut reference: Vec<usize> = Vec::new();
    let mut row = vec![0u8; width];
    for _ in 0..rows {
        let one_d = match kind {
            TwoD::Group4 => false,
            TwoD::Group3 => {
                skip_eol(&mut reader)?;
                let tag = reader.peek(1).ok_or_else(|| bad("short data"))?;
                reader.consume(1).map_err(|_| bad("short data"))?;
                tag == 1
            }
        };
        row.fill(0);
        if one_d {
            one_d_row(&mut reader, &mut row)?;
        } else {
            two_d_row(&mut reader, &reference, &mut row)?;
        }
        reference = changes(&row);
        out.extend_from_slice(&row);
    }
    Ok(out)
}

/// One modified Huffman row inside a T.4 two-dimensional stream.
fn one_d_row(reader: &mut impl BitReader, row: &mut [u8]) -> Result<(), Error> {
    let width = row.len();
    let mut x = 0usize;
    let mut black = false;
    while x < width {
        let run = run_length(reader, black).ok_or_else(|| bad("bad run code"))?;
        let end = (x + usize::from(run)).min(width);
        fill(row, x, end, black);
        x = end;
        black = !black;
    }
    Ok(())
}

/// One two-dimensional row coded against `reference`, the change positions of the row above.
/// Change k on a row turns the color black when k is even and white when k is odd.
fn two_d_row(
    reader: &mut impl BitReader,
    reference: &[usize],
    row: &mut [u8],
) -> Result<(), Error> {
    let width = row.len();
    // a0 starts on an imaginary white pixel just left of the row.
    let mut a0: Option<usize> = None;
    let mut black = false;
    while a0.is_none_or(|a| a < width) {
        let start = a0.unwrap_or(0);
        let (b1, b2) = b1_b2(reference, a0, black, width);
        match mode::decode(reader).ok_or_else(|| bad("bad mode code"))? {
            Mode::Pass => {
                fill(row, start, b2, black);
                a0 = Some(b2.max(start));
            }
            Mode::Vertical(d) => {
                let a1 = b1 as i64 + i64::from(d);
                if a1 < start as i64 || a1 > width as i64 {
                    return Err(bad("vertical code points off the row"));
                }
                let a1 = a1 as usize;
                fill(row, start, a1, black);
                black = !black;
                a0 = Some(a1);
            }
            Mode::Horizontal => {
                let r1 = run_length(reader, black).ok_or_else(|| bad("bad run code"))?;
                let r2 = run_length(reader, !black).ok_or_else(|| bad("bad run code"))?;
                let a1 = (start + usize::from(r1)).min(width);
                let a2 = (a1 + usize::from(r2)).min(width);
                fill(row, start, a1, black);
                fill(row, a1, a2, !black);
                a0 = Some(a2);
            }
            Mode::Extension => {
                return Err(Error::Compression("CCITT fax uncompressed mode".into()))
            }
            Mode::EOF => return Err(bad("page ends before its last row")),
        }
    }
    Ok(())
}

/// b1 is the first change on the reference row right of a0 that turns to the color opposite
/// a0's color; b2 is the change after it. Both are `width` when the row has no such change.
fn b1_b2(reference: &[usize], a0: Option<usize>, black: bool, width: usize) -> (usize, usize) {
    // Changes that turn black sit at even indexes; a0 white wants one of those.
    let want_even = !black;
    let i = reference
        .iter()
        .enumerate()
        .position(|(k, &p)| a0.is_none_or(|a| p > a) && (k % 2 == 0) == want_even);
    match i {
        Some(i) => (reference[i], reference.get(i + 1).copied().unwrap_or(width)),
        None => (width, width),
    }
}

fn fill(row: &mut [u8], from: usize, to: usize, black: bool) {
    let to = to.min(row.len());
    if black && from < to {
        row[from..to].fill(1);
    }
}

/// Positions where a row changes color, reading from an imaginary white pixel on the left.
fn changes(row: &[u8]) -> Vec<usize> {
    let mut prev = 0u8;
    let mut out = Vec::new();
    for (x, &p) in row.iter().enumerate() {
        if p != prev {
            out.push(x);
            prev = p;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Packs a string of '0' and '1' (spaces ignored) into bytes, most significant bit first.
    fn bits(s: &str) -> Vec<u8> {
        let mut out = Vec::new();
        for (n, c) in s.chars().filter(|c| !c.is_whitespace()).enumerate() {
            if n % 8 == 0 {
                out.push(0);
            }
            if c == '1' {
                *out.last_mut().unwrap() |= 0x80 >> (n % 8);
            }
        }
        out
    }

    fn rows_of(px: &[u8], width: usize) -> Vec<String> {
        px.chunks(width)
            .map(|r| r.iter().map(|&p| if p == 1 { '#' } else { '.' }).collect())
            .collect()
    }

    #[test]
    fn group4_all_white_page() {
        // Each row: V0 against an empty reference, so a1 = b1 = the row end.
        let px = decode_strip(&bits("111"), 8, 3, TwoD::Group4, false).unwrap();
        assert_eq!(px, vec![0; 24]);
    }

    #[test]
    fn group4_vertical_line() {
        // Row 1: horizontal, white 3 (1000), black 1 (010); then V0 to the end.
        // Rows 2 to 4: V0 to x 3, V0 to x 4, V0 to the end.
        let s = "001 1000 010 1  111 111 111";
        let px = decode_strip(&bits(s), 8, 4, TwoD::Group4, false).unwrap();
        assert_eq!(rows_of(&px, 8), vec!["...#...."; 4]);
    }

    #[test]
    fn group4_horizontal_pass_and_offsets() {
        // Row 1: horizontal white 2 (0111), black 2 (11), then V0: black at 2 and 3.
        // Row 2: pass (0001) over the reference run to x 4, then V0: all white.
        // Row 3 (reference row 2 is white): horizontal white 5 (1100), black 3 (10).
        // Row 4: VR1 (011) from b1 5 to x 6; then b1 is the row end 8 and VL1 (010) puts
        // the change back to white at x 7; then V0 to the end.
        let s = "001 0111 11 1  0001 1  001 1100 10  011 010 1";
        let px = decode_strip(&bits(s), 8, 4, TwoD::Group4, false).unwrap();
        assert_eq!(
            rows_of(&px, 8),
            vec!["..##....", "........", ".....###", "......#."]
        );
    }

    #[test]
    fn group3_two_dimensional_mixes_row_kinds() {
        // EOL + 1: a one-dimensional row, white 3, black 1, white 4 (1000 010 1011).
        // EOL + 0: two-dimensional rows, V0 V0 V0 each.
        let eol = "000000000001";
        let s = format!("{eol}1 1000 010 1011  {eol}0 111  {eol}0 111");
        let px = decode_strip(&bits(&s), 8, 3, TwoD::Group3, false).unwrap();
        assert_eq!(rows_of(&px, 8), vec!["...#...."; 3]);
        // Fill order 2 gives the same rows.
        let flipped: Vec<u8> = bits(&s).iter().map(|b| b.reverse_bits()).collect();
        let px2 = decode_strip(&flipped, 8, 3, TwoD::Group3, true).unwrap();
        assert_eq!(px, px2);
    }

    #[test]
    fn group4_matches_an_independent_encoder() {
        use fax::{encoder::Encoder, Color, VecWriter};
        let (w, h) = (97u16, 23u16);
        let black = |x: u16, y: u16| (x * 7 + y * 13) % 11 < 4 || (y == 9 && x > 20);
        let mut enc = Encoder::new(VecWriter::new());
        for y in 0..h {
            let line = (0..w).map(|x| {
                if black(x, y) {
                    Color::Black
                } else {
                    Color::White
                }
            });
            enc.encode_line(line, w).unwrap();
        }
        let data = enc.finish().unwrap().finish();
        let px = decode_strip(&data, w.into(), h.into(), TwoD::Group4, false).unwrap();
        for y in 0..h {
            for x in 0..w {
                let got = px[usize::from(y) * usize::from(w) + usize::from(x)];
                assert_eq!(got, u8::from(black(x, y)), "{x},{y}");
            }
        }
    }

    #[test]
    fn bad_input_is_an_error() {
        assert!(decode_strip(&bits("1"), 0, 1, TwoD::Group4, false).is_err());
        assert!(decode_strip(&[], 8, 2, TwoD::Group4, false).is_err());
        // Extension code (uncompressed mode).
        let err = decode_strip(&bits("0000001 000"), 8, 1, TwoD::Group4, false).unwrap_err();
        assert!(matches!(err, Error::Compression(_)), "{err}");
        // VR1 against an empty reference points one pixel past the row end.
        assert!(decode_strip(&bits("011"), 8, 1, TwoD::Group4, false).is_err());
        // End of page before the last row.
        let eofb = "000000000001 000000000001";
        assert!(decode_strip(&bits(eofb), 8, 2, TwoD::Group4, false).is_err());
        assert!(decode_strip(&[0; 32], 8, 1, TwoD::Group3, false).is_err());
    }
}
