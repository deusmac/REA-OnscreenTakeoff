//! Page markup that never counts as takeoff: annotations, the image legend and named views.
//!
//! Annotations (OST-08-001 to OST-08-043) live on the Annotation layer and carry no
//! quantity. The dimension line shows a measured length from the page scale. The legend
//! (OST-08-044 to OST-08-060) lists each condition used on a page with its color. Named
//! views (OST-08-030 to OST-08-038) remember a page, zoom and pan under a name.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::model::{Condition, Id, Measure, Point, Scale, Takeoff};
use crate::units::format_feet_inches;

/// The annotation types we draw. OST-08-001 to OST-08-043 list more (highlighter, callout,
/// oval, polygon, freehand ink).
// shortcut: two-point types only; add polygon, oval, callout and ink when users ask for them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AnnotKind {
    /// Text box anchored at `a`.
    Text(String),
    Line,
    /// Line with an arrow head at `b`.
    Arrow,
    Rectangle,
    /// Rectangle drawn with scalloped edges.
    Cloud,
    /// Two-click dimension line labeled with its real length. OST-08-001.
    Dimension,
}

/// One annotation on one page, in page points.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    pub id: u64,
    pub page_id: Id,
    pub kind: AnnotKind,
    pub a: Point,
    pub b: Point,
    pub color: [u8; 3],
}

/// Image legend settings: one switch for all pages, a position per page. OST-08-044.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Legend {
    pub visible: bool,
    /// Top-left corner per page id, in page points; missing means the page's top-left.
    pub positions: HashMap<Id, Point>,
}

/// A saved page, zoom and pan under a name. OST-08-030.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NamedView {
    pub name: String,
    pub page_id: Id,
    /// Screen points per page point.
    pub zoom: f32,
    /// Page top-left relative to the viewer top-left, in screen points.
    pub offset: [f32; 2],
}

/// A hot link: a box on one page that jumps to another page, optionally zoomed to a
/// region of it, or to a named view (OST-08-031). OST-08-036 to OST-08-038.
/// A view link keeps the view's page in `target_page_id`, so it still opens that page
/// after the view is deleted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HotLink {
    pub id: u64,
    /// Page the box sits on.
    pub page_id: Id,
    /// Opposite corners of the box, in page points.
    pub a: Point,
    pub b: Point,
    /// Page the link opens.
    pub target_page_id: Id,
    /// Region of the target page to zoom to (opposite corners, page points); `None`
    /// fits the whole page.
    #[serde(default)]
    pub target: Option<[Point; 2]>,
    pub color: [u8; 3],
    /// Name of the named view the link opens; it wins over `target` while the view
    /// exists. Missing in links saved before view targets existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_view: Option<String>,
}

/// The named view a link opens, when it targets one that still exists. OST-08-031.
pub fn link_view<'a>(link: &HotLink, views: &'a [NamedView]) -> Option<&'a NamedView> {
    let name = link.target_view.as_deref()?;
    views.iter().find(|v| v.name == name)
}

/// Everything above, saved together as one project extra.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Markup {
    pub annotations: Vec<Annotation>,
    pub legend: Legend,
    pub views: Vec<NamedView>,
    /// Hot links. Missing in projects saved before they existed.
    #[serde(default)]
    pub links: Vec<HotLink>,
}

impl Markup {
    /// Next unused annotation id.
    pub fn next_id(&self) -> u64 {
        self.annotations.iter().map(|a| a.id).max().unwrap_or(0) + 1
    }

    /// Next unused hot link id.
    pub fn next_link_id(&self) -> u64 {
        self.links.iter().map(|l| l.id).max().unwrap_or(0) + 1
    }
}

/// Whether page point `p` lies inside the link's box, grown by `tol` page points on each
/// side. The whole box is a click target. OST-08-038.
pub fn link_hit(link: &HotLink, p: Point, tol: f64) -> bool {
    let (x0, x1) = (link.a.x.min(link.b.x), link.a.x.max(link.b.x));
    let (y0, y1) = (link.a.y.min(link.b.y), link.a.y.max(link.b.y));
    p.x >= x0 - tol && p.x <= x1 + tol && p.y >= y0 - tol && p.y <= y1 + tol
}

/// The link under `p` on page `page_id`; the one drawn last wins when boxes overlap.
pub fn link_at(links: &[HotLink], page_id: Id, p: Point, tol: f64) -> Option<&HotLink> {
    links
        .iter()
        .rev()
        .find(|l| l.page_id == page_id && link_hit(l, p, tol))
}

fn dist(a: Point, b: Point) -> f64 {
    (b.x - a.x).hypot(b.y - a.y)
}

/// Label of a dimension line from `a` to `b`: its real length at the page scale, or
/// "No scale" when the page has none. OST-08-001.
pub fn dimension_label(a: Point, b: Point, scale: Option<&Scale>, measure: Measure) -> String {
    let Some(s) = scale else {
        return "No scale".to_string();
    };
    let real = dist(a, b) * s.real_per_page_unit;
    match measure {
        Measure::Imperial => format_feet_inches(real, 0),
        Measure::Metric => format!("{real:.0} mm"),
    }
}

fn dist_to_segment(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len2 = dx * dx + dy * dy;
    if len2 == 0.0 {
        return dist(p, a);
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / len2).clamp(0.0, 1.0);
    dist(
        p,
        Point {
            x: a.x + t * dx,
            y: a.y + t * dy,
        },
    )
}

/// Whether page point `p` is within `tol` page points of the annotation. Text is hit
/// within `tol` of its anchor; boxes on their edge.
pub fn hit(an: &Annotation, p: Point, tol: f64) -> bool {
    match an.kind {
        AnnotKind::Text(_) => dist(p, an.a) <= tol,
        AnnotKind::Line | AnnotKind::Arrow | AnnotKind::Dimension => {
            dist_to_segment(p, an.a, an.b) <= tol
        }
        AnnotKind::Rectangle | AnnotKind::Cloud => {
            let c = rect_corners(an.a, an.b);
            (0..4).any(|i| dist_to_segment(p, c[i], c[(i + 1) % 4]) <= tol)
        }
    }
}

/// Corners of the box spanned by two points, clockwise from `a`'s corner.
pub fn rect_corners(a: Point, b: Point) -> [Point; 4] {
    [a, Point { x: b.x, y: a.y }, b, Point { x: a.x, y: b.y }]
}

/// Scallop centers along the cloud's edges, about `step` page points apart. The UI draws
/// a half circle of radius `step / 2` at each.
pub fn cloud_scallops(a: Point, b: Point, step: f64) -> Vec<Point> {
    let c = rect_corners(a, b);
    let mut out = Vec::new();
    if step <= 0.0 {
        return out;
    }
    for i in 0..4 {
        let (p, q) = (c[i], c[(i + 1) % 4]);
        let n = (dist(p, q) / step).ceil().max(1.0) as usize;
        for k in 0..n {
            let t = (k as f64 + 0.5) / n as f64;
            out.push(Point {
                x: p.x + (q.x - p.x) * t,
                y: p.y + (q.y - p.y) * t,
            });
        }
    }
    out
}

/// One legend line: a condition used on the page.
#[derive(Debug, Clone, PartialEq)]
pub struct LegendRow {
    pub condition_id: Id,
    pub number: i64,
    pub name: String,
    pub color: [u8; 3],
}

/// Conditions with takeoff on `page_id`, sorted by number. OST-08-044.
// shortcut: no layer filter, type column, quantities or other sorts yet (OST-08-045 to
// OST-08-060); add them with the legend options dialog.
pub fn legend_rows(conditions: &[Condition], takeoffs: &[Takeoff], page_id: Id) -> Vec<LegendRow> {
    let mut rows: Vec<LegendRow> = conditions
        .iter()
        .filter(|c| {
            takeoffs
                .iter()
                .any(|t| t.page_id == page_id && t.condition_id == c.id)
        })
        .map(|c| LegendRow {
            condition_id: c.id,
            number: c.number,
            name: c.name.clone(),
            color: c.color,
        })
        .collect();
    rows.sort_by_key(|r| r.number);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ScaleStyle;

    fn pt(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    /// OST-08-001: a dimension line reads its real length from the page scale.
    #[test]
    fn dimension_uses_page_scale() {
        // 1/8" = 1'-0": 96 real inches per 72 points.
        let s = Scale {
            real_per_page_unit: 96.0 / 72.0,
            style: ScaleStyle::Architectural,
            label: "1/8".into(),
        };
        let l = dimension_label(
            pt(0.0, 0.0),
            pt(72.0 * 1.25, 0.0),
            Some(&s),
            Measure::Imperial,
        );
        assert_eq!(l, "10' 0\"");
        assert_eq!(
            dimension_label(pt(0.0, 0.0), pt(1.0, 0.0), None, Measure::Imperial),
            "No scale"
        );
        let m = Scale {
            real_per_page_unit: 10.0,
            style: ScaleStyle::Metric,
            label: "m".into(),
        };
        assert_eq!(
            dimension_label(pt(0.0, 0.0), pt(3.0, 4.0), Some(&m), Measure::Metric),
            "50 mm"
        );
    }

    /// OST-08-001 to OST-08-043: hit testing by type.
    #[test]
    fn hit_by_kind() {
        let mut an = Annotation {
            id: 1,
            page_id: 1,
            kind: AnnotKind::Line,
            a: pt(0.0, 0.0),
            b: pt(10.0, 0.0),
            color: [0, 0, 0],
        };
        assert!(hit(&an, pt(5.0, 1.0), 2.0));
        assert!(!hit(&an, pt(5.0, 5.0), 2.0));
        an.kind = AnnotKind::Rectangle;
        an.b = pt(10.0, 10.0);
        assert!(hit(&an, pt(10.5, 5.0), 1.0));
        assert!(!hit(&an, pt(5.0, 5.0), 1.0));
        an.kind = AnnotKind::Text("x".into());
        assert!(hit(&an, pt(0.5, 0.5), 1.0));
        assert_eq!(cloud_scallops(pt(0.0, 0.0), pt(10.0, 10.0), 5.0).len(), 8);
    }

    fn link(id: u64, page_id: Id, a: Point, b: Point) -> HotLink {
        HotLink {
            id,
            page_id,
            a,
            b,
            target_page_id: 9,
            target: None,
            color: [0, 0, 255],
            target_view: None,
        }
    }

    /// OST-08-038: the whole link box is a click target, drawn in any direction; the
    /// last drawn link wins and links on other pages never hit.
    #[test]
    fn link_hit_testing() {
        let l = link(1, 1, pt(10.0, 20.0), pt(0.0, 0.0));
        assert!(link_hit(&l, pt(5.0, 5.0), 0.0));
        assert!(link_hit(&l, pt(10.0, 20.0), 0.0));
        assert!(!link_hit(&l, pt(11.0, 5.0), 0.0));
        assert!(link_hit(&l, pt(11.0, 5.0), 1.5));
        let links = vec![
            l,
            link(2, 1, pt(5.0, 5.0), pt(30.0, 30.0)),
            link(3, 2, pt(0.0, 0.0), pt(50.0, 50.0)),
        ];
        assert_eq!(link_at(&links, 1, pt(6.0, 6.0), 0.0).map(|l| l.id), Some(2));
        assert_eq!(link_at(&links, 1, pt(1.0, 1.0), 0.0).map(|l| l.id), Some(1));
        assert_eq!(link_at(&links, 1, pt(40.0, 40.0), 0.0).map(|l| l.id), None);
        assert_eq!(
            link_at(&links, 2, pt(40.0, 40.0), 0.0).map(|l| l.id),
            Some(3)
        );
        let mut m = Markup::default();
        assert_eq!(m.next_link_id(), 1);
        m.links = links;
        assert_eq!(m.next_link_id(), 4);
    }

    /// OST-08-036: links survive a serde round trip, and markup saved before links existed
    /// still reads, with none.
    #[test]
    fn links_serde_round_trip() {
        let mut m = Markup::default();
        let mut l = link(1, 3, pt(1.0, 2.0), pt(3.0, 4.0));
        l.target = Some([pt(100.0, 200.0), pt(300.0, 400.0)]);
        m.links.push(l);
        m.links.push(link(2, 3, pt(0.0, 0.0), pt(1.0, 1.0)));
        let json = serde_json::to_string(&m).unwrap();
        let back: Markup = serde_json::from_str(&json).unwrap();
        assert_eq!(back, m);
        let old = r#"{"annotations":[],"legend":{"visible":false,"positions":{}},"views":[]}"#;
        let back: Markup = serde_json::from_str(old).unwrap();
        assert!(back.links.is_empty());
    }

    /// OST-08-031, OST-08-036: a link to a named view survives a round trip, a link saved
    /// before view targets existed reads with none, and a deleted view falls back to the
    /// link's page.
    #[test]
    fn link_view_target_round_trip() {
        let mut l = link(1, 3, pt(1.0, 2.0), pt(3.0, 4.0));
        l.target_view = Some("Door schedule".into());
        let json = serde_json::to_string(&l).unwrap();
        assert!(json.contains("target_view"));
        let back: HotLink = serde_json::from_str(&json).unwrap();
        assert_eq!(back, l);

        let plain = serde_json::to_string(&link(2, 3, pt(0.0, 0.0), pt(1.0, 1.0))).unwrap();
        assert!(
            !plain.contains("target_view"),
            "old readers see the same shape"
        );
        let old: HotLink = serde_json::from_str(&plain).unwrap();
        assert_eq!(old.target_view, None);

        let view = NamedView {
            name: "Door schedule".into(),
            page_id: 9,
            zoom: 2.0,
            offset: [5.0, 6.0],
        };
        assert_eq!(link_view(&l, std::slice::from_ref(&view)), Some(&view));
        assert_eq!(link_view(&l, &[]), None);
        assert_eq!(link_view(&old, std::slice::from_ref(&view)), None);
    }
}
