//! Mouse and keyboard tools on the plan: select and edit, draw linear, area and count
//! takeoffs, and pick two points to calibrate the scale. Left mouse only; panning stays on
//! the right and middle buttons and the wheel.

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};
use rea_core::model::{ConditionStyle, Geometry, Id, Point};
use rea_core::point_snap::{snap_to_geometry, SnapHit, SnapKind};
use rea_core::snap::{snap_point, DEFAULT_SHIFT_SNAP_DEGREES, DEFAULT_SNAP_DEGREES};
use rea_core::units::format_feet_inches;

use crate::doc::Doc;
use crate::geom;
use crate::viewer::Viewer;

/// Screen pixels within which a click hits a line, a point or a vertex.
const HIT_PX: f64 = 6.0;

/// Screen pixels within which point snap pulls the cursor onto existing takeoff. no ledger
/// ID yet: OST gives no point snap radius.
const SNAP_PX: f64 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Select,
    Draw(Id),
    Calibrate,
    /// Two points on the overlay, then the two matching points on the page. OST-11-059.
    AlignOverlay,
    /// Click the vertices of a zone outline, double-click or Enter to close (OST-07-015).
    Zone,
    /// Click the corners of a hole inside the area takeoff `Id`; double-click or Enter
    /// closes it (OST-06-098).
    Backout(Id),
}

/// Keys pressed this frame while no text box has focus.
#[derive(Debug, Default, Clone, Copy)]
pub struct Keys {
    pub enter: bool,
    pub escape: bool,
    pub backspace: bool,
    pub delete: bool,
    /// B: draw a backout inside the selected area (OST-06-098).
    // shortcut: B key instead of the OST Backout toolbar button.
    pub backout: bool,
    /// S: toggle point snap on and off.
    // shortcut: S key; no ledger ID for a point snap toggle yet.
    pub snap_toggle: bool,
}

pub struct Tools {
    pub tool: Tool,
    /// Points of the shape being drawn, or the calibration points.
    pub points: Vec<Point>,
    pub selected: Option<Id>,
    /// Takeoff and vertex being dragged.
    drag: Option<(Id, usize)>,
    /// Shown in the status bar until the next action.
    pub message: Option<String>,
    /// Two calibration points picked; the app asks for the real length.
    pub calibrated: Option<(Point, Point)>,
    /// A closed zone outline (page id, ring) waiting for its name (OST-07-015).
    pub zone_drawn: Option<(Id, Vec<Point>)>,
    /// Running length or area of the shape in progress, for the status bar.
    pub running_text: Option<String>,
    /// Snap angle in degrees with Shift up and with Shift held; 0 is free (OST-19-006).
    // shortcut: fixed at the OST mouse defaults (15 and 0), no Options dialog yet; make them
    // editable when the program options window is built.
    pub snap_degrees: f64,
    pub snap_degrees_shift: f64,
    /// Shift held this frame.
    shift: bool,
    /// Point snap onto vertices, midpoints and lines of takeoff on the page (S toggles).
    pub point_snap: bool,
    /// Point snap radius in page units and the page shown, refreshed every frame.
    snap_radius: f64,
    snap_page: Option<Id>,
}

impl Default for Tools {
    fn default() -> Self {
        Tools {
            tool: Tool::Select,
            points: Vec::new(),
            selected: None,
            drag: None,
            message: None,
            calibrated: None,
            zone_drawn: None,
            running_text: None,
            snap_degrees: DEFAULT_SNAP_DEGREES,
            snap_degrees_shift: DEFAULT_SHIFT_SNAP_DEGREES,
            shift: false,
            point_snap: true,
            snap_radius: 0.0,
            snap_page: None,
        }
    }
}

impl Tools {
    /// Four clicks in page points: the first two sit on the overlay as currently drawn, so
    /// they go back through the current alignment to get overlay page points. OST-11-059.
    fn finish_align(&mut self, doc: &mut Doc, page: usize) {
        let pts = std::mem::take(&mut self.points);
        self.set(Tool::Select);
        let Some(current) = doc.overlay(page).map(|o| o.align) else {
            self.message = Some("This page has no overlay to align.".into());
            return;
        };
        let Some(inv) = current.inverse() else {
            self.message = Some("The overlay alignment cannot be undone; reset it first.".into());
            return;
        };
        let on_overlay = [inv.apply(pts[0]), inv.apply(pts[1])];
        self.message = Some(
            match doc.align_overlay(page, on_overlay, [pts[2], pts[3]]) {
                Ok(t) => format!(
                    "Overlay aligned: scale {:.4}, rotation {:.2} degrees",
                    t.scale,
                    t.rotation.to_degrees()
                ),
                Err(e) => e,
            },
        );
    }

    /// Closes the zone outline in progress and hands it to the naming prompt. The ring is
    /// checked (convex, no overlap) when the zone is added.
    fn finish_zone(&mut self, doc: &Doc, page: usize) {
        if self.points.is_empty() {
            return;
        }
        if self.points.len() < 3 {
            self.message = Some("A zone needs at least 3 points.".into());
            return;
        }
        let Some(page_id) = doc.pages.get(page).map(|p| p.id) else {
            return;
        };
        let ring = std::mem::take(&mut self.points);
        self.zone_drawn = Some((page_id, ring));
        self.set(Tool::Select);
    }

    /// Arms the backout tool on the selected area takeoff (OST-06-098).
    fn start_backout(&mut self, doc: &Doc) {
        let area = self.selected.and_then(|id| {
            let t = doc.takeoffs.iter().find(|t| t.id == id)?;
            matches!(t.geometry, Geometry::Polygon { .. }).then_some(id)
        });
        match area {
            Some(id) => {
                self.set(Tool::Backout(id));
                self.message = None;
            }
            None => self.message = Some("Select one area takeoff, then press B.".into()),
        }
    }

    /// Closes the backout in progress and adds it to its area (OST-06-098).
    fn finish_backout(&mut self, doc: &mut Doc, area: Id) {
        if self.points.is_empty() {
            return;
        }
        if self.points.len() < 3 {
            self.message = Some("A backout needs at least 3 points.".into());
            return;
        }
        let ring = std::mem::take(&mut self.points);
        match doc.add_backout(area, ring) {
            Ok(()) => {
                self.set(Tool::Select);
                self.selected = Some(area);
            }
            Err(e) => self.message = Some(e),
        }
    }

    pub fn set(&mut self, tool: Tool) {
        self.tool = tool;
        self.points.clear();
        self.drag = None;
        if tool != Tool::Select {
            self.selected = None;
        }
    }

    /// Drops work in progress, for example on a page change.
    pub fn reset(&mut self) {
        self.points.clear();
        self.drag = None;
        self.selected = None;
    }

    /// The style being drawn, if the draw tool is armed with a live condition.
    fn drawing(&self, doc: &Doc) -> Option<(Id, ConditionStyle)> {
        match self.tool {
            Tool::Draw(id) => doc.condition(id).map(|c| (id, c.style)),
            _ => None,
        }
    }

    /// Snap angle in force this frame, in degrees (OST-06-072, OST-19-006).
    fn snap_degrees_now(&self) -> f64 {
        if self.shift {
            self.snap_degrees_shift
        } else {
            self.snap_degrees
        }
    }

    /// Where the next vertex goes for a cursor at `p` (OST-06-072, OST-06-087).
    /// A point snap hit wins over the angle snap.
    fn constrain(&self, doc: &Doc, p: Point) -> Point {
        if let Some(hit) = self.point_hit(doc, p) {
            return hit.point;
        }
        let style = match self.tool {
            Tool::Backout(_) => Some(ConditionStyle::Area),
            _ => self.drawing(doc).map(|d| d.1),
        };
        next_vertex(&self.points, style, p, self.snap_degrees_now())
    }

    /// Point snap for a cursor at `p` while drawing takeoff or a backout: onto takeoff on
    /// the page shown and the shape in progress.
    fn point_hit(&self, doc: &Doc, p: Point) -> Option<SnapHit> {
        let drawing = matches!(self.tool, Tool::Backout(_)) || self.drawing(doc).is_some();
        if !self.point_snap || !drawing || self.snap_page.is_none() {
            return None;
        }
        let progress = Geometry::Polyline(self.points.clone());
        let on_page = doc
            .takeoffs
            .iter()
            .filter(|t| Some(t.page_id) == self.snap_page)
            .map(|t| &t.geometry);
        snap_to_geometry(p, on_page.chain([&progress]), self.snap_radius)
            .ok()
            .flatten()
    }

    /// Status bar hint on the snap angle while a linear or area takeoff is drawn.
    pub fn snap_text(&self, doc: &Doc) -> Option<String> {
        match self.drawing(doc)?.1 {
            ConditionStyle::Linear | ConditionStyle::Area => {}
            ConditionStyle::Count => {
                let point = if self.point_snap { "on" } else { "off" };
                return Some(format!("Point snap {point} (S)"));
            }
        }
        let deg = self.snap_degrees_now();
        let angle = if deg == 0.0 {
            "Angle free".to_string()
        } else if self.shift {
            format!("Snap {deg} deg")
        } else {
            format!("Snap {deg} deg, hold Shift for free angle")
        };
        let point = if self.point_snap { "on" } else { "off" };
        Some(format!("{angle}   Point snap {point} (S)"))
    }

    /// Ends the shape in progress and stores it.
    fn finish(&mut self, doc: &mut Doc, page: usize) {
        let Some((cid, style)) = self.drawing(doc) else {
            return;
        };
        let pts = std::mem::take(&mut self.points);
        let geometry = match style {
            ConditionStyle::Linear if pts.len() >= 2 => Geometry::Polyline(pts),
            ConditionStyle::Area if pts.len() >= 3 => Geometry::Polygon {
                outer: pts,
                backouts: Vec::new(),
            },
            ConditionStyle::Area if !pts.is_empty() => {
                self.message = Some("An area needs at least 3 points.".into());
                return;
            }
            _ => return,
        };
        if let Err(e) = doc.add_takeoff(page, cid, geometry) {
            self.message = Some(e);
        }
    }

    pub fn handle(
        &mut self,
        doc: &mut Doc,
        viewer: &Viewer,
        view: Rect,
        resp: &egui::Response,
        keys: Keys,
    ) {
        let page = viewer.page;
        self.shift = resp.ctx.input(|i| i.modifiers.shift);
        let tol = HIT_PX / viewer.zoom as f64;
        self.snap_radius = SNAP_PX / viewer.zoom as f64;
        self.snap_page = doc.pages.get(page).map(|p| p.id);
        if keys.snap_toggle {
            self.point_snap = !self.point_snap;
        }
        let at = |p: Pos2| viewer.to_page(view, p);
        let click = resp
            .clicked_by(egui::PointerButton::Primary)
            .then(|| resp.interact_pointer_pos())
            .flatten()
            .map(at);
        let double = resp.double_clicked_by(egui::PointerButton::Primary);
        if matches!(self.tool, Tool::Draw(_)) && self.drawing(doc).is_none() {
            self.set(Tool::Select); // the armed condition was deleted
        }

        match self.tool {
            Tool::Draw(cid) => {
                let style = self.drawing(doc).map(|d| d.1);
                if double {
                    self.finish(doc, page);
                } else if let Some(p) = click {
                    let p = self.constrain(doc, p);
                    self.message = None;
                    if let Err(e) = doc.can_draw(page) {
                        self.message = Some(e);
                    } else if style == Some(ConditionStyle::Count) {
                        if let Err(e) = doc.add_takeoff(page, cid, Geometry::Point(p)) {
                            self.message = Some(e);
                        }
                    } else if self
                        .points
                        .last()
                        .is_none_or(|q| (q.x - p.x).hypot(q.y - p.y) > tol)
                    {
                        self.points.push(p);
                    }
                }
                if keys.enter {
                    self.finish(doc, page);
                }
                if keys.backspace {
                    self.points.pop();
                }
                if keys.escape {
                    if self.points.is_empty() {
                        self.set(Tool::Select);
                    } else {
                        self.points.clear();
                    }
                }
            }
            Tool::Backout(area) => {
                if double || keys.enter {
                    self.finish_backout(doc, area);
                } else if let Some(p) = click {
                    let p = self.constrain(doc, p);
                    self.message = None;
                    if self
                        .points
                        .last()
                        .is_none_or(|q| (q.x - p.x).hypot(q.y - p.y) > tol)
                    {
                        self.points.push(p);
                    }
                }
                if keys.backspace {
                    self.points.pop();
                }
                if keys.escape {
                    if self.points.is_empty() {
                        self.set(Tool::Select);
                    } else {
                        self.points.clear();
                    }
                }
            }
            Tool::Calibrate => {
                if let Some(p) = click {
                    self.points.push(p);
                    if let [a, b] = self.points[..] {
                        self.calibrated = Some((a, b));
                        self.set(Tool::Select);
                    }
                }
                if keys.escape {
                    self.set(Tool::Select);
                }
            }
            Tool::Zone => {
                if double || keys.enter {
                    self.finish_zone(doc, page);
                } else if let Some(p) = click {
                    self.message = None;
                    if self
                        .points
                        .last()
                        .is_none_or(|q| (q.x - p.x).hypot(q.y - p.y) > tol)
                    {
                        self.points.push(p);
                    }
                }
                if keys.backspace {
                    self.points.pop();
                }
                if keys.escape {
                    if self.points.is_empty() {
                        self.set(Tool::Select);
                    } else {
                        self.points.clear();
                    }
                }
            }
            Tool::AlignOverlay => {
                if let Some(p) = click {
                    self.points.push(p);
                }
                if self.points.len() == 4 {
                    self.finish_align(doc, page);
                }
                if keys.backspace {
                    self.points.pop();
                }
                if keys.escape {
                    self.set(Tool::Select);
                }
            }
            Tool::Select => {
                let page_id = doc.pages.get(page).map(|p| p.id);
                if resp.drag_started_by(egui::PointerButton::Primary) {
                    let origin = resp.ctx.input(|i| i.pointer.press_origin()).map(at);
                    let hit = origin.and_then(|o| {
                        let t = doc.takeoffs.iter().find(|t| Some(t.id) == self.selected)?;
                        Some((t.id, geom::vertex_at(&t.geometry, o, tol)?))
                    });
                    if let Some(h) = hit {
                        doc.checkpoint();
                        self.drag = Some(h);
                    }
                }
                if let Some((id, i)) = self.drag {
                    if let Some(p) = resp.interact_pointer_pos().map(at) {
                        if let Some(t) = doc.takeoff_mut(id) {
                            geom::move_vertex(&mut t.geometry, i, p);
                            doc.touch();
                        }
                    }
                    if resp.drag_stopped() {
                        self.drag = None;
                    }
                }
                // Alt+click on the selected linear splits it there (OST-09-015).
                // shortcut: modifier click instead of a split tool or context menu; upgrade
                // when the Edit toolbar lands.
                let alt = resp.ctx.input(|i| i.modifiers.alt);
                let split_at = click.filter(|_| alt && self.selected.is_some());
                if let (Some(p), Some(id)) = (split_at, self.selected) {
                    match doc.split_takeoff(id, p, tol) {
                        Ok(_) => self.message = None,
                        Err(e) => self.message = Some(e),
                    }
                } else if let Some(p) = click {
                    self.selected = geom::pick(
                        doc.takeoffs
                            .iter()
                            .filter(|t| Some(t.page_id) == page_id)
                            .map(|t| (t.id, &t.geometry)),
                        p,
                        tol,
                    );
                }
                if keys.backout {
                    self.start_backout(doc);
                }
                if keys.delete {
                    if let Some(id) = self.selected.take() {
                        doc.delete_takeoff(id);
                    }
                }
                if keys.escape {
                    self.selected = None;
                }
            }
        }
    }

    /// The shape in progress with a rubber band to the cursor.
    pub fn paint(
        &self,
        painter: &egui::Painter,
        viewer: &Viewer,
        view: Rect,
        doc: &Doc,
        hover: Option<Pos2>,
    ) {
        // Point snap marker: a square on a vertex, a diamond-ish small square on a
        // midpoint, a circle on a line.
        if let Some(hit) = hover.and_then(|h| self.point_hit(doc, viewer.to_page(view, h))) {
            let c = viewer.to_screen(view, hit.point);
            let stroke = Stroke::new(1.5, Color32::from_rgb(0, 160, 255));
            match hit.kind {
                SnapKind::Vertex => painter.rect_stroke(
                    Rect::from_center_size(c, Vec2::splat(10.0)),
                    0.0,
                    stroke,
                    egui::StrokeKind::Middle,
                ),
                SnapKind::Midpoint => painter.add(egui::Shape::convex_polygon(
                    vec![
                        c + Vec2::new(0.0, -6.0),
                        c + Vec2::new(6.0, 0.0),
                        c + Vec2::new(0.0, 6.0),
                        c + Vec2::new(-6.0, 0.0),
                    ],
                    Color32::TRANSPARENT,
                    stroke,
                )),
                SnapKind::OnLine => painter.circle_stroke(c, 5.0, stroke),
            };
        }
        if self.points.is_empty() {
            return;
        }
        let color = match self.tool {
            Tool::Draw(id) => doc.condition(id).map_or(Color32::RED, |c| {
                Color32::from_rgb(c.color[0], c.color[1], c.color[2])
            }),
            _ => Color32::from_rgb(255, 0, 255),
        };
        let mut line: Vec<Pos2> = self
            .points
            .iter()
            .map(|p| viewer.to_screen(view, *p))
            .collect();
        line.extend(
            hover.map(|h| viewer.to_screen(view, self.constrain(doc, viewer.to_page(view, h)))),
        );
        let closing = (matches!(self.tool, Tool::Zone | Tool::Backout(_))
            || matches!(self.drawing(doc), Some((_, ConditionStyle::Area))))
            && line.len() > 2;
        if closing {
            painter.line_segment(
                [line[line.len() - 1], line[0]],
                Stroke::new(1.0, color.gamma_multiply(0.6)),
            );
        }
        for p in &line[..self.points.len()] {
            painter.circle_filled(*p, 3.0, color);
        }
        painter.line(line, Stroke::new(2.0, color));
    }

    /// Running length, area or calibration distance for the status bar.
    pub fn running(&self, doc: &Doc, page: usize, hover: Option<Point>) -> Option<String> {
        if self.points.is_empty() {
            return None;
        }
        let mut pts = self.points.clone();
        pts.extend(hover.map(|h| self.constrain(doc, h)));
        let scale = doc
            .pages
            .get(page)?
            .scale
            .as_ref()
            .map(|s| s.real_per_page_unit);
        match (self.tool, scale) {
            (Tool::Backout(_), _) => Some(format!(
                "Backout: {} points, double-click or Enter to close, Esc to cancel",
                self.points.len()
            )),
            (Tool::Zone, _) => Some(format!(
                "Zone: {} points, double-click or Enter to close, Esc to cancel",
                self.points.len()
            )),
            (Tool::AlignOverlay, _) => Some(format!(
                "Align overlay: {} of 4 points (two on the overlay, then the same two on the page)",
                pts.len()
            )),
            (Tool::Calibrate, _) => Some(format!(
                "Calibrate: click the second point ({:.1} pt so far)",
                geom::polyline_len(&pts)
            )),
            (Tool::Draw(_), Some(s)) => match self.drawing(doc)?.1 {
                ConditionStyle::Linear => Some(format!(
                    "Length {}",
                    format_feet_inches(geom::polyline_len(&pts) * s, 0)
                )),
                ConditionStyle::Area => Some(format!(
                    "Area {:.2} SF   Perimeter {}",
                    geom::ring_area(&pts) * s * s / 144.0,
                    format_feet_inches(
                        (geom::polyline_len(&pts)
                            + pts
                                .first()
                                .zip(pts.last())
                                .map_or(0.0, |(a, b)| { (a.x - b.x).hypot(a.y - b.y) }))
                            * s,
                        0
                    )
                )),
                ConditionStyle::Count => None,
            },
            _ => None,
        }
    }
}

/// Zone outlines on the page shown, dashed, with their names (OST-07-015).
pub fn paint_zones(painter: &egui::Painter, viewer: &Viewer, view: Rect, doc: &Doc) {
    let Some(page_id) = doc.pages.get(viewer.page).map(|p| p.id) else {
        return;
    };
    let color = Color32::from_rgb(0, 150, 140);
    for z in doc.typicals.zones.iter().filter(|z| z.page_id == page_id) {
        let mut ring: Vec<Pos2> = z.ring.iter().map(|p| viewer.to_screen(view, *p)).collect();
        let Some(first) = ring.first().copied() else {
            continue;
        };
        ring.push(first);
        painter.extend(egui::Shape::dashed_line(
            &ring,
            Stroke::new(2.0, color),
            8.0,
            4.0,
        ));
        let n = (ring.len() - 1) as f32;
        let center = ring[..ring.len() - 1]
            .iter()
            .fold(Vec2::ZERO, |a, p| a + p.to_vec2())
            / n;
        painter.text(
            center.to_pos2(),
            egui::Align2::CENTER_CENTER,
            &z.name,
            egui::FontId::proportional(14.0),
            color,
        );
    }
}

/// The next vertex of a linear or area takeoff: `p` turned about the last vertex to the
/// nearest multiple of `snap_degrees`, keeping its distance (OST-06-072 linear, OST-06-087
/// area, OST-19-006 values). The first vertex, counts and a bad snap value leave `p` as is.
fn next_vertex(
    points: &[Point],
    style: Option<ConditionStyle>,
    p: Point,
    snap_degrees: f64,
) -> Point {
    match (points.last(), style) {
        (Some(last), Some(ConditionStyle::Linear | ConditionStyle::Area)) => {
            snap_point(*last, p, snap_degrees).unwrap_or(p)
        }
        _ => p,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    // OST-06-072: the next linear segment snaps to 15 degrees about the last vertex.
    #[test]
    fn linear_and_area_snap_about_the_last_vertex() {
        let pts = [pt(0.0, 0.0), pt(10.0, 0.0)];
        // From (10, 0), 7 degrees off horizontal snaps back to horizontal.
        let cursor = pt(
            10.0 + 7f64.to_radians().cos() * 20.0,
            7f64.to_radians().sin() * 20.0,
        );
        for style in [ConditionStyle::Linear, ConditionStyle::Area] {
            let p = next_vertex(&pts, Some(style), cursor, DEFAULT_SNAP_DEGREES);
            assert!((p.x - 30.0).abs() < 1e-9 && p.y == 0.0, "{style:?}");
        }
    }

    // OST-06-072, OST-19-006: Shift held uses 0, free; the first click and counts never snap.
    #[test]
    fn free_first_point_and_counts_are_not_moved() {
        let cursor = pt(3.0, 1.0);
        let pts = [pt(0.0, 0.0)];
        let lin = Some(ConditionStyle::Linear);
        assert_eq!(
            next_vertex(&pts, lin, cursor, DEFAULT_SHIFT_SNAP_DEGREES),
            cursor
        );
        assert_eq!(next_vertex(&[], lin, cursor, DEFAULT_SNAP_DEGREES), cursor);
        let count = Some(ConditionStyle::Count);
        assert_eq!(
            next_vertex(&pts, count, cursor, DEFAULT_SNAP_DEGREES),
            cursor
        );
        assert_eq!(
            next_vertex(&pts, None, cursor, DEFAULT_SNAP_DEGREES),
            cursor
        );
        assert_eq!(next_vertex(&pts, lin, cursor, f64::NAN), cursor);
    }
}
