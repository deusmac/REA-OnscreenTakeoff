//! One opened plan file, PDF or raster image (TIFF, PNG, JPEG), behind the page API the
//! viewer uses. Plan import file types: OST-03-011, OST-03-016.

use std::path::Path;

use rea_core::text_find::{words_from_chars, PdfPageFrame, TextRect};
pub use rea_pdf::Image;

/// Extensions offered in the open and new-project dialogs for plans.
pub const PLAN_EXTENSIONS: [&str; 6] = ["pdf", "tif", "tiff", "png", "jpg", "jpeg"];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Pdf(#[from] rea_pdf::Error),
    #[error("{0}")]
    Image(#[from] rea_image::Error),
    #[error("Cannot deskew: {0}.")]
    Deskew(String),
}

pub enum PlanSource {
    Pdf(rea_pdf::PlanFile),
    Image(rea_image::ImageFile),
}

/// Longest side, in pixels, of the PDF render a skew estimate runs on.
const SKEW_ESTIMATE_PX: f32 = 2000.0;

fn to_raster(img: Image) -> rea_image::Image {
    rea_image::Image {
        width: img.width,
        height: img.height,
        rgba: img.rgba,
    }
}

fn from_raster(img: rea_image::Image) -> Image {
    Image {
        width: img.width,
        height: img.height,
        rgba: img.rgba,
    }
}

impl PlanSource {
    /// Opens a raster image by extension, anything else as PDF.
    pub fn open(path: &Path) -> Result<Self, Error> {
        if rea_image::is_image_path(path) {
            Ok(Self::Image(rea_image::ImageFile::open(path)?))
        } else {
            Ok(Self::Pdf(rea_pdf::PlanFile::open(path)?))
        }
    }

    pub fn page_count(&self) -> usize {
        match self {
            Self::Pdf(f) => f.page_count(),
            Self::Image(f) => f.page_count(),
        }
    }

    pub fn page_size(&self, index: usize) -> Option<(f32, f32)> {
        match self {
            Self::Pdf(f) => f.page_size(index),
            Self::Image(f) => f.page_size(index),
        }
    }

    pub fn render_page(&self, index: usize, scale: f32) -> Result<Image, Error> {
        Ok(match self {
            Self::Pdf(f) => f.render_page(index, scale)?,
            Self::Image(f) => from_raster(f.render_page(index, scale)?),
        })
    }

    /// Words on a file page with their boxes in page points as displayed. `None` for a
    /// raster plan, which has no text layer. OST-01-056.
    pub fn page_words(&self, index: usize) -> Result<Option<Vec<(String, TextRect)>>, Error> {
        let Self::Pdf(f) = self else {
            return Ok(None);
        };
        let (w, h) = f.page_size(index).ok_or(rea_pdf::Error::NoPage(index))?;
        let text = f.page_text(index)?;
        let frame = PdfPageFrame {
            quarter_turns: text.quarter_turns,
            origin: (text.origin.0 as f64, text.origin.1 as f64),
            display_size: (w as f64, h as f64),
        };
        let chars: Vec<(char, TextRect)> = text
            .chars
            .iter()
            .map(|c| {
                let b = [c.left, c.bottom, c.right, c.top].map(f64::from);
                if b.iter().all(|v| v.is_finite()) {
                    (c.ch, frame.to_display(b[0], b[1], b[2], b[3]))
                } else {
                    // No box (a generated break): a word break.
                    (' ', TextRect::new(0.0, 0.0, 0.0, 0.0))
                }
            })
            .collect();
        Ok(Some(words_from_chars(&chars)))
    }

    pub fn render_region(
        &self,
        index: usize,
        scale: f32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) -> Result<Image, Error> {
        Ok(match self {
            Self::Pdf(f) => f.render_region(index, scale, x, y, width, height)?,
            Self::Image(f) => from_raster(f.render_region(index, scale, x, y, width, height)?),
        })
    }
}

/// Turns a rendered image clockwise by `quarters` quarter turns (OST-11-030), for showing
/// a rotated page from either source.
pub fn turn(img: Image, quarters: u32) -> Image {
    if quarters.is_multiple_of(4) {
        return img;
    }
    let raster = rea_image::Image {
        width: img.width,
        height: img.height,
        rgba: img.rgba,
    };
    from_raster(rea_image::rotate_quarter(&raster, quarters))
}

impl PlanSource {
    /// Like `render_region`, with the page turned back by `skew_deg` about its center
    /// (OST-11-039). An image plan resamples its decoded pixels; a PDF page (a scanned PDF)
    /// renders the skewed area the region needs at the same scale and resamples that, so
    /// page points mean the same deskewed points for both kinds.
    #[allow(clippy::too_many_arguments)]
    pub fn render_region_deskewed(
        &self,
        index: usize,
        scale: f32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        skew_deg: f64,
    ) -> Result<Image, Error> {
        if skew_deg == 0.0 || !skew_deg.is_finite() {
            return self.render_region(index, scale, x, y, width, height);
        }
        match self {
            Self::Image(f) => Ok(from_raster(
                f.render_region_deskewed(index, scale, x, y, width, height, skew_deg)?,
            )),
            Self::Pdf(f) => {
                let (w, h) = f.page_size(index).ok_or(rea_pdf::Error::NoPage(index))?;
                let (pw, ph) = (w * scale, h * scale);
                let center = (f64::from(pw) / 2.0, f64::from(ph) / 2.0);
                let limit = (pw.round() as i32, ph.round() as i32);
                let region = (x, y, width, height);
                let (sx, sy, sw, sh) =
                    rea_image::deskew::skewed_source_rect(region, center, skew_deg, limit);
                let src = if sw > 0 && sh > 0 {
                    to_raster(f.render_region(index, scale, sx, sy, sw, sh)?)
                } else {
                    rea_image::Image {
                        width: 0,
                        height: 0,
                        rgba: Vec::new(),
                    }
                };
                rea_image::deskew::deskew_region(&src, (sx, sy), region, center, skew_deg)
                    .map(from_raster)
                    .map_err(|e| Error::Deskew(e.to_string()))
            }
        }
    }

    /// Like `render_page`, deskewed as in `render_region_deskewed`.
    pub fn render_page_deskewed(
        &self,
        index: usize,
        scale: f32,
        skew_deg: f64,
    ) -> Result<Image, Error> {
        if skew_deg == 0.0 || !skew_deg.is_finite() {
            return self.render_page(index, scale);
        }
        let (w, h) = self
            .page_size(index)
            .ok_or(rea_image::Error::NoPage(index))?;
        let (pw, ph) = ((w * scale).round() as i32, (h * scale).round() as i32);
        self.render_region_deskewed(index, scale, 0, 0, pw.max(1), ph.max(1), skew_deg)
    }

    /// Estimated skew of a page in degrees (OST-11-039); an error for a page with no
    /// straight linework. A PDF page (a scanned PDF) is measured on a low resolution
    /// render, which is all the estimate's downsampled search uses anyway.
    pub fn estimate_skew(&self, index: usize) -> Result<f64, String> {
        match self {
            Self::Image(f) => f
                .estimate_page_skew(index)
                .map_err(|e| e.to_string())?
                .map_err(|e| format!("Cannot deskew: {e}.")),
            Self::Pdf(f) => {
                let (w, h) = f
                    .page_size(index)
                    .ok_or_else(|| format!("Page {} does not exist.", index + 1))?;
                let scale = SKEW_ESTIMATE_PX / w.max(h).max(1.0);
                let img = f.render_page(index, scale).map_err(|e| e.to_string())?;
                rea_image::deskew::estimate_skew(&to_raster(img))
                    .map_err(|e| format!("Cannot deskew: {e}."))
            }
        }
    }
}
