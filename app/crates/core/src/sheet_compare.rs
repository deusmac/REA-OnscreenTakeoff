//! Sheet compare: color what is only on the old sheet, only on the new sheet, and on both.
//!
//! The overlay view of the spec shows two revisions of a sheet over each other so changes
//! stand out (OST-11-049 to OST-11-063). This module works on two aligned RGBA buffers of
//! the same size: a pixel is ink when it is darker than a threshold once its alpha is laid
//! over white paper, and the composite takes one color per case. [`resample`] brings one
//! render onto the other's pixel grid through the two-point alignment first.
//!
//! Buffers are 8-bit RGBA, unpremultiplied, rows top to bottom, `width * height * 4` bytes.

use crate::model::Point;
use crate::revisions::Similarity;

/// Errors for bad compare input.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
pub enum CompareError {
    #[error("image size must be greater than zero")]
    EmptyImage,
    #[error("image buffer holds {got} bytes, expected {expected}")]
    BufferSize { expected: usize, got: usize },
    #[error("pixels per point must be finite and greater than zero")]
    BadScale,
    #[error("the alignment cannot be inverted")]
    NotInvertible,
}

/// Colors and ink threshold of the compare composite.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompareColors {
    /// A pixel is ink when its luminance over white is below this (0 to 255).
    pub threshold: u8,
    /// Ink only on the old sheet.
    pub old_only: [u8; 4],
    /// Ink only on the new sheet.
    pub new_only: [u8; 4],
    /// Ink on both sheets.
    pub common: [u8; 4],
    /// Ink on neither.
    pub paper: [u8; 4],
}

impl Default for CompareColors {
    /// Old only red, new only green, common dark gray, paper white.
    fn default() -> Self {
        CompareColors {
            threshold: 160,
            old_only: [220, 30, 30, 255],
            new_only: [0, 160, 60, 255],
            common: [70, 70, 70, 255],
            paper: [255, 255, 255, 255],
        }
    }
}

fn check(buf: &[u8], width: usize, height: usize) -> Result<(), CompareError> {
    if width == 0 || height == 0 {
        return Err(CompareError::EmptyImage);
    }
    let expected = width
        .checked_mul(height)
        .and_then(|n| n.checked_mul(4))
        .ok_or(CompareError::EmptyImage)?;
    if buf.len() != expected {
        return Err(CompareError::BufferSize {
            expected,
            got: buf.len(),
        });
    }
    Ok(())
}

/// Luminance of one RGBA pixel laid over white paper, 0 (black) to 255 (white).
pub fn luminance_over_white(px: [u8; 4]) -> u8 {
    let lum = (u32::from(px[0]) * 3 + u32::from(px[1]) * 6 + u32::from(px[2])) / 10;
    let a = u32::from(px[3]);
    (255 - ((255 - lum.min(255)) * a) / 255) as u8
}

fn is_ink(px: &[u8], threshold: u8) -> bool {
    luminance_over_white([px[0], px[1], px[2], px[3]]) < threshold
}

/// The compare composite of two aligned renders of the same size. OST-11-049 (overlay
/// compare colors; the old-only and new-only colors follow the usual compare convention).
pub fn compare_ink(
    old: &[u8],
    new: &[u8],
    width: usize,
    height: usize,
    colors: &CompareColors,
) -> Result<Vec<u8>, CompareError> {
    check(old, width, height)?;
    check(new, width, height)?;
    let mut out = Vec::with_capacity(old.len());
    for (o, n) in old.chunks_exact(4).zip(new.chunks_exact(4)) {
        let c = match (is_ink(o, colors.threshold), is_ink(n, colors.threshold)) {
            (true, true) => colors.common,
            (true, false) => colors.old_only,
            (false, true) => colors.new_only,
            (false, false) => colors.paper,
        };
        out.extend_from_slice(&c);
    }
    Ok(out)
}

/// A render and its resolution, for [`resample`].
#[derive(Debug, Clone, Copy)]
pub struct Raster<'a> {
    pub rgba: &'a [u8],
    pub width: usize,
    pub height: usize,
    /// Pixels per page point the render was made at.
    pub px_per_pt: f64,
}

/// Resamples `src` onto a `width` x `height` grid at `px_per_pt`, where `src_to_dst` maps
/// source page points onto destination page points (the overlay alignment, OST-11-059).
/// Each destination pixel takes the nearest source pixel at its center; pixels that fall
/// off the source page come out white paper.
// shortcut: nearest neighbor only; add bilinear sampling if thin lines break up when the
// two renders differ much in scale.
pub fn resample(
    src: Raster<'_>,
    width: usize,
    height: usize,
    px_per_pt: f64,
    src_to_dst: &Similarity,
) -> Result<Vec<u8>, CompareError> {
    check(src.rgba, src.width, src.height)?;
    if width == 0 || height == 0 {
        return Err(CompareError::EmptyImage);
    }
    for s in [src.px_per_pt, px_per_pt] {
        if !(s.is_finite() && s > 0.0) {
            return Err(CompareError::BadScale);
        }
    }
    let back = src_to_dst.inverse().ok_or(CompareError::NotInvertible)?;
    if !(back.tx.is_finite() && back.ty.is_finite() && back.rotation.is_finite()) {
        return Err(CompareError::NotInvertible);
    }
    let len = width
        .checked_mul(height)
        .and_then(|n| n.checked_mul(4))
        .ok_or(CompareError::EmptyImage)?;
    let mut out = Vec::with_capacity(len);
    for y in 0..height {
        for x in 0..width {
            let p = Point {
                x: (x as f64 + 0.5) / px_per_pt,
                y: (y as f64 + 0.5) / px_per_pt,
            };
            let q = back.apply(p);
            let (sx, sy) = ((q.x * src.px_per_pt).floor(), (q.y * src.px_per_pt).floor());
            if sx >= 0.0 && sy >= 0.0 && sx < src.width as f64 && sy < src.height as f64 {
                let i = (sy as usize * src.width + sx as usize) * 4;
                out.extend_from_slice(&src.rgba[i..i + 4]);
            } else {
                out.extend_from_slice(&[255, 255, 255, 255]);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: [u8; 4] = [255, 255, 255, 255];
    const K: [u8; 4] = [0, 0, 0, 255];

    fn img(px: &[[u8; 4]]) -> Vec<u8> {
        px.iter().flatten().copied().collect()
    }

    fn pixels(buf: &[u8]) -> Vec<[u8; 4]> {
        buf.chunks_exact(4)
            .map(|c| [c[0], c[1], c[2], c[3]])
            .collect()
    }

    /// OST-11-049: each of the four cases takes its own color.
    #[test]
    fn four_cases_take_their_colors() {
        let c = CompareColors::default();
        let old = img(&[K, K, W, W]);
        let new = img(&[K, W, K, W]);
        let out = compare_ink(&old, &new, 2, 2, &c).unwrap();
        assert_eq!(
            pixels(&out),
            vec![c.common, c.old_only, c.new_only, c.paper]
        );
    }

    /// OST-11-049: gray below the threshold is ink, light gray and transparent are paper.
    #[test]
    fn threshold_and_alpha_decide_ink() {
        let c = CompareColors {
            threshold: 128,
            ..Default::default()
        };
        let dark = [100, 100, 100, 255];
        let light = [200, 200, 200, 255];
        let clear_black = [0, 0, 0, 0];
        let old = img(&[dark, light, clear_black]);
        let new = img(&[W, W, W]);
        let out = compare_ink(&old, &new, 3, 1, &c).unwrap();
        assert_eq!(pixels(&out), vec![c.old_only, c.paper, c.paper]);
        assert_eq!(luminance_over_white([0, 0, 0, 128]), 127);
    }

    /// OST-11-059: identity alignment at the same scale copies the source.
    #[test]
    fn resample_identity_copies() {
        let src = img(&[K, W, W, K]);
        let r = Raster {
            rgba: &src,
            width: 2,
            height: 2,
            px_per_pt: 1.0,
        };
        let out = resample(r, 2, 2, 1.0, &Similarity::IDENTITY).unwrap();
        assert_eq!(out, src);
    }

    /// OST-11-059: a shift moves the ink and leaves paper where the source ends.
    #[test]
    fn resample_follows_translation_and_scale() {
        // 2x1 source at 1 px/pt, ink at x = 0; shifted 1 point right.
        let src = img(&[K, W]);
        let r = Raster {
            rgba: &src,
            width: 2,
            height: 1,
            px_per_pt: 1.0,
        };
        let shift = Similarity {
            tx: 1.0,
            ..Similarity::IDENTITY
        };
        let out = resample(r, 3, 1, 1.0, &shift).unwrap();
        assert_eq!(pixels(&out), vec![W, K, W]);
        // Same source onto a grid at 2 px/pt: the ink point covers two pixels.
        let out = resample(r, 4, 1, 2.0, &Similarity::IDENTITY).unwrap();
        assert_eq!(pixels(&out), vec![K, K, W, W]);
    }

    /// OST-11-049, OST-11-059: an old sheet shifted on the new one, aligned, then compared:
    /// the moved line shows old-only and new-only, the line that stayed shows common.
    #[test]
    fn aligned_compare_finds_the_change() {
        // Old: ink at columns 0 and 2. New sheet is the old one shifted 1 point right, with
        // the column-2 line removed and a line added at column 0.
        let old = img(&[K, W, K, W]);
        let new = img(&[K, K, W, W]);
        let shift = Similarity {
            tx: 1.0,
            ..Similarity::IDENTITY
        };
        let r = Raster {
            rgba: &old,
            width: 4,
            height: 1,
            px_per_pt: 1.0,
        };
        let moved = resample(r, 4, 1, 1.0, &shift).unwrap();
        let c = CompareColors::default();
        let out = compare_ink(&moved, &new, 4, 1, &c).unwrap();
        assert_eq!(
            pixels(&out),
            vec![c.new_only, c.common, c.paper, c.old_only]
        );
    }

    #[test]
    fn bad_input_is_an_error() {
        let c = CompareColors::default();
        let a = img(&[K, W]);
        assert_eq!(compare_ink(&a, &a, 0, 1, &c), Err(CompareError::EmptyImage));
        assert_eq!(
            compare_ink(&a, &a[..4], 2, 1, &c),
            Err(CompareError::BufferSize {
                expected: 8,
                got: 4
            })
        );
        assert_eq!(
            compare_ink(&a, &a, usize::MAX, 2, &c),
            Err(CompareError::EmptyImage)
        );
        let r = Raster {
            rgba: &a,
            width: 2,
            height: 1,
            px_per_pt: 1.0,
        };
        let id = Similarity::IDENTITY;
        assert_eq!(resample(r, 2, 1, 0.0, &id), Err(CompareError::BadScale));
        assert_eq!(
            resample(r, 2, 1, f64::NAN, &id),
            Err(CompareError::BadScale)
        );
        let bad = Raster {
            px_per_pt: -1.0,
            ..r
        };
        assert_eq!(resample(bad, 2, 1, 1.0, &id), Err(CompareError::BadScale));
        assert_eq!(resample(r, 0, 1, 1.0, &id), Err(CompareError::EmptyImage));
        let flat = Similarity { scale: 0.0, ..id };
        assert_eq!(
            resample(r, 2, 1, 1.0, &flat),
            Err(CompareError::NotInvertible)
        );
        let short = Raster { rgba: &a[..3], ..r };
        assert!(matches!(
            resample(short, 2, 1, 1.0, &id),
            Err(CompareError::BufferSize { .. })
        ));
    }
}
