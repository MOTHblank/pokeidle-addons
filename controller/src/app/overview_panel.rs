//! Native account overview, live summaries and session history presentation.
use super::*;
use crate::native_boss::{BossEntry, BossView};
use super::ui_icons::{self,Icon};

// One coherent per-account sample is shared by the overview totals, status
// projection and card widgets. Without this, a four-account dashboard clones
// each potentially large HuntView several times per redraw.
pub(super) struct OverviewAccountSample {
    pub(super) health: Health,
    pub(super) view: Option<HuntView>,
    pub(super) boss: Option<BossView>,
    pub(super) native: Option<crate::native_background::NativeSnapshot>,
}

impl OverviewAccountSample {
    pub(super) fn capture(slot: &GameSlot) -> Self {
        let native = slot.native.as_ref().map(|session| session.snapshot());
        let view = slot.native.as_ref().map(|session| session.hunt_snapshot());
        let boss = slot.native.as_ref().map(|session| session.boss_snapshot());
        let health = slot.health_with_native(native.as_ref().zip(view.as_ref()));
        Self { health, view, boss, native }
    }
}

#[derive(Default)]
pub(super) struct OverviewTotals {
    online: usize,
    xp_h: f64,
    xp_samples: usize,
    gold_h: f64,
    gold_samples: usize,
    gold: u64,
    gold_balances: usize,
    gems: u64,
    gem_balances: usize,
}

// Only confirmed live snapshots contribute. Offline accounts are not assumed
// to have zero balances; these totals explicitly describe online balances.
pub(super) fn collect_overview_totals(
    app: &mut ControllerApp,
    profiles: &[usize],
    samples: &[Option<OverviewAccountSample>; 4],
) -> OverviewTotals {
    let mut result = OverviewTotals::default();
    for &index in profiles {
        let sample = samples[index].as_ref().expect("enabled account sampled");
        let health = &sample.health;
        let running = app.runtimes[index].game.is_running();
        if !running || !health.logged_in || !health.bridge_snapshot_ok ||
            (app.runtimes[index].game.native.is_none() && !health.telemetry_is_fresh()) {
            continue;
        }
        result.online += 1;
        if let (Some(view), Some(snapshot)) = (sample.view.as_ref(), sample.native.as_ref()) {
            if view.measurements.valid_trainer {
                result.xp_h += view.measurements.trainer_xp_h;
                result.xp_samples += 1;
            }
            if view.measurements.valid_gold {
                result.gold_h += view.measurements.gold_net_h;
                result.gold_samples += 1;
            }
            if let Some(value) = view.gold.or(snapshot.gold) {
                result.gold = result.gold.saturating_add(value);
                result.gold_balances += 1;
            }
            if let Some(value) = view.orbs.or(snapshot.orbs) {
                result.gems = result.gems.saturating_add(value);
                result.gem_balances += 1;
            }
        } else {
            if let Some(rate) = app.runtimes[index].telemetry.xp_rates.observe(health) {
                result.xp_h += rate;
                result.xp_samples += 1;
            }
            // Gold/h is not provided as an observed browser rate; do not
            // silently include Hunt Atlas estimates in a measured total.
            result.gold = result.gold.saturating_add(health.gold);
            result.gems = result.gems.saturating_add(health.orbs);
            result.gold_balances += 1;
            result.gem_balances += 1;
        }
    }
    result
}

pub(super) fn draw_overview_totals(ui: &mut egui::Ui, totals: &OverviewTotals) {
    let entries = [
        (Icon::Spark, "XP/h total", if totals.xp_samples > 0 {
            format_hunt_amount(totals.xp_h)
        } else { "—".into() }, ACCENT),
        (Icon::DiamondOutline, "Gold/h total", if totals.gold_samples > 0 {
            format_hunt_amount(totals.gold_h)
        } else { "—".into() }, WARN),
        (Icon::Dot, "Online accounts", format!("{}/4", totals.online), GOOD),
        (Icon::Diamond, "Live gold", if totals.gold_balances > 0 {
            format_number(totals.gold)
        } else { "—".into() }, WARN),
        (Icon::DiamondOutline, "Live gems", if totals.gem_balances > 0 {
            format_number(totals.gems)
        } else { "—".into() }, ACCENT),
    ];
    let gap = 8.0;
    let available = ui.available_width();
    let columns = if available >= 900.0 { 5 }
        else if available >= 550.0 { 3 } else { 2 };
    let tile_width = ((available - gap * (columns - 1) as f32) / columns as f32).max(90.0);
    for chunk in entries.chunks(columns) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (symbol, label, value, color) in chunk {
                ui.allocate_ui_with_layout(egui::vec2(tile_width, 0.0),
                    Layout::top_down(Align::Min), |ui| {
                        egui::Frame::new().fill(PANEL)
                            .stroke(Stroke::new(1.0, BORDER))
                            .corner_radius(9.0).inner_margin(10.0)
                            .show(ui, |ui| {
                                ui.set_width((tile_width - 20.0).max(70.0));
                                ui.horizontal(|ui| {
                                    ui_icons::show(ui,*symbol,15.0,*color);
                                    ui.add(egui::Label::new(
                                        RichText::new(tr(label)).size(crate::app::typography::CAPTION).color(MUTED)
                                    ).truncate());
                                });
                                ui.add(egui::Label::new(
                                    RichText::new(value).size(crate::app::typography::METRIC).strong().color(TEXT)
                                ).truncate());
                            });
                    });
            }
        });
        ui.add_space(7.0);
    }
    ui.label(RichText::new(tr(
        "Verified online balances only; unavailable accounts are not counted."
    )).size(crate::app::typography::MICRO).color(DIM))
        .on_hover_text(tr("Rates are measured, never projected; unavailable data stays blank."));
}

/// Current game inventory (server quantities) and separately battle-acquired
/// drops. Shop purchases are never labeled as loot.
pub(super) fn request_item_catalog(app:&mut ControllerApp) {
    if app.inventory_catalog.is_none() && app.inventory_catalog_error.is_none() &&
        !app.inventory_catalog_busy {
        app.inventory_catalog_busy=true;
        let tx=app.inventory_catalog_tx.clone();
        std::thread::Builder::new()
            .name("moth-inventory-catalog-load".into())
            .spawn(move || {
                let result=std::panic::catch_unwind(native_items::load)
                    .unwrap_or_else(|_|Err("Item catalog loader panicked".into()));
                let _=tx.send(result);
            })
            .expect("could not start inventory catalog loader");
    }
}
/// Offline pages should offer one useful next action instead of leaving an
/// almost entirely empty workspace. Authentication is never inferred complete.
pub(super) fn draw_native_missing_panel(
    app:&mut ControllerApp,
    ui:&mut egui::Ui,
    selected:Option<usize>,
    purpose:&str,
) {
    egui::Frame::new().fill(PANEL_ALT).corner_radius(8.0)
        .inner_margin(egui::Margin::same(12)).show(ui,|ui|{
            ui.label(RichText::new(purpose).size(crate::app::typography::BODY).strong().color(TEXT));
            if let Some(index)=selected {
                let profile=app.runtimes[index].game.profile;
                let running=app.runtimes[index].game.is_running();
                let name=app.account_name(profile);
                ui.label(RichText::new(format!("{} · {}",name,
                    if running { tr("Waiting for sign-in") }
                    else { tr("Account is stopped") }))
                    .size(crate::app::typography::SECONDARY).color(if running { WARN } else { DIM }));
                ui.horizontal_wrapped(|ui|{
                    if ui.add_enabled(!running,egui::Button::new(tr("Start account")))
                        .clicked() {
                        app.launch_one(profile);
                    }
                    if ui.small_button(tr("Account settings")).clicked() {
                        app.workspace.panel_tab=PanelTab::Accounts;
                    }
                });
            } else {
                ui.label(RichText::new(tr("Choose an account to get started"))
                    .size(crate::app::typography::SECONDARY).color(DIM));
                ui.horizontal_wrapped(|ui|{
                    if ui.small_button(tr("Launch enabled accounts")).clicked() {
                        app.launch_enabled();
                    }
                    if ui.small_button(tr("Manage accounts")).clicked() {
                        app.workspace.panel_tab=PanelTab::Accounts;
                    }
                });
            }
        });
}

pub(super) fn format_hunt_amount(value: f64) -> String {
    if !value.is_finite() { return "—".into(); }
    let negative = if value < 0.0 { "-" } else { "" };
    let num = value.abs();
    if num >= 1_000_000_000.0 { format!("{negative}{:.2}B", num / 1_000_000_000.0) }
    else if num >= 1_000_000.0 { format!("{negative}{:.2}M", num / 1_000_000.0) }
    else if num >= 1_000.0 { format!("{negative}{:.1}K", num / 1_000.0) }
    else { format!("{negative}{num:.0}") }
}

fn pvp_rank_text(status: &crate::native_pvp::PvpStatus) -> Option<String> {
    let rank = status.rank.as_ref()?;
    let placement_matches = status.placement_matches.unwrap_or(5);
    if rank.matches.is_some_and(|matches| matches < placement_matches) {
        let matches = rank.matches.unwrap_or(0);
        return Some(if pt_br() {
            format!("Não classificado · {matches}/{placement_matches}")
        } else {
            format!("Unranked · {matches}/{placement_matches}")
        });
    }

    let tier = match (pt_br(), rank.tier_id.as_str()) {
        (true, "bronze") => "Bronze",
        (true, "prata") => "Prata",
        (true, "ouro") => "Ouro",
        (true, "platina") => "Platina",
        (true, "diamante") => "Diamante",
        (true, "mestre") => "Mestre",
        (true, "graomestre") => "Grão Mestre",
        (true, "challenger") => "Challenger",
        (false, "bronze") => "Bronze",
        (false, "prata") => "Silver",
        (false, "ouro") => "Gold",
        (false, "platina") => "Platinum",
        (false, "diamante") => "Diamond",
        (false, "mestre") => "Master",
        (false, "graomestre") => "Grandmaster",
        (false, "challenger") => "Challenger",
        (_, other) => other,
    };
    let label = rank.division_num.as_deref()
        .filter(|division| !division.is_empty())
        .map_or_else(|| tier.to_owned(), |division| format!("{tier} {division}"));
    Some(format!("{label} · {} PR", format_number(rank.points)))
}

fn overview_trainer_level_label(running: bool, player_level: u32) -> Option<String> {
    (running && player_level > 0).then(|| format!("Lv. {player_level}"))
}

const DEPOT_WARNING_THRESHOLD: usize = 4_000;

/// Match the game's depot counter: party slots and Pokémon protected in the
/// collection (automation.pokemonTravado) are separate from the depot.
/// The overview already owns an authoritative roster snapshot; no new poll.
fn overview_depot_warning_count(view: Option<&HuntView>) -> Option<usize> {
    let view = view.filter(|view| view.roster_ready)?;
    if view.pokemon_roster.len() < DEPOT_WARNING_THRESHOLD {
        return None;
    }
    let collection: std::collections::HashSet<u64> = view.automation.as_ref()
        .and_then(|automation| automation.get("pokemonTravado"))
        .and_then(serde_json::Value::as_array)
        .into_iter().flatten()
        .filter_map(|id| id.as_u64().or_else(|| id.as_str()?.parse().ok()))
        .collect();
    let count = view.pokemon_roster.iter()
        .filter(|pokemon| pokemon.slot.is_none() && !collection.contains(&pokemon.id))
        .count();
    (count >= DEPOT_WARNING_THRESHOLD).then_some(count)
}

// Hunt Atlas lives in a dedicated child module, sharing the native state and
// rendering primitives without pulling browser JavaScript into the controller.
/// At-a-glance card: keep the operational summary visible for every enabled
/// account, independently of the much longer optional diagnostics panel.
pub(super) fn draw_overview_card(
    app: &mut ControllerApp, ui: &mut egui::Ui, index: usize, width: f32,
    sample: &OverviewAccountSample,
) {
    ui.set_width(width);
    let profile = app.runtimes[index].game.profile;
    let health = &sample.health;
    let running = app.runtimes[index].game.is_running();
    let native_view = sample.view.as_ref();
    let boss_view = sample.boss.as_ref();
    let depot_warning = overview_depot_warning_count(native_view)
        .map(|count| format!("{}: {}", tr("Pokémon in depot"), format_number(count as u64)));
    let needs_reference = boss_view.and_then(overview_boss_key).is_some()
        || native_view.and_then(|v| v.active_pokemon.as_ref())
            .is_some_and(|p| p.grade.is_none());
    if needs_reference && app.hunt_reference.is_none() {
        super::boss_panel::ensure_boss_combat_reference(app);
    }
    let account_name = native_view
        .and_then(|view| view.account_nick.as_deref())
        .filter(|name| !name.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| app.account_name(profile));
    let xp_per_hour = if let Some(view) = native_view {
        if view.measurements.valid_trainer { Some(view.measurements.trainer_xp_h) } else { None }
    } else if running {
        app.runtimes[index].telemetry.xp_rates.observe(health)
    } else {
        app.runtimes[index].telemetry.xp_rates = XpRateTracker::default();
        None
    };
    // Bridge inactivity checks require Firefox telemetry; native battle
    // receipts are assessed independently by the Hunts panel.
    let idle_warning = if app.runtimes[index].game.native.is_some() {
        app.runtimes[index].telemetry.idle_progress = IdleProgressTracker::default();
        false
    } else { app.idle_warning_for(index, health) };
    // Only authentication/setup issues belong on the dashboard.
    // Only actual account sign-in problems appear here.
    let needs_setup = !app.runtimes[index].telemetry.account_setup.setup_complete
        && app.runtimes[index].game.native.is_none();
    // The authenticated game socket supplies the data directly. Browser
    // sampling intervals must not hide its last confirmed snapshot.
    let fresh = running && (health.telemetry_is_fresh()
        || sample.native.as_ref().is_some_and(|state|
            state.phase == "Online" && state.last_received.is_some()
        ));
    let repair_available = monitor_repair_available(
        running,
        health.last_error.as_deref(),
        app.runtimes[index].game.orphaned_pid.is_some() && app.runtimes[index].game.monitor.is_none(),
    );

    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, if app.workspace.selected_details == Some(index) { ACCENT } else { BORDER }))
        .corner_radius(12.0)
        .inner_margin(12.0)
        .show(ui, |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let expanded = app.workspace.selected_details == Some(index);
                let label = tr(if expanded { "Hide details" } else { "Show details" });
                if ui.small_button(label).clicked() {
                    app.workspace.selected_details = if expanded { None } else { Some(index) };
                    if !expanded { app.select_workspace_account(index); }
                }
                // Reserve the warning text before the name so that even
                // long account names cannot push the warning off the card.
                if let Some(tooltip) = depot_warning.as_ref() {
                    ui.add(egui::Label::new(
                        RichText::new(tr("Depot almost full"))
                            .size(crate::app::typography::CAPTION).strong().color(BAD)
                    ).truncate()).on_hover_text(tooltip);
                }
                // Name and trainer level occupy the remaining header space.
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if let Some(tooltip) = depot_warning.as_ref() {
                        ui_icons::show(ui, Icon::Warning, 16.0, WARN)
                            .on_hover_text(tooltip);
                    }
                    let level = overview_trainer_level_label(running, health.player_level);
                    let name_limit = if level.is_some() { 15 } else { 21 };
                    let name = compact_text(&account_name, name_limit);
                    let mut title = egui::text::LayoutJob::default();
                    title.append(&name, 0.0, egui::TextFormat {
                        font_id: egui::FontId::proportional(crate::app::typography::CARD_TITLE),
                        color: TEXT,
                        ..Default::default()
                    });
                    if let Some(level) = level.as_ref() {
                        title.append(&format!("  {level}"), 0.0, egui::TextFormat {
                            font_id: egui::FontId::proportional(crate::app::typography::CAPTION),
                            color: MUTED,
                            ..Default::default()
                        });
                    }
                    ui.add(egui::Label::new(title).truncate()).on_hover_text(
                        match level {
                            Some(level) => format!("{} · {}: {}", account_name, tr("Trainer level"), level.trim_start_matches("Lv. ")),
                            None => account_name.clone(),
                        });
                });
            });
            ui.add_space(3.0);
            ui.horizontal_wrapped(|ui| {
                status_badge(ui, health, running);
                ui.label(RichText::new(if app.runtimes[index].game.native.is_some() {
                    tr("PokéIdle")
                } else if running { "Firefox" } else { tr("Offline") })
                    .size(crate::app::typography::CAPTION).color(DIM));
                if fresh {
                    if let Some(view) = native_view {
                        if view.bonuses.vip_active {
                            ui.label(RichText::new("VIP").size(crate::app::typography::CAPTION).strong().color(WARN));
                        }
                        if view.bonuses.guild_boost_active {
                            let guild_boost = if pt_br() { "Guilda +10%" } else { "Guild +10%" };
                            ui.label(RichText::new(guild_boost).size(crate::app::typography::CAPTION).color(GOOD));
                        }
                        for (label, percent, known) in [
                            ("Twitch", view.bonuses.twitch_pct, view.bonuses.twitch_known),
                            ("Kick", view.bonuses.kick_xp_pct, true),
                            (tr("Guild"), view.bonuses.guild_pct, view.bonuses.guild_known),
                            ("Event", view.bonuses.trainer_event_pct, view.bonuses.trainer_event_known),
                        ] {
                            if known && percent > 0.0 {
                                ui.label(RichText::new(format!("{label} +{percent:.0}%"))
                                    .size(crate::app::typography::CAPTION).color(GOOD));
                            }
                        }
                    }
                }
            });
            ui.add_space(8.0);

            // Preserve the last confirmed account snapshot through a temporary
            // transport outage. Never portray it as fresh live activity.
            if !fresh && native_view.is_some() && health.last_successful_probe_at.is_some() {
                ui.label(RichText::new(tr("Last confirmed data; reconnecting"))
                    .size(crate::app::typography::CAPTION).color(WARN));
            }
            draw_overview_matchup(app, ui, index, health, fresh, native_view, boss_view);
            ui.add_space(6.0);
            if app.workspace.dashboard_session_view {
                draw_overview_session(ui, native_view);
            } else {
                draw_overview_account_summary(app, ui, index, fresh,
                    xp_per_hour, native_view);
            }
            draw_overview_restock(app, ui, index);
            ui.add_space(7.0);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                let active_boss = boss_view.and_then(overview_boss_key);
                let (activity_label, activity_name) = if let Some(key) = active_boss {
                    (tr("Current fight"), boss_view.and_then(overview_boss)
                        .map(|entry| entry.name.as_str()).unwrap_or(key))
                } else {
                    let hunt = if !running { "—" } else if health.hunt.is_empty() {
                        match health.activity.as_str() {
                            "Center" => tr("Online · Center"),
                            "Login" => tr("Waiting for login"),
                            "Hunting" => tr("Hunting"),
                            _ => "—",
                        }
                    } else { &health.hunt };
                    (tr("Current hunt"), hunt)
                };
                ui_icons::label(ui,Icon::Crosshair,12.0,MUTED,
                    RichText::new(format!("{}: {}", activity_label,
                    compact_text(activity_name, 36))).size(crate::app::typography::CAPTION).color(MUTED))
                    .on_hover_text(activity_name);
                // Native fields are Option-valued; an unreceived balance
                // must not masquerade as a legitimate zero.
                let verified = fresh && health.bridge_snapshot_ok;
                let balances = sample.native.as_ref();
                let cached_native = running && native_view.is_some()
                    && balances.as_ref().is_some_and(|s| s.last_received.is_some());
                let gold = if let Some(view) = native_view.filter(|_| verified || cached_native) {
                    view.gold.or_else(|| balances.as_ref().and_then(|s| s.gold))
                } else if verified { Some(health.gold) } else { None };
                let gems = if let Some(view) = native_view.filter(|_| verified || cached_native) {
                    view.orbs.or_else(|| balances.as_ref().and_then(|s| s.orbs))
                } else if verified { Some(health.orbs) } else { None };
                let suffix = if cached_native && !verified {
                    " · último dado"
                } else { "" };
                ui_icons::label(ui,Icon::Diamond,12.0,WARN,RichText::new(format!("{}: {}{}",
                    tr("Gold"), gold.map(format_number).unwrap_or_else(|| "—".into()), suffix))
                    .size(crate::app::typography::CAPTION).color(WARN));
                ui_icons::label(ui,Icon::DiamondOutline,12.0,ACCENT,RichText::new(format!("{}: {}{}",
                    tr("Gems"), gems.map(format_number).unwrap_or_else(|| "—".into()), suffix))
                    .size(crate::app::typography::CAPTION).color(ACCENT));
            });

            ui.add_space(9.0);
            ui.horizontal_wrapped(|ui| {
                // Overview reports the saved Auto Catch switch, NOT temporary
                // throw readiness, inventory state or receipt timing. Those
                // operational diagnostics belong exclusively to Automation.
                let catch_enabled = app.runtimes[index].game.native.as_ref()
                    .map(|native|native.capture_settings().enabled)
                    .unwrap_or(health.autocatch_on);
                automation_badge(
                    ui, "Auto Catch",
                    tr(auto_catch_setting_label(catch_enabled)),
                    catch_enabled,
                );
                // This is a real control, not another status chip. XP boosts
                // already appear in the header above, so they are not duplicated.
                let vip = native_view.is_some_and(|view| view.bonuses.vip_active);
                let game_auto = native_view.and_then(|view| view.automation.as_ref())
                    .and_then(|automation| automation.get("pvpAutoFila"))
                    .and_then(|enabled| enabled.as_bool());
                let previous = app.accounts[index].auto_pvp;
                let pvp_on = crate::native_pvp::PvpAutomation::enabled(
                    previous, vip, game_auto);
                let (text, fill, border) = if pvp_on {
                    (if pt_br() { "Auto PvP ligado" } else { "Auto PvP on" },
                        Color32::from_rgb(24, 108, 65), GOOD)
                } else {
                    (if pt_br() { "Auto PvP desligado" } else { "Auto PvP off" },
                        Color32::from_rgb(144, 43, 52), BAD)
                };
                let hint = if pt_br() {
                    "Ativa ou desativa a busca automática de PvP. Não interrompe hunts. No VIP, o Moth também assume a busca se a fila automática do jogo não entrar."
                } else {
                    "Toggle automatic PvP matchmaking. Does not interrupt hunts. On VIP, Moth also takes over matchmaking if the game's auto queue does not enter."
                };
                if ui.add_sized([147.0, 29.0],
                    egui::Button::new(RichText::new(text)
                        .size(crate::app::typography::SECONDARY).strong().color(Color32::WHITE))
                        .fill(fill).stroke(Stroke::new(1.5, border))
                        .corner_radius(7.0))
                    .on_hover_text(hint).clicked() {
                    let updated = Some(!pvp_on);
                    app.accounts[index].auto_pvp = updated;
                    if app.save_account_config() {
                        if let Some(native) = app.runtimes[index].game.native.as_ref() {
                            native.set_auto_pvp(updated);
                        }
                    } else {
                        app.accounts[index].auto_pvp = previous;
                    }
                }
                if fresh {
                    if let Some(status) = sample.native.as_ref().map(|s| &s.native_pvp) {
                        // Rank is account information, so show it independently
                        // from whether matchmaking automation is enabled.
                        if let Some(rank) = pvp_rank_text(status) {
                            ui.label(RichText::new(format!("PvP · {rank}"))
                                .size(crate::app::typography::CAPTION).color(ACCENT));
                        }
                        // Use the worker's effective state for operational details;
                        // the button above uses the saved preference for immediate toggles.
                        if status.enabled || status.cancelling {
                            let info = if status.cancelling {
                                Some(if pt_br() { "Desligando PvP" } else { "Stopping PvP" }.to_owned())
                            } else if status.paused {
                                Some(if pt_br() { "Pausado pelo jogo" } else { "Paused by game" }.to_owned())
                            } else if status.queued {
                                Some(if pt_br() { "Na fila" } else { "Queued" }.to_owned())
                            } else if status.awaiting_reply {
                                Some(if pt_br() { "Entrando na fila" } else { "Joining queue" }.to_owned())
                            } else if status.waiting_for_team {
                                Some(if pt_br() { "Equipe PvP necessária" } else { "PvP team needed" }.to_owned())
                            } else if let Some(level) = status.waiting_for_level {
                                Some(if pt_br() { format!("Exige nível {level}") }
                                else { format!("Requires level {level}") })
                            } else if status.cooldown_secs > 0 {
                                Some(if pt_br() { format!("Espera {}s", status.cooldown_secs) }
                                else { format!("Cooldown {}s", status.cooldown_secs) })
                            } else if status.retry_secs > 0 {
                                Some(if pt_br() { format!("Nova tentativa em {}s", status.retry_secs) }
                                else { format!("Retry in {}s", status.retry_secs) })
                            } else if status.checking_queue {
                                Some(if pt_br() { "Verificando fila" } else { "Checking queue" }.to_owned())
                            } else {
                                None
                            };
                            if let Some(info) = info {
                                let response = ui.label(RichText::new(info)
                                    .size(crate::app::typography::CAPTION).color(if status.paused || status.cancelling { WARN } else { MUTED }));
                                if let Some(warning) = status.warning.as_ref() {
                                    response.on_hover_text(warning);
                                }
                            }
                        }
                    }
                }
            });

            if needs_setup {
                ui.add_space(7.0);
                if ui.small_button(RichText::new(tr("Setup needed")).color(WARN)).clicked() {
                    app.select_workspace_account(index);
                    app.workspace.panel_tab = PanelTab::Accounts;
                }
            }
            if idle_warning {
                ui.add_space(5.0);
                ui.label(
                    RichText::new(tr("Idle warning: no EXP or Pokéballs used in 5 minutes"))
                        .size(crate::app::typography::CAPTION).color(WARN),
                );
            }
            if running && health.game_ready && health.logged_in
                && health.activity == "Hunting" && !health.bridge_connected {
                ui.label(
                    RichText::new(tr("Game progress unavailable"))
                        .size(crate::app::typography::MICRO).color(DIM),
                );
            }
            if repair_available {
                ui.add_space(6.0);
                if ui.small_button(
                    RichText::new(tr("Restart Firefox to reconnect")).color(WARN)
                )
                .on_hover_text(tr("Restarts Firefox for this account. The game will disconnect briefly."))
                .clicked() {
                    app.repair_monitor(profile);
                }
            }
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                // Native and Firefox are mutually exclusive launch options.
                let action = tr(if app.runtimes[index].game.stopping { "Stopping" }
                    else if app.runtimes[index].game.shutdown_failed { "Retry Stop" }
                    else if !running { "Start account" }
                    else if app.runtimes[index].game.native.is_some() { "Stop" }
                    else if app.runtimes[index].game.browser_only { "Stop Firefox" }
                    else { "Stop login" });
                let (fill, stroke) = if running {
                    (BAD.linear_multiply(0.18), Stroke::new(1.0, BAD.linear_multiply(0.55)))
                } else {
                    (ACCENT.linear_multiply(0.8), Stroke::new(1.0, ACCENT))
                };
                if ui.add(
                    egui::Button::new(
                        RichText::new(action.to_uppercase())
                            .size(crate::app::typography::CONTROL)
                            .strong()
                            .color(TEXT),
                    )
                    .fill(fill)
                    .stroke(stroke)
                    .corner_radius(8.0),
                ).clicked() {
                    if running {
                        app.stop_one(profile);
                    } else {
                        app.launch_one(profile);
                    }
                }
                if ui.add(
                    egui::Button::new(
                        RichText::new(tr("Open in Firefox").to_uppercase())
                            .size(crate::app::typography::CAPTION).strong().color(TEXT),
                    )
                    .fill(PANEL_ALT)
                    .stroke(Stroke::new(1.0, BORDER))
                    .corner_radius(8.0),
                ).on_hover_text(tr("Play this account in a Firefox window instead of the background connection."))
                .clicked() {
                    app.open_in_firefox(profile);
                }
                // Keep diagnostics in the account details; show only a compact status.
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(game) = sample.native.as_ref() {
                        let online = game.phase == "Online";
                        ui.add(egui::Label::new(
                            RichText::new(format!("PokéIdle: {}", tr(&game.phase))).size(crate::app::typography::CAPTION)
                                .color(if online { GOOD } else { WARN })
                        ).truncate()).on_hover_text(format!(
                            "PokéIdle: {} · {} updates · {} battles · {} captures",
                            game.phase, game.frames, game.battle_kills, game.captures
                        ));
                    } else if running {
                        let stage = if app.runtimes[index].game.browser_only {
                            tr("Firefox running")
                        } else if app.runtimes[index].session.native_verifying {
                            tr("Connecting to PokéIdle")
                        } else if app.runtimes[index].session.native_handoff_busy {
                            tr("Checking sign-in")
                        } else {
                            tr("Firefox login")
                        };
                        ui.add(egui::Label::new(
                            RichText::new(stage).size(crate::app::typography::CAPTION).color(WARN)
                        ).truncate()).on_hover_text(tr(if app.runtimes[index].game.browser_only {
                            "Firefox remains open until you stop this account."
                        } else {
                            "Firefox closes after sign-in. PokéIdle keeps running in the app."
                        }));
                    }
                });
            });
            if app.runtimes[index].game.native.is_none() {
                if let Some(error) = app.runtimes[index].session.native_error.as_deref() {
                    ui.add_space(5.0);
                    ui.add(egui::Label::new(
                        RichText::new(format!("{}: {}", tr("Connection error"), compact_text(&tr_dynamic(localize_status(error.to_owned())), 60)))
                            .size(crate::app::typography::CAPTION).color(BAD)
                    ).truncate()).on_hover_text(error);
                }
            }
        });
}

fn overview_stat_tile(ui: &mut egui::Ui, label: &str, value: &str, color: Color32) {
    egui::Frame::new().fill(PANEL_ALT).corner_radius(7.0)
        .inner_margin(Margin::symmetric(9, 6)).show(ui, |ui| {
            ui.label(RichText::new(tr(label)).size(crate::app::typography::MICRO).color(DIM));
            ui.add(egui::Label::new(
                RichText::new(value).size(crate::app::typography::CARD_TITLE).strong().color(color)
            ).truncate()).on_hover_text(value);
        });
}


// Dashboard stock always refers to the selected restock item, never the sum
// of every Poké Ball, potion or revive. Inventory snapshots omit zero-stock
// entries; a missing selected ID means zero only when that inventory category
// has actually been received. An empty map remains unknown.
pub(super) fn selected_restock_stock(inventory: &std::collections::BTreeMap<u64, u64>,
                          selected_id: u64) -> Option<u64> {
    if selected_id == 0 || inventory.is_empty() {
        None
    } else {
        Some(inventory.get(&selected_id).copied().unwrap_or(0))
    }
}

#[cfg(test)]
mod selected_restock_stock_tests {
    use super::selected_restock_stock;
    use std::collections::BTreeMap;

    #[test]
    fn counts_only_the_selected_ball_or_healing_item() {
        let balls = BTreeMap::from([(1, 125), (2, 73), (4, 8), (5, 1)]);
        assert_eq!(selected_restock_stock(&balls, 1), Some(125));
        assert_eq!(selected_restock_stock(&balls, 4), Some(8));
        assert_eq!(selected_restock_stock(&balls, 3), Some(0));

        let items = BTreeMap::from([
            (200, 14), (201, 9), (204, 6), (70070, 2),
            (205, 11), (206, 3), (999, 500),
        ]);
        assert_eq!(selected_restock_stock(&items, 200), Some(14));
        assert_eq!(selected_restock_stock(&items, 70070), Some(2));
        assert_eq!(selected_restock_stock(&items, 205), Some(11));
        assert_eq!(selected_restock_stock(&items, 206), Some(3));
    }

    #[test]
    fn unselected_and_unavailable_stock_is_not_reported_as_zero() {
        let available = BTreeMap::from([(200, 20), (205, 4)]);
        assert_eq!(selected_restock_stock(&available, 0), None);
        assert_eq!(selected_restock_stock(&BTreeMap::new(), 200), None);
        assert_eq!(selected_restock_stock(&BTreeMap::new(), 0), None);
    }
}

fn overview_resource_tile(app: &mut ControllerApp, ui: &mut egui::Ui,
                          index: usize, label: &str, count: Option<u64>,
                          kind: SpriteKind, selected: u64) {
    let expanded = app.workspace.restock_open[index];
    let response = egui::Frame::new().fill(PANEL_ALT)
        .stroke(Stroke::new(1.0, if expanded { ACCENT } else { BORDER }))
        .corner_radius(7.0).inner_margin(Margin::symmetric(6, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(tr(label)).size(crate::app::typography::MICRO).color(DIM));
                    ui.label(RichText::new(count.map(format_number)
                        .unwrap_or_else(|| "—".into()))
                        .size(crate::app::typography::CONTROL).strong().color(TEXT));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !app.visuals.show(ui, kind, selected, None, 23.0) {
                        ui_icons::show(ui,if selected==0{Icon::Cross}else{Icon::Diamond},15.0,ACCENT);
                    }
                });
            });
        }).response.interact(egui::Sense::click());
    if response.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("{} · {} · {}", tr(label),
            tr(if selected == 0 { "No restock item selected" } else { "Selected item only" }),
            tr("Configure restock")))
        .clicked() {
        app.workspace.restock_open[index] = !expanded;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OverviewCombatState { Offline, Center, Active, Hunting, Waiting, Stalled }

// A wild encounter is short-lived; the account's confirmed hunt is not.
// Never switch the overview to "between encounters" or clear its hunt artwork
// just because the battle server briefly sends selvagem:null.
pub(super) fn overview_combat_state(view: Option<&HuntView>, live: bool) -> OverviewCombatState {
    if !live { return OverviewCombatState::Offline; }
    let Some(view) = view else { return OverviewCombatState::Waiting; };
    if view.in_center { return OverviewCombatState::Center; }
    if view.hunt_slug.is_none() { return OverviewCombatState::Waiting; }
    // An encounter may be absent immediately after a kill. Recent combat
    // receipts still confirm that the selected hunt is producing activity.
    if view.measurements.combat_event_age_secs.is_some_and(|age| age <= 180) {
        return OverviewCombatState::Active;
    }
    if view.measurements.combat_event_age_secs.is_some_and(|age| age > 180) {
        return OverviewCombatState::Stalled;
    }
    OverviewCombatState::Hunting
}

// Use the hunt catalog, not the ephemeral wild slot, for a stable right card.
// Choosing the highest-weight species is representative artwork only; the
// card names the hunt rather than asserting this is the exact current enemy.
fn overview_hunt(view: &HuntView) -> Option<&native_hunts::HuntEntry> {
    let slug = view.hunt_slug.as_deref()?;
    view.hunts.iter().find(|entry| entry.slug == slug)
}

fn overview_boss_key(view: &BossView) -> Option<&str> {
    // Only the authoritative arena means a boss is actually being fought.
    // Server repetition may stay enabled (auto + autoKey) while no arena is
    // active, including while the account is visibly in a regular hunt.
    view.arena.as_deref()
}

fn overview_boss(view: &BossView) -> Option<&BossEntry> {
    let key = overview_boss_key(view)?;
    view.catalog.iter().find(|entry| entry.key == key)
}

fn overview_boss_species_id(
    entry: &BossEntry,
    reference: Option<&AtlasReference>,
) -> Option<u64> {
    if entry.species_id.is_some() {
        return entry.species_id;
    }
    let key = |name: &str| name.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(|ch| ch.to_lowercase())
        .collect::<String>();
    let target = key(&entry.name);
    reference.and_then(|reference| reference.species.iter().find_map(|(id, species)|
        (key(&species.name) == target).then_some(*id)))
        .or_else(|| native_hunts::game_species_id_by_name(&entry.name))
}
fn overview_hunt_art_species(view: &HuntView) -> Option<u64> {
    // Artwork follows the hunt's own species ID, never the current wild
    // encounter. A live HuntView retains the selected ID across kills.
    view.hunt_art_species.or_else(|| {
        overview_hunt(view).and_then(native_hunts::representative_hunt_species)
    })
}

fn overview_hunt_art_looktype(view: &HuntView) -> Option<u64> {
    overview_hunt(view).and_then(|hunt| hunt.looktype).filter(|id| *id > 0)
}

// Looktypes are the game's visual IDs; species IDs require a separate
// catalog lookup. Never treat an arbitrary species ID as a looktype.
// 50% larger than the previous 48px overview sprites on both sides.
const OVERVIEW_POKEMON_SPRITE_SIZE: f32 = 72.0;

fn overview_combat_image(
    visuals: &mut VisualCache,
    ui: &mut egui::Ui,
    preferred_looktype: Option<u64>,
    regular_looktype: Option<u64>,
    species_id: Option<u64>,
    opponent: bool,
) {
    let texture = [
        (SpriteKind::PokemonLooktype, preferred_looktype),
        (SpriteKind::PokemonLooktype, regular_looktype),
        (SpriteKind::Pokemon, species_id),
    ].into_iter().find_map(|(kind, id)| {
        id.filter(|id| *id > 0)
            .and_then(|id| visuals.pokemon_texture_sized(ui, kind, id))
    });
    egui::Frame::new()
        .fill(PANEL_ALT)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::same(4))
        .show(ui, |ui| {
            if let Some((texture, image_size)) = texture {
                // Keep the existing 72px slot/frame; scale only the visible
                // Pokémon, centered and without stretching rectangular sprites.
                let (slot, _) = ui.allocate_exact_size(
                    egui::vec2(OVERVIEW_POKEMON_SPRITE_SIZE, OVERVIEW_POKEMON_SPRITE_SIZE),
                    egui::Sense::hover(),
                );
                let longest = image_size.x.max(image_size.y);
                if longest > 0.0 {
                    let size = image_size * (OVERVIEW_POKEMON_SPRITE_SIZE / longest);
                    ui.painter().image(texture,
                        egui::Rect::from_center_size(slot.center(), size),
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                        Color32::WHITE);
                }
            } else {
                let (slot,_)=ui.allocate_exact_size(
                    egui::vec2(OVERVIEW_POKEMON_SPRITE_SIZE,OVERVIEW_POKEMON_SPRITE_SIZE),egui::Sense::hover());
                ui_icons::paint(ui,egui::Rect::from_center_size(slot.center(),egui::vec2(26.0,26.0)),
                    if opponent{Icon::DiamondOutline}else{Icon::Diamond},if opponent{WARN}else{ACCENT});
            }
        });
}

fn overview_team_member_usable(
    view: &HuntView,
    pokemon: &native_hunts::PokemonInfo,
) -> bool {
    pokemon.starter || view.trainer_level
        .is_some_and(|level| pokemon.level <= level.saturating_add(5))
}

#[derive(Clone,Copy)]
struct PartyDrag { account:usize,pokemon_id:u64,slot:u64 }

impl PartyDrag {
    fn swap(self,account:usize,target:&native_hunts::PokemonInfo)->Option<GameCommand> {
        let slot=target.slot?;
        (self.account==account && self.pokemon_id!=target.id && self.slot!=slot)
            .then_some(GameCommand::TeamMove{pokemon_id:self.pokemon_id,from_slot:self.slot,
                target_id:target.id,slot})
    }
}

#[cfg(test)]
mod party_order_tests {
    use super::*;
    #[test]
    fn party_drag_only_targets_other_occupied_slots_in_same_account() {
        let drag=PartyDrag{account:1,pokemon_id:42,slot:0};
        let target=native_hunts::PokemonInfo{id:7,slot:Some(2),..Default::default()};
        let command=drag.swap(1,&target).unwrap();
        assert_eq!(command.wire(),serde_json::json!({"t":"team.move","pokemonId":42,"slot":2}));
        assert!(drag.swap(0,&target).is_none());
        assert!(drag.swap(1,&native_hunts::PokemonInfo{id:42,slot:Some(0),..Default::default()}).is_none());
        assert!(drag.swap(1,&native_hunts::PokemonInfo{id:9,slot:None,..Default::default()}).is_none());
        assert!(drag.swap(1,&native_hunts::PokemonInfo{id:9,slot:Some(0),..Default::default()}).is_none());
    }
}

fn draw_overview_team_menu(
    app: &mut ControllerApp,
    ui: &mut egui::Ui,
    index: usize,
    fresh: bool,
    view: Option<&HuntView>,
) {
    let active_id = view.and_then(|view|
        view.active_pokemon.as_ref().map(|pokemon| pokemon.id));
    if let Some((target_id, requested_at)) = app.workspace.pokemon_switch_pending[index] {
        if active_id == Some(target_id) {
            app.workspace.pokemon_switch_pending[index] = None;
            if let Some(name) = view.and_then(|view|
                view.active_pokemon.as_ref().map(|pokemon| pokemon.name.as_str())) {
                app.set_status(format!("{}: {name}", tr("Active Pokémon")), false);
            }
        } else if !fresh {
            app.workspace.pokemon_switch_pending[index] = None;
            app.set_status(tr("No live connection"), true);
        } else if requested_at.elapsed() > Duration::from_secs(8) {
            app.workspace.pokemon_switch_pending[index] = None;
            app.set_status(tr("Pokémon switch was not confirmed by the game"), true);
        }
    }
    let pending_id = app.workspace.pokemon_switch_pending[index]
        .map(|(pokemon_id, _)| pokemon_id);

    // Unlike an ordinary menu, reordering must not dismiss this popup
    // after an arrow click or a drop onto another member.
    if let Some(queued)=app.workspace.party_move_queued[index] {
        if !fresh || queued.sent.elapsed()>=Duration::from_secs(2) ||
            view.is_some_and(|v|v.party_move_pending.is_some() ||
                v.party_move_until.is_some_and(|until|until>queued.sent)) {
            app.workspace.party_move_queued[index]=None;
        }
    }
    let queued=app.workspace.party_move_queued[index];
    // Reserve a few spaces for the painted disclosure chevron.
    let trigger=ui.button(RichText::new(format!("{}     ",tr("Your Pokémon"))).size(crate::app::typography::CAPTION).color(DIM));
    ui_icons::paint(ui,egui::Rect::from_center_size(
        egui::pos2(trigger.rect.right()-8.0,trigger.rect.center().y),egui::vec2(9.0,9.0)),
        Icon::Chevron,DIM);
    egui::Popup::menu(&trigger)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(304.0);
            let Some(view) = view else {
                ui.label("—");
                return;
            };
            if !view.roster_ready {
                ui.spinner();
                return;
            }

            let mut team = view.pokemon_roster.iter()
                .filter(|pokemon| pokemon.slot.is_some())
                .collect::<Vec<_>>();
            // Like the upstream client, show the requested swap immediately.
            // This is presentation only; all actions and models use real slots.
            let preview=view.party_move_pending.or(queued).filter(|p|
                team.iter().any(|mon|mon.id==p.pokemon_id) &&
                team.iter().any(|mon|mon.id==p.target_id));
            team.sort_by_key(|pokemon| {
                let slot=preview.map_or(pokemon.slot.unwrap_or(u64::MAX),|p|p.display_slot(pokemon));
                (slot,pokemon.id)
            });
            if team.is_empty() {
                ui.label("—");
                return;
            }

            let cooldown=view.party_move_until.map(|until|
                until.saturating_duration_since(Instant::now())).unwrap_or_default();
            let waiting=view.party_move_pending.is_some() || queued.is_some();
            let can_reorder=fresh && pending_id.is_none() && !waiting
                && cooldown.is_zero() && team.len()>1;
            ui.label(RichText::new(tr("Party order")).strong().size(crate::app::typography::CONTROL));
            ui.label(RichText::new(tr("Drag to swap, or use the arrows.")).size(crate::app::typography::CAPTION).color(DIM));
            // Fixed status line keeps the drop targets from shifting whenever
            // the cooldown changes. Confirmed and preview orders are distinct.
            let (status,color)=if !fresh {(tr("No live connection").to_owned(),WARN)}
                else if waiting {(tr("Waiting for party order confirmation").to_owned(),ACCENT)}
                else if let Some(error)=&view.party_move_error {(tr_dynamic(error.clone()),WARN)}
                else if !cooldown.is_zero() && view.party_move_confirmed {(tr("Party order saved").to_owned(),GOOD)}
                else if !cooldown.is_zero() {(tr("Party reorder cooldown").to_owned(),DIM)}
                else {(tr("Ready to reorder").to_owned(),DIM)};
            ui.horizontal(|ui| {
                ui.label(RichText::new(status).size(crate::app::typography::CAPTION).color(color));
                if !cooldown.is_zero() {
                    ui.label(RichText::new(format!("{}s",cooldown.as_secs_f64().ceil() as u64))
                        .size(crate::app::typography::CAPTION).color(WARN))
                        .on_hover_text(tr("Party reorder cooldown"));
                }
            });
            if waiting || !cooldown.is_zero() {
                ui.ctx().request_repaint_after(Duration::from_millis(150));
            }
            ui.separator();
            let mut requested_move=None;
            for (position,pokemon) in team.iter().enumerate() {
                let active=active_id==Some(pokemon.id);
                let pending=pending_id==Some(pokemon.id);
                let usable=overview_team_member_usable(view,pokemon);
                let can_switch=fresh && pending_id.is_none() && !waiting && !active && usable;
                let label=format!("{}{} · Lv. {}",
                    if pending {"... "} else {""},
                    compact_text(&pokemon.name,20),pokemon.level);
                let row=ui.push_id((index,pokemon.id),|ui| {
                    ui.horizontal(|ui| {
                        let grip=ui.add_enabled(can_reorder,
                            egui::Button::new("").min_size(egui::vec2(38.0,30.0))
                                .sense(egui::Sense::drag()))
                            .on_hover_text(tr("Drag to swap party positions"))
                            .on_hover_cursor(egui::CursorIcon::Grab);
                        let grip_color=if can_reorder {
                            ui.style().interact(&grip).fg_stroke.color
                        } else {DIM};
                        ui.painter().text(
                            egui::pos2(grip.rect.left()+10.0,grip.rect.center().y),
                            egui::Align2::CENTER_CENTER,format!("{}",position+1),
                            FontId::proportional(crate::app::typography::CONTROL),grip_color);
                        ui_icons::paint(ui,egui::Rect::from_center_size(
                            egui::pos2(grip.rect.right()-10.0,grip.rect.center().y),
                            egui::vec2(15.0,15.0)),Icon::Grip,grip_color);
                        if can_reorder {
                            if let Some(slot)=pokemon.slot {
                                grip.dnd_set_drag_payload(PartyDrag{account:index,pokemon_id:pokemon.id,slot});
                            }
                        }
                        let dragging=egui::DragAndDrop::payload::<PartyDrag>(ui.ctx()).is_some();
                        let mut text=RichText::new(label).size(crate::app::typography::SECONDARY);
                        if active {text=text.color(GOOD).strong();}
                        // Keep badges in a dedicated column so active and shiny
                        // can coexist without relying on a font or covering text.
                        let (badge_rect,badge)=ui.allocate_exact_size(egui::vec2(22.0,30.0),egui::Sense::hover());
                        if active {
                            let center=badge_rect.center()+egui::vec2(if pokemon.shiny{-5.0}else{0.0},0.0);
                            ui_icons::paint(ui,egui::Rect::from_center_size(center,egui::vec2(11.0,11.0)),Icon::Dot,GOOD);
                        }
                        if pokemon.shiny {
                            let center=badge_rect.center()+egui::vec2(if active{5.0}else{0.0},0.0);
                            ui_icons::paint(ui,egui::Rect::from_center_size(center,egui::vec2(12.0,12.0)),Icon::Star,WARN);
                        }
                        let select=ui.add_enabled(can_switch && !dragging,
                            egui::Button::new(text).selected(active)
                                .min_size(egui::vec2(164.0,30.0)).truncate());
                        let up=ui_icons::button(ui,Icon::Up,can_reorder && !dragging && position>0,
                            egui::vec2(28.0,30.0),14.0).on_hover_text(tr("Move Pokémon up"));
                        let down=ui_icons::button(ui,Icon::Down,can_reorder && !dragging && position+1<team.len(),
                            egui::vec2(28.0,30.0),14.0).on_hover_text(tr("Move Pokémon down"));
                        (grip,badge,select,up,down,dragging)
                    })
                }).inner;
                let (grip,badge,mut response,up,down,dragging)=row.inner;
                // In egui 0.36, container contains_pointer can be false
                // over a child button. Union all responses so the entire
                // visible row accepts a drop, including the active member.
                let target=row.response.union(grip.clone()).union(badge).union(response.clone())
                    .union(up.clone()).union(down.clone());
                if can_reorder {
                    if let Some(drag)=target.dnd_hover_payload::<PartyDrag>() {
                        if drag.swap(index,pokemon).is_some() {
                            ui.painter().rect_stroke(target.rect,4.0,
                                egui::Stroke::new(2.0,ACCENT),egui::StrokeKind::Inside);
                            if let Some(drag)=target.dnd_release_payload::<PartyDrag>() {
                                requested_move=drag.swap(index,pokemon);
                            }
                        }
                    }
                    if grip.dragged() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                        ui.painter().rect_stroke(target.rect,4.0,
                            egui::Stroke::new(1.0,DIM),egui::StrokeKind::Inside);
                    }
                    if let Some(slot)=pokemon.slot {
                        let drag=PartyDrag{account:index,pokemon_id:pokemon.id,slot};
                        if up.clicked() && position>0 {
                            requested_move=drag.swap(index,team[position-1]);
                        } else if down.clicked() && position+1<team.len() {
                            requested_move=drag.swap(index,team[position+1]);
                        }
                    }
                }
                let hint=if active {tr("Active").to_owned()}
                    else if pending {tr("Switching…").to_owned()}
                    else if !fresh {tr("No live connection").to_owned()}
                    else if waiting {tr("Waiting for party order confirmation").to_owned()}
                    else if !usable {tr_dynamic(format!("Requires trainer Lv {}",pokemon.level.saturating_sub(5).max(1)))}
                    else {tr("Select active Pokémon").to_owned()};
                response=response.on_hover_text(hint.clone()).on_disabled_hover_text(hint);
                if response.clicked() && !dragging && requested_move.is_none() {
                    let result=app.runtimes[index].game.native.as_ref()
                        .ok_or_else(||"No live connection".to_owned())
                        .and_then(|native|native.send_command(GameCommand::TeamActive(pokemon.id)));
                    match result {
                        Ok(())=>{
                            app.workspace.pokemon_switch_pending[index]=Some((pokemon.id,Instant::now()));
                            app.set_status(format!("{} {}",tr("Switching…"),pokemon.name),false);
                            ui.close();
                        }
                        Err(error)=>app.set_status(tr_dynamic(error),true),
                    }
                }
            }
            if let Some(GameCommand::TeamMove{pokemon_id,from_slot,target_id,slot})=requested_move {
                let command=GameCommand::TeamMove{pokemon_id,from_slot,target_id,slot};
                let result=app.runtimes[index].game.native.as_ref()
                    .ok_or_else(||"No live connection".to_owned())
                    .and_then(|native|native.send_command(command));
                match result {
                    Ok(())=>{
                        app.workspace.party_move_queued[index]=Some(native_hunts::PartyMove{
                            pokemon_id,from_slot,target_id,slot,sent:Instant::now()});
                        ui.ctx().request_repaint();
                    }
                    Err(error)=>app.set_status(tr_dynamic(error),true),
                }
            }
        });
}

fn overview_pokemon_grade_color(score: f64) -> Color32 {
    if score <= 1.0 { Color32::from_rgb(176, 181, 188) }
    else if score <= 2.0 { Color32::from_rgb(201, 68, 68) }
    else if score <= 3.0 { Color32::from_rgb(240, 136, 48) }
    else if score <= 4.0 { Color32::from_rgb(58, 154, 92) }
    else if score <= 5.0 { Color32::from_rgb(142, 228, 168) }
    else if score <= 6.0 { Color32::from_rgb(66, 255, 154) }
    else if score <= 7.0 { Color32::from_rgb(200, 180, 255) }
    else if score <= 8.0 { Color32::from_rgb(216, 150, 255) }
    else if score <= 9.0 { Color32::from_rgb(255, 184, 220) }
    else { Color32::from_rgb(255, 126, 200) }
}

fn overview_pokemon_grade_display(
    grade: Option<native_atlas::PokemonGrade>,
) -> (String, Color32, bool) {
    let label = tr("Grade");
    match grade {
        Some(native_atlas::PokemonGrade::Score(score)) => (
            format!("{label} {score:.3}"),
            overview_pokemon_grade_color(score),
            true,
        ),
        Some(native_atlas::PokemonGrade::Glitch) => (
            format!("{label} GLITCH"),
            Color32::from_rgb(255, 126, 200),
            true,
        ),
        None => (format!("{label} —"), DIM, false),
    }
}

/// Matchup is always visible, even when the card's lower metrics show Session.
fn draw_overview_matchup(
    app: &mut ControllerApp,
    ui: &mut egui::Ui,
    index: usize,
    health: &Health,
    fresh: bool,
    view: Option<&HuntView>,
    boss_view: Option<&BossView>,
) {
    // Preserve the last confirmed identity and artwork during a reconnect.
    // Connectivity and combat activity below still require fresh telemetry.
    let pokemon = view.and_then(|v|v.active_pokemon.as_ref());
    let boss_key = boss_view.and_then(overview_boss_key);
    let boss = boss_view.and_then(overview_boss);
    let boss_species = boss.and_then(|entry|
        overview_boss_species_id(entry, app.hunt_reference.as_deref()))
        .or_else(|| boss_key.and_then(native_hunts::game_species_id_by_name));
    let boss_level = boss.map(|entry| entry.fight_level());
    let hunt = view.filter(|v| !v.in_center).and_then(overview_hunt);
    let hunt_species = view.filter(|v| !v.in_center)
        .and_then(overview_hunt_art_species);
    let hunt_looktype = view.filter(|v| !v.in_center)
        .and_then(overview_hunt_art_looktype);
    let pokemon_name = pokemon.map(|p|p.name.as_str())
        .filter(|name|!name.is_empty())
        .or_else(|| (fresh && !health.active_pokemon.is_empty())
            .then_some(health.active_pokemon.as_str())).unwrap_or("—");
    let pokemon_level = pokemon.map(|p|p.level.to_string())
        .filter(|level|level!="0")
        .unwrap_or_else(|| if fresh && !health.pokemon_level.is_empty() {
            health.pokemon_level.clone()
        } else { "—".into() });
    let pokemon_grade = pokemon.and_then(|p|
        native_atlas::pokemon_grade(p, app.hunt_reference.as_deref()));
    let (grade_text, grade_color, grade_strong) =
        overview_pokemon_grade_display(pokemon_grade);
    let combat = overview_combat_state(view, fresh);
    ui.columns(2, |cols| {
        draw_overview_team_menu(app, &mut cols[0], index, fresh, view);
        cols[0].horizontal(|ui| {
            overview_combat_image(&mut app.visuals, ui,
                pokemon.and_then(|p| if p.shiny { p.shiny_looktype } else { p.looktype }),
                pokemon.and_then(|p| p.looktype),
                pokemon.and_then(|p| p.species_id), false);
            ui.vertical(|ui| {
                ui.add(egui::Label::new(RichText::new(
                    compact_text(pokemon_name, 16)).size(crate::app::typography::SECONDARY)
                    .strong().color(TEXT)).truncate()).on_hover_text(pokemon_name);
                ui.label(RichText::new(format!("Lv. {pokemon_level}"))
                    .size(crate::app::typography::MICRO).color(DIM));
                let mut grade_rich = RichText::new(grade_text)
                    .size(if grade_strong { 9.5 } else { 9.0 })
                    .color(grade_color);
                if grade_strong { grade_rich = grade_rich.strong(); }
                ui.label(grade_rich);
            });
        });
        // Boss arena state takes precedence over the saved/current hunt.
        // Outside bosses, keep the stable Hunt Atlas representative artwork.
        cols[1].with_layout(Layout::top_down(Align::Max), |ui| {
            ui.label(RichText::new(tr(if boss_key.is_some() { "Current fight" } else { "Current hunt" }))
                .size(crate::app::typography::MICRO).color(DIM));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if boss_key.is_some() {
                    overview_combat_image(&mut app.visuals, ui,
                        None, boss_species.and_then(native_hunts::game_species_looktype),
                        boss_species, true);
                } else {
                    overview_combat_image(&mut app.visuals, ui,
                        None, hunt_looktype, hunt_species, true);
                }
                ui.vertical(|ui| {
                    let name = if let Some(key) = boss_key {
                        boss.map(|entry| entry.name.as_str()).unwrap_or(key)
                    } else if combat == OverviewCombatState::Center {
                        tr("At Pokémon Center")
                    } else {
                        hunt.map(|h| h.name.as_str())
                            .filter(|s| !s.is_empty())
                            .or_else(|| (fresh && !health.hunt.is_empty())
                                .then_some(health.hunt.as_str()))
                            .unwrap_or("—")
                    };
                    ui.add(egui::Label::new(RichText::new(compact_text(name, 21))
                        .size(crate::app::typography::SECONDARY).strong().color(TEXT))
                        .truncate()).on_hover_text(name);
                    let level = if boss_key.is_some() {
                        boss_level.map(|level| format!("Lv. {level}"))
                            .unwrap_or_else(|| "—".into())
                    } else {
                        hunt.filter(|h| h.level > 0)
                            .map(|h| format!("Lv. {}", h.level))
                            .unwrap_or_else(|| "—".into())
                    };
                    ui.label(RichText::new(level).size(crate::app::typography::MICRO).color(DIM));
                });
            });
        });
    });
    let (state_label, color)=if boss_key.is_some() {
        if !fresh {
            (tr("No live connection"), DIM)
        } else if boss_view.is_some_and(|state| state.auto) {
            (tr("Boss farm active"), GOOD)
        } else {
            (tr("Boss fight active"), GOOD)
        }
    } else {
        match combat {
            OverviewCombatState::Active=>(tr("Hunt active"),GOOD),
            OverviewCombatState::Hunting=>(tr("Hunting"),GOOD),
            OverviewCombatState::Center=>(tr("At Pokémon Center"),WARN),
            OverviewCombatState::Waiting=>(tr("Waiting for combat"),WARN),
            OverviewCombatState::Stalled=>(tr("In hunt · no recent activity"),WARN),
            OverviewCombatState::Offline=>(tr("No live connection"),DIM),
        }
    };
    ui.horizontal_wrapped(|ui| {
        ui_icons::label(ui,Icon::Dot,12.0,color,RichText::new(state_label)
            .size(crate::app::typography::SECONDARY).strong().color(color));
        if let Some(age)=view.filter(|_|fresh)
            .and_then(|v|v.measurements.combat_event_age_secs) {
            ui.label(RichText::new(format!("{}: {age}s",
                tr("Last combat activity"))).size(crate::app::typography::MICRO).color(DIM));
        }
    });
    ui.add_space(5.0);
}

fn draw_overview_account_summary(
    app: &mut ControllerApp,
    ui: &mut egui::Ui,
    index: usize,
    fresh: bool,
    xp_per_hour: Option<f64>,
    view: Option<&HuntView>,
) {
    // Cached native measurements remain visible while marked as historical;
    // they must never contribute to the live aggregate totals.
    let showing_last_known = !fresh && view.is_some();
    let gold_h = view.and_then(|v|
        v.measurements.valid_gold.then_some(v.measurements.gold_net_h));
    // The restock editor stages selections while the encrypted save runs.
    // Use those staged IDs immediately so the icon and count always agree.
    let restock_selection = app.runtimes[index].capture.restock_draft.as_ref().cloned()
        .or_else(|| app.runtimes[index].game.native.as_ref().map(|n| n.capture_settings()))
        .unwrap_or_default();
    let balls = view.and_then(|v|
        selected_restock_stock(v.balls.as_ref(), restock_selection.ball_id));
    let potions = view.and_then(|v|
        selected_restock_stock(v.items.as_ref(), restock_selection.potion_id));
    let revives = view.and_then(|v|
        selected_restock_stock(v.items.as_ref(), restock_selection.revive_id));
    ui.columns(2, |cols| {
        overview_stat_tile(&mut cols[0],"XP/h",
            &if fresh || showing_last_known {xp_per_hour.map(format_hunt_amount)
                .unwrap_or_else(||"—".into())}else{"—".into()},
            if showing_last_known { DIM } else { ACCENT });
        overview_stat_tile(&mut cols[1],"Gold/h",
            &gold_h.map(format_hunt_amount)
                .unwrap_or_else(||"—".into()),WARN);
    });
    ui.add_space(4.0);
    ui.columns(3, |cols| {
        overview_resource_tile(app,&mut cols[0],index,"Potions",
            potions,SpriteKind::Item,restock_selection.potion_id);
        overview_resource_tile(app,&mut cols[1],index,"Balls",
            balls,SpriteKind::Ball,restock_selection.ball_id);
        overview_resource_tile(app,&mut cols[2],index,"Revives",
            revives,SpriteKind::Item,restock_selection.revive_id);
    });
}

#[cfg(test)]
mod overview_combat_tests {
    use super::{overview_combat_state, overview_hunt_art_species, OverviewCombatState};
    use crate::native_hunts::{HuntEntry, HuntSpecies, HuntView, WildInfo};
    use std::sync::Arc;

    #[test]
    fn confirmed_hunt_stays_visible_across_encounters() {
        let mut view = HuntView { hunt_slug: Some("scyther-field".into()),
            ..Default::default() };
        assert_eq!(overview_combat_state(Some(&view), true), OverviewCombatState::Hunting);
        view.wild = Some(WildInfo { name: "Scyther".into(), ..Default::default() });
        view.measurements.combat_event_age_secs = Some(10);
        assert_eq!(overview_combat_state(Some(&view), true), OverviewCombatState::Active);
        view.wild = None; // selvagem:null between fights
        assert_eq!(overview_combat_state(Some(&view), true), OverviewCombatState::Active);
        view.measurements.combat_event_age_secs = Some(181);
        assert_eq!(overview_combat_state(Some(&view), true), OverviewCombatState::Stalled);
        assert_eq!(overview_combat_state(Some(&view), false), OverviewCombatState::Offline);
        view.in_center = true;
        assert_eq!(overview_combat_state(Some(&view), true), OverviewCombatState::Center);
    }

    #[test]
    fn overview_art_is_the_hunt_species_not_the_current_wild() {
        let mut view = HuntView { hunt_slug: Some("field-a".into()),
            hunts: Arc::new(vec![
                HuntEntry { slug: "field-a".into(), species: vec![
                    HuntSpecies { id: 2006, weight: 1.0 },
                ], ..Default::default() },
                HuntEntry { slug: "field-b".into(), species: vec![
                    HuntSpecies { id: 14009, weight: 1.0 }
                ], ..Default::default() },
            ]), ..Default::default() };
        assert_eq!(overview_hunt_art_species(&view), Some(2006));
        view.wild = Some(WildInfo { species_id: Some(127), ..Default::default() });
        assert_eq!(overview_hunt_art_species(&view), Some(2006));
        view.wild = None;
        assert_eq!(overview_hunt_art_species(&view), Some(2006));
        view.hunt_slug = Some("field-b".into());
        assert_eq!(overview_hunt_art_species(&view), Some(14009));
        view.hunt_art_species = Some(14009);
        assert_eq!(overview_hunt_art_species(&view), Some(14009));
    }
}

fn rare_session_drop_count(drops: &std::collections::BTreeMap<String, u64>,
                           matches: &[&str]) -> u64 {
    drops.iter()
        .filter(|(name, _)| {
            let name = name.to_lowercase();
            matches.iter().any(|term| name.contains(term))
        })
        .map(|(_, quantity)| *quantity)
        .fold(0u64, u64::saturating_add)
}

fn draw_overview_session(ui: &mut egui::Ui, view: Option<&HuntView>) {
    let Some(view) = view else {
        ui.label(RichText::new(tr("Start an account to see session details"))
            .size(crate::app::typography::SECONDARY).color(MUTED));
        return;
    };
    let session = &view.session;
    ui.columns(3, |cols| {
        overview_stat_tile(&mut cols[0], "Session duration",
            &format!("{:02}:{:02}:{:02}",
                session.duration_secs / 3600,
                (session.duration_secs / 60) % 60,
                session.duration_secs % 60), TEXT);
        overview_stat_tile(&mut cols[1], "Kills", &format_number(session.kills), TEXT);
        overview_stat_tile(&mut cols[2], "Captures", &format_number(session.captures), TEXT);
    });
    ui.add_space(6.0);
    ui.label(RichText::new(tr("Rare drops")).size(crate::app::typography::MICRO).strong().color(DIM));
    let drops: [(&str, &[&str]); 4] = [
        ("Boss Token", &["boss token"]),
        ("Key", &["chave", "key"]),
        ("Shiny Stone", &["shiny stone"]),
        ("Bicycle", &["bicicleta", "bicycle"]),
    ];
    ui.columns(4, |cols| {
        for (col, (label, matches)) in cols.iter_mut().zip(drops.iter()) {
            overview_stat_tile(col, label,
                &format_number(rare_session_drop_count(&session.acquired, matches)), TEXT);
        }
    });
    ui.add_space(6.0);
    ui.columns(2, |cols| {
        overview_stat_tile(&mut cols[0], "shinies seen",
            &format_number(session.shiny_seen), ACCENT);
        overview_stat_tile(&mut cols[1], "shinies caught",
            &format_number(session.shiny_captured), GOOD);
    });
}

#[cfg(test)]
mod dashboard_overview_tests {
    use super::rare_session_drop_count;
    use std::collections::BTreeMap;

    #[test]
    fn session_drop_tiles_count_only_matching_battle_drops() {
        let drops = BTreeMap::from([
            ("Boss Token".to_string(), 2),
            ("Boss Token Fragment".to_string(), 3),
            ("Great Ball".to_string(), 100),
            ("Chave Dourada".to_string(), 1),
        ]);
        assert_eq!(rare_session_drop_count(&drops, &["boss token"]), 5);
        assert_eq!(rare_session_drop_count(&drops, &["chave", "key"]), 1);
        assert_eq!(rare_session_drop_count(&drops, &["bicycle"]), 0);
    }
}

/// Aggregated, 90-day battle history is loaded from the same account's
/// local disk file and updated by the native game worker. Never reconstruct
/// historical XP by adding Pokémon and trainer rewards together.
pub(super) fn draw_history_panel(app: &mut ControllerApp, ui: &mut egui::Ui, index: usize) {
    ui.label(RichText::new(tr("Battle history")).size(crate::app::typography::CARD_TITLE)
        .strong().color(TEXT));
    let runtime = &mut app.runtimes[index];
    let profile=runtime.game.profile;
    let history=if let Some(native)=runtime.game.native.as_ref() {
        runtime.hunt.offline_history=None;
        native.history_snapshot()
    } else {
        if ui.small_button(tr("Reload saved history")).clicked() {
            runtime.hunt.offline_history=None;
        }
        runtime.hunt.offline_history
            .get_or_insert_with(||crate::native_history::load_offline(profile)).clone()
    };
    if !history.owner.is_empty() {
        ui.label(RichText::new(format!("{}: {}",tr("Account"),history.owner))
            .size(crate::app::typography::SECONDARY).color(MUTED));
    }
    let totals=history.totals();
    ui.add_space(8.0);
    ui.label(RichText::new(tr(
        "Up to 90 days of battle history, saved locally for each account."
    )).size(crate::app::typography::CAPTION).color(DIM));
    if let Some(error)=history.load_error.as_deref(){
        ui.colored_label(WARN,tr_dynamic(format!("History load: {error}")));
    }
    if let Some(error)=history.save_error.as_deref(){
        ui.colored_label(WARN,tr_dynamic(format!("History save: {error}")));
    }
    ui.add_space(9.0);
    egui::Frame::new().fill(PANEL).corner_radius(10.0)
        .inner_margin(egui::Margin::same(12)).show(ui,|ui|{
        ui.label(RichText::new(tr("Lifetime totals")).size(crate::app::typography::BODY).strong().color(TEXT));
        ui.columns(3,|cols|{
            detail_stat_line(&mut cols[0],tr("kills"),&format_number(totals.kills));
            detail_stat_line(&mut cols[0],tr("captures"),&format_number(totals.captures));
            detail_stat_line(&mut cols[1],tr("Trainer XP earned"),&format_number(totals.trainer_xp));
            detail_stat_line(&mut cols[1],tr("Pokémon XP earned"),&format_number(totals.pokemon_xp));
            detail_stat_line(&mut cols[2],tr("Combat gold"),&format_number(totals.combat_gold));
            detail_stat_line(&mut cols[2],tr("Auto-sale gold"),&format_number(totals.auto_sale_gold));
        });
        ui.label(format!("{}: {} · {}: {}",tr("shinies seen"),totals.shiny_seen,
            tr("shinies caught"),totals.shiny_captured));
    });
    // Only show days containing activity. Rendering fourteen empty progress
    // bars made history look like an enormous blank table for new accounts.
    if let Some(last_day)=history.days.iter().map(|entry|entry.day).max() {
        let mut points=[(0u64,0u64,0u64);14];
        for (index,point) in points.iter_mut().enumerate() {
            point.0=last_day.saturating_sub((13-index) as u64);
        }
        for entry in &history.days {
            let age=last_day.saturating_sub(entry.day);
            if entry.day<=last_day && age<14 {
                let point=&mut points[13-age as usize];
                point.1=point.1.saturating_add(entry.kills);
                point.2=point.2.saturating_add(entry.captures);
            }
        }
        let active=points.iter().filter(|(_,kills,captures)|
            *kills>0 || *captures>0).collect::<Vec<_>>();
        if !active.is_empty() {
            let max_kills=active.iter().map(|(_,kills,_)|*kills)
                .max().unwrap_or(0).max(1);
            ui.add_space(6.0);
            egui::Frame::new().fill(PANEL_ALT).corner_radius(8.0)
                .inner_margin(egui::Margin::same(10)).show(ui,|ui|{
                    ui.label(RichText::new(tr("Recent active days · kills / captures"))
                        .size(crate::app::typography::CONTROL).strong().color(TEXT));
                    for (day,kills,captures) in active.into_iter().rev().take(7) {
                        ui.horizontal(|ui|{
                            ui.add_sized([83.0,16.0],egui::Label::new(
                                RichText::new(history_day_label(*day)).size(crate::app::typography::CAPTION).color(DIM)));
                            ui.add(egui::ProgressBar::new(*kills as f32/max_kills as f32)
                                .desired_width(ui.available_width().clamp(100.0,350.0))
                                .text(format!("{kills} / {captures}")));
                        });
                    }
                });
        }
    }
    ui.add_space(8.0);
    let mut entries=history.days.iter().collect::<Vec<_>>();
    entries.sort_by(|a,b|b.day.cmp(&a.day).then_with(||a.hunt.cmp(&b.hunt)));
    let total_entries=entries.len();
    let displayed_entries=total_entries.min(app.workspace.history_rows_limit);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(tr("Hunt activity")).size(crate::app::typography::BODY).strong().color(TEXT));
        ui.label(RichText::new(format!("{} / {} {}", displayed_entries,
            total_entries, tr("recorded hunt-days"))).size(crate::app::typography::CAPTION).color(DIM));
    });
    egui::Frame::new().fill(PANEL).corner_radius(8.0)
        .inner_margin(egui::Margin::same(8)).show(ui,|ui|{
            egui::ScrollArea::vertical().id_salt(("history-rows",index))
                .max_height(360.0).show(ui,|ui|{
                    if entries.is_empty() {
                        ui.label(tr("No recorded battles yet"));
                    } else {
                        egui::Grid::new(("history-grid",index))
                            .striped(true).spacing([12.0,6.0])
                            .show(ui,|ui|{
                                for heading in ["Date","Hunt","Kills","Caught",
                                    "Trainer XP","Pokémon XP","Gold","Drops"] {
                                    ui.label(RichText::new(tr(heading))
                                        .size(crate::app::typography::CAPTION).strong().color(MUTED));
                                }
                                ui.end_row();
                                for day in entries.into_iter().take(displayed_entries) {
                                    ui.label(RichText::new(history_day_label(day.day)).size(crate::app::typography::CAPTION));
                                    ui.label(RichText::new(compact_text(&day.hunt,25)).size(crate::app::typography::CAPTION))
                                        .on_hover_text(&day.hunt);
                                    ui.label(format_number(day.kills));
                                    ui.label(format_number(day.captures));
                                    ui.label(format_number(day.trainer_xp));
                                    ui.label(format_number(day.pokemon_xp));
                                    ui.label(format_number(day.combat_gold.saturating_add(day.auto_sale_gold)))
                                        .on_hover_text(tr_dynamic(format!("Combat: {} · Auto-sale: {}",
                                            format_number(day.combat_gold),
                                            format_number(day.auto_sale_gold))));
                                    let drop_text=if day.drops.is_empty() {
                                        "—".to_owned()
                                    } else {
                                        format!("{}",day.drops.len())
                                    };
                                    let drops=day.drops.iter()
                                        .map(|(name,qty)|format!("{name} ×{qty}"))
                                        .collect::<Vec<_>>().join("\n");
                                    ui.label(drop_text).on_hover_text(if drops.is_empty() {
                                        tr("No drops recorded").to_owned()
                                    } else {drops});
                                    ui.end_row();
                                }
                            });
                    }
                });
        });
    if displayed_entries<total_entries {
        if ui.small_button(tr("Show 100 more hunt-days")).clicked() {
            app.workspace.history_rows_limit=app.workspace.history_rows_limit.saturating_add(100);
        }
    }
    ui.add_space(7.0);
    ui.label(RichText::new(tr(
        "History begins when this version first records a battle. Previous in-memory sessions cannot be recovered retroactively."
    )).size(crate::app::typography::CAPTION).color(DIM));
}
fn history_day_label(day:u64)->String {
    // Civil-from-days (Gregorian UTC), no OS locale or timezone guesses.
    let z=day as i64+719_468;
    let era=if z>=0{z}else{z-146_096}/146_097;
    let doe=z-era*146_097;
    let yoe=(doe-doe/1460+doe/36_524-doe/146_096)/365;
    let mut year=yoe+era*400;
    let doy=doe-(365*yoe+yoe/4-yoe/100);
    let mp=(5*doy+2)/153;
    let d=doy-(153*mp+2)/5+1;
    let month=mp+if mp<10{3}else{-9};
    if month<=2 {year+=1;}
    format!("{year:04}-{month:02}-{d:02}")
}
#[cfg(test)]
mod history_ui_tests {
    use super::{
        history_day_label, overview_boss, overview_boss_key, overview_team_member_usable,
        overview_trainer_level_label, overview_depot_warning_count,
    };
    use crate::native_boss::BossView;
    use crate::native_hunts::{HuntView, PokemonInfo};

    #[test]
    fn overview_trainer_level_uses_known_running_account_levels_only() {
        assert_eq!(overview_trainer_level_label(true, 350).as_deref(), Some("Lv. 350"));
        assert_eq!(overview_trainer_level_label(true, 0), None);
        assert_eq!(overview_trainer_level_label(false, 350), None);
    }

    #[test]
    fn depot_warning_starts_at_4000_and_excludes_party_and_collection() {
        let mut roster: Vec<_> = (1..=3999).map(|id| PokemonInfo {
            id, ..Default::default()
        }).collect();
        roster.push(PokemonInfo { id: 4000, slot: Some(0), ..Default::default() });
        roster.push(PokemonInfo { id: 4001, ..Default::default() });
        let mut view = HuntView {
            pokemon_roster: roster.into(),
            automation: Some(serde_json::json!({"pokemonTravado":["4001"]})),
            roster_ready: true,
            ..Default::default()
        };
        assert_eq!(overview_depot_warning_count(Some(&view)), None);
        std::sync::Arc::make_mut(&mut view.pokemon_roster)
            .push(PokemonInfo { id: 4002, ..Default::default() });
        assert_eq!(overview_depot_warning_count(Some(&view)), Some(4000));
        view.automation = Some(serde_json::json!({"pokemonTravado":[]}));
        assert_eq!(overview_depot_warning_count(Some(&view)), Some(4001));
        view.roster_ready = false;
        assert_eq!(overview_depot_warning_count(Some(&view)), None);
        assert_eq!(overview_depot_warning_count(None), None);
    }

    #[test]
    fn team_switch_uses_upstream_trainer_level_allowance() {
        let view = HuntView { trainer_level: Some(20), ..Default::default() };
        let allowed = PokemonInfo { level: 25, ..Default::default() };
        let blocked = PokemonInfo { level: 26, ..Default::default() };
        let starter = PokemonInfo { level: 999, starter: true, ..Default::default() };
        assert!(overview_team_member_usable(&view, &allowed));
        assert!(!overview_team_member_usable(&view, &blocked));
        assert!(overview_team_member_usable(&view, &starter));

        let unknown = HuntView::default();
        assert!(!overview_team_member_usable(&unknown, &allowed));
    }

    #[test]
    fn active_boss_remains_visible_without_playable_catalog() {
        let view = BossView {
            state_known: true,
            arena: Some("rayquaza".into()),
            catalog_ready: false,
            ..Default::default()
        };
        assert_eq!(overview_boss_key(&view), Some("rayquaza"));
        assert!(overview_boss(&view).is_none(),
            "the UI must use the authoritative arena even if metadata is missing");
    }

    #[test]
    fn boss_auto_target_is_not_a_current_fight_without_an_arena() {
        let view = BossView {
            state_known: true,
            auto: true,
            auto_key: Some("rayquaza".into()),
            arena: None,
            ..Default::default()
        };
        assert_eq!(overview_boss_key(&view), None,
            "an armed/repeating boss target is not proof of an active boss encounter");
        assert!(overview_boss(&view).is_none());
    }
    #[test]
    fn utc_epoch_date_and_leap_day_are_stable() {
        assert_eq!(history_day_label(0),"1970-01-01");
        assert_eq!(history_day_label(19782),"2024-02-29");
    }

    #[test]
    fn overview_pokemon_grade_display_formats_score_glitch_and_unknown() {
        use super::{overview_pokemon_grade_display, Color32, DIM};
        use crate::native_atlas::PokemonGrade;

        let (score_text, score_color, score_strong) =
            overview_pokemon_grade_display(Some(PokemonGrade::Score(8.42)));
        assert!(score_text.ends_with(" 8.420"));
        assert_eq!(score_color, Color32::from_rgb(255, 184, 220));
        assert!(score_strong);

        let (glitch_text, _, glitch_strong) =
            overview_pokemon_grade_display(Some(PokemonGrade::Glitch));
        assert!(glitch_text.ends_with(" GLITCH"));
        assert!(glitch_strong);

        let (none_text, none_color, none_strong) = overview_pokemon_grade_display(None);
        assert!(none_text.ends_with(" —"));
        assert_eq!(none_color, DIM);
        assert!(!none_strong);
    }
}

/// Dedicated native automation workspace. Keeps settings out of the
/// scrollable dashboard and provides a stable per-account selection.
/// Consistent selected/unselected workspace navigation used by Automation
/// and Hunt Atlas. Tooltips explain controls without inflating the toolbar.
pub(super) fn workspace_tab_button(
    ui: &mut egui::Ui, label: &str, selected: bool, hint: &str,
) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(tr(label)).size(crate::app::typography::CONTROL)
            .strong().color(if selected { TEXT } else { MUTED }))
            .fill(if selected { ACCENT.linear_multiply(0.20) } else { PANEL })
            .stroke(Stroke::new(1.0, if selected { ACCENT } else { BORDER }))
            .corner_radius(7.0),
    ).on_hover_text(tr(hint))
}

