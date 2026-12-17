//! Print to a printer: the PDF the Print dialog builds is written to a temp file and handed
//! to the Windows shell "print" verb (default printer) or "printto" verb (a printer picked
//! from the installed ones), which prints it through the registered PDF program. Copies
//! repeat the job. Off Windows the PDF is kept and the user prints it from a viewer.
// shortcut: copies re-run the shell verb with a pause between jobs, and the PDF program
// decides paper and scaling. Upgrade with a native print dialog once a Windows API crate is
// in the workspace.

use std::path::{Path, PathBuf};

/// A temp path for one print job's PDF. Kept after printing: the shell verb opens the file
/// after this returns, so it cannot be deleted right away; the OS clears the temp folder.
pub fn temp_pdf_path(project: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let safe: String = project
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(40)
        .collect();
    std::env::temp_dir().join(format!("rea-print-{safe}-{stamp}.pdf"))
}

/// Most copies one Print can send.
pub const MAX_COPIES: u32 = 99;

/// Copies clamped to 1 to `MAX_COPIES`.
pub fn clamp_copies(n: u32) -> u32 {
    n.clamp(1, MAX_COPIES)
}

/// `s` as a PowerShell single-quoted string: only a quote needs escaping (doubled), so
/// spaces, `$` and backticks are taken literally.
pub fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The PowerShell script that prints `pdf` `copies` times, to `printer` or, when that is
/// `None`, to the default printer. The printer name reaches the PDF program as one argument
/// in double quotes; a double quote cannot appear inside it, so any is dropped.
pub fn print_script(pdf: &Path, printer: Option<&str>, copies: u32) -> String {
    let file = ps_quote(&pdf.to_string_lossy());
    let one = match printer {
        None => format!("Start-Process -FilePath {file} -Verb Print"),
        Some(name) => {
            let arg = format!("\"{}\"", name.replace('"', ""));
            format!(
                "Start-Process -FilePath {file} -Verb PrintTo -ArgumentList {}",
                ps_quote(&arg)
            )
        }
    };
    let jobs = vec![one; clamp_copies(copies) as usize];
    // A pause between jobs so the PDF program takes them one at a time.
    jobs.join("; Start-Sleep -Seconds 2; ")
}

fn powershell(script: String) -> (String, Vec<String>) {
    (
        "powershell".into(),
        vec![
            "-NoProfile".into(),
            "-NonInteractive".into(),
            "-WindowStyle".into(),
            "Hidden".into(),
            "-Command".into(),
            script,
        ],
    )
}

/// The program and arguments that print `pdf` (see `print_script`).
// Only `send` on Windows calls it; tests check it everywhere.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn print_command(pdf: &Path, printer: Option<&str>, copies: u32) -> (String, Vec<String>) {
    powershell(print_script(pdf, printer, copies))
}

/// The program and arguments that list installed printers, one name per line.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn list_printers_command() -> (String, Vec<String>) {
    powershell("Get-Printer | Select-Object -ExpandProperty Name".into())
}

/// Printer names from `list_printers_command` output: one per line, blanks and repeats
/// dropped, order kept.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn parse_printer_list(out: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for line in out.lines() {
        let name = line.trim_start_matches('\u{feff}').trim();
        if !name.is_empty() && !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    names
}

/// Runs a PowerShell command with no console window flashing up.
#[cfg(windows)]
fn run(program: String, args: Vec<String>) -> std::io::Result<std::process::Output> {
    use std::os::windows::process::CommandExt;
    /// Process creation flag: no console window flashes up.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
}

/// Installed printer names. Windows only; elsewhere an error.
#[cfg(windows)]
pub fn list_printers() -> Result<Vec<String>, String> {
    let (program, args) = list_printers_command();
    let out = run(program, args).map_err(|e| format!("Could not list printers: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(format!("Could not list printers ({}).", why.trim()));
    }
    Ok(parse_printer_list(&String::from_utf8_lossy(&out.stdout)))
}

/// Installed printer names. Windows only; elsewhere an error.
#[cfg(not(windows))]
pub fn list_printers() -> Result<Vec<String>, String> {
    Err("Printer list needs Windows.".into())
}

/// Sends `pdf` to `printer` (`None` for the default printer), `copies` times. Windows only;
/// elsewhere an error that says where the PDF is, so it can be printed from a viewer.
#[cfg(windows)]
pub fn send(pdf: &Path, printer: Option<&str>, copies: u32) -> Result<String, String> {
    let (program, args) = print_command(pdf, printer, copies);
    let out = run(program, args).map_err(|e| {
        format!(
            "Could not start printing: {e}. The PDF is at {}.",
            pdf.display()
        )
    })?;
    if out.status.success() {
        let to = printer.map_or("the default printer".to_string(), |p| p.to_string());
        let n = clamp_copies(copies);
        Ok(if n == 1 {
            format!("Sent to {to}.")
        } else {
            format!("Sent {n} copies to {to}.")
        })
    } else {
        let why = String::from_utf8_lossy(&out.stderr);
        Err(format!(
            "Printing failed ({}). Is a PDF program installed? The PDF is at {}.",
            why.trim(),
            pdf.display()
        ))
    }
}

/// Sends `pdf` to a printer. Windows only; elsewhere an error that says where the PDF is,
/// so it can be printed from a viewer.
#[cfg(not(windows))]
pub fn send(pdf: &Path, _printer: Option<&str>, _copies: u32) -> Result<String, String> {
    Err(format!(
        "Printing to a printer needs Windows. The PDF is saved at {}; print it from any \
         viewer, or use Save PDF.",
        pdf.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_quotes_spaces_and_apostrophes() {
        let (program, args) = print_command(
            Path::new(r"C:\Users\Jo Ann\O'Neil's plans\a b.pdf"),
            None,
            1,
        );
        assert_eq!(program, "powershell");
        assert_eq!(
            &args[..5],
            [
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command"
            ]
        );
        assert_eq!(
            args[5],
            r"Start-Process -FilePath 'C:\Users\Jo Ann\O''Neil''s plans\a b.pdf' -Verb Print"
        );
    }

    #[test]
    fn command_keeps_dollar_and_backtick_literal() {
        let (_, args) = print_command(Path::new(r"C:\t\$x `y.pdf"), None, 1);
        assert_eq!(
            args[5],
            r"Start-Process -FilePath 'C:\t\$x `y.pdf' -Verb Print"
        );
    }

    #[test]
    fn named_printer_uses_printto_with_quoted_name() {
        let s = print_script(Path::new(r"C:\p\a.pdf"), Some("Jo's \"HP\" 4th Floor"), 1);
        assert_eq!(
            s,
            r#"Start-Process -FilePath 'C:\p\a.pdf' -Verb PrintTo -ArgumentList '"Jo''s HP 4th Floor"'"#
        );
    }

    #[test]
    fn copies_repeat_the_job_within_limits() {
        let one = "Start-Process -FilePath 'a.pdf' -Verb Print";
        let s = print_script(Path::new("a.pdf"), None, 3);
        assert_eq!(s, [one; 3].join("; Start-Sleep -Seconds 2; "));
        assert_eq!(print_script(Path::new("a.pdf"), None, 0), one);
        let many = print_script(Path::new("a.pdf"), None, 500);
        assert_eq!(many.matches("Start-Process").count(), 99);
        assert_eq!(clamp_copies(0), 1);
        assert_eq!(clamp_copies(42), 42);
    }

    #[test]
    fn printer_list_parses_lines() {
        let out = "\u{feff}Microsoft Print to PDF\r\n\r\n  HP LaserJet 4th Floor  \r\nOneNote\r\nOneNote\n";
        assert_eq!(
            parse_printer_list(out),
            ["Microsoft Print to PDF", "HP LaserJet 4th Floor", "OneNote"]
        );
        assert!(parse_printer_list("").is_empty());
        let (program, args) = list_printers_command();
        assert_eq!(program, "powershell");
        assert_eq!(
            args.last().unwrap(),
            "Get-Printer | Select-Object -ExpandProperty Name"
        );
    }

    #[test]
    fn temp_path_is_a_safe_pdf_name() {
        let p = temp_pdf_path("Main St / Unit 7");
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("rea-print-Main_St___Unit_7-"), "{name}");
        assert!(name.ends_with(".pdf"));
    }

    #[cfg(not(windows))]
    #[test]
    fn off_windows_send_offers_the_pdf() {
        let err = send(Path::new("/tmp/x.pdf"), Some("Office"), 2).unwrap_err();
        assert!(
            err.contains("needs Windows") && err.contains("/tmp/x.pdf"),
            "{err}"
        );
        assert!(list_printers().unwrap_err().contains("needs Windows"));
    }
}
