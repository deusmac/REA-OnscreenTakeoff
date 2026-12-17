//! One opened plan file, PDF or raster image (TIFF, PNG, JPEG), behind the page API the
//! viewer uses. Plan import file types: OST-03-011, OST-03-016.

use std::path::Path;

pub use rea_pdf::Image;

/// Extensions offered in the open and new-project dialogs for plans.
pub const PLAN_EXTENSIONS: [&str; 6] = ["pdf", "tif", "tiff", "png", "jpg", "jpeg"];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Pdf(#[from] rea_pdf::Error),
    #[error("{0}")]
    Image(#[from] rea_image::Error),
}

pub enum PlanSource {
    Pdf(rea_pdf::PlanFile),
    Image(rea_image::ImageFile),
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
