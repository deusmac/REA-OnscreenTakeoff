//! Summary export to Excel (OST-16-007: export a tab report to Excel, OST-12-001: one row
//! per Condition with the results chosen in its properties). The rows come straight from
//! the Summary panel; `rea-export` writes the workbook.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rea_export::{write_book, Book, Cell, Sheet};

use crate::quantities::SummaryRow;

/// Display decimals of the quantity cells, the same as the Summary panel (`qty_text`).
/// Only the cell format: the stored number keeps full precision.
const DECIMALS: u8 = 2;

/// The Summary sheet: title lines, a header, then one row per Condition in panel order
/// with Qty 1 to 3 and the unit of each (OST-12-001, OST-16-007). Units sit in their own
/// column because each Condition picks its own results, so a column mixes LF, SF and EA.
/// An unused result leaves both cells empty.
pub fn summary_book(project: &str, exported_on: &str, rows: &[SummaryRow]) -> Book {
    let mut headers = vec!["Condition No.".to_string(), "Condition".to_string()];
    for i in 1..=3 {
        headers.push(format!("Qty {i}"));
        headers.push(format!("Unit {i}"));
    }
    let rows = rows
        .iter()
        .map(|r| {
            let mut cells = vec![Cell::text(r.number.to_string()), Cell::text(&r.name)];
            for q in r.qty {
                match q {
                    Some((v, unit)) => {
                        cells.push(Cell::num(v, DECIMALS));
                        cells.push(Cell::text(unit));
                    }
                    None => cells.extend([Cell::Empty, Cell::Empty]),
                }
            }
            cells
        })
        .collect();
    Book {
        sheets: vec![Sheet {
            name: "Summary".into(),
            title: vec![
                format!("Project: {project}"),
                format!("Exported: {exported_on}"),
            ],
            headers,
            rows,
        }],
    }
}

/// Writes the Summary sheet to `path`.
pub fn export_summary(path: &Path, project: &str, rows: &[SummaryRow]) -> Result<(), String> {
    let book = summary_book(project, &today(), rows);
    write_book(path, &book).map_err(|e| format!("Could not export {}: {e}", path.display()))
}

/// Suggested file name: the project name with characters Windows refuses replaced.
pub fn file_name(project: &str) -> String {
    let clean: String = project
        .chars()
        .map(|c| {
            if c.is_control() || "\\/:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        "Summary.xlsx".into()
    } else {
        format!("{clean} Summary.xlsx")
    }
}

/// Today's date for the title line.
// shortcut: UTC date, since the workspace has no time zone crate; switch to the local date
// if a date crate is ever added.
pub(crate) fn today() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format!("{} UTC", civil_date(secs.div_euclid(86_400) as i64))
}

/// `YYYY-MM-DD` for a count of days since 1970-01-01 (proleptic Gregorian calendar).
fn civil_date(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(number: i64, name: &str, qty: [Option<(f64, &'static str)>; 3]) -> SummaryRow {
        SummaryRow {
            id: number,
            number,
            name: name.into(),
            color: [0, 0, 0],
            qty,
        }
    }

    // OST-12-001, OST-16-007: one row per Condition with each result and its own unit.
    #[test]
    fn book_has_one_row_per_condition_with_units() {
        let rows = [
            row(
                1,
                "Wall 362S",
                [
                    Some((16.123456, "LF")),
                    Some((128.0, "SF")),
                    Some((2.0, "EA")),
                ],
            ),
            row(2, "Ceiling", [Some((64.0, "SF")), None, None]),
        ];
        let book = summary_book("Test Job", "2026-12-17", &rows);
        assert_eq!(book.sheets.len(), 1);
        let s = &book.sheets[0];
        assert_eq!(s.name, "Summary");
        assert_eq!(s.title, ["Project: Test Job", "Exported: 2026-12-17"]);
        assert_eq!(
            s.headers,
            [
                "Condition No.",
                "Condition",
                "Qty 1",
                "Unit 1",
                "Qty 2",
                "Unit 2",
                "Qty 3",
                "Unit 3"
            ]
        );
        assert_eq!(s.rows.len(), 2);
        assert_eq!(
            s.rows[0],
            [
                Cell::text("1"),
                Cell::text("Wall 362S"),
                Cell::num(16.123456, 2),
                Cell::text("LF"),
                Cell::num(128.0, 2),
                Cell::text("SF"),
                Cell::num(2.0, 2),
                Cell::text("EA"),
            ]
        );
        assert_eq!(s.rows[1][2], Cell::num(64.0, 2));
        assert_eq!(
            s.rows[1][4..],
            [Cell::Empty, Cell::Empty, Cell::Empty, Cell::Empty]
        );
        // Every row is as wide as the header.
        assert!(s.rows.iter().all(|r| r.len() == s.headers.len()));
    }

    #[test]
    fn empty_project_still_has_a_header() {
        let book = summary_book("Empty", "2026-12-17", &[]);
        assert!(book.sheets[0].rows.is_empty());
        assert_eq!(book.sheets[0].headers.len(), 8);
    }

    #[test]
    fn export_writes_the_file() {
        let dir = std::env::temp_dir().join(format!("opentakeoff_excel_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.xlsx");
        let rows = [row(1, "Wall", [Some((1.5, "LF")), None, None])];
        export_summary(&path, "Job", &rows).unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > 0);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(export_summary(Path::new("/no/such/dir/s.xlsx"), "Job", &rows).is_err());
    }

    #[test]
    fn file_name_replaces_bad_characters() {
        assert_eq!(file_name("Sweat 440"), "Sweat 440 Summary.xlsx");
        assert_eq!(file_name("A/B: C?"), "A_B_ C_ Summary.xlsx");
        assert_eq!(file_name("  "), "Summary.xlsx");
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil_date(0), "1970-01-01");
        assert_eq!(civil_date(-1), "1969-12-31");
        assert_eq!(civil_date(11_016), "2000-02-29");
        assert_eq!(civil_date(20_804), "2026-12-17");
    }
}
