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

#[test]
fn ccitt_group3_is_a_clear_error() {
    let file = build(&Spec {
        big_endian: false,
        width: 8,
        height: 1,
        bits: 1,
        compression: 3,
        photometric: 0,
        data: &[0],
        color_map: None,
    });
    let err = decode(&file, 0).unwrap_err();
    assert!(matches!(err, Error::Compression(_)), "{err}");
    assert!(err.to_string().contains("Group 3"));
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
