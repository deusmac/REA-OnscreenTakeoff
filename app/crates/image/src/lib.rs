//! Raster plan loading (TIFF, PNG, JPEG) with the same page API as `rea-pdf`, so the
//! viewer can show scanned plans like PDF pages. Covers the plan import file types of
//! OST-03-011 and OST-03-016 (a multipage TIFF becomes one page per image) and the per-page
//! quarter-turn rotation of OST-11-030 (`rotate_quarter`).
//!
//! Page coordinates are points (1/72 in) with the origin at the top-left corner. A render
//! scale is output pixels per point. An image pixel is `72 / dpi` points.

use std::fs::File;
use std::io::{BufReader, Read, Seek};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Dots per inch assumed when the file carries no resolution.
// shortcut: 200 DPI is the common scan resolution for plan sets; a file without a
// resolution tag gets the wrong page size until its scale is set, which is calibrated
// anyway, so quantities are unaffected.
pub const DEFAULT_DPI: f32 = 200.0;

/// File extensions this crate opens (lower case, no dot).
pub const EXTENSIONS: [&str; 5] = ["tif", "tiff", "png", "jpg", "jpeg"];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot read {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Image(#[from] image::ImageError),
    #[error("{0}")]
    Tiff(#[from] tiff::TiffError),
    #[error("{0}")]
    Png(#[from] png::DecodingError),
    #[error("unsupported TIFF pixel format {0}")]
    Unsupported(String),
    #[error("not a plan image type: {0}")]
    Extension(String),
    #[error("page {0} does not exist")]
    NoPage(usize),
    #[error("image has no pages")]
    Empty,
}

/// An RGBA image, row-major, 4 bytes per pixel.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Tiff,
    Other,
}

/// One page's pixel size and resolution.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PageInfo {
    px: (u32, u32),
    dpi: (f32, f32),
}

/// One opened raster plan file. Pages decode on demand; the last decoded page is kept.
pub struct ImageFile {
    path: std::path::PathBuf,
    kind: Kind,
    pages: Vec<PageInfo>,
    cache: Mutex<Option<(usize, Arc<Image>)>>,
}

/// True when `path` has an extension this crate opens.
pub fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

impl ImageFile {
    pub fn open(path: &Path) -> Result<Self, Error> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let kind = match ext.as_str() {
            "tif" | "tiff" => Kind::Tiff,
            "png" | "jpg" | "jpeg" => Kind::Other,
            _ => return Err(Error::Extension(path.display().to_string())),
        };
        let pages = match kind {
            Kind::Tiff => tiff_pages(BufReader::new(File::open(path)?))?,
            Kind::Other => {
                let px = image::image_dimensions(path)?;
                let dpi = if ext == "png" {
                    png_dpi(path)?
                } else {
                    // shortcut: JPEG JFIF/EXIF density is not read; JPEG plans use DEFAULT_DPI.
                    None
                };
                let dpi = dpi.unwrap_or((DEFAULT_DPI, DEFAULT_DPI));
                vec![PageInfo { px, dpi }]
            }
        };
        if pages.is_empty() {
            return Err(Error::Empty);
        }
        Ok(Self {
            path: path.to_path_buf(),
            kind,
            pages,
            cache: Mutex::new(None),
        })
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// Page width and height in points.
    pub fn page_size(&self, index: usize) -> Option<(f32, f32)> {
        self.pages.get(index).map(|p| {
            (
                p.px.0 as f32 * 72.0 / p.dpi.0,
                p.px.1 as f32 * 72.0 / p.dpi.1,
            )
        })
    }

    /// Page width and height in image pixels.
    pub fn page_pixels(&self, index: usize) -> Option<(u32, u32)> {
        self.pages.get(index).map(|p| p.px)
    }

    /// Renders the whole page at `scale` pixels per point.
    pub fn render_page(&self, index: usize, scale: f32) -> Result<Image, Error> {
        let (w, h) = self.page_size(index).ok_or(Error::NoPage(index))?;
        let (pw, ph) = ((w * scale).round() as i32, (h * scale).round() as i32);
        self.render_region(index, scale, 0, 0, pw.max(1), ph.max(1))
    }

    /// Renders the `width` x `height` pixel window whose top-left corner sits at pixel
    /// (`x`, `y`) of the page rendered at `scale`. Pixels outside the page are white.
    // shortcut: nearest-neighbour sampling; thin lines can drop out when zoomed far out.
    pub fn render_region(
        &self,
        index: usize,
        scale: f32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) -> Result<Image, Error> {
        let info = *self.pages.get(index).ok_or(Error::NoPage(index))?;
        let src = self.decoded(index)?;
        let (w, h) = (width.max(0) as usize, height.max(0) as usize);
        let kx = scale * 72.0 / info.dpi.0;
        let ky = scale * 72.0 / info.dpi.1;
        let mut rgba = vec![255u8; w * h * 4];
        if kx <= 0.0 || ky <= 0.0 || !kx.is_finite() || !ky.is_finite() {
            return Ok(Image {
                width: w,
                height: h,
                rgba,
            });
        }
        let cols: Vec<Option<usize>> = (0..w)
            .map(|c| {
                let sx = ((x as f32 + c as f32 + 0.5) / kx).floor();
                (sx >= 0.0 && (sx as usize) < src.width).then_some(sx as usize)
            })
            .collect();
        for r in 0..h {
            let sy = ((y as f32 + r as f32 + 0.5) / ky).floor();
            if sy < 0.0 || sy as usize >= src.height {
                continue;
            }
            let row = sy as usize * src.width;
            for (c, sx) in cols.iter().enumerate() {
                if let Some(sx) = sx {
                    let s = (row + sx) * 4;
                    let d = (r * w + c) * 4;
                    rgba[d..d + 4].copy_from_slice(&src.rgba[s..s + 4]);
                }
            }
        }
        Ok(Image {
            width: w,
            height: h,
            rgba,
        })
    }

    fn decoded(&self, index: usize) -> Result<Arc<Image>, Error> {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((i, img)) = cache.as_ref() {
            if *i == index {
                return Ok(img.clone());
            }
        }
        let img = Arc::new(match self.kind {
            Kind::Tiff => tiff_decode(BufReader::new(File::open(&self.path)?), index)?,
            Kind::Other => {
                let rgba = image::open(&self.path)?.into_rgba8();
                Image {
                    width: rgba.width() as usize,
                    height: rgba.height() as usize,
                    rgba: rgba.into_raw(),
                }
            }
        });
        *cache = Some((index, img.clone()));
        Ok(img)
    }
}

/// Rotates an image clockwise by `quarters` quarter turns (OST-11-030, rotate 90).
pub fn rotate_quarter(img: &Image, quarters: u32) -> Image {
    let q = quarters % 4;
    if q == 0 {
        return img.clone();
    }
    let (w, h) = (img.width, img.height);
    let (nw, nh) = if q % 2 == 1 { (h, w) } else { (w, h) };
    let mut out = vec![0u8; img.rgba.len()];
    for y in 0..h {
        for x in 0..w {
            let (nx, ny) = match q {
                1 => (h - 1 - y, x),
                2 => (w - 1 - x, h - 1 - y),
                _ => (y, w - 1 - x),
            };
            let s = (y * w + x) * 4;
            let d = (ny * nw + nx) * 4;
            out[d..d + 4].copy_from_slice(&img.rgba[s..s + 4]);
        }
    }
    Image {
        width: nw,
        height: nh,
        rgba: out,
    }
}

/// Maps a point on an unrotated page of size `size` (points) to the page turned clockwise
/// by `quarters` quarter turns, so takeoff stored in unrotated coordinates can be drawn on a
/// rotated view.
pub fn rotate_point(p: (f64, f64), size: (f64, f64), quarters: u32) -> (f64, f64) {
    let (w, h) = size;
    match quarters % 4 {
        0 => p,
        1 => (h - p.1, p.0),
        2 => (w - p.0, h - p.1),
        _ => (p.1, w - p.0),
    }
}

/// Inverse of `rotate_point`: a point on the rotated view back to unrotated page points.
pub fn unrotate_point(p: (f64, f64), size: (f64, f64), quarters: u32) -> (f64, f64) {
    let (w, h) = size;
    match quarters % 4 {
        0 => p,
        1 => (p.1, h - p.0),
        2 => (w - p.0, h - p.1),
        _ => (w - p.1, p.0),
    }
}

fn png_dpi(path: &Path) -> Result<Option<(f32, f32)>, Error> {
    let reader = png::Decoder::new(BufReader::new(File::open(path)?)).read_info()?;
    Ok(reader.info().pixel_dims.and_then(|d| {
        (d.unit == png::Unit::Meter && d.xppu > 0 && d.yppu > 0)
            .then_some((d.xppu as f32 * 0.0254, d.yppu as f32 * 0.0254))
    }))
}

fn tiff_rational(v: Option<tiff::decoder::ifd::Value>) -> Option<f32> {
    match v? {
        tiff::decoder::ifd::Value::Rational(n, d) if d > 0 && n > 0 => Some(n as f32 / d as f32),
        _ => None,
    }
}

fn tiff_dpi<R: Read + Seek>(dec: &mut tiff::decoder::Decoder<R>) -> Result<(f32, f32), Error> {
    use tiff::tags::Tag;
    let unit = dec
        .find_tag(Tag::ResolutionUnit)?
        .and_then(|v| v.into_u16().ok())
        .unwrap_or(2);
    // Unit 2 is inch, 3 is centimetre; 1 (none) carries no physical size.
    let per_inch = match unit {
        2 => 1.0,
        3 => 2.54,
        _ => return Ok((DEFAULT_DPI, DEFAULT_DPI)),
    };
    let x = tiff_rational(dec.find_tag(Tag::XResolution)?);
    let y = tiff_rational(dec.find_tag(Tag::YResolution)?);
    Ok(match (x, y) {
        (Some(x), Some(y)) => (x * per_inch, y * per_inch),
        (Some(x), None) => (x * per_inch, x * per_inch),
        _ => (DEFAULT_DPI, DEFAULT_DPI),
    })
}

fn tiff_pages<R: Read + Seek>(r: R) -> Result<Vec<PageInfo>, Error> {
    let mut dec = tiff::decoder::Decoder::new(r)?;
    let mut pages = Vec::new();
    loop {
        pages.push(PageInfo {
            px: dec.dimensions()?,
            dpi: tiff_dpi(&mut dec)?,
        });
        if !dec.more_images() {
            break;
        }
        dec.next_image()?;
    }
    Ok(pages)
}

fn tiff_decode<R: Read + Seek>(r: R, index: usize) -> Result<Image, Error> {
    use tiff::decoder::DecodingResult;
    use tiff::ColorType;
    let mut dec = tiff::decoder::Decoder::new(r)?;
    dec.seek_to_image(index).map_err(|_| Error::NoPage(index))?;
    let (w, h) = dec.dimensions()?;
    let color = dec.colortype()?;
    let data = dec.read_image()?;
    let bytes: Vec<u8> = match data {
        DecodingResult::U8(v) => v,
        DecodingResult::U16(v) => v.into_iter().map(|s| (s >> 8) as u8).collect(),
        _ => return Err(Error::Unsupported(format!("{color:?}"))),
    };
    let n = w as usize * h as usize;
    let mut rgba = Vec::with_capacity(n * 4);
    match color {
        ColorType::Gray(8 | 16) => bytes.iter().take(n).for_each(|&g| {
            rgba.extend_from_slice(&[g, g, g, 255]);
        }),
        ColorType::GrayA(8 | 16) => bytes.chunks_exact(2).take(n).for_each(|p| {
            rgba.extend_from_slice(&[p[0], p[0], p[0], p[1]]);
        }),
        ColorType::RGB(8 | 16) => bytes.chunks_exact(3).take(n).for_each(|p| {
            rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
        }),
        ColorType::RGBA(8 | 16) => rgba.extend_from_slice(&bytes[..(n * 4).min(bytes.len())]),
        // shortcut: 1-bit (bitonal CCITT) and palette TIFFs are not decoded yet.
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

#[cfg(test)]
mod tests;
