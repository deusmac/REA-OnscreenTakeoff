//! TIFF pixel decoding to RGBA: gray at 1, 2, 4, 8 and 16 bits (bitonal scans, CCITT
//! Group 4, one- and two-dimensional Group 3 and modified Huffman included), RGB, RGBA and
//! palette (color-mapped) images. Plan import file types: OST-03-011, OST-03-016.
//!
//! The `tiff` crate already turns WhiteIsZero into BlackIsZero while decoding, so gray
//! samples come back with 0 as black and the top value as white whichever way the file
//! stores them. It does not decode palette images at all; for those the file's
//! PhotometricInterpretation is patched to gray in a private copy so the crate hands back
//! the raw indices, which are then looked up in the ColorMap here.

use std::io::Cursor;

use tiff::decoder::{Decoder, DecodingResult};
use tiff::tags::Tag;
use tiff::ColorType;

use crate::ccitt_2d::{self, TwoD};
use crate::ccitt_g3::{self, Rows};
use crate::{Error, Image};

/// PhotometricInterpretation value for a color-mapped image.
const PHOTOMETRIC_PALETTE: u16 = 3;
/// PhotometricInterpretation value for BlackIsZero gray.
const PHOTOMETRIC_BLACK_IS_ZERO: u16 = 1;

/// Decodes page `index` of the TIFF held in `bytes` to RGBA.
pub(crate) fn decode(bytes: &[u8], index: usize) -> Result<Image, Error> {
    let mut dec = Decoder::new(Cursor::new(bytes))?;
    dec.seek_to_image(index).map_err(|_| Error::NoPage(index))?;
    let (w, h) = dec.dimensions()?;
    match dec.find_tag_unsigned::<u16>(Tag::Compression)? {
        Some(2) => return fax(&mut dec, bytes, w, h, Fax::ModifiedHuffman),
        Some(3) => return fax(&mut dec, bytes, w, h, Fax::Group3),
        Some(4) => return fax(&mut dec, bytes, w, h, Fax::Group4),
        _ => {}
    }
    let n = w as usize * h as usize;
    let photometric = dec.find_tag_unsigned::<u16>(Tag::PhotometricInterpretation)?;
    if photometric == Some(PHOTOMETRIC_PALETTE) {
        let bits = dec
            .find_tag_unsigned::<u16>(Tag::BitsPerSample)?
            .unwrap_or(1);
        let map = dec.get_tag_u16_vec(Tag::ColorMap)?;
        let ifd = dec
            .ifd_pointer()
            .ok_or_else(|| Error::Unsupported("palette TIFF without a directory".into()))?;
        let patched = patch_photometric(bytes, ifd.0)?;
        let mut gray = Decoder::new(Cursor::new(&patched[..]))?;
        gray.seek_to_image(index)
            .map_err(|_| Error::NoPage(index))?;
        let idx = samples(gray.read_image()?, bits, w as usize, h as usize)?;
        return palette_to_rgba(&idx, bits, &map, w, h);
    }
    let color = dec.colortype()?;
    let data = dec.read_image()?;
    let mut rgba = Vec::with_capacity(n * 4);
    match color {
        ColorType::Gray(bits @ (1 | 2 | 4 | 8 | 16)) => {
            let max = (1u32 << bits) - 1;
            for v in samples(data, bits.into(), w as usize, h as usize)? {
                let g = (u32::from(v) * 255 / max) as u8;
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
        }
        ColorType::GrayA(8 | 16) => to_bytes(data, &color)?
            .chunks_exact(2)
            .take(n)
            .for_each(|p| rgba.extend_from_slice(&[p[0], p[0], p[0], p[1]])),
        ColorType::RGB(8 | 16) => to_bytes(data, &color)?
            .chunks_exact(3)
            .take(n)
            .for_each(|p| rgba.extend_from_slice(&[p[0], p[1], p[2], 255])),
        ColorType::RGBA(8 | 16) => {
            let b = to_bytes(data, &color)?;
            rgba.extend_from_slice(&b[..(n * 4).min(b.len())]);
        }
        other => return Err(Error::Unsupported(format!("{other:?}"))),
    }
    if rgba.len() != n * 4 {
        return Err(Error::Unsupported(format!("{color:?} short data")));
    }
    Ok(Image {
        width: w as usize,
        height: h as usize,
        rgba,
    })
}

/// Group3Options (T4Options) tag number.
const TAG_T4_OPTIONS: u16 = 292;
/// Group4Options (T6Options) tag number; bit 1 allows uncompressed mode.
const TAG_T6_OPTIONS: u16 = 293;
const T6_UNCOMPRESSED: u32 = 2;

/// The CCITT flavor named by the Compression tag.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fax {
    ModifiedHuffman,
    Group3,
    Group4,
}
/// FillOrder value for bits stored least significant first.
const FILL_LSB_FIRST: u16 = 2;
/// Largest fax page decoded, in pixels (about 4.7 m by 4.7 m at 400 dpi).
const FAX_MAX_PIXELS: usize = 1 << 30;

/// CCITT compression 2, 3 (one- or two-dimensional) or 4, decoded strip by strip.
fn fax(
    dec: &mut Decoder<Cursor<&[u8]>>,
    bytes: &[u8],
    w: u32,
    h: u32,
    kind: Fax,
) -> Result<Image, Error> {
    let (w, h) = (w as usize, h as usize);
    if w.checked_mul(h).is_none_or(|n| n > FAX_MAX_PIXELS) {
        return Err(Error::Unsupported(format!(
            "{w} x {h} fax page is too large"
        )));
    }
    let mut two_d = false;
    if kind == Fax::Group3 {
        let opts = dec
            .find_tag_unsigned::<u32>(Tag::Unknown(TAG_T4_OPTIONS))?
            .unwrap_or(0);
        two_d = opts & ccitt_g3::T4_2D != 0;
        if opts & ccitt_g3::T4_UNCOMPRESSED != 0 {
            return Err(Error::Compression("CCITT Group 3 uncompressed mode".into()));
        }
    }
    if kind == Fax::Group4 {
        let opts = dec
            .find_tag_unsigned::<u32>(Tag::Unknown(TAG_T6_OPTIONS))?
            .unwrap_or(0);
        if opts & T6_UNCOMPRESSED != 0 {
            return Err(Error::Compression("CCITT Group 4 uncompressed mode".into()));
        }
    }
    if dec.find_tag_unsigned::<u32>(Tag::TileWidth)?.is_some() {
        return Err(Error::Unsupported("tiled CCITT fax TIFF".into()));
    }
    let lsb_first = dec.find_tag_unsigned::<u16>(Tag::FillOrder)? == Some(FILL_LSB_FIRST);
    // CCITT data defaults to WhiteIsZero: a white run is sample 0.
    let white_is_zero = dec
        .find_tag_unsigned::<u16>(Tag::PhotometricInterpretation)?
        .unwrap_or(0)
        == 0;
    let per_strip = dec
        .find_tag_unsigned::<u32>(Tag::RowsPerStrip)?
        .map_or(h, |r| (r as usize).clamp(1, h.max(1)));
    let offsets = dec.get_tag_u64_vec(Tag::StripOffsets)?;
    let counts = dec.get_tag_u64_vec(Tag::StripByteCounts)?;
    let mut samples = Vec::with_capacity(w * h);
    for (k, (&at, &len)) in offsets.iter().zip(&counts).enumerate() {
        let rows_here = per_strip.min(h.saturating_sub(k * per_strip));
        if rows_here == 0 {
            break;
        }
        let strip = usize::try_from(at)
            .ok()
            .zip(usize::try_from(len).ok())
            .and_then(|(a, l)| bytes.get(a..a.checked_add(l)?))
            .ok_or_else(|| Error::Unsupported("fax strip lies outside the file".into()))?;
        samples.extend(match (kind, two_d) {
            (Fax::ModifiedHuffman, _) => {
                ccitt_g3::decode_strip(strip, w, rows_here, Rows::ByteAligned, lsb_first)?
            }
            (Fax::Group3, false) => {
                ccitt_g3::decode_strip(strip, w, rows_here, Rows::EndOfLine, lsb_first)?
            }
            (Fax::Group3, true) => {
                ccitt_2d::decode_strip(strip, w, rows_here, TwoD::Group3, lsb_first)?
            }
            (Fax::Group4, _) => {
                ccitt_2d::decode_strip(strip, w, rows_here, TwoD::Group4, lsb_first)?
            }
        });
    }
    if samples.len() != w * h {
        return Err(Error::Unsupported("fax TIFF is missing strips".into()));
    }
    let mut rgba = Vec::with_capacity(w * h * 4);
    for s in samples {
        let g = if (s == 0) == white_is_zero { 255 } else { 0 };
        rgba.extend_from_slice(&[g, g, g, 255]);
    }
    Ok(Image {
        width: w,
        height: h,
        rgba,
    })
}

/// 8 or 16 bit samples as one byte each (16 bit keeps the high byte).
fn to_bytes(data: DecodingResult, color: &ColorType) -> Result<Vec<u8>, Error> {
    match data {
        DecodingResult::U8(v) => Ok(v),
        DecodingResult::U16(v) => Ok(v.into_iter().map(|s| (s >> 8) as u8).collect()),
        _ => Err(Error::Unsupported(format!("{color:?}"))),
    }
}

/// One-sample-per-pixel data unpacked to one value per pixel, row by row. Rows of 1, 2 and
/// 4 bit data start on a byte boundary, most significant bits first.
fn samples(data: DecodingResult, bits: u16, w: usize, h: usize) -> Result<Vec<u16>, Error> {
    let short = || Error::Unsupported(format!("{bits} bit TIFF short data"));
    match (data, bits) {
        (DecodingResult::U16(v), 16) => {
            (v.len() >= w * h).then_some(()).ok_or_else(short)?;
            Ok(v[..w * h].to_vec())
        }
        (DecodingResult::U8(v), 8) => {
            (v.len() >= w * h).then_some(()).ok_or_else(short)?;
            Ok(v[..w * h].iter().map(|&b| u16::from(b)).collect())
        }
        (DecodingResult::U8(v), 1 | 2 | 4) => {
            let row_bytes = (w * bits as usize).div_ceil(8);
            (v.len() >= row_bytes * h).then_some(()).ok_or_else(short)?;
            let per_byte = 8 / bits as usize;
            let mask = (1u16 << bits) - 1;
            let mut out = Vec::with_capacity(w * h);
            for row in v.chunks_exact(row_bytes).take(h) {
                for x in 0..w {
                    let byte = u16::from(row[x / per_byte]);
                    let shift = 8 - bits as usize * (x % per_byte + 1);
                    out.push((byte >> shift) & mask);
                }
            }
            Ok(out)
        }
        _ => Err(Error::Unsupported(format!("{bits} bit TIFF samples"))),
    }
}

/// Looks each index up in a TIFF ColorMap: all reds, then all greens, then all blues, each
/// 16 bit, `2^bits` entries per channel.
fn palette_to_rgba(idx: &[u16], bits: u16, map: &[u16], w: u32, h: u32) -> Result<Image, Error> {
    if bits > 16 {
        return Err(Error::Unsupported(format!("{bits} bit palette")));
    }
    let entries = 1usize << bits;
    if map.len() < entries * 3 {
        return Err(Error::Unsupported(format!(
            "palette has {} values, {} bit needs {}",
            map.len(),
            bits,
            entries * 3
        )));
    }
    let mut rgba = Vec::with_capacity(idx.len() * 4);
    for &i in idx {
        let i = usize::from(i).min(entries - 1);
        let c = |k: usize| (map[k * entries + i] >> 8) as u8;
        rgba.extend_from_slice(&[c(0), c(1), c(2), 255]);
    }
    Ok(Image {
        width: w as usize,
        height: h as usize,
        rgba,
    })
}

/// A copy of the file with PhotometricInterpretation in the directory at `ifd` set to
/// BlackIsZero, so the `tiff` crate decodes palette indices as gray samples.
fn patch_photometric(bytes: &[u8], ifd: u64) -> Result<Vec<u8>, Error> {
    let bad = || Error::Unsupported("palette TIFF directory is damaged".into());
    let little = match bytes.get(0..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return Err(bad()),
    };
    let rd = |at: usize, len: usize| -> Result<u64, Error> {
        let b = bytes.get(at..at + len).ok_or_else(bad)?;
        let mut v = 0u64;
        for k in 0..len {
            let byte = if little { b[len - 1 - k] } else { b[k] };
            v = (v << 8) | u64::from(byte);
        }
        Ok(v)
    };
    // 42 is classic TIFF (12 byte entries, 2 byte count); 43 is BigTIFF (20 byte entries).
    let (count_len, entry_len, value_at) = match rd(2, 2)? {
        42 => (2, 12, 8),
        43 => (8, 20, 12),
        _ => return Err(bad()),
    };
    let ifd = usize::try_from(ifd).map_err(|_| bad())?;
    let count = usize::try_from(rd(ifd, count_len)?).map_err(|_| bad())?;
    let mut out = bytes.to_vec();
    for e in 0..count {
        let at = ifd + count_len + e * entry_len;
        if rd(at, 2)? == u64::from(Tag::PhotometricInterpretation.to_u16()) {
            // The value is a SHORT (type 3) or, in some writers, a LONG (type 4).
            let len = if rd(at + 2, 2)? == 4 { 4 } else { 2 };
            let v = u32::from(PHOTOMETRIC_BLACK_IS_ZERO).to_le_bytes();
            let mut v = v[..len].to_vec();
            if !little {
                v.reverse();
            }
            let slot = out
                .get_mut(at + value_at..at + value_at + len)
                .ok_or_else(bad)?;
            slot.copy_from_slice(&v);
            return Ok(out);
        }
    }
    Err(bad())
}

#[cfg(test)]
#[path = "tiff_px_tests.rs"]
mod tests;
