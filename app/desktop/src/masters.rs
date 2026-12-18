//! Masters: a company-wide library of conditions (style, color, heights, results, condition
//! numbers) and, when present, the bid library (items, assemblies, payroll classes and
//! markups), kept in one `.reamaster` JSON file and reused across jobs.
//!
//! Pure merge logic, no UI: import selected master conditions into a project, export
//! selected project conditions to the master, and start a new project from the master.
//! Duplicates match by condition number and are skipped, renumbered or replaced, with a
//! report of each.

use std::path::Path;

use rea_bid::Estimate;
use rea_core::model::{Condition, Id};
use serde::{Deserialize, Serialize};

use crate::bid_edit::{merge_library, MergeReport};

/// File extension of a master library.
pub const MASTER_EXTENSION: &str = "reamaster";
/// Format tag written in every master file.
const FORMAT: &str = "rea-master";
/// Newest master file version this build reads and writes.
const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum MasterError {
    #[error("could not read or write the master file: {0}")]
    Io(String),
    #[error("the master file is not valid JSON: {0}")]
    Parse(String),
    #[error("the file is not a master library")]
    NotAMaster,
    #[error("the master file is version {0}, newer than this build reads")]
    NewerVersion(u32),
    #[error("master condition {0} does not exist")]
    NoMasterCondition(usize),
    #[error("project condition {0} does not exist")]
    NoProjectCondition(Id),
    #[error("condition {0} has a size that is not a finite number")]
    NotFinite(i64),
}

/// A master library file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Master {
    pub format: String,
    pub version: u32,
    pub name: String,
    /// Conditions as saved; ids and project ids are not used, numbers are kept.
    #[serde(default)]
    pub conditions: Vec<Condition>,
    /// Bid library: items, assemblies, payroll classes, options and markups. Its own
    /// conditions, alternates and change orders are always empty.
    #[serde(default)]
    pub library: Option<Estimate>,
}

impl Master {
    pub fn new(name: &str) -> Master {
        Master {
            format: FORMAT.into(),
            version: VERSION,
            name: name.into(),
            conditions: Vec::new(),
            library: None,
        }
    }

    pub fn from_json(text: &str) -> Result<Master, MasterError> {
        let m: Master =
            serde_json::from_str(text).map_err(|e| MasterError::Parse(e.to_string()))?;
        if m.format != FORMAT {
            return Err(MasterError::NotAMaster);
        }
        if m.version > VERSION {
            return Err(MasterError::NewerVersion(m.version));
        }
        for c in &m.conditions {
            let sizes = [c.height, c.thickness, c.width, c.depth];
            let slope = c.slope.map_or([0.0, 0.0], |(a, b)| [a, b]);
            if !sizes.iter().chain(&slope).all(|v| v.is_finite()) {
                return Err(MasterError::NotFinite(c.number));
            }
        }
        Ok(m)
    }

    pub fn to_json(&self) -> Result<String, MasterError> {
        serde_json::to_string_pretty(self).map_err(|e| MasterError::Parse(e.to_string()))
    }

    pub fn load(path: &Path) -> Result<Master, MasterError> {
        let text = std::fs::read_to_string(path).map_err(|e| MasterError::Io(e.to_string()))?;
        Master::from_json(&text)
    }

    pub fn save(&self, path: &Path) -> Result<(), MasterError> {
        std::fs::write(path, self.to_json()?).map_err(|e| MasterError::Io(e.to_string()))
    }
}

/// What to do with a condition whose number is already used where it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Duplicates {
    /// Leave the existing condition and do not copy this one.
    #[default]
    Skip,
    /// Copy it under the next free number.
    Renumber,
    /// Overwrite the existing condition's settings, keeping its id (so its takeoff stays
    /// linked). Only when both have the same style; otherwise it is skipped.
    Replace,
}

/// What a condition copy did, by condition number and name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CopyReport {
    pub added: Vec<(i64, String)>,
    /// Old number, new number, name.
    pub renumbered: Vec<(i64, i64, String)>,
    pub replaced: Vec<(i64, String)>,
    pub skipped: Vec<(i64, String)>,
    /// Replace asked, but the styles differ.
    pub style_conflicts: Vec<(i64, String)>,
}

impl CopyReport {
    pub fn changed(&self) -> bool {
        !(self.added.is_empty() && self.renumbered.is_empty() && self.replaced.is_empty())
    }

    /// One status line, then one line per renumbered, skipped or conflicting condition.
    pub fn text(&self) -> String {
        let mut s = format!(
            "{} added, {} renumbered, {} replaced, {} skipped as duplicates, {} not replaced (style differs).",
            self.added.len(),
            self.renumbered.len(),
            self.replaced.len(),
            self.skipped.len(),
            self.style_conflicts.len()
        );
        for (old, new, name) in &self.renumbered {
            s.push_str(&format!("\n#{old} {name}: now #{new}"));
        }
        for (n, name) in &self.skipped {
            s.push_str(&format!("\n#{n} {name}: number already used, skipped"));
        }
        for (n, name) in &self.style_conflicts {
            s.push_str(&format!("\n#{n} {name}: style differs, not replaced"));
        }
        s
    }
}

/// Copies `chosen` into `into`, matching duplicates by number. New entries take ids from
/// `next_id` and the given project id.
fn copy_conditions<'a>(
    into: &mut Vec<Condition>,
    chosen: impl IntoIterator<Item = &'a Condition>,
    dup: Duplicates,
    project_id: Id,
    mut next_id: impl FnMut() -> Id,
) -> CopyReport {
    let mut r = CopyReport::default();
    for src in chosen {
        let entry = (src.number, src.name.clone());
        let existing = into.iter().position(|c| c.number == src.number);
        match (existing, dup) {
            (None, _) => {
                into.push(Condition {
                    id: next_id(),
                    project_id,
                    ..src.clone()
                });
                r.added.push(entry);
            }
            (Some(_), Duplicates::Skip) => r.skipped.push(entry),
            (Some(_), Duplicates::Renumber) => {
                let number = into.iter().map(|c| c.number).max().unwrap_or(0) + 1;
                into.push(Condition {
                    id: next_id(),
                    project_id,
                    number,
                    ..src.clone()
                });
                r.renumbered.push((src.number, number, src.name.clone()));
            }
            (Some(i), Duplicates::Replace) => {
                let t = &mut into[i];
                if t.style == src.style {
                    *t = Condition {
                        id: t.id,
                        project_id: t.project_id,
                        ..src.clone()
                    };
                    r.replaced.push(entry);
                } else {
                    r.style_conflicts.push(entry);
                }
            }
        }
    }
    r
}

/// Imports the master conditions at `selected` (indexes into `master.conditions`) into the
/// project's conditions, with new ids from `first_id` up and the condition numbers kept.
pub fn import_conditions(
    project: &mut Vec<Condition>,
    project_id: Id,
    first_id: Id,
    master: &Master,
    selected: &[usize],
    dup: Duplicates,
) -> Result<CopyReport, MasterError> {
    let chosen = selected
        .iter()
        .map(|&i| {
            master
                .conditions
                .get(i)
                .ok_or(MasterError::NoMasterCondition(i))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut id = first_id;
    Ok(copy_conditions(project, chosen, dup, project_id, || {
        id += 1;
        id - 1
    }))
}

/// Saves the project conditions with ids `ids` into the master. Master entries carry id 0
/// and project id 0; the number is what identifies them.
pub fn export_conditions(
    master: &mut Master,
    project: &[Condition],
    ids: &[Id],
    dup: Duplicates,
) -> Result<CopyReport, MasterError> {
    let chosen = ids
        .iter()
        .map(|&id| {
            project
                .iter()
                .find(|c| c.id == id)
                .ok_or(MasterError::NoProjectCondition(id))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let r = copy_conditions(&mut master.conditions, chosen, dup, 0, || 0);
    for c in &mut master.conditions {
        (c.id, c.project_id) = (0, 0);
    }
    master.conditions.sort_by_key(|c| c.number);
    Ok(r)
}

/// What a bid library copy did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LibraryReport {
    pub merge: MergeReport,
    pub sections_added: Vec<String>,
    pub additional_added: usize,
}

impl LibraryReport {
    pub fn text(&self) -> String {
        format!(
            "{}; {} section markup(s) and {} additional markup row(s) added",
            self.merge.text(),
            self.sections_added.len(),
            self.additional_added
        )
    }
}

/// The library part of an estimate: everything but its job's conditions, alternates and
/// change orders.
fn library_of(est: &Estimate) -> Estimate {
    Estimate {
        conditions: Vec::new(),
        alternates: Vec::new(),
        change_orders: Vec::new(),
        ..est.clone()
    }
}

/// Merges the bid library of `source` into `target`: items, assemblies and payroll through
/// `merge_library` (existing ones kept), section markups whose section is missing, and the
/// additional markup rows only when `target` has none (a partial merge of those rows would
/// break their row references).
fn merge_with_markups(target: &mut Estimate, source: &Estimate) -> LibraryReport {
    let merge = merge_library(target, source);
    let mut sections_added = Vec::new();
    for s in &source.sections {
        if !target.sections.iter().any(|t| t.section == s.section) {
            target.sections.push(s.clone());
            sections_added.push(s.section.clone());
        }
    }
    let additional_added = if target.additional.is_empty() {
        target.additional = source.additional.clone();
        source.additional.len()
    } else {
        0
    };
    LibraryReport {
        merge,
        sections_added,
        additional_added,
    }
}

/// Brings the master's bid library into the project's estimate, starting one named
/// `name` when the project has none. `None` when the master has no bid library.
pub fn import_library(
    target: &mut Option<Estimate>,
    master: &Master,
    name: &str,
) -> Option<LibraryReport> {
    let lib = master.library.as_ref()?;
    let est = target.get_or_insert_with(|| Estimate {
        name: name.into(),
        options: lib.options.clone(),
        ..Default::default()
    });
    Some(merge_with_markups(est, lib))
}

/// Saves the estimate's bid library into the master; existing master entries are kept.
pub fn export_library(master: &mut Master, est: &Estimate) -> LibraryReport {
    match &mut master.library {
        Some(lib) => merge_with_markups(lib, est),
        None => {
            let lib = Estimate {
                name: master.name.clone(),
                ..library_of(est)
            };
            let r = LibraryReport {
                merge: MergeReport {
                    items_added: lib.items.iter().map(|i| i.code.clone()).collect(),
                    assemblies_added: lib.assemblies.iter().map(|a| a.name.clone()).collect(),
                    payroll_added: lib.payroll.iter().map(|p| p.name.clone()).collect(),
                    ..Default::default()
                },
                sections_added: lib.sections.iter().map(|s| s.section.clone()).collect(),
                additional_added: lib.additional.len(),
            };
            master.library = Some(lib);
            r
        }
    }
}

/// A new project's starting conditions and estimate: every master condition with its
/// number, new ids from `first_id` up, and a copy of the master's bid library.
pub fn new_project_from_master(
    master: &Master,
    project_id: Id,
    first_id: Id,
    name: &str,
) -> (Vec<Condition>, Option<Estimate>) {
    let mut conditions = Vec::new();
    let all: Vec<usize> = (0..master.conditions.len()).collect();
    // Indexes are in range by construction, so this cannot fail.
    let _ = import_conditions(
        &mut conditions,
        project_id,
        first_id,
        master,
        &all,
        Duplicates::Renumber,
    );
    let est = master.library.as_ref().map(|lib| Estimate {
        name: name.into(),
        ..library_of(lib)
    });
    (conditions, est)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rea_bid::Assembly;
    use rea_core::model::ConditionStyle;

    fn cond(id: Id, number: i64, name: &str, style: ConditionStyle) -> Condition {
        Condition {
            id,
            project_id: 7,
            number,
            name: name.into(),
            style,
            ctype: "Walls".into(),
            layer: String::new(),
            color: [10, 20, 30],
            pattern: String::new(),
            height: 120.0,
            thickness: 0.0,
            width: 0.0,
            depth: 0.0,
            slope: None,
            count_shape: None,
            results: [None; 3],
        }
    }

    fn master() -> Master {
        let mut m = Master::new("Company");
        m.conditions = vec![
            cond(0, 1, "Wall A", ConditionStyle::Linear),
            cond(0, 2, "Ceiling", ConditionStyle::Area),
            cond(0, 5, "Door", ConditionStyle::Count),
        ];
        m
    }

    #[test]
    fn import_keeps_numbers_and_gives_new_ids() {
        let mut project = vec![cond(3, 9, "Existing", ConditionStyle::Linear)];
        let r =
            import_conditions(&mut project, 7, 100, &master(), &[0, 2], Duplicates::Skip).unwrap();
        assert_eq!(r.added, vec![(1, "Wall A".into()), (5, "Door".into())]);
        assert_eq!(project.len(), 3);
        assert_eq!((project[1].id, project[1].number), (100, 1));
        assert_eq!((project[2].id, project[2].number), (101, 5));
        assert!(project.iter().all(|c| c.project_id == 7));
        assert_eq!(project[1].height, 120.0);
    }

    #[test]
    fn duplicates_skip_renumber_replace() {
        let base = vec![
            cond(3, 1, "Old wall", ConditionStyle::Linear),
            cond(4, 2, "Old ceiling", ConditionStyle::Linear),
        ];

        let mut p = base.clone();
        let r = import_conditions(&mut p, 7, 10, &master(), &[0, 1], Duplicates::Skip).unwrap();
        assert_eq!(r.skipped.len(), 2);
        assert!(!r.changed());
        assert_eq!(p, base);

        let mut p = base.clone();
        let r = import_conditions(&mut p, 7, 10, &master(), &[0, 1], Duplicates::Renumber).unwrap();
        assert_eq!(
            r.renumbered,
            vec![(1, 3, "Wall A".into()), (2, 4, "Ceiling".into())]
        );
        assert_eq!(p.iter().map(|c| c.number).collect::<Vec<_>>(), [1, 2, 3, 4]);
        assert!(r.text().contains("#1 Wall A: now #3"));

        let mut p = base.clone();
        let r = import_conditions(&mut p, 7, 10, &master(), &[0, 1], Duplicates::Replace).unwrap();
        // Same style: settings replaced, id kept so takeoff stays linked.
        assert_eq!(r.replaced, vec![(1, "Wall A".into())]);
        assert_eq!((p[0].id, p[0].name.as_str()), (3, "Wall A"));
        // Area onto a linear condition is refused.
        assert_eq!(r.style_conflicts, vec![(2, "Ceiling".into())]);
        assert_eq!(p[1].name, "Old ceiling");
    }

    #[test]
    fn export_adds_to_master_sorted_by_number() {
        let mut m = master();
        let project = vec![
            cond(3, 4, "New wall", ConditionStyle::Linear),
            cond(4, 1, "Wall A changed", ConditionStyle::Linear),
        ];
        let r = export_conditions(&mut m, &project, &[3, 4], Duplicates::Replace).unwrap();
        assert_eq!(r.added, vec![(4, "New wall".into())]);
        assert_eq!(r.replaced, vec![(1, "Wall A changed".into())]);
        let nums: Vec<i64> = m.conditions.iter().map(|c| c.number).collect();
        assert_eq!(nums, [1, 2, 4, 5]);
        assert!(m.conditions.iter().all(|c| c.id == 0 && c.project_id == 0));
    }

    fn bid_with(item: &str, assembly: &str) -> Estimate {
        let mut e = Estimate {
            name: "Job".into(),
            ..Default::default()
        };
        e.items.push(rea_bid::Item {
            code: item.into(),
            description: String::new(),
            uom: rea_bid::Uom::LF,
            section: "09".into(),
            labor_code: String::new(),
            waste_pct: 0.0,
            material: None,
            labor: None,
            oc_factors: None,
            default_height: None,
            variants: Vec::new(),
            mixture: None,
            chain: Vec::new(),
        });
        e.assemblies.push(Assembly {
            name: assembly.into(),
            lines: Vec::new(),
        });
        e.conditions.push(rea_bid::Condition {
            number: 1,
            name: "Job condition".into(),
            quantities: [0.0; 3],
            uoms: [None; 3],
            height: 0.0,
            lines: Vec::new(),
        });
        e
    }

    #[test]
    fn library_round_trip_keeps_job_conditions_out() {
        let mut m = Master::new("Company");
        let r = export_library(&mut m, &bid_with("STUD", "Wall"));
        assert_eq!(r.merge.items_added, vec!["STUD".to_string()]);
        let lib = m.library.as_ref().unwrap();
        assert!(lib.conditions.is_empty());
        assert_eq!(lib.name, "Company");

        // Second export merges and keeps what the master has.
        let r = export_library(&mut m, &bid_with("STUD", "Ceiling"));
        assert_eq!(r.merge.items_kept, vec!["STUD".to_string()]);
        assert_eq!(r.merge.assemblies_added, vec!["Ceiling".to_string()]);

        // Into a project without an estimate: a new one starts from the library.
        let mut target = None;
        let r = import_library(&mut target, &m, "Job 2").unwrap();
        let est = target.unwrap();
        assert_eq!(est.name, "Job 2");
        assert_eq!(est.assemblies.len(), 2);
        assert_eq!(r.merge.items_added.len(), 1);
        assert!(import_library(&mut None, &Master::new("Empty"), "x").is_none());
    }

    #[test]
    fn markups_merge_by_section_and_whole_additional_list() {
        use rea_bid::markup::{AdditionalMarkup, AdditionalMethod, ApplyTo};
        use rea_bid::SectionMarkup;
        let mut src = Estimate::default();
        let sec = |name: &str| SectionMarkup {
            section: name.into(),
            ..Default::default()
        };
        src.sections = vec![sec("Drywall"), sec("Paint")];
        src.additional = vec![AdditionalMarkup {
            description: "Bond".into(),
            method: AdditionalMethod::Amount(100.0),
            apply_to: ApplyTo::SellingSubtotal,
        }];
        let mut target = Estimate {
            sections: vec![sec("Drywall")],
            ..Default::default()
        };
        let r = merge_with_markups(&mut target, &src);
        assert_eq!(r.sections_added, vec!["Paint".to_string()]);
        assert_eq!(r.additional_added, 1);
        let again = merge_with_markups(&mut target, &src);
        assert_eq!(again.additional_added, 0);
        assert_eq!(target.additional.len(), 1);
    }

    #[test]
    fn new_project_from_master_takes_everything() {
        let mut m = master();
        export_library(&mut m, &bid_with("STUD", "Wall"));
        let (conds, est) = new_project_from_master(&m, 2, 50, "Fresh");
        assert_eq!(conds.len(), 3);
        assert_eq!(
            conds.iter().map(|c| (c.id, c.number)).collect::<Vec<_>>(),
            [(50, 1), (51, 2), (52, 5)]
        );
        let est = est.unwrap();
        assert_eq!(est.name, "Fresh");
        assert_eq!(est.items.len(), 1);
        assert!(est.conditions.is_empty());
    }

    #[test]
    fn file_round_trip() {
        let mut m = master();
        export_library(&mut m, &bid_with("STUD", "Wall"));
        let path = std::env::temp_dir().join("opentakeoff_master_round_trip.reamaster");
        m.save(&path).unwrap();
        let back = Master::load(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(back, m);
    }

    #[test]
    fn bad_input_is_an_error() {
        assert!(matches!(
            Master::from_json("not json"),
            Err(MasterError::Parse(_))
        ));
        assert_eq!(
            Master::from_json(r#"{"format":"other","version":1,"name":"x"}"#),
            Err(MasterError::NotAMaster)
        );
        assert_eq!(
            Master::from_json(r#"{"format":"rea-master","version":99,"name":"x"}"#),
            Err(MasterError::NewerVersion(99))
        );
        let ok = Master::from_json(r#"{"format":"rea-master","version":1,"name":"x"}"#).unwrap();
        assert!(ok.conditions.is_empty() && ok.library.is_none());
        assert!(matches!(
            Master::load(Path::new("/no/such/file.reamaster")),
            Err(MasterError::Io(_))
        ));
        let mut p = Vec::new();
        assert_eq!(
            import_conditions(&mut p, 1, 1, &master(), &[7], Duplicates::Skip),
            Err(MasterError::NoMasterCondition(7))
        );
        let mut m = master();
        assert_eq!(
            export_conditions(&mut m, &[], &[42], Duplicates::Skip),
            Err(MasterError::NoProjectCondition(42))
        );
    }
}
