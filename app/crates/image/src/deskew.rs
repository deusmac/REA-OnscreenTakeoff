//! Deskew for scanned image plans (OST-11-039 to OST-11-041): estimate how far a scan is
//! turned off square and render it turned back by that small angle.
//!
//! Angle convention: the skew is the angle in degrees by which the plan's horizontal lines
//! rise to the right on screen (image y points down), so a positive skew is a
//! counterclockwise turn as seen. Deskewing turns the image back by that angle about the
//! page center; the page size does not change and uncovered corners are white.

use crate::{Error, Image, ImageFile};

/// Errors for bad deskew input.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
pub enum DeskewError {
    #[error("the image has no pixels")]
    Empty,
    #[error("the pixel buffer does not match the image size")]
    BadBuffer,
    #[error("the angle is not a finite number")]
    NotFinite,
    #[error("no dark lines were found to measure the skew from")]
    NoContent,
}

/// Largest skew searched, in degrees either way.
pub const MAX_SKEW_DEG: f64 = 5.0;
/// Search step in degrees; the best step is refined by a parabola through its neighbors.
pub const SKEW_STEP_DEG: f64 = 0.1;
/// Longest side of the downsampled copy the estimate runs on, in pixels.
const ESTIMATE_PX: usize = 1000;
/// Luminance under which a pixel counts as ink.
const INK: u32 = 128;

fn check(img: &Image) -> Result<(), DeskewError> {
    if img.width == 0 || img.height == 0 {
        return Err(DeskewError::Empty);
    }
    if img.rgba.len() != img.width * img.height * 4 {
        return Err(DeskewError::BadBuffer);
    }
    Ok(())
}

fn luminance(px: &[u8]) -> u32 {
    (u32::from(px[0]) * 299 + u32::from(px[1]) * 587 + u32::from(px[2]) * 114) / 1000
}

/// Ink pixel positions on a copy shrunk so its longest side is at most `ESTIMATE_PX`. A
/// block counts as ink when any pixel in it is ink, so thin lines survive the shrink.
fn ink_points(img: &Image) -> (Vec<(f64, f64)>, usize, usize) {
    let k = img.width.max(img.height).div_ceil(ESTIMATE_PX).max(1);
    let (w, h) = (img.width.div_ceil(k), img.height.div_ceil(k));
    let mut ink = vec![false; w * h];
    for y in 0..img.height {
        let row = y * img.width;
        for x in 0..img.width {
            let i = (row + x) * 4;
            if luminance(&img.rgba[i..i + 4]) < INK {
                ink[(y / k) * w + x / k] = true;
            }
        }
    }
    let pts = ink
        .iter()
        .enumerate()
        .filter(|(_, v)| **v)
        .map(|(i, _)| ((i % w) as f64 + 0.5, (i / w) as f64 + 0.5))
        .collect();
    (pts, w, h)
}

/// How sharply the ink lines up along rows and columns turned by `deg`: the sum of
/// squared bin counts of both projection profiles. Lines that line up fill few bins.
fn profile_score(pts: &[(f64, f64)], w: usize, h: usize, deg: f64) -> f64 {
    let (s, c) = deg.to_radians().sin_cos();
    let off = (w + h) as f64;
    let n = 2 * (w + h) + 2;
    let mut rows = vec![0u32; n];
    let mut cols = vec![0u32; n];
    for &(x, y) in pts {
        // Normal of the skewed horizontals, then of the skewed verticals.
        let r = (x * s + y * c + off).floor();
        let q = (x * c - y * s + off).floor();
        if r >= 0.0 && (r as usize) < n {
            rows[r as usize] += 1;
        }
        if q >= 0.0 && (q as usize) < n {
            cols[q as usize] += 1;
        }
    }
    rows.iter()
        .chain(&cols)
        .map(|&v| f64::from(v) * f64::from(v))
        .sum()
}

/// Estimates the skew of a scanned plan in degrees (see the module doc for the sign),
/// within plus or minus `MAX_SKEW_DEG`. Projection profile method: the ink is projected
/// onto rows and columns turned by each candidate angle, in `SKEW_STEP_DEG` steps, on a
/// downsampled copy; the angle whose profiles are most peaked wins, refined by a parabola.
// shortcut: global search over the whole page; a plan whose skew is beyond 5 degrees or
// with little straight linework reads wrong. Upgrade with a coarse-to-fine search or a
// Hough pass if scans like that turn up.
pub fn estimate_skew(img: &Image) -> Result<f64, DeskewError> {
    check(img)?;
    let (pts, w, h) = ink_points(img);
    if pts.len() < 2 {
        return Err(DeskewError::NoContent);
    }
    let steps = (MAX_SKEW_DEG / SKEW_STEP_DEG).round() as i32;
    let scores: Vec<(f64, f64)> = (-steps..=steps)
        .map(|i| {
            let deg = f64::from(i) * SKEW_STEP_DEG;
            (deg, profile_score(&pts, w, h, deg))
        })
        .collect();
    let best = (0..scores.len())
        .max_by(|&a, &b| scores[a].1.total_cmp(&scores[b].1))
        .ok_or(DeskewError::NoContent)?;
    let mut deg = scores[best].0;
    if best > 0 && best + 1 < scores.len() {
        let (l, m, r) = (scores[best - 1].1, scores[best].1, scores[best + 1].1);
        let denom = l - 2.0 * m + r;
        if denom.abs() > f64::EPSILON {
            deg += (0.5 * (l - r) / denom).clamp(-0.5, 0.5) * SKEW_STEP_DEG;
        }
    }
    Ok(deg)
}

/// Bilinear sample at continuous pixel position (`x`, `y`) (pixel centers at .5); white
/// outside the image.
fn sample(img: &Image, x: f64, y: f64) -> [u8; 4] {
    let (fx, fy) = (x - 0.5, y - 0.5);
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - x0, fy - y0);
    let px = |xi: f64, yi: f64| -> [f64; 4] {
        if xi < 0.0 || yi < 0.0 || xi as usize >= img.width || yi as usize >= img.height {
            return [255.0; 4];
        }
        let i = (yi as usize * img.width + xi as usize) * 4;
        let p = &img.rgba[i..i + 4];
        [p[0], p[1], p[2], p[3]].map(f64::from)
    };
    let (a, b, c, d) = (
        px(x0, y0),
        px(x0 + 1.0, y0),
        px(x0, y0 + 1.0),
        px(x0 + 1.0, y0 + 1.0),
    );
    let mut out = [0u8; 4];
    for k in 0..4 {
        let top = a[k] + (b[k] - a[k]) * tx;
        let bottom = c[k] + (d[k] - c[k]) * tx;
        out[k] = (top + (bottom - top) * ty).round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// Where a deskewed point `p` was on the skewed image: `p` turned by the skew about
/// `center`.
fn skewed_from(p: (f64, f64), center: (f64, f64), sin_cos: (f64, f64)) -> (f64, f64) {
    let (s, c) = sin_cos;
    let (vx, vy) = (p.0 - center.0, p.1 - center.1);
    (center.0 + vx * c + vy * s, center.1 - vx * s + vy * c)
}

/// Turns `img` back by `skew_deg` about its center (bilinear), keeping its size; uncovered
/// corners are white. A zero skew returns a copy.
pub fn deskew(img: &Image, skew_deg: f64) -> Result<Image, DeskewError> {
    check(img)?;
    if !skew_deg.is_finite() {
        return Err(DeskewError::NotFinite);
    }
    if skew_deg == 0.0 {
        return Ok(img.clone());
    }
    let sc = skew_deg.to_radians().sin_cos();
    let center = (img.width as f64 / 2.0, img.height as f64 / 2.0);
    let mut rgba = vec![0u8; img.rgba.len()];
    for y in 0..img.height {
        for x in 0..img.width {
            let (sx, sy) = skewed_from((x as f64 + 0.5, y as f64 + 0.5), center, sc);
            let d = (y * img.width + x) * 4;
            rgba[d..d + 4].copy_from_slice(&sample(img, sx, sy));
        }
    }
    Ok(Image {
        width: img.width,
        height: img.height,
        rgba,
    })
}

impl ImageFile {
    /// Skew of page `index` (see `estimate_skew`), measured on the full decoded page.
    pub fn estimate_page_skew(&self, index: usize) -> Result<Result<f64, DeskewError>, Error> {
        let img = self.decoded(index)?;
        Ok(estimate_skew(&img))
    }

    /// Like `render_region`, with the page turned back by `skew_deg` about its center
    /// (bilinear). Page points stay the deskewed page's points.
    // shortcut: bilinear even when zoomed far out (no area averaging); fine lines can
    // shimmer at low zoom. Upgrade with a mip level if it shows.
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
        let info = *self.pages.get(index).ok_or(Error::NoPage(index))?;
        let src = self.decoded(index)?;
        let (w, h) = (width.max(0) as usize, height.max(0) as usize);
        let scale = f64::from(scale);
        let mut rgba = vec![255u8; w * h * 4];
        if scale <= 0.0 || !scale.is_finite() {
            return Ok(Image {
                width: w,
                height: h,
                rgba,
            });
        }
        // Page points per source pixel on each axis.
        let (ppx, ppy) = (72.0 / f64::from(info.dpi.0), 72.0 / f64::from(info.dpi.1));
        let center = (src.width as f64 * ppx / 2.0, src.height as f64 * ppy / 2.0);
        let sc = skew_deg.to_radians().sin_cos();
        for r in 0..h {
            for c in 0..w {
                let p = (
                    (f64::from(x) + c as f64 + 0.5) / scale,
                    (f64::from(y) + r as f64 + 0.5) / scale,
                );
                let (qx, qy) = skewed_from(p, center, sc);
                let d = (r * w + c) * 4;
                rgba[d..d + 4].copy_from_slice(&sample(&src, qx / ppx, qy / ppy));
            }
        }
        Ok(Image {
            width: w,
            height: h,
            rgba,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A white `w` x `h` plan with horizontal and vertical lines 3 px thick, turned so its
    /// horizontals rise to the right by `skew` degrees.
    fn skewed_plan(w: usize, h: usize, skew: f64) -> Image {
        let mut rgba = vec![255u8; w * h * 4];
        let (s, c) = skew.to_radians().sin_cos();
        let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
        for y in 0..h {
            for x in 0..w {
                let (vx, vy) = (x as f64 + 0.5 - cx, y as f64 + 0.5 - cy);
                // Back to the unskewed plan: turn the other way.
                let (ux, uy) = (vx * c - vy * s, vx * s + vy * c);
                let on_h = (uy.rem_euclid(45.0)) < 3.0 && ux.abs() < 0.4 * w as f64;
                let on_v = (ux.rem_euclid(150.0)) < 3.0 && uy.abs() < 0.4 * h as f64;
                if on_h || on_v {
                    let i = (y * w + x) * 4;
                    rgba[i..i + 3].fill(0);
                }
            }
        }
        Image {
            width: w,
            height: h,
            rgba,
        }
    }

    #[test]
    fn estimate_finds_synthetic_skew_within_a_fifth_of_a_degree() {
        for skew in [0.0, 2.3, -3.7, 4.5, -0.6] {
            let img = skewed_plan(1200, 900, skew);
            let est = estimate_skew(&img).unwrap();
            assert!((est - skew).abs() <= 0.2, "skew {skew}: estimated {est}");
        }
    }

    #[test]
    fn estimate_works_on_a_large_page_through_the_downsample() {
        let img = skewed_plan(2600, 1800, 1.4);
        let est = estimate_skew(&img).unwrap();
        assert!((est - 1.4).abs() <= 0.2, "estimated {est}");
    }

    #[test]
    fn deskew_keeps_size_and_straightens() {
        let img = skewed_plan(900, 700, 3.0);
        let fixed = deskew(&img, 3.0).unwrap();
        assert_eq!((fixed.width, fixed.height), (900, 700));
        let est = estimate_skew(&fixed).unwrap();
        assert!(est.abs() <= 0.2, "after deskew {est}");
        assert_eq!(deskew(&img, 0.0).unwrap(), img);
    }

    #[test]
    fn bad_input_is_an_error() {
        let empty = Image {
            width: 0,
            height: 0,
            rgba: vec![],
        };
        assert_eq!(estimate_skew(&empty), Err(DeskewError::Empty));
        let short = Image {
            width: 4,
            height: 4,
            rgba: vec![0; 10],
        };
        assert_eq!(estimate_skew(&short), Err(DeskewError::BadBuffer));
        assert_eq!(deskew(&short, 1.0), Err(DeskewError::BadBuffer));
        let blank = Image {
            width: 8,
            height: 8,
            rgba: vec![255; 8 * 8 * 4],
        };
        assert_eq!(estimate_skew(&blank), Err(DeskewError::NoContent));
        assert_eq!(deskew(&blank, f64::NAN), Err(DeskewError::NotFinite));
    }
}
