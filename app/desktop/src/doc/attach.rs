//! Attachments (OST-05-040, OST-06-107, OST-06-108) and multi-condition takeoff
//! (OST-06-065 to OST-06-070) on the document. Quantity rules live in
//! `rea_core::attachments`.

use rea_core::attachments::{
    can_attach, check_in_area, check_on_segment, multi_count_points, multi_draw_style,
};
use rea_core::model::{ConditionStyle, Geometry, Id, Point, Takeoff};

use super::Doc;

fn style_of(g: &Geometry) -> ConditionStyle {
    match g {
        Geometry::Polyline(_) => ConditionStyle::Linear,
        Geometry::Polygon { .. } => ConditionStyle::Area,
        Geometry::Point(_) => ConditionStyle::Count,
    }
}

impl Doc {
    /// Conditions that may attach to the takeoff `parent` by style (`can_attach`), by
    /// condition number. Size fit is checked only when one is picked.
    pub fn attach_choices(&self, parent: Id) -> Vec<Id> {
        let Some(p) = self.takeoffs.iter().find(|t| t.id == parent) else {
            return Vec::new();
        };
        let parent_style = style_of(&p.geometry);
        let mut out: Vec<(i64, Id)> = self
            .conditions
            .iter()
            .filter(|c| can_attach(c.style, parent_style).is_ok())
            .map(|c| (c.number, c.id))
            .collect();
        out.sort();
        out.into_iter().map(|c| c.1).collect()
    }

    /// Live attachment links as (child, parent), both takeoffs present.
    pub fn attachments(&self) -> impl Iterator<Item = (Id, Id)> + '_ {
        self.typicals
            .attachments
            .iter()
            .map(|(c, p)| (*c, *p))
            .filter(|(c, p)| {
                self.takeoffs.iter().any(|t| t.id == *c) && self.takeoffs.iter().any(|t| t.id == *p)
            })
    }

    /// Drops links whose child or parent is gone, so a reused id never inherits one. Called
    /// by the delete mutators after their checkpoint.
    pub(super) fn prune_attachments(&mut self) {
        let live: std::collections::HashSet<Id> = self.takeoffs.iter().map(|t| t.id).collect();
        self.typicals
            .attachments
            .retain(|c, p| live.contains(c) && live.contains(p));
    }

    /// The OST parent uid a takeoff carries into `job()`: set for every attached child. A
    /// count is read as an area attachment (codes 12 and 33) or a wall opening; a linear or
    /// area child carries `job_attachment` so it counts in its own condition and never cuts
    /// its parent (OST-05-040, OST-05-023).
    pub(super) fn job_parent(&self, t: &Takeoff) -> Option<Id> {
        let parent = self.attached_parent(t.id)?;
        self.takeoffs.iter().find(|p| p.id == parent)?;
        Some(
            self.ost
                .takeoffs
                .get(&parent)
                .map_or(parent, |(_, o)| o.uid),
        )
    }

    /// Whether the takeoff goes into `job()` as a linear or area attachment
    /// (`OstTakeoff::attachment`).
    pub(super) fn job_attachment(&self, t: &Takeoff) -> bool {
        !matches!(t.geometry, Geometry::Point(_)) && self.job_parent(t).is_some()
    }

    /// Attaches `condition` to the takeoff `parent` in one undo step. A count lands at the
    /// middle of the parent's first segment, or the vertex center of an area, and must fit
    /// there; a linear or area attachment follows the parent's shape (a linear on an area
    /// runs its perimeter). Returns the new id.
    pub fn attach_condition(&mut self, parent: Id, condition: Id) -> Result<Id, String> {
        let p = self
            .takeoffs
            .iter()
            .find(|t| t.id == parent)
            .ok_or("That takeoff no longer exists.")?
            .clone();
        let c = self
            .condition(condition)
            .ok_or("That condition no longer exists.")?
            .clone();
        let parent_style = style_of(&p.geometry);
        can_attach(c.style, parent_style).map_err(|e| format!("Cannot attach: {e}."))?;
        let page = self
            .pages
            .iter()
            .position(|pg| pg.id == p.page_id)
            .ok_or("The takeoff's page is gone.")?;
        self.can_draw(page)?;
        // Real inches per page unit; without a scale the fit check uses page units.
        let k = self.pages[page]
            .scale
            .as_ref()
            .map_or(1.0, |s| s.real_per_page_unit);
        let geometry = match (&p.geometry, c.style) {
            (Geometry::Polyline(pts), ConditionStyle::Count) => {
                let (a, b) = match pts.as_slice() {
                    [a, b, ..] => (*a, *b),
                    _ => return Err("The linear has no segment to attach to.".into()),
                };
                let len = ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt() * k;
                check_on_segment(len, c.width, false)
                    .map_err(|e| format!("Cannot attach: {e}."))?;
                Geometry::Point(Point {
                    x: (a.x + b.x) / 2.0,
                    y: (a.y + b.y) / 2.0,
                })
            }
            (Geometry::Polygon { outer, .. }, ConditionStyle::Count) => {
                if outer.is_empty() {
                    return Err("The area has no outline.".into());
                }
                let n = outer.len() as f64;
                let center = (
                    outer.iter().map(|q| q.x).sum::<f64>() / n,
                    outer.iter().map(|q| q.y).sum::<f64>() / n,
                );
                let ring: Vec<(f64, f64)> = outer.iter().map(|q| (q.x * k, q.y * k)).collect();
                let depth = if c.depth > 0.0 { c.depth } else { c.width };
                check_in_area(&ring, (center.0 * k, center.1 * k), c.width, depth)
                    .map_err(|e| format!("Cannot attach: {e}."))?;
                Geometry::Point(Point {
                    x: center.0,
                    y: center.1,
                })
            }
            (Geometry::Polyline(pts), _) => Geometry::Polyline(pts.clone()),
            // A linear on an area runs its closed outline (the area's perimeter).
            (Geometry::Polygon { outer, .. }, ConditionStyle::Linear) => {
                let mut ring = outer.clone();
                ring.extend(outer.first().copied());
                Geometry::Polyline(ring)
            }
            (Geometry::Polygon { outer, .. }, _) => Geometry::Polygon {
                outer: outer.clone(),
                backouts: Vec::new(),
            },
            (Geometry::Point(_), _) => return Err("Nothing can attach to a count.".into()),
        };
        let id = self.next_id();
        self.checkpoint();
        self.takeoffs.push(Takeoff {
            id,
            page_id: p.page_id,
            condition_id: condition,
            bid_area_id: p.bid_area_id,
            negative: false,
            geometry,
        });
        self.typicals.attachments.insert(id, parent);
        Ok(id)
    }

    /// The parent a takeoff is attached to, if any.
    pub fn attached_parent(&self, id: Id) -> Option<Id> {
        self.typicals.attachments.get(&id).copied()
    }

    /// Multi-condition takeoff: one drawn shape makes takeoff for every listed condition in
    /// one undo step (OST-06-065 to OST-06-070). Any area condition means the points close
    /// as an area, else they run as a linear; count conditions land on each vertex.
    /// Returns the new ids.
    pub fn add_multi_takeoff(
        &mut self,
        page: usize,
        conditions: &[Id],
        points: Vec<Point>,
    ) -> Result<Vec<Id>, String> {
        self.can_draw(page)?;
        let conds: Vec<(Id, ConditionStyle)> = conditions
            .iter()
            .map(|&id| {
                self.condition(id)
                    .map(|c| (id, c.style))
                    .ok_or_else(|| "A chosen condition no longer exists.".to_string())
            })
            .collect::<Result<_, _>>()?;
        let styles: Vec<ConditionStyle> = conds.iter().map(|c| c.1).collect();
        let drawn = multi_draw_style(&styles).map_err(|e| format!("Cannot draw: {e}."))?;
        match drawn {
            ConditionStyle::Area if points.len() < 3 => {
                return Err("An area needs at least 3 points.".into())
            }
            ConditionStyle::Linear if points.len() < 2 => {
                return Err("A linear needs at least 2 points.".into())
            }
            _ if points.is_empty() => return Err("Nothing was drawn.".into()),
            _ => {}
        }
        let raw: Vec<(f64, f64)> = points.iter().map(|p| (p.x, p.y)).collect();
        let marks = multi_count_points(&raw);
        let page_id = self.pages[page].id;
        let mut next = self.next_id();
        let mut ids = Vec::new();
        self.checkpoint();
        for (cid, style) in conds {
            let shapes: Vec<Geometry> = match style {
                ConditionStyle::Area => vec![Geometry::Polygon {
                    outer: points.clone(),
                    backouts: Vec::new(),
                }],
                ConditionStyle::Linear if drawn == ConditionStyle::Area => {
                    // A linear drawn with an area runs the closed outline.
                    let mut ring = points.clone();
                    ring.push(points[0]);
                    vec![Geometry::Polyline(ring)]
                }
                ConditionStyle::Linear => vec![Geometry::Polyline(points.clone())],
                ConditionStyle::Count => marks
                    .iter()
                    .map(|&(x, y)| Geometry::Point(Point { x, y }))
                    .collect(),
            };
            for geometry in shapes {
                self.takeoffs.push(Takeoff {
                    id: next,
                    page_id,
                    condition_id: cid,
                    bid_area_id: None,
                    negative: false,
                    geometry,
                });
                ids.push(next);
                next += 1;
            }
        }
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rea_core::model::ResultKind;

    /// The shared sample doc with one linear, area and count condition (ids in that order).
    fn doc_with() -> (Doc, [Id; 3]) {
        let d = super::super::tests::filled();
        let ids = [d.conditions[0].id, d.conditions[1].id, d.conditions[2].id];
        (d, ids)
    }

    fn pt(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    #[test]
    fn attach_count_to_linear_and_undo() {
        let (mut d, [lin, _area, count]) = doc_with();
        let wall = d
            .add_takeoff(
                0,
                lin,
                Geometry::Polyline(vec![pt(0.0, 0.0), pt(100.0, 0.0)]),
            )
            .unwrap();
        let before = d.takeoffs.len();
        let id = d.attach_condition(wall, count).unwrap();
        assert_eq!(d.takeoffs.len(), before + 1);
        assert_eq!(d.attached_parent(id), Some(wall));
        let t = d.takeoffs.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.geometry, Geometry::Point(pt(50.0, 0.0)));
        d.undo();
        assert_eq!(d.takeoffs.len(), before);
        assert_eq!(d.attached_parent(id), None);
    }

    #[test]
    fn attach_rejects_wrong_parent_and_misfit() {
        let (mut d, [lin, area, count]) = doc_with();
        let room = d
            .add_takeoff(
                0,
                area,
                Geometry::Polygon {
                    outer: vec![
                        pt(0.0, 0.0),
                        pt(100.0, 0.0),
                        pt(100.0, 100.0),
                        pt(0.0, 100.0),
                    ],
                    backouts: vec![],
                },
            )
            .unwrap();
        assert!(d.attach_condition(room, lin).is_ok()); // a linear runs the perimeter
        let dot = d
            .add_takeoff(0, count, Geometry::Point(pt(1.0, 1.0)))
            .unwrap();
        assert!(d.attach_condition(dot, count).is_err()); // nothing attaches to a count
        let short = d
            .add_takeoff(
                0,
                lin,
                Geometry::Polyline(vec![pt(0.0, 0.0), pt(0.001, 0.0)]),
            )
            .unwrap();
        assert!(d.attach_condition(short, count).is_err()); // too wide for the segment
        assert!(d.attach_condition(room, count).is_ok());
    }

    #[test]
    fn multi_condition_one_shape_one_undo() {
        let (mut d, [lin, area, count]) = doc_with();
        let before = d.takeoffs.len();
        let ring = vec![pt(0.0, 0.0), pt(50.0, 0.0), pt(50.0, 50.0), pt(0.0, 50.0)];
        let ids = d.add_multi_takeoff(0, &[lin, area, count], ring).unwrap();
        // one linear, one area, four counts on the vertices
        assert_eq!(ids.len(), 6);
        let new: Vec<&Takeoff> = d.takeoffs.iter().filter(|t| ids.contains(&t.id)).collect();
        assert!(matches!(&new[0].geometry, Geometry::Polyline(p) if p.len() == 5));
        assert!(matches!(new[1].geometry, Geometry::Polygon { .. }));
        d.undo();
        assert_eq!(d.takeoffs.len(), before);
        assert!(d
            .add_multi_takeoff(0, &[lin, area], vec![pt(0.0, 0.0)])
            .is_err());
        assert!(d.add_multi_takeoff(0, &[], vec![pt(0.0, 0.0)]).is_err());
    }

    /// Sets the area condition to show codes 11, 12 and 33 and sizes the count 24 in
    /// square, then attaches one count to the 4 ft square area of the sample doc.
    fn area_with_light() -> (Doc, Id, Id) {
        let (mut d, [_lin, area, count]) = doc_with();
        let mut a = d.condition(area).unwrap().clone();
        a.results = [
            Some(ResultKind::Area),
            Some(ResultKind::AreaMinusAttachments),
            Some(ResultKind::PerimeterPlusAttachments),
        ];
        d.put_condition(a);
        let mut c = d.condition(count).unwrap().clone();
        c.width = 24.0;
        c.depth = 24.0;
        d.put_condition(c);
        let room = d
            .takeoffs
            .iter()
            .find(|t| t.condition_id == area)
            .unwrap()
            .id;
        let light = d.attach_condition(room, count).unwrap();
        (d, room, light)
    }

    fn qty(d: &Doc, cond: usize, slot: usize) -> f64 {
        let id = d.conditions[cond].id;
        let rows = d.summary();
        rows.iter().find(|r| r.id == id).unwrap().qty[slot]
            .unwrap()
            .0
    }

    // OST-05-023, OST-05-040: code 12 is area minus attachments, code 33 perimeter plus
    // attachments.
    #[test]
    fn summary_reads_attachments_for_codes_12_and_33() {
        let (d, _room, _light) = area_with_light();
        // 4 ft square: 16 SF, 16 LF. The 2 ft square light: 4 SF, 8 LF.
        assert!((qty(&d, 1, 0) - 16.0).abs() < 1e-9);
        assert!((qty(&d, 1, 1) - 12.0).abs() < 1e-9);
        assert!((qty(&d, 1, 2) - 24.0).abs() < 1e-9);
        // The light still counts with its own condition: two loose counts plus one.
        assert!((qty(&d, 2, 0) - 3.0).abs() < 1e-9);
    }

    #[test]
    fn summary_without_attachment_matches_codes_11_and_15() {
        let (mut d, _room, light) = area_with_light();
        d.delete_takeoffs(&[light]);
        assert!((qty(&d, 1, 1) - 16.0).abs() < 1e-9);
        assert!((qty(&d, 1, 2) - 16.0).abs() < 1e-9);
        // Undo brings the light and its link back.
        d.undo();
        assert!(d.attached_parent(light).is_some());
        assert!((qty(&d, 1, 1) - 12.0).abs() < 1e-9);
    }

    // OST-05-040: a linear on the 4 ft square area runs its 16 LF perimeter and an area on
    // it counts its own 16 SF; neither changes the area's own results nor cuts it.
    #[test]
    fn linear_and_area_attachments_count_in_their_own_condition() {
        let (mut d, room, _light) = area_with_light();
        let lin = d.conditions[0].id;
        let area = d.conditions[1].id;
        let base_lin = qty(&d, 0, 0);
        let base_area = qty(&d, 1, 0);
        let run = d.attach_condition(room, lin).unwrap();
        assert!(matches!(
            &d.takeoffs.iter().find(|t| t.id == run).unwrap().geometry,
            Geometry::Polyline(v) if v.len() == 5
        ));
        assert!((qty(&d, 0, 0) - (base_lin + 16.0)).abs() < 1e-9);
        d.attach_condition(room, area).unwrap();
        // The area condition: its own 16 SF plus the attached 16 SF, no backout.
        assert!((qty(&d, 1, 0) - (base_area + 16.0)).abs() < 1e-9);
        // Codes 12 and 33 of the room still read the one light; the copy adds its own.
        assert!((qty(&d, 1, 1) - (12.0 + 16.0)).abs() < 1e-9);
        assert!((qty(&d, 1, 2) - (24.0 + 16.0)).abs() < 1e-9);
    }

    #[test]
    fn a_count_on_a_linear_does_not_change_the_wall() {
        let (mut d, [lin, _area, count]) = doc_with();
        let before = qty(&d, 0, 0);
        let wall = d
            .takeoffs
            .iter()
            .find(|t| t.condition_id == lin)
            .unwrap()
            .id;
        d.attach_condition(wall, count).unwrap();
        assert!((qty(&d, 0, 0) - before).abs() < 1e-9);
    }
}
