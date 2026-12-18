# CLAUDE.md - OpenTakeoff (repo name REA-OnscreenTakeoff)

Companion docs: `THINKING.md` (debugging and communication doctrine, 142 lines), `docs/HISTORY.md`
(session log, newest on top, plus archived old sections). Update section 11 and add a HISTORY entry
at the end of every session.

## 1. What this is
- A clean-room Rust rebuild of the On-Screen Takeoff (OST) feature set, later joined by a
  QuickBid-style bidding module, for JC's estimating work (JC = John Carlo Tiempo, estimator).
- Goal: one-to-one parity with OST and QuickBid (same workflow, same numbers) and the ability to
  open their job files (`.osp`, `.ost`, `.qbp`).
- State: Phase 1 nearly done (M0 to M4 built). Windows desktop app, run locally via `run.bat`. Not deployed.
- Relation to Pantheon (JC's own Rust takeoff tool, separate repo): this repo is the reference
  implementation. Pantheon pulls `rea-core`, `rea-ost`, `rea-quickbid` by git with a pinned `rev`.
  Read `docs/integration/pantheon.md` before touching public APIs of those crates.
- Repo: GitHub `deusmac/REA-OnscreenTakeoff` (currently public; leave visibility alone). Active
  work branch: `claude/rea-bid-engine-2026-12-17` (pushed, not merged). Default branch:
  `claude/rea-tools-software-analysis-rk9nak`. Cold start for any agent: `HANDOFF.md`.

## 2. How it is built
Rust 1.94 (stable-x86_64-pc-windows-msvc), edition 2021, Cargo workspace in `app/`. UI: egui/eframe 0.35.
PDF: pdfium-render 0.9 with a bundled `app/vendor/pdfium/pdfium.dll` (Pdfium 7881). Store: rusqlite (bundled).
Excel: rust_xlsxwriter. OST/QuickBid packages are CAB files with XML inside (`cab`, `quick-xml`).

Data flow, open an OST job to a summary on screen:
1. `app/desktop/src/project.rs::open_ost` calls `rea_ost::import_path` (`app/crates/ost/src/lib.rs`),
   unpacks plan PDFs to `%TEMP%\opentakeoff\<job>`, builds a `Doc`.
2. `app/desktop/src/doc.rs` (`Doc`, `OstSource`, undo stack) holds project, pages, conditions, takeoffs.
3. `app/desktop/src/viewer.rs` renders pages through `app/crates/pdf` (one thread only), `tools.rs` handles drawing input.
4. `app/desktop/src/quantities.rs::summary` calls `rea_core::ost_totals` (`app/crates/core/src/ost_totals.rs`) for Qty 1 to 3.
5. Save: `project.rs::save` writes `.reaproj` through `app/crates/store/src/lib.rs` (SQLite, schema v2).

State lives in memory in `Doc`, on disk only in `.reaproj`. Plans are linked by path, never copied in
(ledger OST-03-009). Imported OST fields are stored as JSON in the `extra` table under `ost_source`.
External services: none. No network, no keys.

## 3. Folder map
| Path | Belongs here | Not here |
|---|---|---|
| `app/crates/core` | Model, scale, linear, area, count, summary, `ost_totals`, units parser, snap, typicals, zones, revisions, edit, estimate_tab. Pure math, no IO | UI, file formats |
| `app/crates/bid` | QuickBid-style pricing: item qty, labor and crews, markups, back-solve, takeoff sync, bid Excel report, `examples/price.rs` | UI |
| `app/crates/ost` | `.osp` and `.ost` reader into the core model | Writing OST files |
| `app/crates/quickbid` | `.qbp` reader (model, parse, attrs, summary) | Pricing math (in `crates/bid`) |
| `app/crates/pdf` | Pdfium wrapper (`PlanFile`, render page, render region) | Anything else |
| `app/crates/store` | `.reaproj` SQLite, `SCHEMA_VERSION` and `migrate` | UI state |
| `app/crates/export` | Summary grid and multi-sheet books to `.xlsx` (Summary export wired in `desktop/src/excel.rs`) | |
| `app/desktop/src` | egui app: main, doc, geom, project, tools, viewer, conditions_ui, quantities, excel, bid_ui | Quantity rules (go in core) |
| `app/vendor/pdfium` | Bundled `pdfium.dll`, LICENSE, VERSION (tracked in git) | |
| `tools/` | `ost-answer-key.ps1` (exports an OST .mdb copy to CSV for the parity test) | |
| `docs/spec`, `docs/study` | Our paraphrased specs and evidence ledgers (IDs like OST-05-015, QB-08-015) | Raw vendor text |
| `docs/study/formats` | File format and quantity rules proven on real jobs | |
| `docs/plan`, `docs/integration`, `docs/screens` | Phase 1 plan, Pantheon guide, proof screenshots (`mN-*.png`) | |
| `reference/` | Planned home for a reference job export; does not exist yet | Client data to commit |

Test data lives outside the repo: `E:\opentakeoff-study\corpus` (copies of `C:\OCS Documents`: 38 .osp,
17 .qbp, 115 .mdb), `E:\opentakeoff-study\answer-keys\<db>\`, `E:\opentakeoff-study\m3-test\test.reaproj`.

## 4. Commands
Run from `app\` in PowerShell 5.1. Always set the build folder first (see Traps 1):
```
$env:CARGO_TARGET_DIR="E:\cargo-targets\opentakeoff"
cargo fmt --all -- --check                                  # about 10 s
cargo clippy --workspace --all-targets -- -D warnings       # about 20 s warm
cargo test --workspace                                      # about 100 s on a cold target
cargo test -p rea-core ost_totals                           # single test or module filter
$env:OST_ANSWER_KEY="E:\opentakeoff-study\answer-keys\<db>"; cargo test -p rea-core --test ost_parity -- --nocapture
cargo test -p rea-desktop -- --ignored                      # real-job round trip, needs the E: corpus
cargo run --release -p rea-ost --example scan -- <folder>   # same for rea-quickbid
```
- Run the app: double-click `run.bat` in the repo root, or `.\run.bat "<plan.pdf | job.osp | file.reaproj>"`.
  It builds release into `E:\cargo-targets\opentakeoff` (else `app\target`), copies `pdfium.dll`, starts `rea-desktop.exe`.
- Export an OST answer key: `.\tools\ost-answer-key.ps1 -Mdb "<copy.mdb>"` from 64-bit PowerShell (needs ACE OLEDB 16.0).
- There is no server and no port. The only stale process is a running `rea-desktop.exe`: close it before
  `run.bat`, since the exe is overwritten on build. Rust changes always need a rebuild; there is no hot reload.
- App controls: left mouse draws with the armed condition (double-click or Enter finishes, Esc cancels,
  Backspace undoes a point; the next linear or area segment snaps to 15 degree steps, hold Shift
  for a free angle), V or Esc selects, Delete removes, drag a vertex to move, right or middle drag
  and wheel pan, Ctrl+wheel zoom, Ctrl+Z/Ctrl+Y, Ctrl+S, Ctrl+N new from PDF, Ctrl+O open.
- No CI workflows exist. Packaging and deploy: none (UNVERIFIED: no installer; `run.bat` is the launcher).

## 5. Coding rules in this repo
- Workspace lint `clippy::all = warn`, and CI-equivalent bar is clippy `-D warnings` plus fmt. Example: any crate `Cargo.toml` has `[lints] workspace = true`.
- Quantity and geometry math belongs in `rea-core`, never in the desktop crate. Example: `app/desktop/src/quantities.rs` only calls `rea_core::ost_totals`.
- Every core rule cites a ledger ID in a doc comment and its test cites it too. Example: `app/crates/core/src/linear.rs`.
- Library crates return `thiserror` error enums; the desktop layer turns them into `Result<_, String>` for the UI. Example: `app/crates/ost/src/lib.rs` (`OstError`), `desktop/src/project.rs`.
- Readers must tolerate bad input without panicking; each has a `bad_input_is_an_error` style test. Example: `app/crates/ost/src/tests.rs`.
- Tests: unit tests in `mod tests` beside the code (`#[cfg(test)]`), integration tests in `crates/*/tests/`. Real-job checks are `#[ignore]` and read `E:\opentakeoff-study`. Example: `app/desktop/src/project.rs`.
- Desktop split: `doc.rs` state and undo (`Doc` mutators such as `add_takeoff` call `checkpoint()` before changing state; new mutators must do the same so undo works), `tools.rs` input, `viewer.rs` rendering, `conditions_ui.rs` panel, `project.rs` file IO. New UI features go into the matching file, not `main.rs`.
- Shortcuts that cut a corner carry `// shortcut: <limit>, <when to upgrade>`. Example: `desktop/src/doc.rs` near line 552.
- Persistent store changes: bump `SCHEMA_VERSION` and add a step in `rea-store::migrate`. Example: `app/crates/store/src/lib.rs`.
- Text and comments: no em dashes, no emoji, phone numbers without a leading plus.
- Plan the work in writing before anything bigger than a one-file change; root cause before fix, no stacked failed fixes (details in `THINKING.md`).

## 6. Design rules
Native egui app, no custom theme file and no token system. Default egui look. Observed constants only:
| Item | Value | Where |
|---|---|---|
| Selection highlight | `Color32::from_rgb(255,200,0)` | `desktop/src/viewer.rs` `SELECT_COLOR` |
| Error text | rgb(220,60,40) | `desktop/src/main.rs` ~554 |
| Canvas background | `Color32::from_gray(90)` | `desktop/src/main.rs` ~658 |
| Unknown condition color | magenta rgb(255,0,255) | `desktop/src/tools.rs` ~240 |
| Condition colors | stored per condition as `[u8;3]`, never hard-coded | `conditions_ui.rs`, `tools.rs` |
| Swatch radius | 2.0 | `conditions_ui.rs` |
Do not invent new colors or a second palette; add a named constant next to `SELECT_COLOR`. Reuse
`ConditionsUi` and `qty_text` from `conditions_ui.rs` for any quantity display. API for egui 0.35: see Traps 5.
Window default 1280x800, minimum 900x600. Check changes on the actual window (Done checklist), phone width does not apply.

## 7. Traps
1. `CARGO_TARGET_DIR` is set machine-wide to another project (`E:\cargo-targets\meetily`) and C: is nearly full.
   Why: builds on C: filled the disk to 0 bytes on 2026-10-20. Do instead: set `$env:CARGO_TARGET_DIR="E:\cargo-targets\opentakeoff"` in every shell; subagents in worktrees must share it.
2. Pdfium crashes when two threads use it, even with `thread_safe`.
   Why: the C library is not re-entrant. Do instead: keep every `rea-pdf` call on one thread; tests serialize on a mutex.
3. Trusting `.reaproj` save of an imported OST job: test `saved_ost_job_keeps_exact_totals` FAILS today at `assert_eq!(r.ost, d.ost)`.
   Why: `OstSource` saved as JSON in `.reaproj` does not reload equal. Unproven suspect: serde_json without `float_roundtrip` alters the last f64 digit. Do instead: try `serde_json = { version = "1", features = ["float_roundtrip"] }` in `app/crates/store/Cargo.toml`, rerun the ignored test, and if it still fails diff the structs field by field. Do not call `.reaproj` save of OST jobs reliable until it passes.
4. Synthetic mouse input once landed in JC's QuickBid window and mail was visible on screen.
   Why: our GPU window can fail to come to front and PrintWindow returns black. Do instead: click only when `GetForegroundWindow` is our window, capture only our window rect (never the full screen), and if it will not come to front stop and rely on tests.
5. egui/eframe 0.35 API differs from older docs.
   Why: models guess from memory. Do instead: implement `App::ui(&mut self, ui, frame)` (not `update`) and `egui::Panel::top/bottom/left` with `.show(ui, ..)`. Copy patterns from `desktop/src/main.rs`.
6. Writing `.bat` files or text with backslashes through the Bash tool.
   Why: Bash rewrites `>nul` to `/dev/null` and eats backslash escapes. Do instead: write them with the Write tool or PowerShell.
7. The edit hook (GateGuard) blocks the first edit of each file until four facts are stated, and a blocked edit inside a batch is silently skipped.
   Why: one merge once committed conflict markers this way. Do instead: re-read the file after batched edits and grep for `<<<<<<<` before committing.
8. Agent worktrees under `.claude/worktrees` vanish after a session-limit resume, and agents hit usage limits.
   Do instead: tell agents to commit often, resume them with SendMessage instead of starting new ones, prefer Sonnet agents for planned work (session 4 cost over $500, mostly Opus subagents).
9. Plan paths read from job or project files can point at network shares or use `..`.
   Why: security fix in commits a9d1a53 and 1af887c. Do instead: always pass them through `project::local_plan_path` (drive-letter absolute paths only, no UNC, no `..`).
10. Packages carry an Employee record with a Password attribute.
    Do instead: never commit `.ost` or job files; importers skip that section (`rea-ost` `xml.rs`, test `employees_never_read`); QuickBid contacts and personal fields are dropped in `quickbid/src/attrs.rs`.
11. OST positions are real inches, not sheet units, and area/linear residuals mostly come from rows OST never recalculated.
    Do instead: read `docs/study/formats/ost-quantities.md` before changing any rule; run the parity test and keep it at or above 46,089 of 46,173.
12. Reading `.ost` or `.osp` data tempts using the app to compare.
    Why: JC asked that OST study not drive his PC. Do instead: no Windows-MCP, computer-use, desktop screenshots, or launching OST/QuickBid; use public docs, YouTube and his exported files only.

## 8. Token map and delegation
Do not read whole: `app/crates/ost/src/lib.rs` (847), `app/desktop/src/main.rs` (782), `doc.rs` (761),
`app/crates/store/src/lib.rs` (730), `ost_totals.rs` (624), `area.rs` (540), `linear.rs` (400),
`quickbid/src/model.rs` (379), `conditions_ui.rs` (344), `project.rs` (314). Search with
`grep -n "pub fn\|pub struct\|^impl" <file>`, then read a range. Docs: `docs/spec/ost-features.md` (482)
and `quickbid-features.md` (408), search by ledger ID; `docs/plan/phase-1-rust.md` (223).

| To change | Open first |
|---|---|
| An OST quantity rule (lengths, areas, counts, round-up, zones) | `docs/study/formats/ost-quantities.md`, then `core/src/ost_totals.rs`, then `core/tests/ost_parity.rs` |
| What the Summary panel shows | `desktop/src/quantities.rs`, `desktop/src/conditions_ui.rs` |
| Drawing or editing behavior, shortcuts | `desktop/src/tools.rs`, `desktop/src/main.rs` (`impl App`) |
| Page scale, calibrate, entry parsing | `core/src/scale.rs`, `core/src/units.rs`, `desktop/src/main.rs` |
| Project save/open format | `store/src/lib.rs`, `desktop/src/project.rs`, `desktop/src/doc.rs` (`OstSource`) |
| Reading more OST fields | `docs/study/formats/ost-package.md`, `ost/src/lib.rs`, `ost/src/xml.rs` |
| Reading QuickBid data | `docs/study/formats/quickbid-package.md`, `quickbid/src/parse.rs`, `model.rs` |
| Excel export | `desktop/src/excel.rs` (Summary sheet), `export/src/lib.rs` and `export/src/book.rs` |
| PDF rendering or zoom | `desktop/src/viewer.rs`, `pdf/src/lib.rs` |
| Pantheon integration | `docs/integration/pantheon.md` |

Cheap model (Haiku/Sonnet): grep and extraction, ledger lookups, mechanical edits, adding tests that cite
an existing rule, UI layout in `conditions_ui.rs`, docs and screenshots, running fmt/clippy/test.
Strongest model: anything that moves a quantity (`ost_totals.rs`, `linear.rs`, `area.rs`, `count.rs`,
`summary.rs` rounding), parity debugging, `.reaproj` schema or `OstSource` round trip, file readers
(`ost`, `quickbid`), plan path security, QuickBid pricing design, and any clean-room judgment call.

## 9. Done checklist
1. In `app\` with `CARGO_TARGET_DIR` set: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`. All must be clean (last run 2026-11-16: all pass).
2. If a quantity rule changed: run the parity test with `OST_ANSWER_KEY` set; no regression below 46,089 of 46,173 (99.82%).
3. If save/open changed: `cargo test -p rea-desktop -- --ignored` must pass (currently fails, Traps 3).
4. Run `run.bat` with a real job (for example the Sweat 440 `.osp` in `E:\opentakeoff-study\corpus\ost`), look at the window:
   plan renders sharp, takeoffs sit on the walls, the right-hand Summary shows Qty 1 to 3 with sensible units.
   Draw one linear, one area, one count takeoff; the Summary updates live; Ctrl+Z undoes; Save then reopen the `.reaproj` shows the same numbers.
5. Save a screenshot of only our window into `docs/screens/` (`mN-*.png`), never the full screen.
6. Anything meant for a non-developer ships with a one-click launcher and a one-page plain guide.
7. Add a `docs/HISTORY.md` entry, update section 11, commit, push the branch.

## 10. Guardrails
Clean-room rules, binding (this project lives or dies on them):
- Never decompile, disassemble, debug-attach to, or unpack OST or QuickBid binaries, DLLs or installers. (The REA MCP request on those binaries was declined for this reason.)
- JC allowed (2026-10-20) reading his own OST and QuickBid job files for import/export compatibility. Work on copies only, never inside `C:\OCS Documents`. Never modify the OST or QuickBid installation or his real job files.
- Study only observable behavior and published material: manuals, help files, training videos, exports (Excel, CSV, PDF).
- Never copy their code, icons, images, UI artwork, help text, product names or branding. Specs describe behavior in our own words.
- Raw vendor article text is copyrighted: keep it in the session scratchpad, commit only paraphrased ledgers and specs.
- Never commit raw job files, `.ost` data, answer-key CSVs, or anything with client data. Keep the repo private. Check reference files for client-confidential data before committing.
Data and systems:
- Never delete or overwrite originals (job files, PDFs, corpus, backups). Tests write only to temp folders.
- Never write to live company data (production sheets, real email, Drive) while testing; stage or dry-run.
- Secrets: none exist yet. If one appears, it goes in a gitignored `.env` (`.gitignore` already ignores `.env` and `.env.*`) and never in commits.
- JC's PC runs live work in QuickBid and OST; treat those windows as production (Traps 4).
- Owner context for company questions (emails, GCs, invoices): `C:\Users\User\Desktop\CLAUDE CONTEXT\CLAUDE.md`.

## 11. Status
Phase 1 nearly done: M0 to M4 built; OST quantity rules match 99.82% of 46,173 stored quantities;
OST (37 of 38 .osp) and QuickBid (17 of 17 .qbp) readers work. Branch
`claude/rea-bid-engine-2026-12-17` (rounds one to ten, a cloud smoke test and a real job check, 488 tests) added the `rea-bid` engine and
Bid window (editing, alternates, change orders, proposal, .qbp import, material rules), Excel and
PDF output, snaps, multi-select and edit, backouts, zones of any simple shape, typical groups,
overlays with compare colors, revisions, annotations, hot links, find text, attachments, page
rotate, image and TIFF plans, masters, packages, printer printing, Bid undo,
background find text, G4 TIFF. Cloud smoke test on
screen passed for takeoff and Bid basics (HANDOFF.md section 3); not yet seen on Windows. Not built: multi-user. Traps 3:
`float_roundtrip` now on; re-run the ignored round-trip test on JC's PC. Plan and gap list:
`docs/handoff-2026-12-17.md`.
JC owes: one reference export of a real job (OST Summary and Estimate, QuickBid bid summary) into `reference/`.
Untracked `AGENTS.md` in the repo root is an older copy of this file; do not rely on it. Full log: `docs/HISTORY.md`.
