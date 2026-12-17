//! Attachments (OST-05-040, OST-06-107, OST-06-108) and multi-condition takeoff
//! (OST-06-065 to OST-06-070) on the document. Quantity rules live in
//! `rea_core::attachments`.

use rea_core::attachments::{
    can_attach, check_in_area, check_on_segment, multi_count_points, multi_draw_style,
};
use rea_core::model::{ConditionStyle, Geometry, Id, Point, Takeoff};

use super::Doc;

// shortcut: the toolbar and key hooks that call these land with the next tools.rs pass;
// until then only tests call them.
#[cfg_attr(not(test), allow(dead_code))]
fn style_of(g: &Geometry) -> ConditionStyle {
    match g {
        Geometry::Polyline(_) => ConditionStyle::Linear,
        Geometry::Polygon { .. } => ConditionStyle::Area,
        Geometry::Point(_) => ConditionStyle::Count,
    }
}

#[cfg_attr(not(test), allow(dead_code))]
impl Doc {
    /// Attaches `condition` to the takeoff `parent` in one undo step. A count lands at the
    /// middle of the parent's first segment, or the vertex center of an area, and must fit
    /// there; a linear or area attachment follows the parent's shape. Returns the new id.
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
        assert!(d.attach_condition(room, lin).is_err()); // linear on an area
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
}
