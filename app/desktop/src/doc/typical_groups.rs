//! Typical groups and their markers on the document (OST-10-019 to OST-10-047): a named set
//! of takeoffs drawn once, placed elsewhere by markers that each stand for a number of
//! copies. The totals rule lives in `rea_core::rollup` (the original counts once, each
//! marker adds its count); this file keeps the data and its undoable edits.

use std::collections::{HashMap, HashSet};

use rea_core::model::{Id, Point, TypicalGroupDef, TypicalMarker};
use rea_core::rollup::{GroupSpec, MarkerSpec};
use rea_core::typicals::GROUP_NAME_MAX;

use super::Doc;

impl Doc {
    /// The typical group a takeoff belongs to, if any.
    pub fn typical_group_of(&self, takeoff: Id) -> Option<Id> {
        self.typicals
            .groups
            .iter()
            .find(|g| g.takeoffs.contains(&takeoff))
            .map(|g| g.id)
    }

    /// The default name of the next group: "Typical N", the first N not taken.
    pub fn next_group_name(&self) -> String {
        (1..)
            .map(|n| format!("Typical {n}"))
            .find(|n| !self.typicals.groups.iter().any(|g| &g.name == n))
            .unwrap_or_default()
    }

    /// Makes a typical group of the takeoffs `ids` in one undo step (OST-10-019). They must
    /// all be on one page (one frame per group, OST-10-023) and in no other group. A blank
    /// name becomes "Typical N". Returns the group id.
    pub fn make_typical_group(&mut self, ids: &[Id], name: &str) -> Result<Id, String> {
        let mut takeoffs: Vec<Id> = Vec::new();
        let mut page = None;
        for id in ids {
            let t = self
                .takeoffs
                .iter()
                .find(|t| t.id == *id)
                .ok_or("A selected takeoff no longer exists.")?;
            if *page.get_or_insert(t.page_id) != t.page_id {
                return Err("A typical group must be on one page.".into());
            }
            if let Some(g) = self.typical_group_of(*id) {
                let name = self.group_name(g);
                return Err(format!("A selected takeoff is already in {name}."));
            }
            if !takeoffs.contains(id) {
                takeoffs.push(*id);
            }
        }
        let page_id = page.ok_or("Select the takeoff to make a typical group from.")?;
        let name = self.group_name_checked(name)?;
        self.checkpoint();
        let id = self.typicals.groups.iter().map(|g| g.id).max().unwrap_or(0) + 1;
        self.typicals.groups.push(TypicalGroupDef {
            id,
            name,
            page_id,
            takeoffs,
        });
        Ok(id)
    }

    fn group_name(&self, id: Id) -> String {
        self.typicals
            .groups
            .iter()
            .find(|g| g.id == id)
            .map_or_else(String::new, |g| g.name.clone())
    }

    fn group_name_checked(&self, name: &str) -> Result<String, String> {
        let name = match name.trim() {
            "" => self.next_group_name(),
            n => n.to_string(),
        };
        if name.chars().count() > GROUP_NAME_MAX {
            return Err(format!(
                "A group name can be at most {GROUP_NAME_MAX} characters."
            ));
        }
        Ok(name)
    }

    /// Renames a group. A blank name is refused.
    pub fn rename_typical_group(&mut self, id: Id, name: &str) -> Result<(), String> {
        if name.trim().is_empty() {
            return Err("A typical group needs a name.".into());
        }
        let name = self.group_name_checked(name)?;
        let i = self
            .typicals
            .groups
            .iter()
            .position(|g| g.id == id)
            .ok_or("That typical group no longer exists.")?;
        if self.typicals.groups[i].name != name {
            self.checkpoint();
            self.typicals.groups[i].name = name;
        }
        Ok(())
    }

    /// Removes a group and its markers; its takeoffs stay as plain takeoff. False if no
    /// such group (nothing is recorded for undo then).
    pub fn delete_typical_group(&mut self, id: Id) -> bool {
        if !self.typicals.groups.iter().any(|g| g.id == id) {
            return false;
        }
        self.checkpoint();
        self.typicals.groups.retain(|g| g.id != id);
        self.typicals.markers.retain(|m| m.group_id != id);
        true
    }

    /// Places a marker of `group` at `at` (PDF points) on page index `page`, standing for
    /// one copy (OST-10-038, OST-10-040). Returns the marker id.
    pub fn place_typical_marker(
        &mut self,
        group: Id,
        page: usize,
        at: Point,
    ) -> Result<Id, String> {
        if !self.typicals.groups.iter().any(|g| g.id == group) {
            return Err("That typical group no longer exists.".into());
        }
        if !(at.x.is_finite() && at.y.is_finite()) {
            return Err("The marker point is not on the page.".into());
        }
        let page_id = self.page_id(page)?;
        self.checkpoint();
        let id = self
            .typicals
            .markers
            .iter()
            .map(|m| m.id)
            .max()
            .unwrap_or(0)
            + 1;
        self.typicals.markers.push(TypicalMarker {
            id,
            group_id: group,
            page_id,
            at,
            count: 1,
        });
        Ok(id)
    }

    /// Sets how many copies a marker stands for (OST-10-043); 0 adds none. False if no such
    /// marker or nothing changes.
    pub fn set_marker_count(&mut self, id: Id, count: u32) -> bool {
        let Some(i) = self.typicals.markers.iter().position(|m| m.id == id) else {
            return false;
        };
        if self.typicals.markers[i].count == count {
            return false;
        }
        self.checkpoint();
        self.typicals.markers[i].count = count;
        true
    }

    /// Removes one marker. False if no such marker.
    pub fn delete_typical_marker(&mut self, id: Id) -> bool {
        if !self.typicals.markers.iter().any(|m| m.id == id) {
            return false;
        }
        self.checkpoint();
        self.typicals.markers.retain(|m| m.id != id);
        true
    }

    /// Drops deleted takeoffs from the groups, then groups left empty with their markers, so
    /// a reused id never joins a group. Called by the delete mutators after their checkpoint.
    pub(super) fn prune_typical_groups(&mut self) {
        let live: HashSet<Id> = self.takeoffs.iter().map(|t| t.id).collect();
        for g in &mut self.typicals.groups {
            g.takeoffs.retain(|t| live.contains(t));
        }
        let gone: HashSet<Id> = self
            .typicals
            .groups
            .iter()
            .filter(|g| g.takeoffs.is_empty())
            .map(|g| g.id)
            .collect();
        self.typicals.groups.retain(|g| !gone.contains(&g.id));
        self.typicals
            .markers
            .retain(|m| !gone.contains(&m.group_id));
    }

    /// The groups as `rea_core::rollup` reads them: job uids (an imported takeoff keeps its
    /// OST uid, as in `job()`) and marker points in real inches.
    pub fn group_specs(&self) -> Vec<GroupSpec> {
        let scales: HashMap<Id, f64> = self
            .pages
            .iter()
            .filter_map(|p| Some((p.id, p.scale.as_ref()?.real_per_page_unit)))
            .collect();
        let live: HashSet<Id> = self.takeoffs.iter().map(|t| t.id).collect();
        self.typicals
            .groups
            .iter()
            .map(|g| GroupSpec {
                id: g.id,
                name: g.name.clone(),
                takeoffs: g
                    .takeoffs
                    .iter()
                    .filter(|t| live.contains(t))
                    .map(|t| self.ost.takeoffs.get(t).map_or(*t, |(_, o)| o.uid))
                    .collect(),
                markers: self
                    .typicals
                    .markers
                    .iter()
                    .filter(|m| m.group_id == g.id)
                    .map(|m| {
                        // Unscaled page: the point only places the marker in a zone, and
                        // zones on unscaled pages are not used.
                        let k = scales.get(&m.page_id).copied().unwrap_or(1.0);
                        MarkerSpec {
                            id: m.id,
                            page: m.page_id,
                            at: (m.at.x * k, m.at.y * k),
                            count: m.count,
                        }
                    })
                    .collect(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rea_core::model::Geometry;

    fn pt(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    fn q(d: &Doc, cond: usize, slot: usize) -> f64 {
        let id = d.conditions[cond].id;
        d.summary().iter().find(|r| r.id == id).unwrap().qty[slot]
            .unwrap()
            .0
    }

    // OST-10-040, OST-10-043: the sample's linear (6 LF) and two counts as a group; the
    // original counts once, a marker adds one copy, a marker set to 3 adds three.
    #[test]
    fn group_totals_count_original_plus_markers() {
        let mut d = super::super::tests::filled();
        let lin = d.takeoffs[0].id;
        let dots: Vec<Id> = d.takeoffs[2..].iter().map(|t| t.id).collect();
        let g = d.make_typical_group(&[lin, dots[0], dots[1]], "").unwrap();
        assert_eq!(d.typicals.groups[0].name, "Typical 1");
        assert!((q(&d, 0, 0) - 6.0).abs() < 1e-9);
        let m1 = d.place_typical_marker(g, 0, pt(500.0, 500.0)).unwrap();
        assert!((q(&d, 0, 0) - 12.0).abs() < 1e-9);
        assert!((q(&d, 2, 0) - 4.0).abs() < 1e-9);
        // A marker on the unscaled page still counts its copies.
        let m2 = d.place_typical_marker(g, 1, pt(10.0, 10.0)).unwrap();
        assert!(d.set_marker_count(m2, 3));
        assert!((q(&d, 0, 0) - 30.0).abs() < 1e-9);
        assert!((q(&d, 2, 0) - 10.0).abs() < 1e-9);
        // The area is outside the group and stays once.
        assert!((q(&d, 1, 0) - 16.0).abs() < 1e-9);
        // Undo the count, then the second marker.
        assert!(d.undo());
        assert!((q(&d, 0, 0) - 18.0).abs() < 1e-9);
        assert!(d.undo());
        assert!((q(&d, 0, 0) - 12.0).abs() < 1e-9);
        assert!(d.delete_typical_marker(m1));
        assert!((q(&d, 0, 0) - 6.0).abs() < 1e-9);
    }

    #[test]
    fn rename_delete_and_prune() {
        let mut d = super::super::tests::filled();
        let lin = d.takeoffs[0].id;
        let area = d.takeoffs[1].id;
        let g = d.make_typical_group(&[lin, area], "Unit A").unwrap();
        d.place_typical_marker(g, 0, pt(1.0, 1.0)).unwrap();
        assert!(d.rename_typical_group(g, "  ").is_err());
        d.rename_typical_group(g, "Unit B").unwrap();
        assert_eq!(d.typicals.groups[0].name, "Unit B");
        assert!(d.undo());
        assert_eq!(d.typicals.groups[0].name, "Unit A");
        // Deleting a member keeps the group; deleting the last one drops it and its markers.
        d.delete_takeoffs(&[lin]);
        assert_eq!(d.typicals.groups[0].takeoffs, vec![area]);
        d.delete_takeoffs(&[area]);
        assert!(d.typicals.groups.is_empty() && d.typicals.markers.is_empty());
        assert!(d.undo());
        assert!(d.delete_typical_group(g));
        assert!(d.typicals.markers.is_empty());
        assert!(!d.delete_typical_group(g));
    }

    #[test]
    fn bad_input_is_an_error() {
        let mut d = super::super::tests::filled();
        let lin = d.takeoffs[0].id;
        assert!(d.make_typical_group(&[], "").is_err());
        assert!(d.make_typical_group(&[9999], "").is_err());
        assert!(d.make_typical_group(&[lin], &"x".repeat(300)).is_err());
        let other = d
            .add_takeoff(1, d.conditions[2].id, Geometry::Point(pt(1.0, 1.0)))
            .unwrap_or(lin);
        if other != lin {
            assert!(d.make_typical_group(&[lin, other], "").is_err());
        }
        let g = d.make_typical_group(&[lin], "").unwrap();
        assert!(d.make_typical_group(&[lin], "").is_err());
        assert!(d.place_typical_marker(g + 1, 0, pt(0.0, 0.0)).is_err());
        assert!(d.place_typical_marker(g, 9, pt(0.0, 0.0)).is_err());
        assert!(d.place_typical_marker(g, 0, pt(f64::NAN, 0.0)).is_err());
        assert!(!d.set_marker_count(42, 2));
        assert_eq!(d.typicals.markers.len(), 0);
    }
}
