//! Join, simplify, add vertex and remove vertex on takeoffs (OST-09-012 to OST-09-014,
//! OST-09-023). The geometry rules live in `rea_core::shape_edit`; these mutators check
//! the takeoffs, apply the result and checkpoint for undo.

use rea_core::model::{Geometry, Id, Point};
use rea_core::shape_edit;

use super::Doc;

impl Doc {
    /// Joins the listed linears into one, end to end (no ledger ID). They must all be
    /// linears of the same condition on the same page. The first listed takeoff keeps its
    /// id and gets the joined line; the others are deleted. Ends up to `max_gap` page points
    /// apart are bridged. Returns the kept id.
    pub fn join_takeoffs(&mut self, ids: &[Id], max_gap: f64) -> Result<Id, String> {
        let picked: Vec<_> = ids
            .iter()
            .filter_map(|id| self.takeoffs.iter().find(|t| t.id == *id))
            .collect();
        if picked.len() < 2 {
            return Err("Select two or more linear takeoffs to join.".into());
        }
        let first = picked[0];
        let mut lines = Vec::new();
        for t in &picked {
            let Geometry::Polyline(points) = &t.geometry else {
                return Err("Only linear takeoffs can be joined.".into());
            };
            if t.condition_id != first.condition_id {
                return Err("Cannot join: the selected linears use different conditions.".into());
            }
            if t.page_id != first.page_id {
                return Err("Cannot join takeoffs on different pages.".into());
            }
            lines.push(points.clone());
        }
        let joined = shape_edit::join_polylines(&lines, max_gap)
            .map_err(|e| format!("Cannot join: {e}."))?;
        let keep = first.id;
        let gone: Vec<Id> = picked[1..].iter().map(|t| t.id).collect();
        self.checkpoint();
        if let Some(t) = self.takeoff_mut(keep) {
            t.geometry = Geometry::Polyline(joined);
        }
        self.takeoffs.retain(|t| !gone.contains(&t.id));
        self.prune_attachments();
        self.prune_typical_groups();
        Ok(keep)
    }

    /// Simplifies the listed linears and areas (OST-09-014, OST-09-023): drops collinear
    /// and near-duplicate vertices within `tolerance` page points without moving the
    /// quantity more than that (see `rea_core::shape_edit::simplify`). Counts are skipped.
    /// Returns how many vertices went; zero means no change and no undo step.
    pub fn simplify_takeoffs(&mut self, ids: &[Id], tolerance: f64) -> Result<usize, String> {
        let err = |e: shape_edit::ShapeEditError| format!("Cannot simplify: {e}.");
        let mut changed: Vec<(Id, Geometry)> = Vec::new();
        let mut removed = 0;
        for t in self.takeoffs.iter().filter(|t| ids.contains(&t.id)) {
            let (geometry, before, after) = match &t.geometry {
                Geometry::Polyline(p) => {
                    let s = shape_edit::simplify(p, tolerance, false).map_err(err)?;
                    let n = s.len();
                    (Geometry::Polyline(s), p.len(), n)
                }
                Geometry::Polygon { outer, backouts } => {
                    let o = shape_edit::simplify(outer, tolerance, true).map_err(err)?;
                    let b = backouts
                        .iter()
                        .map(|r| shape_edit::simplify(r, tolerance, true))
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(err)?;
                    let before = outer.len() + backouts.iter().map(Vec::len).sum::<usize>();
                    let after = o.len() + b.iter().map(Vec::len).sum::<usize>();
                    (
                        Geometry::Polygon {
                            outer: o,
                            backouts: b,
                        },
                        before,
                        after,
                    )
                }
                Geometry::Point(_) => continue,
            };
            if after < before {
                removed += before - after;
                changed.push((t.id, geometry));
            }
        }
        if !changed.is_empty() {
            self.checkpoint();
            for (id, g) in changed {
                if let Some(t) = self.takeoff_mut(id) {
                    t.geometry = g;
                }
            }
        }
        Ok(removed)
    }

    /// Vertex edit at a click on takeoff `id`. With `remove`, deletes the vertex within
    /// `tolerance` of `at` (OST-09-013). Otherwise splits a linear there (OST-09-015,
    /// returns the new half's id) or adds a vertex on an area's outer edge (OST-09-012,
    /// returns `None`).
    // shortcut: the vertex remove is a modifier click, not OST's drag onto a neighbor;
    // add-vertex works on the outer ring only. Upgrade with backouts as their own objects.
    pub fn vertex_edit(
        &mut self,
        id: Id,
        at: Point,
        tolerance: f64,
        remove: bool,
    ) -> Result<Option<Id>, String> {
        let t = self
            .takeoffs
            .iter()
            .find(|t| t.id == id)
            .ok_or("That takeoff no longer exists.")?;
        let geometry = match (&t.geometry, remove) {
            (Geometry::Point(_), _) => return Err("A count has no vertices to edit.".into()),
            (Geometry::Polyline(_), false) => {
                return self.split_takeoff(id, at, tolerance).map(Some);
            }
            (Geometry::Polyline(p), true) => {
                let i = shape_edit::nearest_vertex(p, at, tolerance)
                    .ok_or("Click on a vertex to remove it.")?;
                let p = shape_edit::delete_vertex(p, i, false)
                    .map_err(|e| format!("Cannot remove the vertex: {e}."))?;
                Geometry::Polyline(p)
            }
            (Geometry::Polygon { outer, backouts }, true) => {
                let i = shape_edit::nearest_vertex(outer, at, tolerance)
                    .ok_or("Click on a corner of the area to remove it.")?;
                let o = shape_edit::delete_vertex(outer, i, true)
                    .map_err(|e| format!("Cannot remove the vertex: {e}."))?;
                Geometry::Polygon {
                    outer: o,
                    backouts: backouts.clone(),
                }
            }
            (Geometry::Polygon { outer, backouts }, false) => {
                let (o, _) = shape_edit::break_edge(outer, at, tolerance, true)
                    .map_err(|e| format!("Cannot add a vertex here: {e}."))?;
                Geometry::Polygon {
                    outer: o,
                    backouts: backouts.clone(),
                }
            }
        };
        self.checkpoint();
        if let Some(t) = self.takeoff_mut(id) {
            t.geometry = geometry;
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use rea_core::model::{ConditionStyle, Geometry};

    use crate::doc::tests::{pt, sample};

    #[test]
    fn join_merges_same_condition_and_refuses_mixed() {
        let mut d = sample();
        let a = d.new_condition(ConditionStyle::Linear);
        d.put_condition(a.clone());
        let b = d.new_condition(ConditionStyle::Linear);
        d.put_condition(b.clone());
        let line = |x0: f64, x1: f64| Geometry::Polyline(vec![pt(x0, 0.0), pt(x1, 0.0)]);
        let t1 = d.add_takeoff(0, a.id, line(0.0, 10.0)).unwrap();
        let t2 = d.add_takeoff(0, a.id, line(10.0, 30.0)).unwrap();
        let t3 = d.add_takeoff(0, b.id, line(30.0, 40.0)).unwrap();
        let n = d.takeoffs.len();
        let e = d.join_takeoffs(&[t1, t3], 1.0).unwrap_err();
        assert!(e.contains("different conditions"), "{e}");
        assert_eq!(d.takeoffs.len(), n);
        assert_eq!(d.join_takeoffs(&[t1, t2], 1.0).unwrap(), t1);
        assert_eq!(d.takeoffs.len(), n - 1);
        assert_eq!(
            d.takeoffs[0].geometry,
            Geometry::Polyline(vec![pt(0.0, 0.0), pt(10.0, 0.0), pt(30.0, 0.0)])
        );
        assert!(d.undo());
        assert_eq!(d.takeoffs.len(), n);
    }

    #[test]
    fn simplify_and_vertex_edits_undo() {
        let mut d = sample();
        let c = d.new_condition(ConditionStyle::Area);
        d.put_condition(c.clone());
        let ring = vec![
            pt(0.0, 0.0),
            pt(5.0, 0.0),
            pt(10.0, 0.0),
            pt(10.0, 10.0),
            pt(0.0, 10.0),
        ];
        let id = d
            .add_takeoff(
                0,
                c.id,
                Geometry::Polygon {
                    outer: ring,
                    backouts: vec![],
                },
            )
            .unwrap();
        let undo = d.undo.len();
        assert_eq!(d.simplify_takeoffs(&[id], 0.5).unwrap(), 1);
        assert_eq!(d.undo.len(), undo + 1);
        assert_eq!(d.simplify_takeoffs(&[id], 0.5).unwrap(), 0);
        assert_eq!(d.undo.len(), undo + 1, "no change, no undo step");
        // Add a vertex on the bottom edge, then remove it again.
        assert_eq!(d.vertex_edit(id, pt(5.0, 0.3), 1.0, false).unwrap(), None);
        let outer_len = |d: &crate::doc::Doc| match &d.takeoffs[0].geometry {
            Geometry::Polygon { outer, .. } => outer.len(),
            _ => 0,
        };
        assert_eq!(outer_len(&d), 5);
        d.vertex_edit(id, pt(5.0, 0.0), 1.0, true).unwrap();
        assert_eq!(outer_len(&d), 4);
        d.vertex_edit(id, pt(10.0, 10.0), 1.0, true).unwrap();
        assert_eq!(outer_len(&d), 3);
        assert!(d.vertex_edit(id, pt(0.0, 0.0), 1.0, true).is_err());
        assert!(d.undo());
        assert_eq!(outer_len(&d), 4);
    }
}
