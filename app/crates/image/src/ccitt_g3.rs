//! CCITT one-dimensional fax decoding for TIFF plans: compression 2 (modified Huffman, each
//! row starts on a byte boundary, no end-of-line codes) and compression 3 (Group 3 / T.4,
//! rows marked by end-of-line codes, optionally padded with fill bits). Plan import file
//! types: OST-03-011, OST-03-016.
//!
//! The run-length code tables come from the `fax` crate; the row loop is here because that
//! crate's Group 3 decoder needs end-of-line codes, which compression 2 never has.
//! shortcut: two-dimensional T.4 (Group3Options bit 0) is reported as unsupported, upgrade
//! when a real 2D Group 3 plan turns up (the 2D modes would reuse the Group 4 logic).

use fax::{maps, BitReader, ByteReader};

use crate::Error;

/// Group3Options (T4Options) bit: rows may be coded two-dimensionally.
pub(crate) const T4_2D: u32 = 1;
/// Group3Options (T4Options) bit: uncompressed mode allowed.
pub(crate) const T4_UNCOMPRESSED: u32 = 2;

/// How rows are delimited in the stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rows {
    /// Compression 2: no end-of-line codes, each row starts on a byte boundary.
    ByteAligned,
    /// Compression 3: an end-of-line code (with optional fill bits) before each row.
    EndOfLine,
}

fn bad(what: &str) -> Error {
    Error::Unsupported(format!("damaged CCITT fax data: {what}"))
}

/// Decodes `rows` rows of `width` pixels from one strip. Each output byte is 0 for a pixel
/// coded as a white run and 1 for a black run (the TIFF sample value before photometric
/// interpretation). `lsb_first` is FillOrder 2 (bits stored least significant first).
pub(crate) fn decode_strip(
    strip: &[u8],
    width: usize,
    rows: usize,
    mode: Rows,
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
    for _ in 0..rows {
        if mode == Rows::EndOfLine {
            skip_eol(&mut reader)?;
        }
        let mut x = 0usize;
        let mut black = false;
        while x < width {
            let run = run_length(&mut reader, black).ok_or_else(|| bad("bad run code"))?;
            let end = (x + usize::from(run)).min(width);
            out.extend(std::iter::repeat_n(u8::from(black), end - x));
            x = end;
            black = !black;
        }
        if mode == Rows::ByteAligned {
            let pad = reader.bits_to_byte_boundary();
            reader.consume(pad).map_err(|_| bad("short row"))?;
        }
    }
    Ok(out)
}

/// One run: makeup codes (64 and up) followed by a terminating code (below 64).
fn run_length(reader: &mut impl BitReader, black: bool) -> Option<u16> {
    let mut sum = 0u16;
    loop {
        let n = if black {
            maps::black::decode(reader)?
        } else {
            maps::white::decode(reader)?
        };
        sum = sum.checked_add(n)?;
        if n < 64 {
            return Some(sum);
        }
    }
}

/// Consumes an end-of-line code (eleven or more zero bits then a one) if one is next. No run
/// code starts with more than seven zeros, so eleven zeros can only be an end-of-line.
fn skip_eol(reader: &mut impl BitReader) -> Result<(), Error> {
    if reader.peek(11) != Some(0) {
        return Ok(());
    }
    // Fill bits are zeros too; a stream of nothing but zeros is cut short.
    for _ in 0..4096 {
        match reader.peek(1) {
            Some(0) => reader.consume(1).map_err(|_| bad("short data"))?,
            Some(_) => return reader.consume(1).map_err(|_| bad("short data")),
            None => break,
        }
    }
    Err(bad("end-of-line code never ends"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use fax::{BitWriter, VecWriter};

    /// Writes one row of pixels (true = black) as modified Huffman runs.
    pub(crate) fn encode_row(w: &mut VecWriter, row: &[bool]) {
        let mut black = false;
        let mut x = 0;
        while x < row.len() {
            let run = row[x..].iter().take_while(|&&p| p == black).count();
            put_run(w, run as u16, black);
            x += run;
            black = !black;
        }
    }

    fn put_run(w: &mut VecWriter, mut n: u16, black: bool) {
        let code = |v: u16| {
            if black {
                maps::black::encode(v).unwrap()
            } else {
                maps::white::encode(v).unwrap()
            }
        };
        while n >= 2560 {
            w.write(code(2560)).unwrap();
            n -= 2560;
        }
        if n >= 64 {
            w.write(code(n & !63)).unwrap();
            n &= 63;
        }
        w.write(code(n)).unwrap();
    }

    #[test]
    fn long_runs_use_makeup_codes() {
        let row: Vec<bool> = (0..3000).map(|x| (100..2800).contains(&x)).collect();
        let mut w = VecWriter::new();
        encode_row(&mut w, &row);
        let data = w.finish();
        let px = decode_strip(&data, 3000, 1, Rows::ByteAligned, false).unwrap();
        let want: Vec<u8> = row.iter().map(|&b| u8::from(b)).collect();
        assert_eq!(px, want);
    }

    #[test]
    fn bad_input_is_an_error() {
        assert!(decode_strip(&[0xFF; 4], 0, 1, Rows::ByteAligned, false).is_err());
        assert!(decode_strip(&[], 8, 3, Rows::ByteAligned, false).is_err());
        assert!(decode_strip(&[0; 64], 8, 1, Rows::EndOfLine, false).is_err());
    }
}
