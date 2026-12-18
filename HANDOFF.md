# HANDOFF - start here (any agent or person)

Last updated: 2026-12-18 (Manila). Keep this file current: update the "Status" and "Next" sections
at the end of every work session, then commit and push.

Read in this order: this file, `CLAUDE.md` (binding rules, sections 5 and 10), `THINKING.md`,
`docs/handoff-2026-12-17.md` (full gap list table), `docs/HISTORY.md` (session log).

## 1. What REA is for
REA (repo `deusmac/REA-OnscreenTakeoff`, app name OpenTakeoff) is John's own Windows desktop app
that should do everything he uses On-Screen Takeoff (takeoff on plans) and Quick Bid (pricing the
bid) for, in one program, so he can stop using both. Target: same workflow and the same numbers,
and it can open their job files (`.osp`, `.ost`, `.qbp`).

## 2. Hard rules (do not break)
- Clean room. Match behavior from public docs, help pages, videos and John's own exports only.
  Never decompile, disassemble, debug-attach or unpack the vendors' programs, and never copy their
  code, icons, artwork, help text, product names or branding into the app. Paraphrase only.
- Never commit raw job files, `.ost` data, answer-key CSVs or client data. Test data lives on
  John's PC (`E:\opentakeoff-study\...`), not in git.
- Don't change the repo's visibility (it is currently public; John knows).
- Math goes in `rea-core` (or `rea-bid` for pricing). The UI only calls it.
- Every change: `cargo fmt`, `cargo clippy -- -D warnings`, tests green. No em dashes or emoji in
  code, docs or UI text.
- Don't merge to the default branch without John saying so. Work on a branch and push.

## 3. Build, run, test
- Rust stable, Cargo workspace in `app/`. Desktop UI is egui/eframe 0.35.
- Windows (John's PC): double-click `run.bat` in the repo root. It builds release and copies the
  bundled `app/vendor/pdfium/pdfium.dll` next to the exe.
- Tests anywhere (Linux cloud too), from `app/`:
  ```
  cargo test --workspace --exclude rea-pdf
  cargo clippy --workspace --all-targets -- -D warnings
  cargo fmt --all --check
  ```
  `rea-pdf` tests need pdfium, which is bundled for Windows only, so they are skipped off Windows.
  Last result: 488 passed, 0 failed, 5 ignored.
- Windows-only code (printing) is type-checked from Linux with
  `rustup target add x86_64-pc-windows-gnu`, `apt install gcc-mingw-w64-x86-64`, then
  `cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings`
  (clean as of round ten).
- Sample bid without the UI: `cargo run -p rea-bid --example price -- crates/bid/examples/sample-estimate.json`
  (fictional job; bid total 45,740.59).
- Cloud smoke test (2026-12-17, Linux, Xvfb virtual screen): `apt install xvfb xdotool imagemagick
  libxkbcommon-x11-0 libgl1 libegl1`, `cargo build --release -p rea-desktop`, `Xvfb :99 &`,
  `DISPLAY=:99 target/release/rea-desktop /abs/path/plan.png`. Run `xdotool windowfocus` on the
  window before typing, or keys do not arrive. PDFs do not open on Linux (Pdfium is bundled for
  Windows only), so render a sheet to PNG with `pdftoppm -r 100 -png` first; the PNG keeps its DPI.
  File dialogs (export, import) do not open there either.
- What that test confirmed on a real sheet (a floor plan at 1/4" scale): plan opens, scale list,
  new condition dialog, linear, area and count takeoff, Summary panel, Bid window pull from
  takeoff, item entry, condition line, bid total. A 2'-7 1/2" printed dimension measured 2.53 ft
  by hand click, so scale math is right. Not tested on screen: zones, typical groups, QuickBid
  import, Excel export, printing, supplier quotes (all need a file dialog or a Windows PC).

## 4. Architecture (where things live)
Crates in `app/crates`:
- `core` (`rea-core`): model, scale, linear/area/count rules, OST quantity totals (`ost_totals.rs`),
  snap and point snap, edit and shape_edit (split, join, simplify, vertex edit), backouts,
  attachments (codes 12 and 33), typicals and typical groups, zones (any simple polygon), rollup
  and summary, revisions and overlay align, sheet_compare (old/new colors), annotations and hot
  links, text_find, nav_history, estimate_tab, units parser.
- `bid` (`rea-bid`): Quick Bid style pricing. qty methods, labor and crews, markups and
  back-solve, takeoff sync, alternates, change orders, schedule of values, material rules
  (containers, sizes/styles, swap, mixtures, chains), supplier quotes, CSV exports, Excel reports
  incl. proposal and cover letter, `.qbp` import (`qbp.rs`, code meanings are guesses).
- `ost`: reads `.osp`/`.ost` jobs. `quickbid`: reads `.qbp`. `pdf`: pdfium wrapper incl. page text.
  `image`: PNG/JPG/TIFF plans (incl. black-and-white, palette and CCITT G3 1D and 2D, G4), rotate, deskew.
  `store`: `.reaproj` SQLite file (extras table holds JSON for newer features).
  `export`: Excel books and a hand-written PDF writer (`pdf_out.rs`).
Desktop app in `app/desktop/src`:
- `main.rs` app shell and menus; `doc.rs` + `doc/` the open job and undo; `project.rs` open/save;
  `viewer.rs`, `plan.rs`, `page_turn.rs`, `page_deskew.rs` page display; `tools.rs` + `tools/`
  drawing and editing; `conditions_ui.rs`, `summary_ui.rs`, `quantities.rs` conditions and totals;
  `bid_ui.rs`, `bid_tabs.rs`, `bid_edit.rs`, `bid_materials.rs`, `bid_quotes.rs` the Bid window;
  `revisions_ui.rs` overlays; `annotations.rs`, `links.rs`, `find.rs` markup, hot links, Ctrl+F;
  `print.rs`, `print_ui.rs` Print to PDF; `masters.rs`, `masters_ui.rs` master library;
  `excel.rs` Summary export; `typical_ui.rs` typical groups.
Specs we wrote (paraphrased): `docs/spec/ost-features.md`, `docs/spec/quickbid-features.md`.
Evidence ledger IDs (OST-xx-yyy, QB-xx-yyy) are cited in code comments.

## 5. Branch status
- Work branch: `claude/rea-bid-engine-2026-12-17`. All work below is pushed there. Not merged.
- Default branch on GitHub: `claude/rea-tools-software-analysis-rk9nak` (older, Phase 1 M0 to M4).
  A draft pull request from the work branch into it lists the changes (do not merge without John).
- Old local `claude/rea-wt-*` and `worktree-*` branches are spent helper branches; ignore them.

## 6. Status (what is done)
Takeoff: PDF and image plans, scale and calibrate, linear/area/count with heights, snap, point
snap, split, join, simplify, vertex edit, multi-select, move, copy, paste, rotate, backouts,
attachments, multi-condition draw, zones of any shape, page repeats, typical groups and markers,
overlays with two-point align and red/green compare, replace sheet with takeoff carried, revision
quantity delta, annotations, legend, named views, hot links with Back/Forward, find text, page
rotate, deskew (image and PDF plans), Summary with group by zone, Excel export, Print to PDF,
Print to a chosen Windows printer with copies, masters, packages (`.reapkg`).
Bid: items, assemblies, payroll, crews, markups, alternates, change orders, schedule of values,
proposal and cover letter, material rules, supplier quotes (freight and tax posted as other cost),
CSV exports, `.qbp` import, undo and redo in the Bid window (Ctrl+Z, Ctrl+Y).

## 7. Known issues and guesses
- Only a cloud smoke test has been run on screen (section 3). Expect layout and usability bugs on Windows.
- Mouse wheel pans the plan; Ctrl+wheel zooms (one notch jumps 75% to 250%). On-Screen Takeoff
  zooms on the plain wheel. Ask John before changing it.
- A plan opens at the zoom that fits the first window size and does not refit when the window grows.
- `.qbp` import, checked against one real OST + QuickBid job pair (15 conditions, Dec 17):
  - Quantities now match. REA's own OST recompute equals QuickBid's stored quantity on 14 of 15
    conditions to the hundredth. One lay-in ceiling differs: REA 1,008.00 SF and 126 tiles,
    QuickBid 1,021.85 SF and 127.73 tiles. Unexplained; check the OST area math on that condition.
  - Fixed in the import: blank-named item sizes collided and stopped the import; area rows with
    Count 0 zeroed every quantity; quantities were not converted from tenths of a millimetre;
    installer rows are `PayClassUID` + `Crew` (wage = that pay class's row for the item's
    `WageTypeUID`); an on-center of 0 is a plain per-unit line; UOM -1 means no unit.
  - Pricing does NOT match yet: REA material came out about 22 times QuickBid's. Biggest causes
    seen: `MatPriceBy` 2 items (screws, fasteners) priced per piece instead of per box (size
    `UnitsPerCtr`); lay-in ceiling grid and tile lines price 0 (area condition with no height);
    about 20 items still have no crew row and lose labor. Detail `Quantity` and `CdnQty` are
    unread. All code tables in `crates/bid/src/qbp.rs` are still guesses marked `shortcut`.
- Typical groups: the drawn original counts once plus each marker. OST may count group content
  only through markers. Check on a real job before trusting totals.
- CCITT uncompressed fax mode still returns an error.
- Printing was never tried on a real printer; copies re-run the job with a 2-second pause.
- Page rendering still runs on the UI thread (6-page render cache helps); background render is a `shortcut` in viewer.rs.
- rea-pdf now wraps every Pdfium call in one process-wide lock so find text can read pages on a
  background thread. Not runtime-tested (no Pdfium on Linux); watch for hangs on the PC.
- Find text caches page text by file path, so a plan replaced on disk under the same name shows
  stale text until restart.
- Bid undo: a half-typed cell edit is saved only when the field loses focus.
- Hot links can target a page or a named view.
- `cargo test` round-trip test for stored floats is ignored off Windows; re-run on John's PC.
- If an agent reads `AGENTS.md`: John's local untracked `AGENTS.md` is an old copy of CLAUDE.md.
  Rules here and in `CLAUDE.md` win.

## 8. Next, in priority order
1. John runs `run.bat`, opens a real OST job and a real `.qbp`, and lists what looks wrong. Fix those first.
2. `.qbp` pricing: decode `MatPriceBy` (per piece, per container), area-condition ceiling lines,
   the remaining crew rows and detail `Quantity`/`CdnQty`, then re-check against QuickBid's stored
   condition totals (`rea_quickbid::summarize`) on a real job. Re-run the OST parity tests on
   `E:\opentakeoff-study\corpus`.
3. Performance: background page rendering (worker with its own Pdfium handle), bigger jobs.
4. Multi-user database (shared jobs over a network folder or server).

Next concrete step for an agent with no PC access: pick item 3 or 4, build it on the
work branch with tests, push, and update sections 6 to 8 here.
