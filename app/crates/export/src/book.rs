//! Multi-sheet report workbook (bid reports, QB-12-001 to QB-12-029: "every tab exports
//! to Excel"). Callers build plain sheets; this module only writes them.

use std::path::Path;

use rust_xlsxwriter::{Format, Workbook, XlsxError};

use crate::{temp_path, ExportError};

/// One cell. Money and numbers stay full precision; the decimals only set the format.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Empty,
    Text(String),
    Bold(String),
    Number { value: f64, decimals: u8 },
    Money(f64),
    Percent(f64),
}

impl Cell {
    pub fn text(s: impl Into<String>) -> Cell {
        Cell::Text(s.into())
    }
    pub fn num(value: f64, decimals: u8) -> Cell {
        Cell::Number { value, decimals }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sheet {
    /// Sheet tab name (31 chars max in Excel; longer names are cut).
    pub name: String,
    /// Lines above the header, written bold.
    pub title: Vec<String>,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Book {
    pub sheets: Vec<Sheet>,
}

/// Writes the book to `path` through a temp file, like `write_summary`.
pub fn write_book(path: &Path, book: &Book) -> Result<(), ExportError> {
    let mut wb = build(book)?;
    let tmp = temp_path(path);
    let result = wb
        .save(&tmp)
        .map_err(ExportError::from)
        .and_then(|()| std::fs::rename(&tmp, path).map_err(ExportError::from));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn sheet_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if "[]:*?/\\".contains(c) { ' ' } else { c })
        .collect();
    let cut: String = clean.chars().take(31).collect();
    if cut.trim().is_empty() {
        "Sheet".into()
    } else {
        cut
    }
}

fn build(book: &Book) -> Result<Workbook, XlsxError> {
    let mut wb = Workbook::new();
    let bold = Format::new().set_bold();
    let money = Format::new().set_num_format("#,##0.00");
    let pct = Format::new().set_num_format("0.00%");
    for s in &book.sheets {
        let ws = wb.add_worksheet();
        ws.set_name(sheet_name(&s.name))?;
        let mut r: u32 = 0;
        for line in &s.title {
            ws.write_string_with_format(r, 0, line, &bold)?;
            r += 1;
        }
        if !s.title.is_empty() {
            r += 1;
        }
        if !s.headers.is_empty() {
            for (i, h) in s.headers.iter().enumerate() {
                ws.write_string_with_format(r, i as u16, h, &bold)?;
            }
            ws.set_freeze_panes(r + 1, 0)?;
            r += 1;
        }
        for row in &s.rows {
            for (i, cell) in row.iter().enumerate() {
                let c = i as u16;
                match cell {
                    Cell::Empty => {}
                    Cell::Text(t) => {
                        ws.write_string(r, c, t)?;
                    }
                    Cell::Bold(t) => {
                        ws.write_string_with_format(r, c, t, &bold)?;
                    }
                    Cell::Number { value, decimals } => {
                        let f = Format::new().set_num_format(crate::num_format(*decimals));
                        ws.write_number_with_format(r, c, *value, &f)?;
                    }
                    Cell::Money(v) => {
                        ws.write_number_with_format(r, c, *v, &money)?;
                    }
                    Cell::Percent(v) => {
                        ws.write_number_with_format(r, c, *v, &pct)?;
                    }
                }
            }
            r += 1;
        }
        ws.autofit();
    }
    if book.sheets.is_empty() {
        wb.add_worksheet();
    }
    Ok(wb)
}

#[cfg(test)]
mod tests {
    use super::*;
    use calamine::{open_workbook, Data, Reader, Xlsx};

    #[test]
    fn writes_sheets_titles_and_numbers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("b.xlsx");
        let book = Book {
            sheets: vec![
                Sheet {
                    name: "Bid Summary".into(),
                    title: vec!["Job: Test".into()],
                    headers: vec!["Item".into(), "Total".into()],
                    rows: vec![
                        vec![Cell::text("Studs"), Cell::Money(1234.5678)],
                        vec![Cell::Bold("Total".into()), Cell::Percent(0.125)],
                    ],
                },
                Sheet {
                    name: "a/b:c*very long sheet name over thirty one".into(),
                    rows: vec![vec![Cell::Empty, Cell::num(2.5, 1)]],
                    ..Default::default()
                },
            ],
        };
        write_book(&path, &book).unwrap();
        let mut wb: Xlsx<_> = open_workbook(&path).unwrap();
        let names = wb.sheet_names();
        assert_eq!(names[0], "Bid Summary");
        assert_eq!(names[1].chars().count(), 31);
        let rows: Vec<Vec<Data>> = wb
            .worksheet_range("Bid Summary")
            .unwrap()
            .rows()
            .map(|r| r.to_vec())
            .collect();
        assert_eq!(rows[0][0], Data::String("Job: Test".into()));
        assert_eq!(rows[2][1], Data::String("Total".into()));
        assert_eq!(rows[3][1], Data::Float(1234.5678));
    }

    #[test]
    fn bad_path_is_an_error() {
        let book = Book::default();
        assert!(write_book(Path::new("/no/such/dir/x.xlsx"), &book).is_err());
    }
}
