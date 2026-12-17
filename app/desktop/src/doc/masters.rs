//! Doc mutators for the master library: import master conditions and the master's bid
//! library into the project (see `crate::masters`).

use super::Doc;
use crate::masters::{self, CopyReport, Duplicates, LibraryReport, Master};

impl Doc {
    /// Imports the master conditions at `selected` (indexes into `master.conditions`).
    /// Undoable; nothing is recorded when nothing changes.
    pub fn import_master_conditions(
        &mut self,
        master: &Master,
        selected: &[usize],
        dup: Duplicates,
    ) -> Result<CopyReport, String> {
        let mut conditions = self.conditions.clone();
        let first = self.next_id();
        let r = masters::import_conditions(
            &mut conditions,
            self.project.id,
            first,
            master,
            selected,
            dup,
        )
        .map_err(|e| e.to_string())?;
        if r.changed() {
            self.checkpoint();
            self.conditions = conditions;
        }
        Ok(r)
    }

    /// Brings the master's bid library into the project's estimate (undoable). `None` when
    /// the master has no bid library.
    pub fn import_master_library(&mut self, master: &Master) -> Option<LibraryReport> {
        let name = self.project.name.clone();
        let before = self.estimate.clone();
        let r = masters::import_library(&mut self.estimate, master, &name)?;
        let after = std::mem::replace(&mut self.estimate, before);
        self.set_estimate(after);
        Some(r)
    }

    /// A project with no conditions and no estimate takes every master condition (numbers
    /// kept) and a copy of the master's bid library. Undoable.
    pub fn start_from_master(&mut self, master: &Master) -> Result<String, String> {
        if !self.conditions.is_empty() || self.estimate.is_some() {
            return Err("Start from master needs a project with no conditions and no bid.".into());
        }
        let name = self.project.name.clone();
        let (conditions, est) =
            masters::new_project_from_master(master, self.project.id, self.next_id(), &name);
        let n = conditions.len();
        self.checkpoint();
        self.conditions = conditions;
        let bid = est.is_some();
        self.estimate = est;
        Ok(format!(
            "Started from master {}: {n} condition(s){}.",
            master.name,
            if bid { " and its bid library" } else { "" }
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::tests::sample as empty_doc;
    use rea_core::model::ConditionStyle;

    fn master_from(doc: &Doc) -> Master {
        let mut m = Master::new("Company");
        let ids: Vec<_> = doc.conditions.iter().map(|c| c.id).collect();
        masters::export_conditions(&mut m, &doc.conditions, &ids, Duplicates::Skip).unwrap();
        m
    }

    #[test]
    fn import_is_undoable_and_start_needs_an_empty_project() {
        let mut src = empty_doc();
        let c = src.new_condition(ConditionStyle::Linear);
        src.put_condition(c);
        let m = master_from(&src);

        let mut d = empty_doc();
        let r = d
            .import_master_conditions(&m, &[0], Duplicates::Skip)
            .unwrap();
        assert_eq!(r.added.len(), 1);
        assert_eq!(d.conditions.len(), 1);
        d.undo();
        assert!(d.conditions.is_empty());

        assert!(d.start_from_master(&m).is_ok());
        assert_eq!(d.conditions.len(), 1);
        assert!(d.start_from_master(&m).is_err());
        assert!(d.import_master_library(&m).is_none());
    }
}
