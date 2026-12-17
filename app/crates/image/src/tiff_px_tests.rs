use super::*;

/// Fields of a small one-strip TIFF built by hand for these tests.
struct Spec<'a> {
    big_endian: bool,
    width: u32,
    height: u32,
    bits: u16,
    compression: u16,
    photometric: u16,
    data: &'a [u8],
    color_map: Option<&'a [u16]>,
}

/// Writes a classic TIFF with one strip holding `data` as given (already packed or
/// compressed), the data right after the header and the directory after the data.
fn build(s: &Spec) -> Vec<u8> {
    build_with(s, &[])
}

/// As `build`, with extra one-value SHORT or LONG directory entries `(tag, type, value)`.
fn build_with(s: &Spec, extra: &[(u16, u16, u32)]) -> Vec<u8> {
    let put16 = |out: &mut Vec<u8>, v: u16| {
        out.extend_from_slice(&if s.big_endian {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        })
    };
    let put32 = |out: &mut Vec<u8>, v: u32| {
        out.extend_from_slice(&if s.big_endian {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        })
    };
    let mut out = Vec::new();
    out.extend_from_slice(if s.big_endian { b"MM" } else { b"II" });
    put16(&mut out, 42);
    let data_at = 8u32;
    let map_at = data_at + s.data.len() as u32;
    let map_len = s.color_map.map_or(0, |m| m.len() as u32 * 2);
    let ifd_at = map_at + map_len;
    put32(&mut out, ifd_at);
    out.extend_from_slice(s.data);
    if let Some(m) = s.color_map {
        for &v in m {
            put16(&mut out, v);
        }
    }
    // (tag, type, count, value): type 3 SHORT, 4 LONG. SHORT values sit left-justified.
    let mut entries: Vec<(u16, u16, u32, u32)> = vec![
        (256, 4, 1, s.width),
        (257, 4, 1, s.height),
        (258, 3, 1, u32::from(s.bits)),
        (259, 3, 1, u32::from(s.compression)),
        (262, 3, 1, u32::from(s.photometric)),
        (273, 4, 1, data_at),
        (277, 3, 1, 1),
        (278, 4, 1, s.height),
        (279, 4, 1, s.data.len() as u32),
    ];
    if let Some(m) = s.color_map {
        entries.push((320, 3, m.len() as u32, map_at));
    }
    entries.extend(extra.iter().map(|&(t, ty, v)| (t, ty, 1, v)));
    entries.sort_by_key(|e| e.0);
    put16(&mut out, entries.len() as u16);
    for (tag, ty, count, value) in entries {
        put16(&mut out, tag);
        put16(&mut out, ty);
        put32(&mut out, count);
        if ty == 3 && count == 1 {
            put16(&mut out, value as u16);
            put16(&mut out, 0);
        } else {
            put32(&mut out, value);
        }
    }
    put32(&mut out, 0);
    out
}

/// Packs one row of bits (true = bit set), most significant bit first, padded to a byte.
fn pack(row: &[bool]) -> Vec<u8> {
    row.chunks(8)
        .map(|c| {
            c.iter()
                .enumerate()
                .fold(0u8, |b, (i, &on)| b | (u8::from(on) << (7 - i)))
        })
        .collect()
}

/// A 10 x 3 bitonal pattern: a diagonal plus the whole bottom row set.
fn pattern() -> Vec<Vec<bool>> {
    (0..3)
        .map(|y| (0..10).map(|x| y == 2 || x == y * 3).collect())
        .collect()
}

fn px(img: &Image, x: usize, y: usize) -> [u8; 4] {
    let i = (y * img.width + x) * 4;
    img.rgba[i..i + 4].try_into().unwrap()
}

const BLACK: [u8; 4] = [0, 0, 0, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];

fn bitonal(photometric: u16) -> Image {
    let data: Vec<u8> = pattern().iter().flat_map(|r| pack(r)).collect();
    let file = build(&Spec {
        big_endian: false,
        width: 10,
        height: 3,
        bits: 1,
        compression: 1,
        photometric,
        data: &data,
        color_map: None,
    });
    decode(&file, 0).unwrap()
}

#[test]
fn bitonal_black_is_zero_set_bits_are_white() {
    let img = bitonal(1);
    assert_eq!((img.width, img.height), (10, 3));
    for (y, row) in pattern().iter().enumerate() {
        for (x, &on) in row.iter().enumerate() {
            assert_eq!(px(&img, x, y), if on { WHITE } else { BLACK }, "{x},{y}");
        }
    }
}

#[test]
fn bitonal_white_is_zero_set_bits_are_black() {
    let img = bitonal(0);
    for (y, row) in pattern().iter().enumerate() {
        for (x, &on) in row.iter().enumerate() {
            assert_eq!(px(&img, x, y), if on { BLACK } else { WHITE }, "{x},{y}");
        }
    }
}

#[test]
fn ccitt_group4_bitonal_decodes() {
    use fax::{encoder::Encoder, Color, VecWriter};
    let (w, h) = (37u16, 5u16);
    // A black frame one pixel wide with a black dot in the middle.
    let black = |x: u16, y: u16| x == 0 || y == 0 || x == w - 1 || y == h - 1 || (x, y) == (18, 2);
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
    let file = build(&Spec {
        big_endian: false,
        width: w.into(),
        height: h.into(),
        bits: 1,
        compression: 4,
        photometric: 0,
        data: &data,
        color_map: None,
    });
    let img = decode(&file, 0).unwrap();
    for y in 0..h {
        for x in 0..w {
            let want = if black(x, y) { BLACK } else { WHITE };
            assert_eq!(px(&img, x.into(), y.into()), want, "{x},{y}");
        }
    }
}

/// A frame with a dot, as in the Group 4 test, black = true.
fn fax_pattern(w: usize, h: usize) -> Vec<Vec<bool>> {
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| x == 0 || y == 0 || x == w - 1 || y == h - 1 || (x, y) == (w / 2, 2))
                .collect()
        })
        .collect()
}

/// Encodes rows as modified Huffman: byte aligned rows (compression 2) or each row after an
/// end-of-line code, with fill bits so every code ends on a byte boundary (compression 3).
fn fax_encode(rows: &[Vec<bool>], eol: bool) -> Vec<u8> {
    use fax::{BitWriter, Bits, VecWriter};
    let mut w = VecWriter::new();
    for row in rows {
        if eol {
            w.write(Bits { data: 0, len: 4 }).unwrap();
            w.write(Bits { data: 1, len: 12 }).unwrap();
        }
        crate::ccitt_g3::tests::encode_row(&mut w, row);
        if !eol {
            w.pad();
        }
    }
    w.finish()
}

fn check_fax(img: &Image, rows: &[Vec<bool>], black_is_one: bool) {
    for (y, row) in rows.iter().enumerate() {
        for (x, &b) in row.iter().enumerate() {
            let want = if b == black_is_one { BLACK } else { WHITE };
            assert_eq!(px(img, x, y), want, "{x},{y}");
        }
    }
}

fn fax_spec(w: usize, h: usize, compression: u16, photometric: u16, data: &[u8]) -> Spec<'_> {
    Spec {
        big_endian: false,
        width: w as u32,
        height: h as u32,
        bits: 1,
        compression,
        photometric,
        data,
        color_map: None,
    }
}

#[test]
fn ccitt_modified_huffman_decodes() {
    let rows = fax_pattern(37, 5);
    let data = fax_encode(&rows, false);
    let img = decode(&build(&fax_spec(37, 5, 2, 0, &data)), 0).unwrap();
    check_fax(&img, &rows, true);
    // BlackIsZero flips the meaning of the runs.
    let img = decode(&build(&fax_spec(37, 5, 2, 1, &data)), 0).unwrap();
    check_fax(&img, &rows, false);
}

#[test]
fn ccitt_group3_one_dimensional_decodes() {
    let rows = fax_pattern(70, 6);
    let data = fax_encode(&rows, true);
    let img = decode(
        &build_with(&fax_spec(70, 6, 3, 0, &data), &[(292, 4, 4)]),
        0,
    )
    .unwrap();
    check_fax(&img, &rows, true);
    // Same data stored least significant bit first (FillOrder 2).
    let flipped: Vec<u8> = data.iter().map(|b| b.reverse_bits()).collect();
    let file = build_with(&fax_spec(70, 6, 3, 0, &flipped), &[(266, 3, 2)]);
    check_fax(&decode(&file, 0).unwrap(), &rows, true);
}

/// Packs '0' and '1' characters (spaces ignored) most significant bit first.
fn bit_string(s: &str) -> Vec<u8> {
    let bits: Vec<bool> = s
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| c == '1')
        .collect();
    bits.chunks(8)
        .map(|c| {
            c.iter()
                .enumerate()
                .fold(0u8, |b, (k, &on)| b | (u8::from(on) << (7 - k)))
        })
        .collect()
}

#[test]
fn ccitt_group3_two_dimensional_decodes() {
    // A vertical line at x 3 on an 8 pixel row: a one-dimensional first row (EOL + 1), then
    // two-dimensional rows (EOL + 0) of three V0 codes.
    let eol = "000000000001";
    let s = format!("{eol}1 1000 010 1011 {eol}0 111 {eol}0 111");
    let data = bit_string(&s);
    let file = build_with(&fax_spec(8, 3, 3, 0, &data), &[(292, 4, 1)]);
    let img = decode(&file, 0).unwrap();
    let rows: Vec<Vec<bool>> = (0..3).map(|_| (0..8).map(|x| x == 3).collect()).collect();
    check_fax(&img, &rows, true);
}

#[test]
fn ccitt_group4_fill_order_2_decodes() {
    // Same vertical line coded as Group 4, bits stored least significant first.
    let data: Vec<u8> = bit_string("001 1000 010 1 111 111")
        .iter()
        .map(|b| b.reverse_bits())
        .collect();
    let file = build_with(&fax_spec(8, 3, 4, 0, &data), &[(266, 3, 2)]);
    let rows: Vec<Vec<bool>> = (0..3).map(|_| (0..8).map(|x| x == 3).collect()).collect();
    check_fax(&decode(&file, 0).unwrap(), &rows, true);
    // Uncompressed mode allowed by Group4Options is a clear error.
    let file = build_with(&fax_spec(8, 3, 4, 0, &data), &[(293, 4, 2)]);
    assert!(matches!(decode(&file, 0), Err(Error::Compression(_))));
}

#[test]
fn ccitt_group3_damaged_data_is_an_error() {
    let err = decode(&build(&fax_spec(8, 2, 3, 0, &[0, 0, 0])), 0).unwrap_err();
    assert!(err.to_string().contains("CCITT"), "{err}");
}

/// A 16-entry color map with entry i = (i * 4096, 65535 - i * 4096, 32768) in 16 bit.
fn map16() -> Vec<u16> {
    let r = (0..16).map(|i| i * 4096);
    let g = (0..16).map(|i| 65535 - i * 4096);
    let b = (0..16).map(|_| 32768);
    r.chain(g).chain(b).collect()
}

fn map_color(i: u16) -> [u8; 4] {
    [
        ((i * 4096) >> 8) as u8,
        ((65535 - i * 4096) >> 8) as u8,
        128,
        255,
    ]
}

#[test]
fn palette_4_bit_odd_width_both_byte_orders() {
    // 3 x 2, indices row 0: 1 2 15, row 1: 0 7 9; rows padded to a byte.
    let data = [0x12, 0xF0, 0x07, 0x90];
    let idx = [[1u16, 2, 15], [0, 7, 9]];
    for big_endian in [false, true] {
        let file = build(&Spec {
            big_endian,
            width: 3,
            height: 2,
            bits: 4,
            compression: 1,
            photometric: 3,
            data: &data,
            color_map: Some(&map16()),
        });
        let img = decode(&file, 0).unwrap();
        for (y, row) in idx.iter().enumerate() {
            for (x, &i) in row.iter().enumerate() {
                assert_eq!(px(&img, x, y), map_color(i), "{x},{y} be={big_endian}");
            }
        }
    }
}

#[test]
fn palette_8_bit_maps_every_index() {
    let mut map = vec![0u16; 256 * 3];
    for i in 0..256 {
        map[i] = (i as u16) << 8; // red ramps up
        map[256 + i] = 0xFF00; // green full
        map[512 + i] = ((255 - i) as u16) << 8; // blue ramps down
    }
    let data: Vec<u8> = (0..=255).collect();
    let file = build(&Spec {
        big_endian: false,
        width: 16,
        height: 16,
        bits: 8,
        compression: 1,
        photometric: 3,
        data: &data,
        color_map: Some(&map),
    });
    let img = decode(&file, 0).unwrap();
    for i in 0..256usize {
        assert_eq!(px(&img, i % 16, i / 16), [i as u8, 255, 255 - i as u8, 255]);
    }
}

#[test]
fn palette_tiff_opens_through_image_file() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("scan.tif");
    let file = build(&Spec {
        big_endian: false,
        width: 3,
        height: 2,
        bits: 4,
        compression: 1,
        photometric: 3,
        data: &[0x12, 0xF0, 0x07, 0x90],
        color_map: Some(&map16()),
    });
    std::fs::write(&p, file).unwrap();
    let f = crate::ImageFile::open(&p).unwrap();
    let img = f.render_page(0, crate::DEFAULT_DPI / 72.0).unwrap();
    assert_eq!((img.width, img.height), (3, 2));
    assert_eq!(px(&img, 2, 0), map_color(15));
}

#[test]
fn bad_input_is_an_error() {
    // Not a TIFF at all.
    assert!(decode(b"not a tiff file", 0).is_err());
    // A palette image whose color map is too short for 4 bit.
    let short_map = [0u16; 6];
    let file = build(&Spec {
        big_endian: false,
        width: 3,
        height: 2,
        bits: 4,
        compression: 1,
        photometric: 3,
        data: &[0x12, 0xF0, 0x07, 0x90],
        color_map: Some(&short_map),
    });
    assert!(decode(&file, 0).is_err());
    // Strip shorter than the image says.
    let file = build(&Spec {
        big_endian: false,
        width: 64,
        height: 64,
        bits: 1,
        compression: 1,
        photometric: 1,
        data: &[0; 3],
        color_map: None,
    });
    assert!(decode(&file, 0).is_err());
    // Directory pointer past the end, and a wrong magic number.
    assert!(patch_photometric(b"II*\0\x08\0\0\0", 9_999).is_err());
    assert!(patch_photometric(b"XX*\0\x08\0\0\0", 8).is_err());
    // A page that does not exist.
    assert!(matches!(decode(&bitonal_file(), 3), Err(Error::NoPage(3))));
}

fn bitonal_file() -> Vec<u8> {
    build(&Spec {
        big_endian: false,
        width: 8,
        height: 1,
        bits: 1,
        compression: 1,
        photometric: 1,
        data: &[0xAA],
        color_map: None,
    })
}
