use super::*;
use std::io::BufWriter;
use tiff::encoder::{colortype, Rational, TiffEncoder};
use tiff::tags::ResolutionUnit;

/// Writes a `w` x `h` PNG whose left half is red and right half blue.
fn write_png(path: &Path, w: u32, h: u32) {
    let img = image::RgbaImage::from_fn(w, h, |x, _| {
        if x < w / 2 {
            image::Rgba([255, 0, 0, 255])
        } else {
            image::Rgba([0, 0, 255, 255])
        }
    });
    img.save(path).unwrap();
}

/// Writes a 2-page TIFF: page 0 is 40 x 20 gray 10 at 100 DPI, page 1 is 30 x 60 RGB green
/// with no physical resolution unit.
fn write_tiff(path: &Path) {
    let mut enc = TiffEncoder::new(BufWriter::new(File::create(path).unwrap())).unwrap();
    let mut img = enc.new_image::<colortype::Gray8>(40, 20).unwrap();
    img.resolution(ResolutionUnit::Inch, Rational { n: 100, d: 1 });
    img.write_data(&[10u8; 800]).unwrap();
    let mut img = enc.new_image::<colortype::RGB8>(30, 60).unwrap();
    img.resolution_unit(ResolutionUnit::None);
    let rgb: Vec<u8> = (0..30 * 60).flat_map(|_| [0u8, 200, 0]).collect();
    img.write_data(&rgb).unwrap();
}

#[test]
fn png_opens_as_one_page_at_default_dpi() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.PNG");
    write_png(&p, 200, 100);
    let f = ImageFile::open(&p).unwrap();
    assert_eq!(f.page_count(), 1);
    // image crate writes no pHYs chunk, so 200 px at 200 DPI is 1 in = 72 pt.
    let (w, h) = f.page_size(0).unwrap();
    assert!((w - 72.0).abs() < 1e-3 && (h - 36.0).abs() < 1e-3);
    assert_eq!(f.page_size(1), None);
}

#[test]
fn png_render_page_samples_both_halves() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.png");
    write_png(&p, 200, 100);
    let f = ImageFile::open(&p).unwrap();
    // scale 200/72 px per pt renders at native size.
    let img = f.render_page(0, 200.0 / 72.0).unwrap();
    assert_eq!((img.width, img.height), (200, 100));
    assert_eq!(&img.rgba[0..4], &[255, 0, 0, 255]);
    let last = (100 * 200 - 1) * 4;
    assert_eq!(&img.rgba[last..last + 4], &[0, 0, 255, 255]);
}

#[test]
fn render_region_offsets_and_pads_white() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("plan.png");
    write_png(&p, 200, 100);
    let f = ImageFile::open(&p).unwrap();
    // A 10 x 10 window straddling the right edge: first 5 columns blue, rest white.
    let img = f.render_region(0, 200.0 / 72.0, 195, 0, 10, 10).unwrap();
    assert_eq!(&img.rgba[0..4], &[0, 0, 255, 255]);
    assert_eq!(&img.rgba[9 * 4..9 * 4 + 4], &[255, 255, 255, 255]);
    // Half scale: the 200 px page renders 100 px wide.
    let half = f.render_page(0, 100.0 / 72.0).unwrap();
    assert_eq!((half.width, half.height), (100, 50));
}

#[test]
fn two_page_tiff_sizes_and_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("set.tif");
    write_tiff(&p);
    let f = ImageFile::open(&p).unwrap();
    assert_eq!(f.page_count(), 2);
    assert_eq!(f.page_pixels(0), Some((40, 20)));
    assert_eq!(f.page_pixels(1), Some((30, 60)));
    // 40 px at 100 DPI = 0.4 in = 28.8 pt.
    let (w, h) = f.page_size(0).unwrap();
    assert!((w - 28.8).abs() < 1e-3 && (h - 14.4).abs() < 1e-3);
    // No unit: default DPI.
    let (w1, _) = f.page_size(1).unwrap();
    assert!((w1 - 30.0 * 72.0 / DEFAULT_DPI).abs() < 1e-3);
    let g = f.render_page(0, 100.0 / 72.0).unwrap();
    assert_eq!((g.width, g.height), (40, 20));
    assert_eq!(&g.rgba[0..4], &[10, 10, 10, 255]);
    let c = f.render_page(1, DEFAULT_DPI / 72.0).unwrap();
    assert_eq!((c.width, c.height), (30, 60));
    assert_eq!(&c.rgba[0..4], &[0, 200, 0, 255]);
    // Back to page 0 after the cache moved to page 1.
    assert_eq!(
        &f.render_page(0, 1.0).unwrap().rgba[0..4],
        &[10, 10, 10, 255]
    );
}

#[test]
fn rotate_quarter_turns_pixels_clockwise() {
    // 2 x 1: red, blue.
    let img = Image {
        width: 2,
        height: 1,
        rgba: vec![255, 0, 0, 255, 0, 0, 255, 255],
    };
    let r = rotate_quarter(&img, 1);
    assert_eq!((r.width, r.height), (1, 2));
    assert_eq!(&r.rgba[0..4], &[255, 0, 0, 255]);
    let r2 = rotate_quarter(&img, 2);
    assert_eq!(&r2.rgba[0..4], &[0, 0, 255, 255]);
    assert_eq!(rotate_quarter(&img, 4), img);
    assert_eq!(rotate_quarter(&rotate_quarter(&img, 1), 3), img);
}

#[test]
fn rotate_point_round_trips_and_matches_image() {
    let size = (100.0, 50.0);
    for q in 0..4 {
        let p = (12.5, 30.0);
        let r = rotate_point(p, size, q);
        let back = unrotate_point(r, size, q);
        assert!((back.0 - p.0).abs() < 1e-9 && (back.1 - p.1).abs() < 1e-9);
    }
    // Top-left corner goes to the top-right of the turned page.
    assert_eq!(rotate_point((0.0, 0.0), size, 1), (50.0, 0.0));
}

#[test]
fn bad_input_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(
        ImageFile::open(&dir.path().join("plan.pdf")),
        Err(Error::Extension(_))
    ));
    assert!(matches!(
        ImageFile::open(&dir.path().join("missing.tif")),
        Err(Error::Io(_))
    ));
    let junk = dir.path().join("junk.tiff");
    std::fs::write(&junk, b"not a tiff at all").unwrap();
    assert!(ImageFile::open(&junk).is_err());
    let junk_png = dir.path().join("junk.png");
    std::fs::write(&junk_png, b"\x89PNG broken").unwrap();
    assert!(ImageFile::open(&junk_png).is_err());
    let p = dir.path().join("ok.png");
    write_png(&p, 4, 4);
    let f = ImageFile::open(&p).unwrap();
    assert!(matches!(f.render_page(3, 1.0), Err(Error::NoPage(3))));
    assert!(is_image_path(Path::new("a/B.TIF")));
    assert!(!is_image_path(Path::new("a/b.pdf")));
}
