//! Print to a printer: the PDF the Print dialog builds is written to a temp file and handed
//! to the Windows shell "print" verb, which prints it through the default PDF program to
//! the default printer. Off Windows the PDF is kept and the user prints it from a viewer.
// shortcut: no printer or copies choice in the app; the shell verb uses the default printer
// and whatever PDF program is registered. Upgrade with a native print dialog once a
// Windows API crate is in the workspace.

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

/// The program and arguments that print `pdf` through the shell print verb. The path goes
/// in a PowerShell single-quoted string, where only a quote needs escaping (doubled), so
/// spaces, apostrophes, `$` and backticks in a path are taken literally.
// Only `send` on Windows calls it; tests check it everywhere.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn print_command(pdf: &Path) -> (String, Vec<String>) {
    let quoted = pdf.to_string_lossy().replace('\'', "''");
    let script = format!("Start-Process -FilePath '{quoted}' -Verb Print");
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

/// Sends `pdf` to the default printer. Windows only; elsewhere an error that says where
/// the PDF is, so it can be printed from a viewer.
#[cfg(windows)]
pub fn send(pdf: &Path) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    /// Process creation flag: no console window flashes up.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let (program, args) = print_command(pdf);
    let out = std::process::Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| {
            format!(
                "Could not start printing: {e}. The PDF is at {}.",
                pdf.display()
            )
        })?;
    if out.status.success() {
        Ok("Sent to the default printer.".into())
    } else {
        let why = String::from_utf8_lossy(&out.stderr);
        Err(format!(
            "Printing failed ({}). Is a PDF program installed? The PDF is at {}.",
            why.trim(),
            pdf.display()
        ))
    }
}

/// Sends `pdf` to the default printer. Windows only; elsewhere an error that says where
/// the PDF is, so it can be printed from a viewer.
#[cfg(not(windows))]
pub fn send(pdf: &Path) -> Result<String, String> {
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
        let (program, args) = print_command(Path::new(r"C:\Users\Jo Ann\O'Neil's plans\a b.pdf"));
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
        let (_, args) = print_command(Path::new(r"C:\t\$x `y.pdf"));
        assert_eq!(
            args[5],
            r"Start-Process -FilePath 'C:\t\$x `y.pdf' -Verb Print"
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
        let err = send(Path::new("/tmp/x.pdf")).unwrap_err();
        assert!(
            err.contains("needs Windows") && err.contains("/tmp/x.pdf"),
            "{err}"
        );
    }
}
