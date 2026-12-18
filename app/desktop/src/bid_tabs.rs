//! Bid window edit tabs: items, Condition lines, markups and payroll. Each tab draws over a
//! `&mut Estimate` and returns `Edit` so the window re-prices and marks the project dirty.
//! Structural changes (add, delete, rename) go through `bid_edit`, which is unit tested.

use eframe::egui;
use rea_bid::labor::{Burden, CrewMember, MAX_BURDENS};
use rea_bid::markup::{AdditionalMethod, ApplyTo};
use rea_bid::qty::DirectQty;
use rea_bid::{AlternateKind, CoStatus, SovGroup};
use rea_bid::{Category, Estimate, InsertMode, MarkupMethod, MaterialPrice, QtyMethod, QtySource};

use crate::bid_edit as be;
use crate::bid_materials as bm;

/// Which part of the Bid window shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Summary,
    Items,
    Lines,
    Markups,
    Payroll,
    Alternates,
    ChangeOrders,
    Quotes,
    Proposal,
}

impl Tab {
    pub const ALL: [Tab; 9] = [
        Tab::Summary,
        Tab::Items,
        Tab::Lines,
        Tab::Markups,
        Tab::Payroll,
        Tab::Alternates,
        Tab::ChangeOrders,
        Tab::Quotes,
        Tab::Proposal,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Summary => "Summary",
            Tab::Items => "Items",
            Tab::Lines => "Condition lines",
            Tab::Markups => "Markups",
            Tab::Payroll => "Payroll",
            Tab::Alternates => "Alternates",
            Tab::ChangeOrders => "Change orders",
            Tab::Quotes => "Supplier quotes",
            Tab::Proposal => "Proposal",
        }
    }
}

/// UI-only state for the edit tabs.
#[derive(Default)]
pub struct EditState {
    pub tab: Tab,
    cond: usize,
    new_line_item: String,
    asm: usize,
    target: String,
    /// Category shown in the section markup grid; None edits all five at once.
    markup_cat: Option<Category>,
    code_buf: Option<(usize, String)>,
    class_buf: Option<(usize, String)>,
    /// Exclusions text area, one per line; reloaded when the estimate's list differs.
    excl_buf: Option<String>,
    sov_group: SovGroup,
    /// Item detail (sizes, mixture, chain) and the Material swap dialog.
    pub mat: bm::MatState,
    /// Supplier quotes tab, cover letter and CSV exports.
    pub quotes: crate::bid_quotes::QuoteState,
}

/// What a tab did this frame.
#[derive(Debug, Default)]
pub struct Edit {
    pub changed: bool,
    pub msg: Option<Result<String, String>>,
}

impl Edit {
    fn ok(&mut self, s: String) {
        self.changed = true;
        self.msg = Some(Ok(s));
    }
    fn err(&mut self, s: String) {
        self.msg = Some(Err(s));
    }
}

fn num(ui: &mut egui::Ui, v: &mut f64, speed: f64) -> bool {
    ui.add(egui::DragValue::new(v).speed(speed).max_decimals(4))
        .changed()
}

/// A text box whose value is committed only on focus loss, so a code or name is checked
/// once, not on every key. Returns the new text when it differs.
fn committed(
    ui: &mut egui::Ui,
    buf: &mut Option<(usize, String)>,
    idx: usize,
    current: &str,
) -> Option<String> {
    let mut s = match buf {
        Some((i, s)) if *i == idx => s.clone(),
        _ => current.to_string(),
    };
    let r = ui.add(egui::TextEdit::singleline(&mut s).desired_width(90.0));
    if r.has_focus() {
        *buf = Some((idx, s.clone()));
    }
    if r.lost_focus() {
        *buf = None;
        if s != current {
            return Some(s);
        }
    }
    None
}

enum ItemAct {
    Delete(usize),
    Rename(usize, String),
    Labor(usize, bool),
}

// shortcut: one table row per item; OC factors, default height and labor code are
// edited only through JSON import for now.
/// Items: code, description, UOM, section, waste, material price, labor production and
/// crew (QB-05-001, QB-05-016, QB-05-089 to QB-05-104).
pub fn items_tab(ui: &mut egui::Ui, est: &mut Estimate, st: &mut EditState) -> Edit {
    let mut out = Edit::default();
    ui.horizontal(|ui| {
        if ui.button("Add item").clicked() {
            let i = be::add_item(est);
            out.ok(format!("Added item {}", est.items[i].code));
        }
        ui.separator();
        out.changed |= bm::rounding_combo(ui, est);
        ui.separator();
        if ui
            .add_enabled(!est.items.is_empty(), egui::Button::new("Material swap..."))
            .on_hover_text("Replace one item or size with another across the bid and reprice")
            .clicked()
        {
            st.mat.swap_open = true;
        }
    });
    let classes: Vec<String> = est.payroll.iter().map(|p| p.name.clone()).collect();
    let uses: Vec<usize> = est
        .items
        .iter()
        .map(|i| be::item_uses(est, &i.code))
        .collect();
    let mut act = None;
    egui::Grid::new("bid_items")
        .striped(true)
        .num_columns(12)
        .show(ui, |ui| {
            for h in [
                "Code",
                "Description",
                "UOM",
                "Section",
                "Waste %",
                "Material",
                "Price",
                "Per / units",
                "Labor per hr",
                "Crew",
                "Sizes / mixture / chain",
                "",
            ] {
                ui.strong(h);
            }
            ui.end_row();
            for (i, item) in est.items.iter_mut().enumerate() {
                let ch = &mut out.changed;
                if let Some(s) = committed(ui, &mut st.code_buf, i, &item.code) {
                    act = Some(ItemAct::Rename(i, s));
                }
                *ch |= ui
                    .add(egui::TextEdit::singleline(&mut item.description).desired_width(140.0))
                    .changed();
                egui::ComboBox::from_id_salt(("uom", i))
                    .width(50.0)
                    .selected_text(item.uom.label())
                    .show_ui(ui, |ui| {
                        for u in be::UOMS {
                            *ch |= ui.selectable_value(&mut item.uom, u, u.label()).changed();
                        }
                    });
                *ch |= ui
                    .add(egui::TextEdit::singleline(&mut item.section).desired_width(70.0))
                    .changed();
                *ch |= num(ui, &mut item.waste_pct, 0.5);
                let kind = match item.material {
                    None => 0,
                    Some(MaterialPrice::PerUnit { .. }) => 1,
                    Some(MaterialPrice::PerContainer { .. }) => 2,
                };
                let mut k = kind;
                egui::ComboBox::from_id_salt(("mat", i))
                    .width(80.0)
                    .selected_text(["None", "Per unit", "Container"][k])
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut k, 0, "None");
                        ui.selectable_value(&mut k, 1, "Per unit");
                        ui.selectable_value(&mut k, 2, "Container");
                    });
                if k != kind {
                    *ch = true;
                    item.material = match k {
                        1 => Some(MaterialPrice::PerUnit {
                            price: 0.0,
                            per: 1.0,
                        }),
                        2 => Some(MaterialPrice::PerContainer {
                            price: 0.0,
                            units: 1.0,
                        }),
                        _ => None,
                    };
                }
                match &mut item.material {
                    Some(MaterialPrice::PerUnit { price, per }) => {
                        *ch |= num(ui, price, 0.01);
                        // QB-07-058: price per 1, 100 or 1000 units.
                        egui::ComboBox::from_id_salt(("per", i))
                            .width(50.0)
                            .selected_text(format!("/{per}"))
                            .show_ui(ui, |ui| {
                                for p in [1.0, 100.0, 1000.0] {
                                    *ch |= ui.selectable_value(per, p, format!("/{p}")).changed();
                                }
                            });
                    }
                    Some(MaterialPrice::PerContainer { price, units }) => {
                        *ch |= num(ui, price, 0.01);
                        *ch |= num(ui, units, 1.0);
                    }
                    None => {
                        ui.label("");
                        ui.label("");
                    }
                }
                let mut has_labor = item.labor.is_some();
                match &mut item.labor {
                    Some(l) => {
                        ui.horizontal(|ui| {
                            if ui.checkbox(&mut has_labor, "").changed() {
                                act = Some(ItemAct::Labor(i, false));
                            }
                            *ch |= num(ui, &mut l.per_hour, 0.5);
                        });
                        ui.vertical(|ui| {
                            let mut drop = None;
                            for (m, cm) in l.crew.iter_mut().enumerate() {
                                ui.horizontal(|ui| {
                                    *ch |= num(ui, &mut cm.count, 0.1);
                                    egui::ComboBox::from_id_salt(("crew", i, m))
                                        .width(80.0)
                                        .selected_text(cm.class.as_str())
                                        .show_ui(ui, |ui| {
                                            for c in &classes {
                                                *ch |= ui
                                                    .selectable_value(&mut cm.class, c.clone(), c)
                                                    .changed();
                                            }
                                        });
                                    if ui.small_button("x").clicked() {
                                        drop = Some(m);
                                    }
                                });
                            }
                            if let Some(m) = drop {
                                l.crew.remove(m);
                                *ch = true;
                            }
                            if ui.small_button("+ crew").clicked() {
                                l.crew.push(CrewMember {
                                    class: classes.first().cloned().unwrap_or_default(),
                                    count: 1.0,
                                });
                                *ch = true;
                            }
                        });
                    }
                    None => {
                        if ui.checkbox(&mut has_labor, "").changed() {
                            act = Some(ItemAct::Labor(i, true));
                        }
                        ui.label("");
                    }
                }
                if ui
                    .small_button(bm::summary(item))
                    .on_hover_text("Edit sizes and styles, mixture parts and chained items")
                    .clicked()
                {
                    st.mat.detail = Some(i);
                }
                let n = uses[i];
                let hover = if n == 0 {
                    "Delete this item".to_string()
                } else {
                    format!("Delete this item and the {n} line(s) that use it")
                };
                if ui.small_button("Delete").on_hover_text(hover).clicked() {
                    act = Some(ItemAct::Delete(i));
                }
                ui.end_row();
            }
        });
    match act {
        Some(ItemAct::Delete(i)) => match be::delete_item(est, i) {
            Ok(n) => out.ok(format!("Deleted item and {n} line(s)")),
            Err(e) => out.err(e),
        },
        Some(ItemAct::Rename(i, s)) => match be::rename_item(est, i, &s) {
            Ok(()) => out.ok(format!("Item code is now {}", s.trim())),
            Err(e) => out.err(e),
        },
        Some(ItemAct::Labor(i, on)) => {
            be::set_labor(est, i, on);
            out.changed = true;
        }
        None => {}
    }
    for e in [
        bm::detail_panel(ui, est, &mut st.mat),
        bm::swap_window(ui.ctx(), est, &mut st.mat),
    ] {
        out.changed |= e.changed;
        if e.msg.is_some() {
            out.msg = e.msg;
        }
    }
    out
}

const METHODS: [(&str, QtyMethod); 6] = [
    (
        "Standard",
        QtyMethod::Standard {
            horizontal: false,
            continuous: false,
        },
    ),
    (
        "Horizontal",
        QtyMethod::Standard {
            horizontal: true,
            continuous: false,
        },
    ),
    (
        "Continuous",
        QtyMethod::Standard {
            horizontal: false,
            continuous: true,
        },
    ),
    (
        "Horiz + cont",
        QtyMethod::Standard {
            horizontal: true,
            continuous: true,
        },
    ),
    ("Qty x height", QtyMethod::QtyTimesHeight),
    ("Condition qty", QtyMethod::ConditionQty),
];

fn method_label(m: QtyMethod) -> &'static str {
    METHODS
        .iter()
        .find(|(_, x)| *x == m)
        .map_or("?", |(l, _)| l)
}

/// Condition lines: item, quantity source, method, height, on center, layers, direct
/// quantity; add from an item, delete, insert an assembly (QB-07-051 to QB-07-073,
/// QB-05-037 to QB-05-061).
pub fn lines_tab(ui: &mut egui::Ui, est: &mut Estimate, st: &mut EditState) -> Edit {
    let mut out = Edit::default();
    if est.conditions.is_empty() {
        ui.label("No Conditions yet. Pull quantities from takeoff first.");
        return out;
    }
    st.cond = st.cond.min(est.conditions.len() - 1);
    let codes: Vec<String> = est.items.iter().map(|i| i.code.clone()).collect();
    // The pickers show "code  description": a bare code like ITEM-1 says nothing on its own.
    let labels: Vec<String> = est
        .items
        .iter()
        .map(|i| item_label(&i.code, &i.description))
        .collect();
    let sizes: Vec<Vec<String>> = codes.iter().map(|c| bm::variant_names(est, c)).collect();
    ui.horizontal(|ui| {
        ui.label("Condition");
        egui::ComboBox::from_id_salt("bid_cond")
            .width(220.0)
            .selected_text({
                let c = &est.conditions[st.cond];
                format!("{} {}", c.number, c.name)
            })
            .show_ui(ui, |ui| {
                for (i, c) in est.conditions.iter().enumerate() {
                    ui.selectable_value(&mut st.cond, i, format!("{} {}", c.number, c.name));
                }
            });
        let c = &mut est.conditions[st.cond];
        for q in 0..3 {
            ui.label(format!(
                "Q{} {:.2} {}",
                q + 1,
                c.quantities[q],
                c.uoms[q].map_or("", |u| u.label())
            ));
        }
        ui.label("Height ft");
        out.changed |= num(ui, &mut c.height, 0.1);
    });
    let ci = st.cond;
    let mut drop = None;
    egui::Grid::new("bid_lines")
        .striped(true)
        .num_columns(10)
        .show(ui, |ui| {
            for h in [
                "Item",
                "Size / style",
                "Qty",
                "Method",
                "Height ft",
                "OC ft",
                "Layers",
                "Direct qty",
                "",
            ] {
                ui.strong(h);
            }
            ui.end_row();
            let c = &mut est.conditions[ci];
            let cond_qtys = c.quantities;
            for (li, l) in c.lines.iter_mut().enumerate() {
                let ch = &mut out.changed;
                egui::ComboBox::from_id_salt(("line_item", li))
                    .width(100.0)
                    .selected_text(l.item.as_str())
                    .show_ui(ui, |ui| {
                        for (code, label) in codes.iter().zip(&labels) {
                            if ui
                                .selectable_value(&mut l.item, code.clone(), label)
                                .changed()
                            {
                                l.variant = None;
                                *ch = true;
                            }
                        }
                    });
                let names = codes
                    .iter()
                    .position(|c| *c == l.item)
                    .map_or(&[][..], |i| &sizes[i][..]);
                *ch |= bm::line_variant(ui, li, names, &mut l.variant);
                egui::ComboBox::from_id_salt(("line_q", li))
                    .width(40.0)
                    .selected_text(format!("Q{}", l.qty_source.index() + 1))
                    .show_ui(ui, |ui| {
                        for (q, s) in [QtySource::Q1, QtySource::Q2, QtySource::Q3]
                            .into_iter()
                            .enumerate()
                        {
                            *ch |= ui
                                .selectable_value(&mut l.qty_source, s, format!("Q{}", q + 1))
                                .changed();
                        }
                    });
                egui::ComboBox::from_id_salt(("line_m", li))
                    .width(100.0)
                    .selected_text(method_label(l.method))
                    .show_ui(ui, |ui| {
                        for (label, m) in METHODS {
                            *ch |= ui.selectable_value(&mut l.method, m, label).changed();
                        }
                    });
                ui.horizontal(|ui| {
                    let mut own = l.height.is_some();
                    if ui
                        .checkbox(&mut own, "")
                        .on_hover_text("Off: item default height, then Condition height")
                        .changed()
                    {
                        l.height = own.then_some(0.0);
                        *ch = true;
                    }
                    if let Some(h) = &mut l.height {
                        *ch |= num(ui, h, 0.1);
                    }
                });
                *ch |= num(ui, &mut l.on_center, 0.05);
                *ch |= num(ui, &mut l.layers, 1.0);
                ui.horizontal(|ui| {
                    let mut on = l.direct.is_some();
                    if ui
                        .checkbox(&mut on, "")
                        .on_hover_text("Typed quantity that keeps its ratio (QB-05-042)")
                        .changed()
                    {
                        l.direct = on.then_some(DirectQty {
                            entered: 0.0,
                            cond_qty_at_entry: cond_qtys[l.qty_source.index()],
                        });
                        *ch = true;
                    }
                    if let Some(d) = &mut l.direct {
                        if num(ui, &mut d.entered, 1.0) {
                            d.cond_qty_at_entry = cond_qtys[l.qty_source.index()];
                            *ch = true;
                        }
                    }
                });
                if ui.small_button("Delete").clicked() {
                    drop = Some(li);
                }
                ui.end_row();
            }
        });
    if let Some(li) = drop {
        match be::delete_line(est, ci, li) {
            Ok(()) => out.ok("Deleted line".into()),
            Err(e) => out.err(e),
        }
    }
    ui.separator();
    ui.horizontal(|ui| {
        if !codes.contains(&st.new_line_item) {
            st.new_line_item = codes.first().cloned().unwrap_or_default();
        }
        egui::ComboBox::from_id_salt("new_line_item")
            .width(120.0)
            .selected_text(st.new_line_item.as_str())
            .show_ui(ui, |ui| {
                for (code, label) in codes.iter().zip(&labels) {
                    ui.selectable_value(&mut st.new_line_item, code.clone(), label);
                }
            });
        if ui
            .add_enabled(!codes.is_empty(), egui::Button::new("Add line"))
            .clicked()
        {
            match be::add_line(est, ci, &st.new_line_item) {
                Ok(_) => out.ok(format!("Added line {}", st.new_line_item)),
                Err(e) => out.err(e),
            }
        }
        ui.separator();
        if est.assemblies.is_empty() {
            ui.label("No assemblies in this bid");
            return;
        }
        st.asm = st.asm.min(est.assemblies.len() - 1);
        egui::ComboBox::from_id_salt("bid_asm")
            .width(140.0)
            .selected_text(est.assemblies[st.asm].name.as_str())
            .show_ui(ui, |ui| {
                for (i, a) in est.assemblies.iter().enumerate() {
                    ui.selectable_value(&mut st.asm, i, &a.name);
                }
            });
        for (label, mode) in [
            ("Append assembly", InsertMode::Append),
            ("Replace with assembly", InsertMode::Replace),
        ] {
            if ui.button(label).clicked() {
                match be::insert_assembly(est, ci, st.asm, mode) {
                    Ok(n) => out.ok(format!("Inserted assembly; {n} line(s)")),
                    Err(e) => out.err(e),
                }
            }
        }
    });
    out
}

/// Reads the shown category, or Material when all five edit together.
// shortcut: "All five" shows the Material value and overwrites every category on edit;
// pick one category to see or keep mixed values.
fn pc_get(p: &rea_bid::PerCategory, cat: Option<Category>) -> f64 {
    p.get(cat.unwrap_or(Category::Material))
}

fn pc_set(p: &mut rea_bid::PerCategory, cat: Option<Category>, v: f64) {
    match cat {
        Some(c) => p.0[c.index()] = v,
        None => *p = rea_bid::PerCategory::uniform(v),
    }
}

/// Markups: per-section overhead, profit, tax, escalation; additional markups; markup
/// method; target selling price back-solve (QB-08-015, QB-08-016, QB-08-055 to
/// QB-08-070, QB-11-005 to QB-11-009).
pub fn markups_tab(ui: &mut egui::Ui, est: &mut Estimate, st: &mut EditState) -> Edit {
    let mut out = Edit::default();
    ui.horizontal(|ui| {
        ui.label("Markup method");
        let m = &mut est.options.markup_method;
        out.changed |= ui
            .selectable_value(m, MarkupMethod::Straight, "Straight")
            .changed();
        out.changed |= ui
            .selectable_value(m, MarkupMethod::Gross, "Gross")
            .changed();
        ui.separator();
        ui.label("Category");
        egui::ComboBox::from_id_salt("markup_cat")
            .selected_text(st.markup_cat.map_or("All five", Category::label))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut st.markup_cat, None, "All five");
                for c in Category::ALL {
                    ui.selectable_value(&mut st.markup_cat, Some(c), c.label());
                }
            });
    });
    let cat = st.markup_cat;
    egui::Grid::new("bid_sections")
        .striped(true)
        .num_columns(5)
        .show(ui, |ui| {
            for h in ["Section", "Overhead %", "Profit %", "Tax %", "Escalation %"] {
                ui.strong(h);
            }
            ui.end_row();
            for s in be::sections(est) {
                ui.label(&s);
                let m = be::section_markup(est, &s);
                for p in [
                    &mut m.overhead_pct,
                    &mut m.profit_pct,
                    &mut m.tax_pct,
                    &mut m.escalation_pct,
                ] {
                    let mut v = pc_get(p, cat);
                    if num(ui, &mut v, 0.1) {
                        pc_set(p, cat, v);
                        out.changed = true;
                    }
                }
                ui.end_row();
            }
        });
    ui.separator();
    ui.horizontal(|ui| {
        ui.strong("Additional markups");
        if ui.button("Add").clicked() {
            be::add_additional(est);
            out.ok("Added markup row".into());
        }
    });
    let mut drop = None;
    egui::Grid::new("bid_additional")
        .striped(true)
        .num_columns(5)
        .show(ui, |ui| {
            for (i, a) in est.additional.iter_mut().enumerate() {
                let ch = &mut out.changed;
                *ch |= ui
                    .add(egui::TextEdit::singleline(&mut a.description).desired_width(140.0))
                    .changed();
                let kind = match a.method {
                    AdditionalMethod::Amount(_) => 0,
                    AdditionalMethod::Percent { gross: false, .. } => 1,
                    AdditionalMethod::Percent { gross: true, .. } => 2,
                    AdditionalMethod::PerThousand(_) => 3,
                    AdditionalMethod::Subtotal => 4,
                };
                const KINDS: [&str; 5] = ["Amount", "Percent", "Gross %", "Per 1000", "Subtotal"];
                let mut k = kind;
                egui::ComboBox::from_id_salt(("add_kind", i))
                    .width(80.0)
                    .selected_text(KINDS[k])
                    .show_ui(ui, |ui| {
                        for (j, l) in KINDS.iter().enumerate() {
                            ui.selectable_value(&mut k, j, *l);
                        }
                    });
                if k != kind {
                    a.method = match k {
                        0 => AdditionalMethod::Amount(0.0),
                        1 | 2 => AdditionalMethod::Percent {
                            pct: 0.0,
                            gross: k == 2,
                        },
                        3 => AdditionalMethod::PerThousand(0.0),
                        _ => AdditionalMethod::Subtotal,
                    };
                    *ch = true;
                }
                match &mut a.method {
                    AdditionalMethod::Amount(v) | AdditionalMethod::PerThousand(v) => {
                        *ch |= num(ui, v, 1.0);
                    }
                    AdditionalMethod::Percent { pct, .. } => *ch |= num(ui, pct, 0.1),
                    AdditionalMethod::Subtotal => {
                        ui.label("");
                    }
                }
                let apply_label = |t: ApplyTo| match t {
                    ApplyTo::SellingSubtotal => "Selling subtotal".to_string(),
                    ApplyTo::DirectCost => "Direct cost".to_string(),
                    ApplyTo::RunningTotal => "Running total".to_string(),
                    ApplyTo::Row(r) => format!("Row {}", r + 1),
                };
                egui::ComboBox::from_id_salt(("add_to", i))
                    .width(110.0)
                    .selected_text(apply_label(a.apply_to))
                    .show_ui(ui, |ui| {
                        let mut opts = vec![
                            ApplyTo::SellingSubtotal,
                            ApplyTo::DirectCost,
                            ApplyTo::RunningTotal,
                        ];
                        opts.extend((0..i).map(ApplyTo::Row));
                        for t in opts {
                            *ch |= ui
                                .selectable_value(&mut a.apply_to, t, apply_label(t))
                                .changed();
                        }
                    });
                if ui.small_button("Delete").clicked() {
                    drop = Some(i);
                }
                ui.end_row();
            }
        });
    if let Some(i) = drop {
        match be::delete_additional(est, i) {
            Ok(()) => out.ok("Deleted markup row".into()),
            Err(e) => out.err(e),
        }
    }
    ui.separator();
    ui.horizontal(|ui| {
        ui.label("Target selling price");
        let r = ui.add(egui::TextEdit::singleline(&mut st.target).desired_width(100.0));
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui
            .button("Solve")
            .on_hover_text("Sets one profit percent on every section to reach this price")
            .clicked()
            || enter
        {
            match be::solve_target(est, &st.target) {
                Ok(p) => out.ok(format!("Profit set to {p:.3}% on every section")),
                Err(e) => out.err(e),
            }
        }
    });
    out
}

enum ClassAct {
    Delete(usize),
    Rename(usize, String),
}

/// Payroll: classes with base wage and up to eight burdens (QB-03-013 to QB-03-016).
pub fn payroll_tab(ui: &mut egui::Ui, est: &mut Estimate, st: &mut EditState) -> Edit {
    let mut out = Edit::default();
    if ui.button("Add class").clicked() {
        let i = be::add_class(est);
        out.ok(format!("Added payroll class {}", est.payroll[i].name));
    }
    let uses: Vec<usize> = est
        .payroll
        .iter()
        .map(|p| be::class_uses(est, &p.name))
        .collect();
    let mut act = None;
    egui::Grid::new("bid_payroll")
        .striped(true)
        .num_columns(5)
        .show(ui, |ui| {
            for h in ["Class", "Base wage", "Burdens", "Total burden", ""] {
                ui.strong(h);
            }
            ui.end_row();
            for (i, p) in est.payroll.iter_mut().enumerate() {
                let ch = &mut out.changed;
                if let Some(s) = committed(ui, &mut st.class_buf, i, &p.name) {
                    act = Some(ClassAct::Rename(i, s));
                }
                *ch |= num(ui, &mut p.base_wage, 0.25);
                ui.vertical(|ui| {
                    let mut drop = None;
                    for (b, burden) in p.burdens.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            let is_pct = matches!(burden, Burden::Percent(_));
                            let mut pct = is_pct;
                            ui.selectable_value(&mut pct, true, "%");
                            ui.selectable_value(&mut pct, false, "$/hr");
                            if pct != is_pct {
                                *burden = if pct {
                                    Burden::Percent(0.0)
                                } else {
                                    Burden::Amount(0.0)
                                };
                                *ch = true;
                            }
                            let (Burden::Percent(v) | Burden::Amount(v)) = burden;
                            *ch |= num(ui, v, 0.1);
                            if ui.small_button("x").clicked() {
                                drop = Some(b);
                            }
                        });
                    }
                    if let Some(b) = drop {
                        p.burdens.remove(b);
                        *ch = true;
                    }
                    if ui
                        .add_enabled(
                            p.burdens.len() < MAX_BURDENS,
                            egui::Button::new("+ burden").small(),
                        )
                        .clicked()
                    {
                        p.burdens.push(Burden::Percent(0.0));
                        *ch = true;
                    }
                });
                ui.label(
                    p.burden_pct()
                        .map_or_else(|e| e.to_string(), |v| format!("{v:.2}%")),
                );
                let n = uses[i];
                let del = ui.add_enabled(n == 0, egui::Button::new("Delete").small());
                if del
                    .on_disabled_hover_text(format!("Used by {n} crew row(s)"))
                    .clicked()
                {
                    act = Some(ClassAct::Delete(i));
                }
                ui.end_row();
            }
        });
    match act {
        Some(ClassAct::Delete(i)) => match be::delete_class(est, i) {
            Ok(()) => out.ok("Deleted payroll class".into()),
            Err(e) => out.err(e),
        },
        Some(ClassAct::Rename(i, s)) => match be::rename_class(est, i, &s) {
            Ok(()) => out.ok(format!("Payroll class is now {}", s.trim())),
            Err(e) => out.err(e),
        },
        None => {}
    }
    out
}

fn red(ui: &mut egui::Ui, e: &str) {
    ui.colored_label(egui::Color32::from_rgb(220, 60, 40), e);
}

/// Alternates: name, Add or Deduct, accepted, and the Conditions in each (QB-06-040 to
/// QB-06-043), with each alternate's price and the project total (spec section 12).
pub fn alternates_tab(ui: &mut egui::Ui, est: &mut Estimate, _st: &mut EditState) -> Edit {
    let mut out = Edit::default();
    if ui.button("Add alternate").clicked() {
        let i = be::add_alternate(est);
        out.ok(format!("Added {}", est.alternates[i].name));
    }
    let priced = rea_bid::price_with_alternates(est).map_err(|e| e.to_string());
    let conds: Vec<(i64, String)> = est
        .conditions
        .iter()
        .map(|c| (c.number, c.name.clone()))
        .collect();
    let mut del = None;
    let mut assign = None;
    for (i, a) in est.alternates.iter_mut().enumerate() {
        ui.separator();
        ui.horizontal(|ui| {
            out.changed |= ui
                .add(egui::TextEdit::singleline(&mut a.name).desired_width(160.0))
                .changed();
            for k in [AlternateKind::Add, AlternateKind::Deduct] {
                out.changed |= ui.selectable_value(&mut a.kind, k, k.label()).changed();
            }
            out.changed |= ui.checkbox(&mut a.accepted, "Accepted").changed();
            if let Ok(r) = &priced {
                if let Some(p) = r.alternates.get(i) {
                    ui.strong(crate::bid_ui::money(p.amount));
                }
            }
            if ui.small_button("Delete").clicked() {
                del = Some(i);
            }
        });
        egui::CollapsingHeader::new(format!("Conditions ({})", a.conditions.len()))
            .id_salt(("alt_conds", i))
            .show(ui, |ui| {
                for (n, name) in &conds {
                    let mut on = a.conditions.contains(n);
                    if ui.checkbox(&mut on, format!("{n}  {name}")).changed() {
                        assign = Some((i, *n, on));
                    }
                }
            });
    }
    if let Some((i, n, on)) = assign {
        be::set_alternate_condition(est, i, n, on);
        out.changed = true;
    }
    if let Some(i) = del {
        match be::delete_alternate(est, i) {
            Ok(name) => out.ok(format!("Deleted {name}")),
            Err(e) => out.err(e),
        }
    }
    ui.separator();
    match &priced {
        Ok(r) => {
            ui.label(format!(
                "Base bid {}   Project total (base plus accepted) {}",
                crate::bid_ui::money(r.base.bid_total),
                crate::bid_ui::money(r.project_total)
            ));
        }
        Err(e) => red(ui, e),
    }
    out
}

/// Change orders: number, description, status and quantity changes per Condition
/// (QB-06-040 to QB-06-043), with each amount and the running and revised contract.
pub fn change_orders_tab(ui: &mut egui::Ui, est: &mut Estimate, _st: &mut EditState) -> Edit {
    let mut out = Edit::default();
    if ui.button("Add change order").clicked() {
        let i = be::add_change_order(est);
        out.ok(format!(
            "Added change order {}",
            est.change_orders[i].number
        ));
    }
    let log = rea_bid::price_change_orders(est).map_err(|e| e.to_string());
    let conds: Vec<(i64, String)> = est
        .conditions
        .iter()
        .map(|c| (c.number, c.name.clone()))
        .collect();
    let mut del = None;
    for (i, co) in est.change_orders.iter_mut().enumerate() {
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("No.");
            let mut n = co.number;
            if ui
                .add(egui::DragValue::new(&mut n).range(1..=9999))
                .changed()
            {
                co.number = n;
                out.changed = true;
            }
            out.changed |= ui
                .add(egui::TextEdit::singleline(&mut co.description).desired_width(200.0))
                .changed();
            egui::ComboBox::from_id_salt(("co_status", i))
                .selected_text(co.status.label())
                .show_ui(ui, |ui| {
                    for s in [CoStatus::Pending, CoStatus::Approved, CoStatus::Rejected] {
                        out.changed |= ui.selectable_value(&mut co.status, s, s.label()).changed();
                    }
                });
            if let Ok(l) = &log {
                if let Some(p) = l.orders.iter().find(|p| p.number == co.number) {
                    ui.strong(crate::bid_ui::money(p.amount));
                    ui.label(format!(
                        "contract after {}",
                        crate::bid_ui::money(p.contract_after)
                    ));
                }
            }
            if ui.small_button("Delete").clicked() {
                del = Some(i);
            }
        });
        egui::CollapsingHeader::new(format!("Quantity changes ({})", co.deltas.len()))
            .id_salt(("co_deltas", i))
            .show(ui, |ui| {
                egui::Grid::new(("co_grid", i))
                    .striped(true)
                    .show(ui, |ui| {
                        for h in ["Condition", "Q1", "Q2", "Q3"] {
                            ui.strong(h);
                        }
                        ui.end_row();
                        for (n, name) in &conds {
                            ui.label(format!("{n}  {name}"));
                            let mut d = be::co_delta(co, *n);
                            let mut ch = false;
                            for v in &mut d {
                                ch |= num(ui, v, 1.0);
                            }
                            if ch {
                                be::set_co_delta(co, *n, d);
                                out.changed = true;
                            }
                            ui.end_row();
                        }
                    });
            });
    }
    if let Some(i) = del {
        match be::delete_change_order(est, i) {
            Ok(n) => out.ok(format!("Deleted change order {n}")),
            Err(e) => out.err(e),
        }
    }
    ui.separator();
    match &log {
        Ok(l) => {
            ui.label(format!(
                "Original contract {}   Approved changes {}   Revised contract {}",
                crate::bid_ui::money(l.original_contract),
                crate::bid_ui::money(l.approved_total),
                crate::bid_ui::money(l.revised_contract)
            ));
        }
        Err(e) => red(ui, e),
    }
    out
}

// shortcut: the proposal preview shows the schedule of values only; the Proposal sheet's
// inclusions text is seen in the exported workbook.
/// Proposal: exclusions (one per line), a schedule-of-values preview by Condition or CSI
/// section (QB-13-010 to QB-13-016), and export of the proposal workbook.
pub fn proposal_tab(ui: &mut egui::Ui, est: &mut Estimate, st: &mut EditState) -> Edit {
    let mut out = Edit::default();
    if st
        .excl_buf
        .as_deref()
        .is_none_or(|b| be::parse_exclusions(b) != est.exclusions)
    {
        st.excl_buf = Some(be::exclusions_text(&est.exclusions));
    }
    ui.label("Exclusions (one per line)");
    if let Some(buf) = st.excl_buf.as_mut() {
        if ui
            .add(
                egui::TextEdit::multiline(buf)
                    .desired_rows(5)
                    .desired_width(f32::INFINITY),
            )
            .changed()
        {
            let ex = be::parse_exclusions(buf);
            if ex != est.exclusions {
                est.exclusions = ex;
                out.changed = true;
            }
        }
    }
    ui.separator();
    ui.horizontal(|ui| {
        ui.strong("Schedule of values");
        ui.selectable_value(&mut st.sov_group, SovGroup::Condition, "By Condition");
        ui.selectable_value(&mut st.sov_group, SovGroup::Section, "By section");
    });
    let sov = rea_bid::alternates::contract_estimate(est)
        .and_then(|c| c.price())
        .and_then(|p| rea_bid::schedule_of_values(&p, st.sov_group));
    match sov {
        Ok(lines) => {
            egui::Grid::new("bid_sov").striped(true).show(ui, |ui| {
                for h in ["Line", "Amount", "%"] {
                    ui.strong(h);
                }
                ui.end_row();
                for l in &lines {
                    ui.label(&l.label);
                    ui.label(crate::bid_ui::money(l.amount as f64));
                    ui.label(format!("{:.1}", l.pct * 100.0));
                    ui.end_row();
                }
            });
        }
        Err(e) => red(ui, &e.to_string()),
    }
    ui.separator();
    let extra = crate::bid_quotes::proposal_extras(ui, est, &mut st.quotes);
    out.changed |= extra.changed;
    if extra.msg.is_some() {
        out.msg = extra.msg;
    }
    ui.separator();
    if ui.button("Export proposal to Excel...").clicked() {
        let path = rfd::FileDialog::new()
            .set_title("Export proposal to Excel")
            .add_filter("Excel workbook", &["xlsx"])
            .set_file_name(crate::bid_ui::export_name(&format!(
                "{} proposal",
                est.name
            )))
            .save_file()
            .map(|p| p.with_extension("xlsx"));
        if let Some(path) = path {
            out.msg = Some(
                rea_bid::report::write_proposal(&path, est)
                    .map(|()| format!("Exported proposal {}", path.display()))
                    .map_err(|e| format!("Could not export {}: {e}", path.display())),
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every line method has a distinct label so the combo round-trips.
    #[test]
    fn method_labels_round_trip() {
        for (l, m) in METHODS {
            assert_eq!(method_label(m), l);
        }
    }

    #[test]
    fn per_category_all_or_one() {
        let mut p = rea_bid::PerCategory::default();
        pc_set(&mut p, None, 5.0);
        assert_eq!(p.0, [5.0; 5]);
        pc_set(&mut p, Some(Category::Labor), 2.0);
        assert_eq!(pc_get(&p, Some(Category::Labor)), 2.0);
        assert_eq!(pc_get(&p, None), 5.0);
    }
}

/// Picker text for an item: its code, then its description when it has one.
fn item_label(code: &str, description: &str) -> String {
    let d = description.trim();
    if d.is_empty() || d == code {
        code.to_string()
    } else {
        format!("{code}  {d}")
    }
}

#[cfg(test)]
mod item_label_tests {
    use super::item_label;

    #[test]
    fn shows_description_after_code_when_present() {
        assert_eq!(
            item_label("ITEM-1", "Wall framing+GWB"),
            "ITEM-1  Wall framing+GWB"
        );
        assert_eq!(item_label("ITEM-1", "  "), "ITEM-1");
        assert_eq!(item_label("GWB", "GWB"), "GWB");
    }
}
