//! Bid window material rules: container rounding setting, sizes and styles, mixtures and
//! chains for one item, the size or style picker on lines, and the Material swap dialog.
//! The math is in `rea_bid::materials`; the pure edit helpers here are unit tested and
//! the draw functions only call them.

use eframe::egui;
use rea_bid::{
    swap_material, Component, ContainerRound, Estimate, Item, MaterialPrice, MaterialRef, Mixture,
    SwapScope, Variant,
};

use crate::bid_tabs::Edit;

/// UI-only state for item detail and the swap dialog.
#[derive(Default)]
pub struct MatState {
    /// Item shown in the detail panel under the Items grid.
    pub detail: Option<usize>,
    pub swap_open: bool,
    from: MaterialRef,
    to: MaterialRef,
    /// None is the whole bid; Some lists the picked Condition numbers.
    picked: Option<Vec<i64>>,
    report: Vec<String>,
    vname_buf: Option<(usize, String)>,
}

/// Size and style names of item `code`, in order.
pub fn variant_names(est: &Estimate, code: &str) -> Vec<String> {
    est.item(code)
        .map(|i| i.variants.iter().map(|v| v.name.clone()).collect())
        .unwrap_or_default()
}

/// Short text for the Items grid: "2 sizes, mixture of 3, adds 1".
pub fn summary(item: &Item) -> String {
    let mut v = Vec::new();
    if !item.variants.is_empty() {
        v.push(format!("{} sizes", item.variants.len()));
    }
    if let Some(m) = &item.mixture {
        v.push(format!("mixture of {}", m.parts.len()));
    }
    if !item.chain.is_empty() {
        v.push(format!("adds {}", item.chain.len()));
    }
    if v.is_empty() {
        "none".into()
    } else {
        v.join(", ")
    }
}

/// Every reference to (code, old variant) in lines, mixtures and chains, renamed or, with
/// `new` None, cleared back to the item price. Returns how many changed.
fn retarget_variant(est: &mut Estimate, code: &str, old: &str, new: Option<&str>) -> usize {
    let mut n = 0;
    let lines = est
        .conditions
        .iter_mut()
        .flat_map(|c| c.lines.iter_mut())
        .chain(est.assemblies.iter_mut().flat_map(|a| a.lines.iter_mut()));
    for l in lines {
        if l.item == code && l.variant.as_deref() == Some(old) {
            l.variant = new.map(str::to_string);
            n += 1;
        }
    }
    for it in &mut est.items {
        let mix = it.mixture.iter_mut().flat_map(|m| m.parts.iter_mut());
        for p in mix.chain(it.chain.iter_mut()) {
            if p.item == code && p.variant.as_deref() == Some(old) {
                p.variant = new.map(str::to_string);
                n += 1;
            }
        }
    }
    n
}

/// Adds a size or style to item `idx`, named `Size n`, priced like the item
/// (QB-05-072). Returns its name.
pub fn add_variant(est: &mut Estimate, idx: usize) -> Result<String, String> {
    let item = est.items.get_mut(idx).ok_or("no such item")?;
    let name = (1..)
        .map(|n| format!("Size {n}"))
        .find(|n| item.variants.iter().all(|v| &v.name != n))
        .unwrap_or_default();
    item.variants.push(Variant {
        name: name.clone(),
        material: item.material,
        per_hour: None,
    });
    Ok(name)
}

/// Renames a size or style and carries every line and mixture or chain part along.
pub fn rename_variant(est: &mut Estimate, idx: usize, vi: usize, new: &str) -> Result<(), String> {
    let new = new.trim();
    if new.is_empty() {
        return Err("a size or style needs a name".into());
    }
    let item = est.items.get(idx).ok_or("no such item")?;
    let old = item.variants.get(vi).ok_or("no such size")?.name.clone();
    if old == new {
        return Ok(());
    }
    if item.variants.iter().any(|v| v.name == new) {
        return Err(format!("{} already has a size {new}", item.code));
    }
    let code = item.code.clone();
    est.items[idx].variants[vi].name = new.into();
    retarget_variant(est, &code, &old, Some(new));
    Ok(())
}

/// Deletes a size or style; lines and parts that used it go back to the item price.
/// Returns how many uses changed.
pub fn delete_variant(est: &mut Estimate, idx: usize, vi: usize) -> Result<usize, String> {
    let item = est.items.get_mut(idx).ok_or("no such item")?;
    if vi >= item.variants.len() {
        return Err("no such size".into());
    }
    let old = item.variants.remove(vi).name;
    let code = item.code.clone();
    Ok(retarget_variant(est, &code, &old, None))
}

/// Turns item `idx` into a mixture (yield 1, no parts yet) or back into a plain item.
pub fn set_mixture(est: &mut Estimate, idx: usize, on: bool) {
    if let Some(it) = est.items.get_mut(idx) {
        it.mixture = on.then(Mixture::default);
    }
}

/// Adds a part to item `idx`'s mixture (or chain): the first other item, qty 1.
pub fn add_part(est: &mut Estimate, idx: usize, chain: bool) -> Result<(), String> {
    let code = &est.items.get(idx).ok_or("no such item")?.code;
    let other = est
        .items
        .iter()
        .find(|i| &i.code != code)
        .ok_or("add another item first")?
        .code
        .clone();
    let part = Component {
        item: other,
        variant: None,
        qty: 1.0,
    };
    let it = &mut est.items[idx];
    if chain {
        it.chain.push(part);
    } else {
        it.mixture
            .get_or_insert_with(Mixture::default)
            .parts
            .push(part);
    }
    Ok(())
}

/// Runs the swap and returns the report lines (QB-09-002 to QB-09-008).
pub fn run_swap(
    est: &mut Estimate,
    from: &MaterialRef,
    to: &MaterialRef,
    picked: Option<&[i64]>,
) -> Result<Vec<String>, String> {
    let scope = match picked {
        None => SwapScope::All,
        Some([]) => return Err("pick at least one Condition".into()),
        Some(p) => SwapScope::Conditions(p.to_vec()),
    };
    swap_material(est, from, to, &scope)
        .map(|r| r.lines())
        .map_err(|e| e.to_string())
}

fn num(ui: &mut egui::Ui, v: &mut f64, speed: f64) -> bool {
    ui.add(egui::DragValue::new(v).speed(speed).max_decimals(4))
        .changed()
}

/// Container rounding setting, drawn above the Items grid (QB-09-011).
pub fn rounding_combo(ui: &mut egui::Ui, est: &mut Estimate) -> bool {
    let mut ch = false;
    ui.label("Containers");
    egui::ComboBox::from_id_salt("container_round")
        .width(230.0)
        .selected_text(est.options.container_round.label())
        .show_ui(ui, |ui| {
            for r in ContainerRound::ALL {
                ch |= ui
                    .selectable_value(&mut est.options.container_round, r, r.label())
                    .changed();
            }
        })
        .response
        .on_hover_text("Items priced by container can buy whole containers; the extra shows on the Summary and Materials sheet");
    ch
}

/// Price editor: None (item price), per unit or per container.
fn price_editor(ui: &mut egui::Ui, id: (&str, usize), p: &mut Option<MaterialPrice>) -> bool {
    let mut ch = false;
    let kind = match p {
        None => 0,
        Some(MaterialPrice::PerUnit { .. }) => 1,
        Some(MaterialPrice::PerContainer { .. }) => 2,
    };
    let mut k = kind;
    let labels = ["Item price", "Per unit", "Container"];
    egui::ComboBox::from_id_salt(("vprice", id.0, id.1))
        .width(80.0)
        .selected_text(labels[k])
        .show_ui(ui, |ui| {
            for (i, l) in labels.iter().enumerate() {
                ui.selectable_value(&mut k, i, *l);
            }
        });
    if k != kind {
        ch = true;
        *p = match k {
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
    match p {
        Some(MaterialPrice::PerUnit { price, per }) => {
            ch |= num(ui, price, 0.01);
            ui.label("per");
            ch |= num(ui, per, 1.0);
        }
        Some(MaterialPrice::PerContainer { price, units }) => {
            ch |= num(ui, price, 0.01);
            ui.label("units");
            ch |= num(ui, units, 1.0);
        }
        None => {}
    }
    ch
}

/// Item and size picker used by parts and the swap dialog. `none` names the empty size.
fn ref_picker(
    ui: &mut egui::Ui,
    id: (&str, usize),
    items: &[(String, Vec<String>)],
    item: &mut String,
    variant: &mut Option<String>,
    none: &str,
) -> bool {
    let mut ch = false;
    egui::ComboBox::from_id_salt(("ref_item", id.0, id.1))
        .width(110.0)
        .selected_text(item.as_str())
        .show_ui(ui, |ui| {
            for (code, _) in items {
                if ui.selectable_value(item, code.clone(), code).changed() {
                    *variant = None;
                    ch = true;
                }
            }
        });
    let names = items
        .iter()
        .find(|(c, _)| c == item)
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    ui.add_enabled_ui(!names.is_empty(), |ui| {
        egui::ComboBox::from_id_salt(("ref_var", id.0, id.1))
            .width(90.0)
            .selected_text(variant.as_deref().unwrap_or(none))
            .show_ui(ui, |ui| {
                ch |= ui.selectable_value(variant, None, none).changed();
                for n in &names {
                    ch |= ui.selectable_value(variant, Some(n.clone()), n).changed();
                }
            });
    });
    ch
}

fn item_refs(est: &Estimate) -> Vec<(String, Vec<String>)> {
    est.items
        .iter()
        .map(|i| {
            (
                i.code.clone(),
                i.variants.iter().map(|v| v.name.clone()).collect(),
            )
        })
        .collect()
}

/// Size or style picker on a Condition line (QB-05-073). Returns true on change.
pub fn line_variant(
    ui: &mut egui::Ui,
    li: usize,
    names: &[String],
    variant: &mut Option<String>,
) -> bool {
    let mut ch = false;
    ui.add_enabled_ui(!names.is_empty(), |ui| {
        egui::ComboBox::from_id_salt(("line_var", li))
            .width(80.0)
            .selected_text(variant.as_deref().unwrap_or(if names.is_empty() {
                "-"
            } else {
                "Item price"
            }))
            .show_ui(ui, |ui| {
                ch |= ui.selectable_value(variant, None, "Item price").changed();
                for n in names {
                    ch |= ui.selectable_value(variant, Some(n.clone()), n).changed();
                }
            });
    });
    ch
}

enum PartAct {
    Drop { chain: bool, at: usize },
    Add { chain: bool },
}

/// Parts grid for a mixture or a chain.
fn parts_grid(
    ui: &mut egui::Ui,
    salt: &str,
    parts: &mut [Component],
    refs: &[(String, Vec<String>)],
    qty_label: &str,
    chain: bool,
    act: &mut Option<PartAct>,
) -> bool {
    let mut ch = false;
    egui::Grid::new(("parts", salt))
        .num_columns(3)
        .show(ui, |ui| {
            ui.strong("Item and size");
            ui.strong(qty_label);
            ui.label("");
            ui.end_row();
            for (pi, p) in parts.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ch |= ref_picker(
                        ui,
                        (salt, pi),
                        refs,
                        &mut p.item,
                        &mut p.variant,
                        "Item price",
                    );
                });
                ch |= num(ui, &mut p.qty, 0.01);
                if ui.small_button("x").clicked() {
                    *act = Some(PartAct::Drop { chain, at: pi });
                }
                ui.end_row();
            }
        });
    if ui.small_button("+ part").clicked() {
        *act = Some(PartAct::Add { chain });
    }
    ch
}

/// Detail panel for the selected item: sizes and styles, mixture and chain
/// (QB-05-031 to QB-05-034, QB-05-069 to QB-05-085).
pub fn detail_panel(ui: &mut egui::Ui, est: &mut Estimate, st: &mut MatState) -> Edit {
    let mut out = Edit::default();
    let Some(idx) = st.detail.filter(|i| *i < est.items.len()) else {
        st.detail = None;
        return out;
    };
    let refs = item_refs(est);
    ui.separator();
    ui.horizontal(|ui| {
        let it = &est.items[idx];
        ui.strong(format!(
            "{} {} ({})",
            it.code,
            it.description,
            it.uom.label()
        ));
        if ui.small_button("Close").clicked() {
            st.detail = None;
        }
    });
    ui.label("Sizes and styles: each has its own price and, if set, its own production.");
    let mut rename = None;
    let mut drop_v = None;
    let mut part_act = None;
    let item = &mut est.items[idx];
    egui::Grid::new("bid_variants")
        .striped(true)
        .num_columns(4)
        .show(ui, |ui| {
            ui.strong("Name");
            ui.strong("Material price");
            ui.strong("Units per hour");
            ui.label("");
            ui.end_row();
            for (vi, v) in item.variants.iter_mut().enumerate() {
                let mut s = match &st.vname_buf {
                    Some((i, s)) if *i == vi => s.clone(),
                    _ => v.name.clone(),
                };
                let r = ui.add(egui::TextEdit::singleline(&mut s).desired_width(90.0));
                if r.has_focus() {
                    st.vname_buf = Some((vi, s.clone()));
                }
                if r.lost_focus() {
                    st.vname_buf = None;
                    if s != v.name {
                        rename = Some((vi, s));
                    }
                }
                ui.horizontal(|ui| {
                    out.changed |= price_editor(ui, ("v", vi), &mut v.material);
                });
                ui.horizontal(|ui| {
                    let mut own = v.per_hour.is_some();
                    if ui
                        .checkbox(&mut own, "")
                        .on_hover_text("Off: the item's production")
                        .changed()
                    {
                        v.per_hour = own.then(|| item.labor.as_ref().map_or(1.0, |l| l.per_hour));
                        out.changed = true;
                    }
                    if let Some(h) = &mut v.per_hour {
                        out.changed |= num(ui, h, 0.5);
                    }
                });
                if ui.small_button("Delete").clicked() {
                    drop_v = Some(vi);
                }
                ui.end_row();
            }
        });
    if ui.small_button("+ size or style").clicked() {
        match add_variant(est, idx) {
            Ok(n) => {
                out.changed = true;
                out.msg = Some(Ok(format!("Added size {n}")));
            }
            Err(e) => out.msg = Some(Err(e)),
        }
    }
    let item = &mut est.items[idx];
    ui.separator();
    let mut mix_on = item.mixture.is_some();
    if ui
        .checkbox(
            &mut mix_on,
            "Mixture: made of other items per a yield (replaces the item price)",
        )
        .changed()
    {
        set_mixture(est, idx, mix_on);
        out.changed = true;
    }
    let item = &mut est.items[idx];
    if let Some(m) = &mut item.mixture {
        ui.horizontal(|ui| {
            ui.label(format!("Yield ({})", item.uom.label()));
            out.changed |= num(ui, &mut m.yield_qty, 1.0);
        });
        out.changed |= parts_grid(
            ui,
            "mix",
            &mut m.parts,
            &refs,
            "Qty per yield",
            false,
            &mut part_act,
        );
    }
    ui.separator();
    ui.label(format!(
        "Chain: items added per 1 {} of this item (material only)",
        item.uom.label()
    ));
    out.changed |= parts_grid(
        ui,
        "chain",
        &mut item.chain,
        &refs,
        "Qty per unit",
        true,
        &mut part_act,
    );
    if let Some((vi, s)) = rename {
        match rename_variant(est, idx, vi, &s) {
            Ok(()) => {
                out.changed = true;
                out.msg = Some(Ok(format!("Size is now {}", s.trim())));
            }
            Err(e) => out.msg = Some(Err(e)),
        }
    }
    if let Some(vi) = drop_v {
        match delete_variant(est, idx, vi) {
            Ok(n) => {
                out.changed = true;
                out.msg = Some(Ok(format!(
                    "Deleted size; {n} use(s) back to the item price"
                )));
            }
            Err(e) => out.msg = Some(Err(e)),
        }
    }
    match part_act {
        Some(PartAct::Add { chain }) => match add_part(est, idx, chain) {
            Ok(()) => out.changed = true,
            Err(e) => out.msg = Some(Err(e)),
        },
        Some(PartAct::Drop { chain, at }) => {
            let it = &mut est.items[idx];
            if chain {
                if at < it.chain.len() {
                    it.chain.remove(at);
                }
            } else if let Some(m) = &mut it.mixture {
                if at < m.parts.len() {
                    m.parts.remove(at);
                }
            }
            out.changed = true;
        }
        None => {}
    }
    out
}

/// The Material swap dialog (QB-09-002 to QB-09-008, QB-02-052).
pub fn swap_window(ctx: &egui::Context, est: &mut Estimate, st: &mut MatState) -> Edit {
    let mut out = Edit::default();
    if !st.swap_open {
        return out;
    }
    let refs = item_refs(est);
    if refs.is_empty() {
        st.swap_open = false;
        return out;
    }
    for r in [&mut st.from, &mut st.to] {
        if !refs.iter().any(|(c, _)| *c == r.item) {
            r.item = refs[0].0.clone();
            r.variant = None;
        }
    }
    let mut open = st.swap_open;
    egui::Window::new("Material swap")
        .open(&mut open)
        .resizable(true)
        .default_width(520.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Replace");
                ref_picker(
                    ui,
                    ("swap_from", 0),
                    &refs,
                    &mut st.from.item,
                    &mut st.from.variant,
                    "Any size",
                );
            });
            ui.horizontal(|ui| {
                ui.label("With");
                ref_picker(
                    ui,
                    ("swap_to", 0),
                    &refs,
                    &mut st.to.item,
                    &mut st.to.variant,
                    "Item price",
                );
            });
            ui.label(
                "Quantity, method, production and section stay; both items need the same unit.",
            );
            let mut all = st.picked.is_none();
            ui.horizontal(|ui| {
                ui.radio_value(&mut all, true, "Whole bid");
                ui.radio_value(&mut all, false, "Picked Conditions");
            });
            if all {
                st.picked = None;
            } else {
                let picked = st.picked.get_or_insert_with(Vec::new);
                egui::ScrollArea::vertical()
                    .id_salt("swap_conds")
                    .max_height(140.0)
                    .show(ui, |ui| {
                        for c in &est.conditions {
                            let mut on = picked.contains(&c.number);
                            if ui
                                .checkbox(&mut on, format!("{} {}", c.number, c.name))
                                .changed()
                            {
                                if on {
                                    picked.push(c.number);
                                } else {
                                    picked.retain(|n| *n != c.number);
                                }
                            }
                        }
                    });
            }
            if ui.button("Swap and reprice").clicked() {
                match run_swap(est, &st.from, &st.to, st.picked.as_deref()) {
                    Ok(lines) => {
                        let changed = lines.len() > 1;
                        out.changed |= changed;
                        out.msg = Some(Ok(lines.last().cloned().unwrap_or_default()));
                        st.report = lines;
                    }
                    Err(e) => {
                        out.msg = Some(Err(e.clone()));
                        st.report = vec![e];
                    }
                }
            }
            if !st.report.is_empty() {
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("swap_report")
                    .max_height(180.0)
                    .show(ui, |ui| {
                        for l in &st.report {
                            ui.label(l);
                        }
                    });
            }
        });
    st.swap_open = open;
    out
}

/// The material bill on the Summary: needed, containers, bought, extra and cost per item
/// and size, mixtures exploded (QB-09-011).
pub fn bill_view(ui: &mut egui::Ui, bill: &[rea_bid::MaterialTotal]) {
    if bill.is_empty() {
        return;
    }
    ui.separator();
    egui::CollapsingHeader::new(format!("Materials ({})", bill.len()))
        .id_salt("bid_bill")
        .show(ui, |ui| {
            egui::Grid::new("bid_bill_rows")
                .striped(true)
                .num_columns(7)
                .show(ui, |ui| {
                    for h in [
                        "Item",
                        "Description",
                        "Needed",
                        "Containers",
                        "Bought",
                        "Extra",
                        "Material",
                    ] {
                        ui.strong(h);
                    }
                    ui.end_row();
                    for t in bill {
                        ui.label(&t.item);
                        ui.label(&t.description);
                        ui.label(format!("{:.2} {}", t.qty, t.uom.label()));
                        ui.label(t.containers.map_or(String::new(), |c| format!("{c:.2}")));
                        ui.label(format!("{:.2}", t.bought_qty));
                        ui.label(if t.extra_qty.abs() < 1e-9 {
                            String::new()
                        } else {
                            format!("{:.2}", t.extra_qty)
                        });
                        ui.label(crate::bid_ui::money(t.cost));
                        ui.end_row();
                    }
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bid_ui::tests::tiny;
    use rea_bid::Line;

    fn with_sizes() -> Estimate {
        let mut e = tiny();
        e.conditions[0].quantities[0] = 100.0;
        add_variant(&mut e, 0).unwrap();
        add_variant(&mut e, 0).unwrap();
        e.items[0].variants[1].material = Some(MaterialPrice::PerUnit {
            price: 2.0,
            per: 1.0,
        });
        e
    }

    /// QB-05-072: new sizes get unique names and the item price.
    #[test]
    fn add_variant_names_and_prices() {
        let e = with_sizes();
        assert_eq!(variant_names(&e, "TRK"), vec!["Size 1", "Size 2"]);
        assert_eq!(e.items[0].variants[0].material, e.items[0].material);
        assert_eq!(summary(&e.items[0]), "2 sizes");
    }

    /// Renaming a size carries lines, assemblies and parts; duplicates are refused.
    #[test]
    fn rename_variant_carries_uses() {
        let mut e = with_sizes();
        e.conditions[0].lines[0].variant = Some("Size 2".into());
        e.assemblies.push(rea_bid::Assembly {
            name: "A".into(),
            lines: vec![Line {
                variant: Some("Size 2".into()),
                ..Line::new("TRK")
            }],
        });
        rename_variant(&mut e, 0, 1, "20 ga").unwrap();
        assert_eq!(e.conditions[0].lines[0].variant.as_deref(), Some("20 ga"));
        assert_eq!(e.assemblies[0].lines[0].variant.as_deref(), Some("20 ga"));
        assert!(rename_variant(&mut e, 0, 0, "20 ga").is_err());
        assert!(rename_variant(&mut e, 0, 0, " ").is_err());
        assert!(e.price().is_ok());
    }

    /// Deleting a size sends its lines back to the item price, so the bid still prices.
    #[test]
    fn delete_variant_clears_uses() {
        let mut e = with_sizes();
        e.conditions[0].lines[0].variant = Some("Size 2".into());
        assert_eq!(delete_variant(&mut e, 0, 1).unwrap(), 1);
        assert_eq!(e.conditions[0].lines[0].variant, None);
        assert!(e.price().is_ok());
        assert!(delete_variant(&mut e, 0, 5).is_err());
    }

    /// Mixture and chain parts pick another item; a lone item cannot have parts.
    #[test]
    fn parts_need_another_item() {
        let mut e = tiny();
        assert!(add_part(&mut e, 0, false).is_err());
        let mut mud = e.items[0].clone();
        mud.code = "MUD".into();
        e.items.push(mud);
        set_mixture(&mut e, 0, true);
        add_part(&mut e, 0, false).unwrap();
        add_part(&mut e, 0, true).unwrap();
        assert_eq!(e.items[0].mixture.as_ref().unwrap().parts[0].item, "MUD");
        assert_eq!(e.items[0].chain[0].item, "MUD");
        assert_eq!(summary(&e.items[0]), "mixture of 1, adds 1");
        set_mixture(&mut e, 0, false);
        assert!(e.items[0].mixture.is_none());
    }

    /// QB-05-004: renaming an item carries mixture and chain parts; deleting it drops them.
    #[test]
    fn item_rename_and_delete_reach_parts() {
        let mut e = tiny();
        let mut mud = e.items[0].clone();
        mud.code = "MUD".into();
        e.items.push(mud);
        add_part(&mut e, 0, false).unwrap();
        add_part(&mut e, 0, true).unwrap();
        crate::bid_edit::rename_item(&mut e, 1, "MUD2").unwrap();
        assert_eq!(e.items[0].mixture.as_ref().unwrap().parts[0].item, "MUD2");
        assert_eq!(e.items[0].chain[0].item, "MUD2");
        crate::bid_edit::delete_item(&mut e, 1).unwrap();
        assert!(e.items[0].mixture.as_ref().unwrap().parts.is_empty());
        assert!(e.items[0].chain.is_empty());
        assert!(e.price().is_ok());
    }

    /// QB-09-008: swap one size to another through the dialog helper.
    #[test]
    fn swap_reports_and_reprices() {
        let mut e = with_sizes();
        let before = e.price().unwrap().bid_total;
        let lines = run_swap(
            &mut e,
            &MaterialRef::new("TRK", None),
            &MaterialRef::new("TRK", Some("Size 2")),
            None,
        )
        .unwrap();
        assert_eq!(lines.len(), 2);
        assert!(e.price().unwrap().bid_total > before);
        assert!(run_swap(
            &mut e,
            &MaterialRef::new("TRK", None),
            &MaterialRef::new("TRK", None),
            Some(&[]),
        )
        .is_err());
    }
}
