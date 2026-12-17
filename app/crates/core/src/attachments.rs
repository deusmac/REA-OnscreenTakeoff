//! Attachments and multi-condition takeoff.
//!
//! An attachment is a count-like object that lives on a parent takeoff and moves with it:
//! doors and windows on a linear, lights and vents on an area (OST-05-040). Linear-shaped
//! attachments go only on linears and area-shaped ones only on areas; an attachment must
//! fit along its segment or sit fully inside its parent area, and never on a curved
//! segment (OST-06-107, OST-06-108).
//!
//! Linear and area attachments are takeoff of their own condition that follow a parent: a
//! linear on a linear or along an area perimeter, an area on an area. In the totals they
//! count at full quantity in their own condition and never cut their parent
//! (`ost_totals::OstTakeoff::attachment`); only count attachments feed codes 12 and 33.
//!
//! Area results that read attachments (docs/spec/ost-features.md 7.3, OST-05-023):
//! - code 12, Area minus attachments = (A - BA) * slope - AA
//! - code 33, Perimeter plus attachments = P + BL + AL
//!
//! where AA and AL are the summed footprint area and footprint perimeter of the count
//! objects attached to the area. docs/study/formats/ost-quantities.md found codes 12 and 33
//! equal to 11 and 15 on every stored row, none of which had an attachment, which this
//! rule reproduces.
//!
//! Multi-condition takeoff (OST-06-065 to OST-06-070): several conditions of mixed styles
//! share one drawn shape. Any area among them means the shape is drawn as an area, else as
//! a linear, else as counts; count conditions land on the shape's vertices.

use crate::count::{CountDims, CountShape};
use crate::linear::{points_inside, Point};
use crate::model::ConditionStyle;

/// Why an attachment cannot sit on its parent.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum AttachError {
    #[error("an attachment cannot sit on a curved segment")]
    CurvedSegment,
    #[error("the attachment is {width} in wide but the segment is only {length} in long")]
    TooWide { width: f64, length: f64 },
    #[error("the attachment must sit fully inside its parent area")]
    OutsideArea,
    #[error("a {child:?} attachment cannot go on a {parent:?} takeoff")]
    WrongParent {
        child: ConditionStyle,
        parent: ConditionStyle,
    },
    #[error("a multi-condition takeoff needs at least one condition")]
    NoConditions,
}

/// One attached count object, its size from its condition (sizes live on the condition,
/// OST-05-034). `sign` is -1 for a takeoff counted as negative.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Attached {
    pub shape: CountShape,
    pub width: f64,
    pub depth: f64,
    pub sign: f64,
}

/// Summed footprints of the attachments on one parent: AA, AL and the net count.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AttachmentTotals {
    /// AA: footprint area, square inches.
    pub area: f64,
    /// AL: footprint perimeter, inches.
    pub perimeter: f64,
    pub count: f64,
}

/// Footprint (plan) area of one object: W * D, a circle pi * W^2 / 4.
// unknown: U-06, round and odd shapes other than the circle use the bounding box.
pub fn footprint_area(shape: CountShape, width: f64, depth: f64) -> f64 {
    let d = CountDims::new(shape, 0.0, width, depth);
    if d.round {
        std::f64::consts::PI * width * width / 4.0
    } else {
        d.width * d.depth
    }
}

/// Footprint perimeter of one object, the same per-object perimeter as count code 13.
pub fn footprint_perimeter(shape: CountShape, width: f64, depth: f64) -> f64 {
    CountDims::new(shape, 0.0, width, depth).perimeter_each
}

/// AA, AL and the net count of the attachments on one parent.
pub fn attachment_totals(items: &[Attached]) -> AttachmentTotals {
    items
        .iter()
        .fold(AttachmentTotals::default(), |acc, a| AttachmentTotals {
            area: acc.area + a.sign * footprint_area(a.shape, a.width, a.depth),
            perimeter: acc.perimeter + a.sign * footprint_perimeter(a.shape, a.width, a.depth),
            count: acc.count + a.sign,
        })
}

/// Code 12: the parent's net area (already slope-adjusted, backouts out) minus AA.
// unknown: whether the slope factor applies to AA; an attached object keeps its own size
// here.
pub fn area_minus_attachments(net_area: f64, att: &AttachmentTotals) -> f64 {
    net_area - att.area
}

/// Code 33: the parent's perimeter with backouts (P + BL) plus AL.
// unknown: U-05, the sign convention of attachment perimeters; added as the name says.
pub fn perimeter_plus_attachments(perimeter: f64, att: &AttachmentTotals) -> f64 {
    perimeter + att.perimeter
}

/// Fit rule for an attachment on a linear segment (OST-06-107, OST-06-108).
pub fn check_on_segment(segment_length: f64, width: f64, curved: bool) -> Result<(), AttachError> {
    if curved {
        return Err(AttachError::CurvedSegment);
    }
    if width > segment_length + 1e-9 {
        return Err(AttachError::TooWide {
            width,
            length: segment_length,
        });
    }
    Ok(())
}

/// Fit rule for an attachment inside a parent area: its footprint box around `center`
/// must lie inside the ring (OST-06-108).
pub fn check_in_area(
    ring: &[Point],
    center: Point,
    width: f64,
    depth: f64,
) -> Result<(), AttachError> {
    let (hw, hd) = (width / 2.0, depth / 2.0);
    let (x, y) = center;
    let corners = [
        (x - hw, y - hd),
        (x + hw, y - hd),
        (x + hw, y + hd),
        (x - hw, y + hd),
    ];
    if points_inside(&corners, ring) {
        Ok(())
    } else {
        Err(AttachError::OutsideArea)
    }
}

/// Which parent styles a child style may attach to: counts go on linears or areas; linear
/// attachments on linears or along an area's perimeter, area attachments only on areas
/// (OST-05-040). Linear on an area perimeter has no ledger ID yet: our extension, for trim
/// and base runs that follow a room outline.
pub fn can_attach(child: ConditionStyle, parent: ConditionStyle) -> Result<(), AttachError> {
    use ConditionStyle::*;
    match (child, parent) {
        (Count, Linear | Area) | (Linear, Linear | Area) | (Area, Area) => Ok(()),
        _ => Err(AttachError::WrongParent { child, parent }),
    }
}

/// How one multi-condition shape is drawn (OST-06-065 to OST-06-070): any area means an
/// area, else a linear, else counts.
pub fn multi_draw_style(styles: &[ConditionStyle]) -> Result<ConditionStyle, AttachError> {
    if styles.is_empty() {
        return Err(AttachError::NoConditions);
    }
    Ok(if styles.contains(&ConditionStyle::Area) {
        ConditionStyle::Area
    } else if styles.contains(&ConditionStyle::Linear) {
        ConditionStyle::Linear
    } else {
        ConditionStyle::Count
    })
}

/// Where the counts of a multi-condition shape land: on each vertex (segment breaks),
/// one per distinct point.
pub fn multi_count_points(vertices: &[Point]) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::new();
    for &p in vertices {
        if !out
            .iter()
            .any(|q| (q.0 - p.0).abs() < 1e-9 && (q.1 - p.1).abs() < 1e-9)
        {
            out.push(p);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn att(shape: CountShape, w: f64, d: f64) -> Attached {
        Attached {
            shape,
            width: w,
            depth: d,
            sign: 1.0,
        }
    }

    #[test]
    fn footprints_by_shape() {
        assert_eq!(footprint_area(CountShape::Square, 24.0, 99.0), 576.0);
        assert_eq!(footprint_area(CountShape::Rectangle, 24.0, 48.0), 1152.0);
        let c = footprint_area(CountShape::Circle, 12.0, 12.0);
        assert!((c - std::f64::consts::PI * 36.0).abs() < 1e-9);
        assert_eq!(
            footprint_perimeter(CountShape::Rectangle, 24.0, 48.0),
            144.0
        );
    }

    #[test]
    fn totals_net_out_negative_attachments() {
        let mut neg = att(CountShape::Square, 24.0, 24.0);
        neg.sign = -1.0;
        let t = attachment_totals(&[
            att(CountShape::Square, 24.0, 24.0),
            att(CountShape::Square, 24.0, 24.0),
            neg,
        ]);
        assert_eq!(t.count, 1.0);
        assert_eq!(t.area, 576.0);
        assert_eq!(t.perimeter, 96.0);
    }

    #[test]
    fn codes_12_and_33_equal_11_and_15_without_attachments() {
        let none = attachment_totals(&[]);
        assert_eq!(area_minus_attachments(14400.0, &none), 14400.0);
        assert_eq!(perimeter_plus_attachments(480.0, &none), 480.0);
        let one = attachment_totals(&[att(CountShape::Rectangle, 24.0, 48.0)]);
        assert_eq!(area_minus_attachments(14400.0, &one), 14400.0 - 1152.0);
        assert_eq!(perimeter_plus_attachments(480.0, &one), 480.0 + 144.0);
    }

    #[test]
    fn fit_rules() {
        assert_eq!(check_on_segment(120.0, 36.0, false), Ok(()));
        assert_eq!(
            check_on_segment(30.0, 36.0, false),
            Err(AttachError::TooWide {
                width: 36.0,
                length: 30.0
            })
        );
        assert_eq!(
            check_on_segment(120.0, 36.0, true),
            Err(AttachError::CurvedSegment)
        );
        let ring = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)];
        assert_eq!(check_in_area(&ring, (50.0, 50.0), 24.0, 24.0), Ok(()));
        assert_eq!(
            check_in_area(&ring, (95.0, 50.0), 24.0, 24.0),
            Err(AttachError::OutsideArea)
        );
    }

    #[test]
    fn parent_styles() {
        use ConditionStyle::*;
        assert!(can_attach(Count, Linear).is_ok());
        assert!(can_attach(Count, Area).is_ok());
        assert!(can_attach(Linear, Linear).is_ok());
        assert!(can_attach(Linear, Area).is_ok());
        assert!(can_attach(Count, Count).is_err());
        assert!(can_attach(Area, Linear).is_err());
        assert!(can_attach(Area, Count).is_err());
    }

    #[test]
    fn multi_condition_draw_style_and_count_points() {
        use ConditionStyle::*;
        assert_eq!(multi_draw_style(&[Count, Linear, Area]), Ok(Area));
        assert_eq!(multi_draw_style(&[Count, Linear]), Ok(Linear));
        assert_eq!(multi_draw_style(&[Count]), Ok(Count));
        assert_eq!(multi_draw_style(&[]), Err(AttachError::NoConditions));
        let pts = multi_count_points(&[(0.0, 0.0), (10.0, 0.0), (0.0, 0.0)]);
        assert_eq!(pts, vec![(0.0, 0.0), (10.0, 0.0)]);
    }
}
