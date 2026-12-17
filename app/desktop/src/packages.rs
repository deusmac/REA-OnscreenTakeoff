//! Packages: a set of takeoff conditions (style, sizes, results, numbers) saved together
//! with their bid conditions (line grids) and the items, assemblies and payroll classes
//! those use, in one `.reapkg` JSON file, and inserted into a job in one step.
//!
//! Pure logic, no UI. Insert gives new ids, keeps each number unless the job already uses
//! it (then the next number past the job's highest), and merges the bid library like the
//! master library does (existing items, assemblies and payroll classes are kept).

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use rea_bid::Estimate;
use rea_core::model::{Condition, Id};
use serde::{Deserialize, Serialize};

use crate::bid_edit::{merge_library, MergeReport};
use crate::masters::CopyReport;

/// File extension of a package.
pub const PACKAGE_EXTENSION: &str = "reapkg";
/// Format tag written in every package file.
const FORMAT: &str = "rea-package";
/// Newest package file version this build reads and writes.
const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PackageError {
    #[error("could not read or write the package file: {0}")]
    Io(String),
    #[error("the package file is not valid JSON: {0}")]
    Parse(String),
    #[error("the file is not a package")]
    NotAPackage,
    #[error("the package file is version {0}, newer than this build reads")]
    NewerVersion(u32),
    #[error("pick at least one condition for the package")]
    Empty,
    #[error("project condition {0} does not exist")]
    NoCondition(Id),
    #[error("condition {0} has a size that is not a finite number")]
    NotFinite(i64),
    #[error("condition number {0} is in the package twice")]
    DuplicateNumber(i64),
}

/// A package file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Package {
    pub format: String,
    pub version: u32,
    pub name: String,
    /// Takeoff conditions; ids and project ids are 0, numbers are kept.
    pub conditions: Vec<Condition>,
    /// The bid's conditions with the same numbers (their line grids), if any.
    #[serde(default)]
    pub bid_conditions: Vec<rea_bid::Condition>,
    /// Items, assemblies and payroll classes the bid conditions use. Its own conditions,
    /// markups and charges are empty.
    #[serde(default)]
    pub library: Option<Estimate>,
}

impl Package {
    pub fn from_json(text: &str) -> Result<Package, PackageError> {
        let p: Package =
            serde_json::from_str(text).map_err(|e| PackageError::Parse(e.to_string()))?;
        if p.format != FORMAT {
            return Err(PackageError::NotAPackage);
        }
        if p.version > VERSION {
            return Err(PackageError::NewerVersion(p.version));
        }
        let mut seen = BTreeSet::new();
        for c in &p.conditions {
            let sizes = [c.height, c.thickness, c.width, c.depth];
            let slope = c.slope.map_or([0.0, 0.0], |(a, b)| [a, b]);
            if !sizes.iter().chain(&slope).all(|v| v.is_finite()) {
                return Err(PackageError::NotFinite(c.number));
            }
            if !seen.insert(c.number) {
                return Err(PackageError::DuplicateNumber(c.number));
            }
        }
        Ok(p)
    }

    pub fn to_json(&self) -> Result<String, PackageError> {
        serde_json::to_string_pretty(self).map_err(|e| PackageError::Parse(e.to_string()))
    }

    pub fn load(path: &Path) -> Result<Package, PackageError> {
        let text = std::fs::read_to_string(path).map_err(|e| PackageError::Io(e.to_string()))?;
        Package::from_json(&text)
    }

    pub fn save(&self, path: &Path) -> Result<(), PackageError> {
        std::fs::write(path, self.to_json()?).map_err(|e| PackageError::Io(e.to_string()))
    }
}

/// Item codes the lines use, with mixture parts and chained items followed through.
fn items_used<'a>(est: &Estimate, lines: impl Iterator<Item = &'a rea_bid::Line>) -> Vec<String> {
    let mut todo: Vec<String> = lines.map(|l| l.item.clone()).collect();
    let mut seen = BTreeSet::new();
    while let Some(code) = todo.pop() {
        if !seen.insert(code.clone()) {
            continue;
        }
        if let Some(item) = est.item(&code) {
            let parts = item.mixture.iter().flat_map(|m| &m.parts);
            todo.extend(parts.chain(&item.chain).map(|c| c.item.clone()));
        }
    }
    seen.into_iter().collect()
}

/// Builds a package from the project conditions with ids `ids` and, when there is a bid,
/// its conditions with the same numbers and the library they use.
pub fn package_from(
    name: &str,
    conditions: &[Condition],
    ids: &[Id],
    est: Option<&Estimate>,
) -> Result<Package, PackageError> {
    if ids.is_empty() {
        return Err(PackageError::Empty);
    }
    let mut chosen = ids
        .iter()
        .map(|&id| {
            conditions
                .iter()
                .find(|c| c.id == id)
                .map(|c| Condition {
                    id: 0,
                    project_id: 0,
                    ..c.clone()
                })
                .ok_or(PackageError::NoCondition(id))
        })
        .collect::<Result<Vec<_>, _>>()?;
    chosen.sort_by_key(|c| c.number);
    let numbers: BTreeSet<i64> = chosen.iter().map(|c| c.number).collect();
    let (bid_conditions, library) = match est {
        None => (Vec::new(), None),
        Some(est) => {
            let bc: Vec<rea_bid::Condition> = est
                .conditions
                .iter()
                .filter(|c| numbers.contains(&c.number))
                .cloned()
                .collect();
            let codes = items_used(est, bc.iter().flat_map(|c| &c.lines));
            let items: Vec<rea_bid::Item> = est
                .items
                .iter()
                .filter(|i| codes.contains(&i.code))
                .cloned()
                .collect();
            let classes: BTreeSet<&str> = items
                .iter()
                .filter_map(|i| i.labor.as_ref())
                .flat_map(|l| &l.crew)
                .map(|m| m.class.as_str())
                .collect();
            // shortcut: an assembly goes along only when every item it uses is in the
            // package; offer to pick assemblies (and their items) when JC asks.
            let assemblies = est
                .assemblies
                .iter()
                .filter(|a| a.lines.iter().all(|l| codes.contains(&l.item)))
                .cloned()
                .collect();
            let lib = Estimate {
                name: name.into(),
                options: est.options.clone(),
                payroll: est
                    .payroll
                    .iter()
                    .filter(|p| classes.contains(p.name.as_str()))
                    .cloned()
                    .collect(),
                items,
                assemblies,
                ..Default::default()
            };
            (bc, Some(lib))
        }
    };
    Ok(Package {
        format: FORMAT.into(),
        version: VERSION,
        name: name.into(),
        conditions: chosen,
        bid_conditions,
        library,
    })
}

/// What inserting a package did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InsertReport {
    /// Takeoff conditions added or renumbered (`skipped` and `replaced` stay empty).
    pub conditions: CopyReport,
    pub bid_conditions: usize,
    pub library: MergeReport,
}

impl InsertReport {
    pub fn text(&self) -> String {
        let mut s = format!(
            "Package inserted: {} condition(s), {} bid condition(s). {}",
            self.conditions.added.len() + self.conditions.renumbered.len(),
            self.bid_conditions,
            self.library.text()
        );
        for (old, new, name) in &self.conditions.renumbered {
            s.push_str(&format!("\n#{old} {name}: number used, now #{new}"));
        }
        s
    }
}

/// Inserts `pkg` into a job: new ids from `first_id` up, a clashing number moves past the
/// highest number the job (takeoff or bid) uses, and the bid conditions follow their
/// takeoff condition's number. A job without a bid gets one named `name` when the package
/// carries bid conditions or a library.
pub fn insert_package(
    conditions: &mut Vec<Condition>,
    estimate: &mut Option<Estimate>,
    pkg: &Package,
    project_id: Id,
    first_id: Id,
    name: &str,
) -> InsertReport {
    let mut used: BTreeSet<i64> = conditions.iter().map(|c| c.number).collect();
    used.extend(
        estimate
            .iter()
            .flat_map(|e| &e.conditions)
            .map(|c| c.number),
    );
    let mut report = InsertReport::default();
    let mut map = HashMap::new();
    for (id, src) in (first_id..).zip(&pkg.conditions) {
        let number = if used.contains(&src.number) {
            let n = used.last().copied().unwrap_or(0).max(0) + 1;
            report
                .conditions
                .renumbered
                .push((src.number, n, src.name.clone()));
            n
        } else {
            report.conditions.added.push((src.number, src.name.clone()));
            src.number
        };
        used.insert(number);
        map.insert(src.number, number);
        conditions.push(Condition {
            id,
            project_id,
            number,
            ..src.clone()
        });
    }
    if pkg.bid_conditions.is_empty() && pkg.library.is_none() {
        return report;
    }
    let est = estimate.get_or_insert_with(|| Estimate {
        name: name.into(),
        options: pkg
            .library
            .as_ref()
            .map(|l| l.options.clone())
            .unwrap_or_default(),
        ..Default::default()
    });
    if let Some(lib) = &pkg.library {
        report.library = merge_library(est, lib);
    }
    for bc in &pkg.bid_conditions {
        // A bid condition whose takeoff condition is not in the package keeps a free
        // number of its own.
        let number = match map.get(&bc.number) {
            Some(&n) => n,
            None if used.contains(&bc.number) => used.last().copied().unwrap_or(0) + 1,
            None => bc.number,
        };
        used.insert(number);
        est.conditions.push(rea_bid::Condition {
            number,
            ..bc.clone()
        });
        report.bid_conditions += 1;
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bid_ui::tests::tiny;
    use rea_core::model::ConditionStyle;

    fn cond(id: Id, number: i64, name: &str) -> Condition {
        Condition {
            id,
            project_id: 1,
            number,
            name: name.into(),
            style: ConditionStyle::Linear,
            ctype: String::new(),
            layer: String::new(),
            color: [10, 20, 30],
            pattern: String::new(),
            height: 10.0,
            thickness: 0.0,
            width: 0.0,
            depth: 0.0,
            slope: None,
            count_shape: None,
            results: [None; 3],
        }
    }

    /// Source job: conditions 1 and 2, a bid whose condition 1 uses TRK (with a chained
    /// STUD) and an unused item.
    fn source() -> (Vec<Condition>, Estimate) {
        let mut est = tiny();
        let mut stud = est.items[0].clone();
        stud.code = "STUD".into();
        est.items[0].chain.push(rea_bid::Component {
            item: "STUD".into(),
            variant: None,
            qty: 1.0,
        });
        let mut unused = stud.clone();
        unused.code = "UNUSED".into();
        est.items.push(stud);
        est.items.push(unused);
        (vec![cond(5, 1, "Wall A"), cond(6, 2, "Wall B")], est)
    }

    #[test]
    fn save_takes_used_items_only_and_round_trips() {
        let (conds, est) = source();
        let p = package_from("Walls", &conds, &[5], Some(&est)).unwrap();
        assert_eq!(p.conditions.len(), 1);
        assert_eq!(p.conditions[0].id, 0);
        assert_eq!(p.bid_conditions.len(), 1);
        let lib = p.library.as_ref().unwrap();
        let codes: Vec<&str> = lib.items.iter().map(|i| i.code.as_str()).collect();
        assert_eq!(codes, ["TRK", "STUD"]);
        assert_eq!(lib.payroll.len(), 1);
        let back = Package::from_json(&p.to_json().unwrap()).unwrap();
        assert_eq!(back, p);
    }

    #[test]
    fn insert_renumbers_clashes_past_the_highest() {
        let (conds, est) = source();
        let p = package_from("Walls", &conds, &[5, 6], Some(&est)).unwrap();
        // Target job already uses 1 and 7 (7 only in its bid).
        let mut job = vec![cond(40, 1, "Existing")];
        let mut target = tiny();
        target.conditions[0].number = 7;
        let mut bid = Some(target);
        let r = insert_package(&mut job, &mut bid, &p, 99, 100, "Job");
        assert_eq!(r.conditions.renumbered, vec![(1, 8, "Wall A".to_string())]);
        assert_eq!(r.conditions.added, vec![(2, "Wall B".to_string())]);
        assert_eq!(job.len(), 3);
        assert_eq!((job[1].id, job[1].project_id, job[1].number), (100, 99, 8));
        assert_eq!((job[2].id, job[2].number), (101, 2));
        let bid = bid.unwrap();
        // The bid condition follows its takeoff condition to number 8.
        assert!(bid.conditions.iter().any(|c| c.number == 8));
        assert_eq!(r.bid_conditions, 1);
        // TRK was already there and is kept; STUD is new.
        assert_eq!(r.library.items_added, vec!["STUD".to_string()]);
        assert_eq!(r.library.items_kept, vec!["TRK".to_string()]);
        assert!(bid.price().is_ok());
        assert!(r.text().contains("now #8"));
    }

    #[test]
    fn insert_into_job_without_bid_starts_one() {
        let (conds, est) = source();
        let p = package_from("Walls", &conds, &[6, 5], Some(&est)).unwrap();
        let mut job = Vec::new();
        let mut bid = None;
        let r = insert_package(&mut job, &mut bid, &p, 1, 1, "New job");
        assert!(r.conditions.renumbered.is_empty());
        assert_eq!(job.iter().map(|c| c.number).collect::<Vec<_>>(), [1, 2]);
        let bid = bid.unwrap();
        assert_eq!(bid.name, "New job");
        assert_eq!(bid.items.len(), 2);
        assert!(bid.price().is_ok());
        // A package without a bid adds conditions only.
        let p = package_from("Takeoff only", &conds, &[5], None).unwrap();
        let mut bid = None;
        insert_package(&mut job, &mut bid, &p, 1, 10, "Job");
        assert!(bid.is_none());
        assert_eq!(job.last().unwrap().number, 3);
    }

    #[test]
    fn bad_input_is_an_error() {
        let (conds, est) = source();
        assert_eq!(
            package_from("x", &conds, &[], Some(&est)),
            Err(PackageError::Empty)
        );
        assert_eq!(
            package_from("x", &conds, &[77], None),
            Err(PackageError::NoCondition(77))
        );
        assert!(matches!(
            Package::from_json("not json"),
            Err(PackageError::Parse(_))
        ));
        let mut p = package_from("x", &conds, &[5], None).unwrap();
        p.format = "other".into();
        assert_eq!(
            Package::from_json(&p.to_json().unwrap()),
            Err(PackageError::NotAPackage)
        );
        p.format = FORMAT.into();
        p.version = VERSION + 1;
        assert_eq!(
            Package::from_json(&p.to_json().unwrap()),
            Err(PackageError::NewerVersion(VERSION + 1))
        );
        p.version = VERSION;
        p.conditions.push(p.conditions[0].clone());
        assert_eq!(
            Package::from_json(&p.to_json().unwrap()),
            Err(PackageError::DuplicateNumber(1))
        );
        p.conditions.pop();
        p.conditions[0].height = f64::INFINITY;
        // JSON writes infinity as null, which does not parse back as a number.
        assert!(Package::from_json(&p.to_json().unwrap()).is_err());
        assert!(Package::load(Path::new("/nonexistent/x.reapkg")).is_err());
    }
}
