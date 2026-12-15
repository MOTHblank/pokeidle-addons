//! Game-side automation settings editor using existing native worker snapshots.
use super::{automation_badge, draw_native_missing_panel, egui, format_number,
    localize_status, tr, tr_dynamic, AutomationDraft, ControllerApp, GameCommand,
    PanelTab, RichText, DIM, MUTED, PANEL, PANEL_ALT, TEXT, WARN};

pub(super) fn draw_game_automation_contents(app: &mut ControllerApp, ui: &mut egui::Ui) {
    let index = app.workspace.automation_account;
    if app.runtimes[index].game.native.is_none() {
        draw_native_missing_panel(app,ui,Some(index),
            tr("Start this account to manage game settings"));
        return;
    }
    let (snapshot, view) = {
        let native = app.runtimes[index].game.native.as_ref().expect("checked above");
        (native.snapshot(), native.hunt_snapshot())
    };
    if let Some(automation) = view.automation.as_ref() {
        if !app.runtimes[index].automation.automation_draft.initialized {
            app.runtimes[index].automation.automation_draft=AutomationDraft::from_server(automation);
        }
        let mut commands:Vec<(String,serde_json::Value)>=Vec::new();
        let can_edit=snapshot.phase=="Online" &&
            snapshot.native_automation.pending_field.is_none();
        egui::Frame::new().fill(PANEL).corner_radius(10.0)
            .inner_margin(egui::Margin::same(12)).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("Game automation")).size(crate::app::typography::BODY).strong().color(TEXT));
                if ui.small_button(tr("Reload game settings")).clicked() {
                    app.runtimes[index].automation.automation_draft=AutomationDraft::from_server(automation);
                }
                if let Some(field)=snapshot.native_automation.pending_field.as_deref() {
                    ui.label(RichText::new(format!("{}: {field}",tr("Awaiting confirmation")))
                        .size(crate::app::typography::CAPTION).color(WARN));
                }
                ui.label(RichText::new(format!("{}: {} · {}: {}",
                    tr("Confirmed"),snapshot.native_automation.confirmed,
                    tr("Queued"),snapshot.native_automation.queued))
                    .size(crate::app::typography::CAPTION).color(DIM));
            });
            if let Some(error)=snapshot.native_automation.error.as_deref(){
                ui.label(RichText::new(tr_dynamic(localize_status(error.to_owned()))).size(crate::app::typography::CAPTION).color(WARN));
            }
            ui.label(RichText::new(tr(
                "Changes only take effect after PokéIdle confirms them."
            )).size(crate::app::typography::CAPTION).color(DIM));
            ui.add_space(8.0);
            ui.label(RichText::new(tr("Recovery & selling")).size(crate::app::typography::SECONDARY).strong().color(MUTED));
            ui.horizontal_wrapped(|ui| {
                for (key, label) in [
                    ("autoPotion", "Auto Potion"),
                    ("autoRevive", "Auto Revive"),
                    ("autoVoltarHunt", "Return to Hunt"),
                ] {
                    if let Some(current)=automation.get(key).and_then(serde_json::Value::as_bool) {
                        let mut enabled=current;
                        if ui.add_enabled(can_edit,
                            egui::Checkbox::new(&mut enabled,tr(label))).changed() {
                            commands.push((key.into(),serde_json::json!(enabled)));
                        }
                    }
                }
                let mut auto_sell = automation.get("autoVendaDepot")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                if ui.add_enabled(can_edit,
                    egui::Checkbox::new(&mut auto_sell, tr("Auto Sell"))).changed() {
                    commands.push(("autoVendaDepot".into(), serde_json::json!(auto_sell)));
                }
            });
            ui.add_space(5.0);
            let colecao = crate::native_automation::effective_auto_colecao(automation);
            ui.label(RichText::new(tr("Pokémon protection")).size(crate::app::typography::SECONDARY).strong().color(MUTED));
            ui.horizontal_wrapped(|ui| {
                for (line, label) in [
                    ("lendario", "Lock Legendary"),
                    ("shiny", "Lock Shiny"),
                    ("pot", "Lock Potency"),
                    ("nota", "Lock Grade"),
                    ("potencial", "Lock Potential"),
                ] {
                    let current = colecao.get(line)
                        .and_then(|l| l.get("on"))
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    let mut enabled = current;
                    if ui.add_enabled(can_edit,
                        egui::Checkbox::new(&mut enabled, tr(label))).changed() {
                        let mut updated = colecao.clone();
                        if let Some(entry) = updated.get_mut(line)
                            .and_then(serde_json::Value::as_object_mut) {
                            entry.insert("on".into(), serde_json::Value::Bool(enabled));
                            commands.push(("autoColecao".into(), updated));
                        }
                    }
                }
            });
            ui.add_space(10.0);
            let draft=&mut app.runtimes[index].automation.automation_draft;
            ui.horizontal_wrapped(|ui| {
                if automation.get("hpLimiar").is_some() {
                    ui.label(tr("Potion HP threshold (%)"));
                    ui.add(egui::DragValue::new(&mut draft.hp_limit)
                        .range(0.0..=100.0).speed(0.5));
                    if ui.add_enabled(can_edit,egui::Button::new(tr("Apply HP"))).clicked() {
                        commands.push(("hpLimiar".into(),serde_json::json!(draft.hp_limit)));
                    }
                }
                ui.label(tr("Minimum lock grade"));
                ui.add(egui::DragValue::new(&mut draft.lock_grade)
                    .range(0.0..=10.0).speed(0.1));
                if ui.add_enabled(can_edit,egui::Button::new(tr("Apply grade"))).clicked() {
                    let mut updated = colecao.clone();
                    if let Some(nota) = updated.get_mut("nota")
                        .and_then(serde_json::Value::as_object_mut) {
                        nota.insert("min".into(), serde_json::json!(draft.lock_grade));
                        commands.push(("autoColecao".into(), updated));
                    }
                }
            });
        });
        for (field,value) in commands {
            if let Err(error)=app.runtimes[index].game.native.as_ref().expect("checked above").send_command(GameCommand::SetAutomation {field,value}) {
                app.status=format!("Server automation: {error}");
                app.status_error=true;
            }
        }
        ui.add_space(10.0);
    } else {
        ui.label(RichText::new(tr("Loading game automation settings"))
            .size(crate::app::typography::SECONDARY).color(WARN));
    }
    let restock = &snapshot.native_restock;
    egui::Frame::new().fill(PANEL_ALT).corner_radius(10.0)
        .inner_margin(egui::Margin::same(12)).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("Restock details"))
                    .size(crate::app::typography::BODY).strong().color(TEXT));
                automation_badge(ui, "Restock", &restock.phase,
                    restock.enabled && restock.phase == "Stock OK");
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{} {} · {} {}", restock.ordered, tr("ordered"),
                    restock.confirmed, tr("confirmed")));
                if restock.pending { ui.label(RichText::new(tr("Pending")).color(WARN)); }
                if let Some(order) = restock.last_order.as_deref() {
                    ui.label(RichText::new(order).size(crate::app::typography::CAPTION).color(MUTED));
                }
            });
            if let Some(error) = restock.last_error.as_deref() {
                ui.label(RichText::new(tr(error)).size(crate::app::typography::CAPTION).color(WARN));
            }
            ui.add_space(8.0);
            for rule in &restock.rules {
                ui.horizontal_wrapped(|ui| {
                    let below_target=rule.current.is_some_and(|stock|stock<rule.low);
                    ui.label(RichText::new(&rule.name).size(crate::app::typography::SECONDARY).strong()
                        .color(if below_target{WARN}else{TEXT}))
                        .on_hover_text(tr_dynamic(format!("Item #{}",rule.id)));
                    ui.label(RichText::new(format!(
                        "{} {} / {} · {} {}",
                        rule.current.map(|n|n.to_string()).unwrap_or_else(||"—".into()),
                        tr("in stock"),rule.target,
                        tr("buy at"),rule.low
                    )).size(crate::app::typography::CAPTION).color(DIM));
                    let price = rule.price.map(|n|format!("{} gold",format_number(n)))
                        .unwrap_or_else(||tr("Price unavailable").into());
                    ui.label(RichText::new(format!("{} · {}",price,rule.price_source))
                        .size(crate::app::typography::CAPTION).color(if rule.price.is_some() { MUTED } else { WARN }));
                });
            }
            if restock.enabled && restock.rules.is_empty() {
                ui.label(RichText::new(tr("No valid restock rules configured"))
                    .size(crate::app::typography::CAPTION).color(WARN));
            }
        });
    ui.add_space(10.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(tr("Restock is configured on each Overview account card"))
            .size(crate::app::typography::SECONDARY).color(MUTED));
        if ui.small_button(tr("Open restock on Overview")).clicked() {
            app.workspace.restock_open[index] = true;
            app.workspace.selected_details = None;
            app.workspace.panel_tab = PanelTab::Overview;
        }
    });
}

