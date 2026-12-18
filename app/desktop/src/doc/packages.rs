//! Doc mutator for packages: insert a `.reapkg` into the job (see `crate::packages`).

use super::Doc;
use crate::packages::{self, InsertReport, Package};

impl Doc {
    /// Inserts the package's conditions and bid conditions as one undo step. The Bid window
    /// picks up the new estimate as after an undo.
    pub fn insert_package(&mut self, pkg: &Package) -> InsertReport {
        let mut conditions = self.conditions.clone();
        let mut estimate = self.estimate.clone();
        let first = self.next_id();
        let name = self.project.name.clone();
        let r = packages::insert_package(
            &mut conditions,
            &mut estimate,
            pkg,
            self.project.id,
            first,
            &name,
        );
        self.checkpoint();
        self.conditions = conditions;
        if self.estimate != estimate {
            self.estimate = estimate;
            self.estimate_restored = true;
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use crate::doc::tests::sample;
    use crate::packages::package_from;

    #[test]
    fn insert_is_one_undo_step() {
        let mut d = sample();
        let c = d.new_condition(rea_core::model::ConditionStyle::Linear);
        let est = crate::bid_ui::tests::tiny();
        let p = package_from("P", std::slice::from_ref(&c), &[c.id], Some(&est)).unwrap();
        let before = (d.conditions.clone(), d.estimate.clone());
        let r = d.insert_package(&p);
        assert_eq!(r.conditions.added.len() + r.conditions.renumbered.len(), 1);
        assert!(d.take_estimate_restored());
        assert!(d.estimate.is_some());
        assert!(d.undo());
        assert_eq!((d.conditions.clone(), d.estimate.clone()), before);
    }
}
