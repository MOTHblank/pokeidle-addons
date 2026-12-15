//! Boss management UI; the game worker owns navigation and all game commands.
//! Reuse the controller's themed cards, badges, resource chips and detail rows.
use super::{
    automation_badge, compact_text, detail_stat_line, draw_native_missing_panel, egui,
    native_atlas, request_item_catalog, resource_chip, tr, tr_dynamic, AtlasReference,
    ControllerApp, GameCommand, RichText, Stroke, ACCENT, BORDER, DIM, MUTED,
    PANEL, PANEL_ALT, TEXT, WARN, GOOD, BAD,
};
use super::hunt_panel::components::{
    atlas_type_multiplier, atlas_type_name, atlas_types_for_active, draw_atlas_matchup,
};
use crate::native_boss::{BossAttemptValue, BossCatalogDrop, BossEntry, BossView, tower, raid};
use crate::native_hunts::HuntView;
use crate::native_items::ItemCatalog;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const BOSS_HISTORY_PAGE_SIZE: usize = 15;

// Favor hover-revealed full names over horizontal overflow on small windows.
fn boss_name_limit(width: f32) -> usize {
    if width < 240.0 { 16 }
    else if width < 340.0 { 24 }
    else { 42 }
}

fn history_range(page: &mut usize, count: usize) -> std::ops::Range<usize> {
    let page_count = count.div_ceil(BOSS_HISTORY_PAGE_SIZE).max(1);
    *page = (*page).min(page_count - 1);
    let start = *page * BOSS_HISTORY_PAGE_SIZE;
    start..(start + BOSS_HISTORY_PAGE_SIZE).min(count)
}

fn leave_confirmation_valid(live: bool, arena: Option<&str>, target: Option<&str>) -> bool {
    live && matches!((arena, target), (Some(arena), Some(target)) if arena == target)
}

fn loot_age(now: u64, at: u64) -> String {
    let elapsed = now.saturating_sub(at);
    if elapsed < 60 {
        "<1m".to_owned()
    } else if elapsed < 3_600 {
        format!("{}m", elapsed / 60)
    } else if elapsed < 86_400 {
        format!("{}h", elapsed / 3_600)
    } else {
        format!("{}d", elapsed / 86_400)
    }
}


const TYPE_ORDER: [&str; 18] = [
    "NORMAL", "FIRE", "WATER", "ELECTRIC", "GRASS", "ICE", "FIGHTING",
    "POISON", "GROUND", "FLYING", "PSYCHIC", "BUG", "ROCK", "GHOST",
    "DRAGON", "DARK", "STEEL", "FAIRY",
];

pub(super) fn ensure_boss_combat_reference(app: &mut ControllerApp) {
    if app.hunt_reference.is_none() && app.hunt_reference_error.is_none() &&
        !app.hunt_reference_busy {
        app.hunt_reference_busy = true;
        let tx = app.hunt_reference_tx.clone();
        std::thread::Builder::new()
            .name("moth-boss-reference-load".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(native_atlas::load)
                    .unwrap_or_else(|_| Err(tr("Pokémon data unavailable").into()));
                let _ = tx.send(result);
            })
            .expect("could not start Boss Farm reference loader");
    }
}

fn boss_type_label(entry: &BossEntry) -> String {
    if entry.types.is_empty() {
        return tr("Type data unavailable").to_owned();
    }
    entry.types.iter().map(|kind| atlas_type_name(kind))
        .collect::<Vec<_>>().join(" · ")
}

fn boss_name_for_key<'a>(view: &'a BossView, key: &'a str) -> &'a str {
    view.catalog.iter()
        .find(|entry| entry.key == key)
        .map(|entry| entry.name.as_str())
        .unwrap_or(key)
}

fn boss_region_name(region: &str) -> String {
    match region {
        "kanto" => "Kanto".to_owned(),
        "johto" => "Johto".to_owned(),
        "hoenn" => "Hoenn".to_owned(),
        "sinnoh" => "Sinnoh".to_owned(),
        "unova" => "Unova".to_owned(),
        "kalos" => "Kalos".to_owned(),
        "alola" => "Alola".to_owned(),
        "galar" => "Galar".to_owned(),
        "paldea" => "Paldea".to_owned(),
        other => other.to_owned(),
    }
}

fn boss_trio_label(entry: &BossEntry) -> Option<String> {
    let trio = entry.trio.as_deref()?;
    Some(match trio {
        "Legendary Birds Trio" => tr("Legendary Birds Trio").to_owned(),
        "Legendary Beasts Trio" => tr("Legendary Beasts Trio").to_owned(),
        "Weather Trio" => tr("Weather Trio").to_owned(),
        "Creation Trio" => tr("Creation Trio").to_owned(),
        "\"Tao\" Trio" => tr("\"Tao\" Trio").to_owned(),
        "Aura Trio" => tr("Aura Trio").to_owned(),
        "Light Trio" => tr("Light Trio").to_owned(),
        "Combat Trio" => tr("Combat Trio").to_owned(),
        "Loyal Trio" => tr("Loyal Trio").to_owned(),
        other => other.to_owned(),
    })
}

fn boss_reward_label(entry: &BossEntry, now: u64) -> Option<String> {
    let reward = entry.reward_at(now)?;
    Some(match reward {
        "tm" => tr("Z-Move + AoE TM").to_owned(),
        "mega" => tr("Mega + Shiny Mega").to_owned(),
        "tickets" => tr("Mystic + Safari").to_owned(),
        other => other.to_owned(),
    })
}

fn format_gems(value: f64) -> String {
    if !value.is_finite() || value <= 0.0 {
        return "0".to_owned();
    }
    if value >= 100.0 {
        format!("{:.0}", value)
    } else if value >= 10.0 {
        format!("{:.1}", value)
    } else {
        format!("{:.2}", value)
    }
}

fn format_drop_rate(drop: &BossCatalogDrop) -> String {
    let qty_prefix = match drop.quantity_range {
        Some((min, max)) if (min, max) != (1, 1) => {
            if min == max {
                Some(format!("×{}", min))
            } else {
                Some(format!("×{}–{}", min, max))
            }
        }
        _ => None,
    };
    match (drop.chance, qty_prefix) {
        (Some(chance), Some(qty)) => {
            let pct = chance * 100.0;
            if pct >= 1.0 {
                format!("{} ({:.1}%)", qty, pct)
            } else {
                format!("{} ({:.2}%)", qty, pct)
            }
        }
        (Some(chance), None) => {
            let pct = chance * 100.0;
            if pct >= 1.0 {
                format!("{:.1}%", pct)
            } else {
                format!("{:.2}%", pct)
            }
        }
        (None, Some(qty)) => qty,
        (None, None) => "—".to_owned(),
    }
}

fn seconds_until_boss_rotation(now: u64) -> u64 {
    let shifted = (now as i64).saturating_add(3 * 3_600);
    (86_400 - shifted.rem_euclid(86_400)) as u64
}

fn boss_region_heading(entry: &BossEntry) -> Option<String> {
    let region = boss_region_name(entry.region.as_deref()?);
    let trio = boss_trio_label(entry)?;
    Some(format!("{} · {}", region, trio))
}

fn boss_damage_multiplier(entry: &BossEntry, hunt: &HuntView) -> String {
    let Some(multiplier) = entry.damage_multiplier(hunt) else {
        return "—".to_owned();
    };
    if (multiplier - multiplier.round()).abs() < 0.05 {
        format!("×{:.0}", multiplier)
    } else if multiplier < 10.0 {
        format!("×{:.2}", multiplier)
    } else {
        format!("×{:.1}", multiplier)
    }
}

fn boss_cooldown_remaining(view: &BossView, now: Instant) -> Option<u64> {
    let until = view.cooldown_until?;
    (until > now).then(|| until.duration_since(now).as_secs_f32().ceil() as u64)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BossCardState {
    Offline,
    Loading,
    Requested,
    Fighting,
    Farming,
    OtherBossActive,
    OperationBusy,
    LevelUnavailable,
    LevelRequired,
    TokensMissing,
    Ready,
}

fn boss_card_state(
    entry: &BossEntry,
    view: &BossView,
    hunt: &HuntView,
    live: bool,
    optimistic_request: Option<&str>,
) -> BossCardState {
    if !live {
        return BossCardState::Offline;
    }
    if !view.state_known {
        return BossCardState::Loading;
    }
    if view.auto && view.auto_key.as_deref() == Some(entry.key.as_str()) {
        return BossCardState::Farming;
    }
    if view.arena.as_deref() == Some(entry.key.as_str()) {
        return BossCardState::Fighting;
    }
    if optimistic_request == Some(entry.key.as_str())
        || view.request_key.as_deref() == Some(entry.key.as_str()) {
        return BossCardState::Requested;
    }
    if optimistic_request.is_some()
        || view.request_key.is_some()
        || view.auto
        || view.arena.is_some() {
        return BossCardState::OtherBossActive;
    }
    if view.busy {
        return BossCardState::OperationBusy;
    }
    let Some(level) = hunt.trainer_level else {
        return BossCardState::LevelUnavailable;
    };
    if level < entry.min_level {
        return BossCardState::LevelRequired;
    }
    let tokens = hunt.items.get(&entry.token_id).copied().unwrap_or(0);
    if tokens < entry.tokens_per_entry {
        return BossCardState::TokensMissing;
    }
    BossCardState::Ready
}

fn boss_status_label(view: &BossView, hunt: &HuntView, live: bool) -> &'static str {
    if !live {
        return tr("Offline");
    }
    if !view.state_known {
        return tr("Loading boss state…");
    }
    if view.phase.starts_with("Stopping") {
        return tr("Stopping boss farm");
    }
    if view.phase.starts_with("Leaving")
        || (view.busy && (view.phase.contains("Returning to saved hunt")
            || view.phase.contains("Restoring saved hunt"))) {
        return tr("Returning to hunt");
    }
    if view.phase.contains("cancel") {
        return tr("Cancelling boss request");
    }
    if view.phase.starts_with("Waiting for boss cooldown")
        || (view.auto && view.arena.is_none()
            && boss_cooldown_remaining(view, Instant::now()).is_some()) {
        return tr("Waiting for next boss…");
    }
    if view.auto {
        return tr("Boss farm active");
    }
    if view.arena.is_some() {
        return tr("Boss fight active");
    }
    if view.request_key.is_some() {
        if hunt.pending_center {
            return tr("Waiting for a safe opening…");
        }
        if hunt.in_center {
            return tr("Starting boss");
        }
        return tr("Going to Pokémon Center");
    }
    if view.busy {
        return tr("Boss operation in progress");
    }
    tr("Ready")
}

fn draw_boss_selector(
    ui: &mut egui::Ui,
    entry: &BossEntry,
    selected: bool,
    view: &BossView,
    hunt: &HuntView,
    live: bool,
    optimistic_request: Option<&str>,
    now: u64,
) -> bool {
    let tokens = hunt.items.get(&entry.token_id).copied().unwrap_or(0);
    let attempts = tokens / entry.tokens_per_entry.max(1);
    let fight_level = entry.fight_level().to_string();
    let state = boss_card_state(entry, view, hunt, live, optimistic_request);
    let (availability, availability_color) = match state {
        BossCardState::Requested => (Some(tr("Requested").to_owned()), WARN),
        BossCardState::Fighting => (Some(tr("Fighting").to_owned()), GOOD),
        BossCardState::Farming => (Some(tr("Farming").to_owned()), GOOD),
        BossCardState::LevelRequired =>
            (Some(format!("{} {}", tr("Required level"), entry.min_level)), WARN),
        BossCardState::Offline
        | BossCardState::Loading
        | BossCardState::OtherBossActive
        | BossCardState::OperationBusy
        | BossCardState::LevelUnavailable
        | BossCardState::TokensMissing
        | BossCardState::Ready => (None, MUTED),
    };
    let emphasized = matches!(
        state,
        BossCardState::Requested | BossCardState::Fighting | BossCardState::Farming
    );
    let emphasis_color = if state == BossCardState::Requested { WARN } else { GOOD };
    let card = egui::Frame::new()
        .fill(if emphasized { emphasis_color.linear_multiply(0.08) }
            else if selected { ACCENT.linear_multiply(0.13) } else { PANEL })
        .stroke(Stroke::new(1.0, if emphasized { emphasis_color.linear_multiply(0.7) }
            else if selected { ACCENT } else { BORDER }))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(9, 7))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(&entry.name).strong().size(crate::app::typography::CONTROL).color(TEXT));
                    ui.label(
                        RichText::new(format!(
                            "{} · Lv {}",
                            boss_type_label(entry), fight_level,
                        ))
                        .size(crate::app::typography::MICRO)
                        .color(MUTED),
                    );
                    if let Some(reward) = boss_reward_label(entry, now) {
                        ui.label(RichText::new(reward).size(crate::app::typography::MICRO).color(ACCENT));
                    }
                    if view.rmt_prices_ready {
                        if let Some(val) = entry
                            .expected_value_at(now, &view.rmt_gem_prices)
                            .filter(|v| v.priced_drops > 0)
                        {
                            ui.label(
                                RichText::new(format!(
                                    "~{} {} / {}{}",
                                    format_gems(val.expected_gems),tr("Gems"),
                                    tr("win"), if val.priced_drops < val.total_drops { " (partial)" } else { "" },
                                ))
                                .size(crate::app::typography::MICRO)
                                .color(GOOD),
                            );
                        }
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(format!("{} {}", attempts, tr("entries")))
                                .size(crate::app::typography::CAPTION)
                                .strong()
                                .color(TEXT),
                        );
                        if let Some(availability) = availability {
                            ui.label(
                                RichText::new(availability)
                                    .size(crate::app::typography::MICRO)
                                    .strong()
                                    .color(availability_color),
                            );
                        }
                    });
                });
            });
        });
    let clicked = ui.interact(
        card.response.rect,
        ui.id().with(("boss-selector", &entry.key)),
        egui::Sense::click(),
    ).on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
    ui.add_space(5.0);
    clicked
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum BossSort {
    #[default]
    Region,
    Value,
    ValuePerToken,
    Attempts,
    Damage,
}

#[derive(Clone, Default)]
pub(super) struct BossFilters {
    query: String,
    region: String,
    reward: String,
    eligible: bool,
    sort: BossSort,
}

fn boss_attempts(entry: &BossEntry, hunt: &HuntView) -> u64 {
    hunt.items.get(&entry.token_id).copied().unwrap_or(0) / entry.tokens_per_entry.max(1)
}

fn filtered_bosses<'a>(
    view: &'a BossView,
    hunt: &HuntView,
    optimistic_request: Option<&str>,
    now: u64,
    filters: &BossFilters,
) -> Vec<&'a BossEntry> {
    let query = filters.query.trim().to_lowercase();
    let mut entries: Vec<_> = view.catalog.iter().filter(|entry| {
        let active = view.arena.as_deref() == Some(entry.key.as_str()) ||
            (view.auto && view.auto_key.as_deref() == Some(entry.key.as_str())) ||
            view.request_key.as_deref() == Some(entry.key.as_str()) ||
            optimistic_request == Some(entry.key.as_str());
        active || ((query.is_empty() || entry.name.to_lowercase().contains(&query) || entry.key.to_lowercase().contains(&query))
            && (filters.region.is_empty() || entry.region.as_deref() == Some(filters.region.as_str()))
            && (filters.reward.is_empty() || entry.reward_at(now) == Some(filters.reward.as_str()))
            && (!filters.eligible || (hunt.trainer_level.is_some_and(|level| level >= entry.min_level) && boss_attempts(entry, hunt) > 0)))
    }).collect();
    let value = |entry: &BossEntry| entry.expected_value_at(now, &view.rmt_gem_prices)
        .filter(|v| v.priced_drops > 0).map(|v| v.expected_gems).unwrap_or(-1.0);
    match filters.sort {
        BossSort::Region => {},
        BossSort::Value => entries.sort_by(|a, b| value(b).total_cmp(&value(a))),
        BossSort::ValuePerToken => entries.sort_by(|a,b| {
            let per_token = |entry: &BossEntry| entry.expected_value_at(now, &view.rmt_gem_prices)
                .filter(|v| v.priced_drops > 0)
                .map(|v| v.expected_gems / entry.tokens_per_entry.max(1) as f64).unwrap_or(-1.0);
            per_token(b).total_cmp(&per_token(a))
        }),
        BossSort::Attempts => entries.sort_by_key(|entry| std::cmp::Reverse(boss_attempts(entry, hunt))),
        BossSort::Damage => entries.sort_by(|a, b| b.damage_multiplier(hunt).unwrap_or(-1.0)
            .total_cmp(&a.damage_multiplier(hunt).unwrap_or(-1.0))),
    }
    entries
}

fn draw_boss_catalog(
    ui: &mut egui::Ui,
    view: &BossView,
    hunt: &HuntView,
    live: bool,
    optimistic_request: Option<&str>,
    selected: &mut String,
    now: u64,
    filters: &mut BossFilters,
) {
    ui.add(egui::TextEdit::singleline(&mut filters.query).hint_text(tr("Search bosses")));
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("boss-region-filter")
            .selected_text(if filters.region.is_empty() { tr("All regions").to_owned() } else { boss_region_name(&filters.region) })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut filters.region, String::new(), tr("All regions"));
                let regions = view.catalog.iter().filter_map(|entry| entry.region.as_deref())
                    .collect::<std::collections::BTreeSet<_>>();
                for region in regions {
                    ui.selectable_value(&mut filters.region, region.to_owned(), boss_region_name(region));
                }
            });
        let rewards = [("", "All rewards"), ("tm", "Z-Move + AoE TM"), ("mega", "Mega + Shiny Mega"), ("tickets", "Mystic + Safari")];
        egui::ComboBox::from_id_salt("boss-reward-filter")
            .selected_text(tr(rewards.iter().find(|(key, _)| *key == filters.reward.as_str()).map(|(_, label)| *label).unwrap_or("All rewards")))
            .show_ui(ui, |ui| {
                for (key, label) in rewards {
                    ui.selectable_value(&mut filters.reward, key.to_owned(), tr(label));
                }
            });
        let sorts = [(BossSort::Region, "Region"), (BossSort::Value, "Estimated value"), (BossSort::ValuePerToken, "Value per token"), (BossSort::Attempts, "Available entries"), (BossSort::Damage, "Boss damage")];
        egui::ComboBox::from_id_salt("boss-sort")
            .selected_text(tr(sorts.iter().find(|(kind, _)| *kind == filters.sort).map(|(_, label)| *label).unwrap_or("Region")))
            .show_ui(ui, |ui| {
                for (kind, label) in sorts { ui.selectable_value(&mut filters.sort, kind, tr(label)); }
            });
        ui.checkbox(&mut filters.eligible, tr("Eligible bosses only"));
        if ui.button(tr("Reset filters")).clicked() { *filters = BossFilters::default(); }
    });
    let entries = filtered_bosses(view, hunt, optimistic_request, now, filters);
    if entries.is_empty() {
        selected.clear();
        ui.label(tr("No bosses match these filters"));
        return;
    }
    if !entries.iter().any(|entry| entry.key == *selected) {
        *selected = entries[0].key.clone();
    }
    let mut last_region = None::<String>;
    for entry in entries {
        if filters.sort == BossSort::Region && entry.region != last_region {
            if last_region.is_some() { ui.add_space(7.0); }
            if let Some(heading) = boss_region_heading(entry) {
                ui.label(RichText::new(heading).size(crate::app::typography::CAPTION).strong().color(ACCENT));
                ui.add_space(4.0);
            }
            last_region = entry.region.clone();
        }
        if draw_boss_selector(ui, entry, selected.as_str() == entry.key,
            view, hunt, live, optimistic_request, now) {
            *selected = entry.key.clone();
        }
    }
}

fn draw_boss_weaknesses(
    ui: &mut egui::Ui,
    reference: Option<&AtlasReference>,
    types: &[String],
) {
    if types.is_empty() { return; }
    let Some(reference) = reference else {
        ui.label(RichText::new(tr("Loading Pokémon data...")).size(crate::app::typography::CAPTION).color(MUTED));
        return;
    };
    let weaknesses = TYPE_ORDER.iter().filter_map(|kind| {
        let multiplier = atlas_type_multiplier(reference, kind, types)?;
        (multiplier > 1.0 + f64::EPSILON).then_some((*kind, multiplier))
    }).collect::<Vec<_>>();
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(tr("Weak to")).size(crate::app::typography::CAPTION).color(MUTED));
        if weaknesses.is_empty() {
            ui.label(RichText::new(tr("No type weakness")).size(crate::app::typography::CAPTION).color(DIM));
        } else {
            for (kind, multiplier) in weaknesses {
                resource_chip(ui, &format!(
                    "{} {:.0}×", atlas_type_name(kind), multiplier,
                ));
            }
        }
    });
}

fn draw_boss_details(
    ui: &mut egui::Ui,
    entry: &BossEntry,
    view: &BossView,
    hunt: &HuntView,
    live: bool,
    reference: Option<&AtlasReference>,
    item_catalog: Option<&ItemCatalog>,
    restock_enabled: bool,
    pending_start: Option<(&str, bool)>,
    action: &mut Option<GameCommand>,
    now: u64,
) {
    let tokens = hunt.items.get(&entry.token_id).copied().unwrap_or(0);
    let attempts = tokens / entry.tokens_per_entry.max(1);
    let level = hunt.trainer_level;
    let has_level = level.is_some_and(|current| current >= entry.min_level);
    let has_tokens = tokens >= entry.tokens_per_entry;
    let pending_mode = pending_start
        .filter(|(key, _)| *key == entry.key.as_str())
        .map(|(_, repeat)| repeat);
    let any_pending = pending_start.is_some();
    let todays_drops = entry.drops_at(now);
    let attempt_value = entry.expected_value_at(now, &view.rmt_gem_prices);

    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(9.0)
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(&entry.name).size(crate::app::typography::CARD_TITLE).strong().color(TEXT));
            ui.horizontal_wrapped(|ui| {
                for kind in &entry.types {
                    ui.label(RichText::new(atlas_type_name(kind)).size(crate::app::typography::CAPTION).color(ACCENT));
                }
                if entry.types.is_empty() {
                    ui.label(RichText::new(tr("Type data unavailable")).size(crate::app::typography::CAPTION).color(DIM));
                }
            });
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                resource_chip(ui, &format!("Lv {}", entry.fight_level()));
                resource_chip(ui, &format!("{} {}", attempts, tr("entries")));
                if let Some(reward) = boss_reward_label(entry, now) {
                    resource_chip(ui, &reward);
                }
                if !todays_drops.is_empty() {
                    if !view.rmt_prices_ready {
                        resource_chip(ui, &format!("{}: …", tr("Est. loot / win")));
                    } else if let Some(val) = attempt_value.as_ref().filter(|v| v.priced_drops > 0) {
                        resource_chip(ui, &format!(
                            "{}: ~{} {}",
                            tr("Est. loot / win"),
                            format_gems(val.expected_gems),tr("Gems"),
                        ));
                        if attempts > 0 {
                            resource_chip(ui, &format!(
                                "{}: ~{} {}",
                                tr("If every entry wins"),
                                format_gems(val.expected_gems * attempts as f64),tr("Gems"),
                            ));
                        }
                    } else {
                        resource_chip(ui, &format!("{}: —", tr("Est. loot / win")));
                    }
                }
                resource_chip(ui, &format!(
                    "{}: {}", tr("Boss damage"), boss_damage_multiplier(entry, hunt),
                ));
                if !has_level {
                    let current = level.map(|value| value.to_string()).unwrap_or_else(|| "—".into());
                    resource_chip(ui, &format!(
                        "{}: {} / {}", tr("Trainer level"), current, entry.min_level,
                    ));
                }
            });
            ui.add_space(5.0);
            draw_boss_weaknesses(ui, reference, &entry.types);
            draw_party_assessment(ui, entry, hunt, reference);
            if let Some(total) = view.server_victories.as_ref().map(|v| v.get(&entry.key).copied().unwrap_or(0)) {
                ui.label(format!("{}: {}", tr("Lifetime server victories"), total));
            }
            if let Some(val) = attempt_value.as_ref().filter(|v| v.priced_drops > 0) {
                ui.label(format!("{}: {} / {} · {}: {}",
                    tr("Priced rewards"), val.priced_drops, val.total_drops,
                    tr("Unknown probabilities"), val.unknown_chance_drops));
                ui.label(format!("{}: ~{} {}",
                    tr("Gross loot per token (on win)"),
                    format_gems(val.expected_gems / entry.tokens_per_entry.max(1) as f64), tr("Gems")));
                if let Some(rate) = view.win_rate(&entry.key) {
                    let gross = val.expected_gems * rate;
                    ui.label(format!("{}: ~{} {} ({:.1}%)",
                        tr("Win-rate adjusted loot per entry"), format_gems(gross), tr("Gems"), rate * 100.0));
                    if let Some(price) = token_price(view, entry.token_id) {
                        ui.label(format!("{}: {:+.2} {}",
                            tr("Estimated net per entry (priced loot)"), gross - price * entry.tokens_per_entry as f64, tr("Gems")));
                    }
                }
            }
            egui::CollapsingHeader::new(tr("Three-day reward forecast"))
                .id_salt(("boss-forecast", &entry.key)).show(ui, |ui| {
                    for (offset, label) in ["Today", "Tomorrow", "Day after tomorrow"].into_iter().enumerate() {
                        let when = now.saturating_add(offset as u64 * 86_400);
                        let reward = boss_reward_label(entry, when).unwrap_or_else(|| "—".into());
                        let value = entry.expected_value_at(when, &view.rmt_gem_prices);
                        ui.label(format!("{}: {} · {}", tr(label), reward, value_text(value.as_ref(), 1.0)));
                    }
                });
            if let Some(stats) = view.statistics.get(&entry.key) {
                egui::CollapsingHeader::new(tr("Boss statistics"))
                    .id_salt(("boss-stats", &entry.key))
                    .show(ui, |ui| {
                        ui.label(tr("Recorded totals since tracking began (older losses unavailable)"));
                        let encounters = stats.victories.saturating_add(stats.defeats);
                        ui.horizontal_wrapped(|ui| {
                            resource_chip(ui, &format!("{}: {}", tr("Victories"), stats.victories));
                            resource_chip(ui, &format!("{}: {}", tr("Defeats"), stats.defeats));
                            if encounters > 0 {
                                resource_chip(ui, &format!("{}: {:.1}%", tr("Win rate"),
                                    stats.victories as f64 * 100.0 / encounters as f64));
                            }
                        });
                        let current_price = |id: u64| view.rmt_gem_prices.get(&id)
                            .and_then(|p| p.avg_gems).filter(|v| v.is_finite() && *v > 0.0);
                        let gross: f64 = stats.quantities.iter().filter_map(|(&id, &qty)|
                            current_price(id).map(|p| p * qty as f64)).sum();
                        if view.rmt_prices_ready {
                            ui.label(format!("{}: ~{} {}", tr("Recorded loot value (priced items only)"), format_gems(gross), tr("Gems")));
                            if stats.observed_entries>0{
                                let tracked_gross:f64=stats.observed_drops.iter().filter_map(|(&id,&qty)|
                                    current_price(id).map(|price|price*qty as f64)).sum();
                                let costs:Option<f64>=stats.observed_tokens.iter().map(|(&id,&qty)|
                                    current_price(id).map(|price|price*qty as f64)).sum();
                                ui.label(format!("{}: {} · {}: {} · {}: {} · {}: {}",
                                    tr("Observed paid entries"),stats.observed_entries,tr("Victories"),stats.observed_wins,
                                    tr("Defeats"),stats.observed_losses,tr("Exits"),stats.observed_exits));
                                for (&id,&qty) in &stats.observed_tokens{
                                    ui.label(format!("{}: {} ×{}",tr("Entry token cost (catalog)"),crate::native_items::display_name(item_catalog,id),qty));
                                }
                                let unresolved=stats.observed_entries.saturating_sub(stats.observed_wins.saturating_add(stats.observed_losses).saturating_add(stats.observed_exits));
                                if unresolved>0{ui.label(format!("{}: {}",tr("Unresolved entries"),unresolved));}
                                if let Some(cost)=costs{
                                    ui.label(format!("{}: {:+.2} {}",tr("Observed-entry net (priced loot)"),tracked_gross-cost,tr("Gems")));
                                }
                            }else{ui.label(tr("Historical entries were not tracked; net value is unavailable."));}
                            let mut actual = 0.0;
                            let mut expected = 0.0;
                            let mut comparable = 0u64;
                            for battle in view.log.iter().filter(|battle| battle.key == entry.key) {
                                if let Some(value) = entry.expected_value_at(battle.at, &view.rmt_gem_prices)
                                    .filter(|value| value.priced_drops > 0) {
                                    let observed: f64 = battle.drops.iter().filter_map(|drop|
                                        current_price(drop.item_id).map(|price| price * drop.quantity as f64)).sum();
                                    actual += observed;
                                    expected += value.expected_gems;
                                    comparable += 1;
                                }
                            }
                            if comparable > 0 {
                                ui.label(format!("{} ({}): {} / {} {}", tr("Retained wins: actual / expected"),
                                    comparable, format_gems(actual), format_gems(expected), tr("Gems")));
                            }
                        }
                        for (&id, &qty) in &stats.quantities {
                            let observed = stats.drop_encounters.get(&id).copied().unwrap_or(0);
                            let rate = if stats.victories > 0 { observed as f64 * 100.0 / stats.victories as f64 } else { 0.0 };
                            ui.label(format!("{} ×{} · {}: {:.1}%",
                                crate::native_items::display_name(item_catalog, id), qty, tr("Observed drop rate"), rate));
                        }
                    });
            }
            if !todays_drops.is_empty() {
                ui.add_space(7.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(tr("Today's drops")).size(crate::app::typography::CAPTION).strong().color(TEXT));
                    ui.label(
                        RichText::new(format!("({})", tr("7d RMT gems avg")))
                            .size(crate::app::typography::MICRO)
                            .color(DIM),
                    );
                });
                ui.add_space(3.0);
                for drop in todays_drops {
                    let catalog_name = crate::native_items::display_name(item_catalog, drop.item_id);
                    let item_name = if catalog_name.starts_with("Item #") {
                        drop.name.clone().unwrap_or(catalog_name)
                    } else {
                        catalog_name
                    };
                    let rate = format_drop_rate(drop);
                    let price_text = if !view.rmt_prices_ready {
                        "…".to_owned()
                    } else if let Some(avg_gems) = view
                        .rmt_gem_prices
                        .get(&drop.item_id)
                        .and_then(|p| p.avg_gems)
                        .filter(|g| g.is_finite() && *g > 0.0)
                    {
                        if let Some(eq) = drop.expected_quantity() {
                            format!(
                                "{} {} (+{} {}/{})",
                                format_gems(avg_gems),tr("Gems"),
                                format_gems(eq * avg_gems),tr("Gems"),
                                tr("try"),
                            )
                        } else {
                            format!("{} {}",format_gems(avg_gems),tr("Gems"))
                        }
                    } else {
                        tr("No gem sales (7d)").to_owned()
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(item_name).size(crate::app::typography::CAPTION).color(TEXT));
                        ui.label(RichText::new(rate).size(crate::app::typography::CAPTION).color(MUTED));
                        ui.label(RichText::new(price_text).size(crate::app::typography::CAPTION).color(GOOD));
                    });
                }
            }

            ui.add_space(8.0);
            let lead_types = reference.map(|guide| atlas_types_for_active(hunt, guide))
                .unwrap_or_default();
            draw_atlas_matchup(
                ui,
                reference,
                &lead_types,
                &entry.types,
                hunt.active_pokemon.as_ref().map(|pokemon| pokemon.name.as_str())
                    .unwrap_or(tr("Your Pokémon")),
                &entry.name,
                tr("Against your active Pokémon"),
            );

            if !restock_enabled {
                ui.add_space(7.0);
                ui.label(
                    RichText::new(tr("Restock is off for this account."))
                        .size(crate::app::typography::CAPTION)
                        .color(MUTED),
                );
            }

            let ready = live
                && !view.tower.busy() && !view.raid.busy()
                && view.state_known
                && !view.busy
                && !view.auto
                && view.arena.is_none()
                && !any_pending
                && has_level
                && has_tokens;
            ui.add_space(9.0);
            ui.horizontal_wrapped(|ui| {
                let farm_label = tr("Auto farm");
                if pending_mode == Some(true) {
                    ui.add_enabled(false,
                        egui::Button::new(RichText::new(tr("Starting farm…")).strong())
                            .fill(WARN.linear_multiply(0.14))
                            .stroke(Stroke::new(1.0, WARN.linear_multiply(0.7)))
                            .corner_radius(8.0));
                    let progress = if view.request_key.is_some() {
                        boss_status_label(view, hunt, live)
                    } else if hunt.in_center {
                        tr("Starting boss")
                    } else {
                        tr("Waiting for a safe opening…")
                    };
                    ui.label(
                        RichText::new(progress)
                            .size(crate::app::typography::CAPTION)
                            .strong()
                            .color(WARN),
                    );
                } else if ui.add_enabled(
                    ready,
                    egui::Button::new(RichText::new(farm_label).strong())
                        .fill(if ready { ACCENT.linear_multiply(0.32) } else { PANEL_ALT })
                        .stroke(Stroke::new(
                            1.0,
                            if ready { ACCENT.linear_multiply(0.65) } else { BORDER },
                        ))
                        .corner_radius(8.0),
                ).on_hover_text(tr("Farm until tokens run out")).clicked() {
                    *action = Some(GameCommand::BossStart {
                        key: entry.key.clone(),
                        repeat: true,
                    });
                }
                if pending_mode == Some(false) {
                    ui.add_enabled(false,
                        egui::Button::new(tr("Starting fight…"))
                            .fill(WARN.linear_multiply(0.14))
                            .stroke(Stroke::new(1.0, WARN.linear_multiply(0.7))));
                    let progress = if view.request_key.is_some() {
                        boss_status_label(view, hunt, live)
                    } else if hunt.in_center {
                        tr("Starting boss")
                    } else {
                        tr("Waiting for a safe opening…")
                    };
                    ui.label(
                        RichText::new(progress)
                            .size(crate::app::typography::CAPTION)
                            .strong()
                            .color(WARN),
                    );
                } else if ui.add_enabled(
                    ready,
                    egui::Button::new(tr("Fight once")),
                ).clicked() {
                    *action = Some(GameCommand::BossStart {
                        key: entry.key.clone(),
                        repeat: false,
                    });
                }
            });
        });
}

fn draw_boss_status_card(
    app: &mut ControllerApp,
    ui: &mut egui::Ui,
    index: usize,
    view: &BossView,
    hunt: &HuntView,
    live: bool,
    action: &mut Option<GameCommand>,
) {
    egui::Frame::new()
        .fill(PANEL_ALT)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let optimistic_start = app.workspace.boss_start_pending[index].as_ref();
            let status = if optimistic_start.is_some() && view.request_key.is_none() {
                if !live {
                    tr("Offline")
                } else if hunt.in_center {
                    tr("Starting boss")
                } else {
                    tr("Waiting for a safe opening…")
                }
            } else {
                boss_status_label(view, hunt, live)
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(tr("Boss status"))
                        .size(crate::app::typography::BODY)
                        .strong()
                        .color(TEXT),
                );
                let settled = view.auto
                    || view.arena.is_some()
                    || (!view.busy && view.request_key.is_none() && optimistic_start.is_none());
                automation_badge(
                    ui, "Status", status,
                    live && view.state_known && view.warning.is_none() && settled,
                );
            });
            if let Some(arena) = view.arena.as_deref() {
                detail_stat_line(ui, tr("Fighting"), boss_name_for_key(view, arena));
            } else if let Some(key) = view.auto_key.as_deref() {
                detail_stat_line(ui, tr("Farm target"), boss_name_for_key(view, key));
            } else if let Some(key) = view.request_key.as_deref() {
                detail_stat_line(ui, tr("Target boss"), boss_name_for_key(view, key));
            } else if let Some((key, _, _)) = optimistic_start {
                detail_stat_line(ui, tr("Target boss"), boss_name_for_key(view, key));
            }
            if let Some(original) = view.original_hunt.as_deref() {
                detail_stat_line(ui, tr("Return destination"), original);
            }
            if view.auto || view.request_key.is_some() {
                if let Some(seconds) = boss_cooldown_remaining(view, Instant::now()) {
                    let remaining = format!("{}s", seconds);
                    detail_stat_line(ui, tr("Next fight"), &remaining);
                    ui.ctx().request_repaint_after(Duration::from_millis(250));
                }
            }
            if let Some(warning) = view.warning.as_deref() {
                ui.label(RichText::new(tr(warning)).size(crate::app::typography::CAPTION).color(WARN));
            }
            if let Some(warning) = hunt.navigation_warning.as_deref() {
                ui.label(RichText::new(tr(warning)).size(crate::app::typography::CAPTION).color(WARN));
            }
            if let Some(error) = app.workspace.boss_action_error[index].clone() {
                ui.add_space(5.0);
                egui::Frame::new()
                    .fill(BAD.linear_multiply(0.06))
                    .stroke(Stroke::new(1.0, BAD.linear_multiply(0.35)))
                    .corner_radius(7.0)
                    .inner_margin(egui::Margin::symmetric(9, 6))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(error).size(crate::app::typography::CAPTION).color(BAD));
                            if ui.small_button(tr("Dismiss")).clicked() {
                                app.workspace.boss_action_error[index] = None;
                            }
                        });
                    });
            }

            // Never let a confirmation from a previous arena or
            // disconnected session authorize leaving a new encounter.
            if app.workspace.boss_leave_confirm[index]
                && !leave_confirmation_valid(
                    live, view.arena.as_deref(),
                    app.workspace.boss_leave_target[index].as_deref(),
                )
            {
                app.workspace.boss_leave_confirm[index] = false;
                app.workspace.boss_leave_target[index] = None;
            }

            let stopping = app.workspace.boss_stop_pending[index].is_some()
                || view.phase.starts_with("Stopping");
            let leaving = app.workspace.boss_leave_pending[index].is_some()
                || view.phase.starts_with("Leaving");
            let pending_entry = view.can_stop
                && view.request_key.is_some()
                && view.arena.is_none()
                && !view.auto;
            let can_stop = live && view.can_stop;
            let can_leave = live && view.arena.is_some() && !leaving;
            if stopping || can_stop || leaving || can_leave {
                ui.add_space(8.0);
                let compact_actions = ui.available_width() < 340.0;
                ui.horizontal_wrapped(|ui| {
                    let stop_label = if pending_entry {
                        tr("Cancel request")
                    } else if compact_actions {
                        tr("Stop & return")
                    } else {
                        tr("Stop farm and return")
                    };
                    if stopping {
                        ui.add_enabled(false, egui::Button::new(tr("Stopping…"))
                            .fill(WARN.linear_multiply(0.14))
                            .stroke(Stroke::new(1.0, WARN.linear_multiply(0.7))));
                        ui.label(RichText::new(tr("Waiting for server confirmation…"))
                            .size(crate::app::typography::CAPTION).color(WARN));
                    } else if can_stop && ui.button(stop_label)
                        .on_hover_text(if pending_entry {
                            tr("Cancel the pending boss request")
                        } else {
                            tr("Stop farm and return")
                        }).clicked() {
                        *action = Some(GameCommand::BossStop);
                        app.workspace.boss_leave_confirm[index] = false;
                        app.workspace.boss_leave_target[index] = None;
                    }

                    let leave_label = if compact_actions {
                        tr("Leave arena")
                    } else {
                        tr("Leave boss encounter")
                    };
                    if leaving {
                        ui.add_enabled(false, egui::Button::new(tr("Leaving…"))
                            .fill(WARN.linear_multiply(0.14))
                            .stroke(Stroke::new(1.0, WARN.linear_multiply(0.7))));
                        ui.label(RichText::new(tr("Returning to the saved hunt…"))
                            .size(crate::app::typography::CAPTION).color(WARN));
                    } else if can_leave && ui.add(
                        egui::Button::new(RichText::new(leave_label).color(WARN))
                            .stroke(Stroke::new(1.0, WARN.linear_multiply(0.5))),
                    ).on_hover_text(
                        tr("Leaving an active boss encounter may forfeit its entry. Confirm?"),
                    ).clicked() {
                        app.workspace.boss_leave_confirm[index] = true;
                        app.workspace.boss_leave_target[index] = view.arena.clone();
                    }
                });
            }
            if app.workspace.boss_leave_confirm[index] {
                ui.add_space(7.0);
                egui::Frame::new()
                    .fill(WARN.linear_multiply(0.08))
                    .stroke(Stroke::new(1.0, WARN.linear_multiply(0.5)))
                    .corner_radius(7.0)
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(tr("Leaving an active boss encounter may forfeit its entry. Confirm?"))
                                .size(crate::app::typography::SECONDARY)
                                .color(WARN),
                        );
                        ui.horizontal_wrapped(|ui| {
                            if ui.add_enabled(
                                leave_confirmation_valid(
                                    live, view.arena.as_deref(),
                                    app.workspace.boss_leave_target[index].as_deref(),
                                ),
                                egui::Button::new(tr("Confirm leave")),
                            ).clicked() {
                                *action = Some(GameCommand::BossLeave);
                                app.workspace.boss_leave_confirm[index] = false;
                                app.workspace.boss_leave_target[index] = None;
                            }
                            if ui.button(tr("Cancel")).clicked() {
                                app.workspace.boss_leave_confirm[index] = false;
                                app.workspace.boss_leave_target[index] = None;
                            }
                        });
                    });
            }
        });
}

fn draw_boss_history_card(
    app: &mut ControllerApp,
    ui: &mut egui::Ui,
    index: usize,
    view: &BossView,
    now: u64,
) {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new(tr("Boss history"))
                    .size(crate::app::typography::BODY)
                    .strong()
                    .color(TEXT),
            );
            ui.horizontal_wrapped(|ui| {
                resource_chip(
                    ui,
                    &format!("{}: {}", tr("Recorded victories"), view.log.len()),
                );
            });
            if let Some(error) = view.storage_warning.as_deref() {
                ui.label(RichText::new(tr(error)).size(crate::app::typography::CAPTION).color(WARN));
            }
            if let Ok(status) = view.write_status.lock() {
                if let Some(error) = status.warning.as_deref() {
                    ui.label(
                        RichText::new(format!(
                            "{}: {}",
                            tr("Boss loot could not be saved; retrying"),
                            error,
                        ))
                        .size(crate::app::typography::CAPTION)
                        .color(WARN),
                    );
                }
            }
    
            let mut totals = BTreeMap::<u64, u64>::new();
            for battle in view.log.iter() {
                for drop in &battle.drops {
                    let total = totals.entry(drop.item_id).or_default();
                    *total = total.saturating_add(drop.quantity);
                }
            }
            if view.log.is_empty() {
                ui.label(
                    RichText::new(tr("No boss victories recorded yet."))
                        .size(crate::app::typography::CAPTION)
                        .color(DIM),
                );
            } else if totals.is_empty() {
                ui.label(
                    RichText::new(tr("No loot was recorded in these victories."))
                        .size(crate::app::typography::CAPTION)
                        .color(DIM),
                );
            } else {
                ui.add_space(7.0);
                egui::CollapsingHeader::new(format!(
                    "{} ({})", tr("Loot totals"), totals.len(),
                ))
                .id_salt(("boss-loot-totals", index))
                .default_open(false)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (id, quantity) in &totals {
                            let name = crate::native_items::display_name(
                                app.inventory_catalog.as_deref(),
                                *id,
                            );
                            resource_chip(ui, &format!("×{quantity} {name}"));
                        }
                    });
                });
            }
    
            if !view.log.is_empty() {
                ui.add_space(10.0);
                ui.separator();
    
                // A per-account filter and bounded page keep the
                // retained 500-entry journal navigable without
                // creating hundreds of widgets on every repaint.
                let mut boss_names = BTreeMap::<String, String>::new();
                for result in view.log.iter().rev() {
                    if !result.key.is_empty() {
                        boss_names.entry(result.key.clone())
                            .or_insert_with(|| result.boss.clone());
                    }
                }
                let filter = &mut app.workspace.boss_history_filter[index];
                if !filter.is_empty() && !boss_names.contains_key(filter.as_str()) {
                    filter.clear();
                }
                if boss_names.len() > 1 {
                    let previous_filter = filter.clone();
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(tr("Filter history"))
                                .size(crate::app::typography::CAPTION)
                                .color(MUTED),
                        );
                        let selected_name = boss_names
                            .get(filter.as_str()).map(String::as_str)
                            .unwrap_or(tr("All bosses"));
                        let max_chars = boss_name_limit(ui.available_width());
                        egui::ComboBox::from_id_salt(("boss-history-filter", index))
                            .selected_text(compact_text(selected_name, max_chars))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut *filter,
                                    String::new(),
                                    tr("All bosses"),
                                );
                                for (key, name) in &boss_names {
                                    ui.selectable_value(
                                        &mut *filter,
                                        key.clone(),
                                        compact_text(name, max_chars),
                                    ).on_hover_text(name);
                                }
                            })
                            .response
                            .on_hover_text(selected_name);
                    });
                    if *filter != previous_filter {
                        app.workspace.boss_history_page[index] = 0;
                    }
                } else if !filter.is_empty() {
                    filter.clear();
                    app.workspace.boss_history_page[index] = 0;
                }
                let filtered: Vec<_> = view.log.iter().rev()
                    .filter(|result| filter.is_empty() || result.key == *filter)
                    .collect();
                let count = filtered.len();
                let page = &mut app.workspace.boss_history_page[index];
                let page_count = count.div_ceil(BOSS_HISTORY_PAGE_SIZE).max(1);
                *page = (*page).min(page_count - 1);
                if page_count > 1 {
                    ui.horizontal_wrapped(|ui| {
                        if ui.add_enabled(
                            *page > 0,
                            egui::Button::new(tr("Previous")),
                        ).clicked() {
                            *page -= 1;
                        }
                        if ui.add_enabled(
                            *page + 1 < page_count,
                            egui::Button::new(tr("Next")),
                        ).clicked() {
                            *page += 1;
                        }
                        ui.label(
                            RichText::new(format!(
                                "{} {} / {}",
                                tr("Page"), *page + 1, page_count,
                            ))
                            .size(crate::app::typography::CAPTION)
                            .color(DIM),
                        );
                    });
                }
                // Compute the range after clicks: the count and rows
                // now describe the same page in this exact frame.
                let range = history_range(page, count);
                if filtered.is_empty() {
                    ui.label(
                        RichText::new(tr("No victories match this boss."))
                            .size(crate::app::typography::CAPTION)
                            .color(DIM),
                    );
                }
                // Both navigation and row selection use this
                // frame's final, clamped page index.
                for result in &filtered[range] {
                    let drops = if result.drops.is_empty() {
                        tr("No items").to_owned()
                    } else {
                        result.drops.iter().map(|drop| {
                            let name = crate::native_items::display_name(
                                app.inventory_catalog.as_deref(),
                                drop.item_id,
                            );
                            format!("{} ×{}", name, drop.quantity)
                        }).collect::<Vec<_>>().join(" · ")
                    };
                    let name_limit = boss_name_limit(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(compact_text(&result.boss, name_limit))
                                .size(crate::app::typography::SECONDARY)
                                .strong()
                                .color(TEXT),
                        ).on_hover_text(&result.boss);
                        ui.label(
                            RichText::new(loot_age(now, result.at))
                                .size(crate::app::typography::CAPTION)
                                .color(DIM),
                        );
                    });
                    ui.add(
                        egui::Label::new(RichText::new(drops).size(crate::app::typography::CAPTION).color(MUTED))
                            .wrap(),
                    );
                    ui.add_space(6.0);
                    ui.separator();
                }
            }
            if view.log.len() >= 500 {
                ui.label(
                    RichText::new(tr("Only the latest 500 victories are retained per account."))
                        .size(crate::app::typography::CAPTION)
                        .color(DIM),
                );
            }
        });
}

fn draw_party_assessment(ui:&mut egui::Ui,entry:&BossEntry,hunt:&HuntView,reference:Option<&AtlasReference>){
    egui::CollapsingHeader::new(tr("Party combat assessment")).id_salt(("boss-party", &entry.key)).show(ui,|ui|{
        if !hunt.roster_ready {ui.label(tr("Waiting for the server-provided Pokémon roster"));return;}
        ui.label(tr("Type matchups use unlocked moves or species types; they are not a battle simulation."));
        let mut party:Vec<_>=hunt.pokemon_roster.iter().filter(|p|p.slot.is_some()).collect();
        party.sort_by_key(|p|p.slot);
        let denominator=entry.team_level.unwrap_or_else(||entry.fight_level()).max(1);
        for p in party {
            let species=reference.and_then(|r|p.species_id.and_then(|id|r.species.get(&id)));
            let types=if p.types.is_empty(){species.map(|s|s.types.as_slice()).unwrap_or(&[])}else{p.types.as_slice()};
            let contribution=(f64::from(p.level)/f64::from(denominator)).min(1.0);
            let mut attack_types:Vec<&str>=species.into_iter().flat_map(|s|s.moves.iter())
                .filter(|m|m.min_level<=p.level&&m.power>0.0).map(|m|m.move_type.as_str()).collect();
            if attack_types.is_empty(){attack_types.extend(types.iter().map(String::as_str));}
            let best=reference.and_then(|r|attack_types.iter().filter_map(|kind|atlas_type_multiplier(r,kind,&entry.types)).max_by(f64::total_cmp));
            let worst=reference.and_then(|r|entry.types.iter().filter_map(|kind|atlas_type_multiplier(r,kind,types)).max_by(f64::total_cmp));
            ui.horizontal_wrapped(|ui|{
                ui.label(RichText::new(format!("{} · Lv {}",p.name,p.level)).strong());
                ui.label(format!("HP {}/{} · {} {:.2}",p.hp.map(|x|x.to_string()).unwrap_or_else(||"—".into()),
                    p.max_hp.map(|x|x.to_string()).unwrap_or_else(||"—".into()),tr("Strength"),contribution));
                if let Some(n)=best{ui.label(format!("{} ×{:.2}",tr("Best attack type"),n));}
                if let Some(n)=worst{ui.label(format!("{} ×{:.2}",tr("Worst incoming type"),n));}
            });
        }
    });
}

fn token_price(view: &BossView, item_id: u64) -> Option<f64> {
    view.rmt_gem_prices.get(&item_id).and_then(|p| p.avg_gems)
        .filter(|p| p.is_finite() && *p > 0.0)
}

fn value_text(value: Option<&BossAttemptValue>, divisor: f64) -> String {
    match value {
        Some(v) if v.priced_drops > 0 => format!("~{} {}{}",
            format_gems(v.expected_gems / divisor), tr("Gems"),
            if v.priced_drops < v.total_drops { " (partial)" } else { "" }),
        Some(v) if v.total_drops == 0 => format!("0 {}", tr("Gems")),
        _ => "—".into(),
    }
}

fn draw_tower_planner(ui: &mut egui::Ui, view: &BossView, hunt: &HuntView, now: u64,
    index: usize, catalog: Option<&ItemCatalog>, live: bool, action:&mut Option<GameCommand>) {
    egui::CollapsingHeader::new(tr("Eternal Tower"))
        .id_salt(("tower-planner", index)).default_open(true).show(ui, |ui| {
            let tower = &view.tower;
            let tokens = hunt.items.get(&tower::TOKEN_ID).copied().unwrap_or(0);
            ui.horizontal_wrapped(|ui| {
                resource_chip(ui, &format!("{}: {}", tr("Boss Tokens"), tokens));
                resource_chip(ui, match (tower.enabled, tower.active, tower.used_today) {
                    (Some(false), _, _) => tr("Closed"),
                    (_, Some(true), _) => tr("In progress"),
                    (_, _, Some(true)) => tr("Used today"),
                    (Some(true), Some(false), Some(false)) => tr("Available"),
                    _ => tr("Waiting for Tower information"),
                });
                if let Some(rotation) = tower.rotation.and_then(|r| tower::ROTATIONS.get(usize::from(r)-1)) {
                    resource_chip(ui, rotation);
                }
                if let Some(rotation) = tower.next_rotation.and_then(|r| tower::ROTATIONS.get(usize::from(r)-1)) {
                    resource_chip(ui, &format!("{}: {}", tr("Tomorrow"), rotation));
                }
                if let Some(reset) = tower.next_reset_ms {
                    let remaining = (reset / 1000).saturating_sub(now);
                    resource_chip(ui, &format!("{}: {:02}:{:02}:{:02}", tr("Reset"),
                        remaining/3600, remaining/60%60, remaining%60));
                }
            });
            if let Some(floor) = tower.floor {
                ui.label(format!("{}: {} / {}", tr("Floor"), floor,
                    tower.target.map(|n| n.to_string()).unwrap_or_else(|| "—".into())));
            }
            if let Some(best) = tower.best_floor {
                ui.label(format!("{}: {} · {}: {}", tr("Weekly best floor"), best,
                    tr("Rank"), tower.weekly_rank.map(|n| n.to_string()).unwrap_or_else(|| "—".into())));
            }
            if !tower.status.is_empty() { ui.label(tr_dynamic(tower.status.clone())); }
            let mut preferences=tower.preferences;
            ui.horizontal_wrapped(|ui|{
                let options=[(tower::GuardianPreference::Manual,"Manual"),(tower::GuardianPreference::Heal,"Heal 15%"),
                    (tower::GuardianPreference::Revive,"Revive strongest or heal"),(tower::GuardianPreference::Aoe,"AoE strongest or heal")];
                egui::ComboBox::from_id_salt(("tower-guardian-choice",index))
                    .selected_text(tr(options.iter().find(|(v,_)|*v==preferences.guardian).map(|(_,s)|*s).unwrap_or("Manual")))
                    .show_ui(ui,|ui|{for (v,s) in options{ui.selectable_value(&mut preferences.guardian,v,tr(s));}});
                let options=[(tower::CommonPreference::Manual,"Manual"),(tower::CommonPreference::Damage,"Damage +10%"),(tower::CommonPreference::Defense,"Defense +10%")];
                egui::ComboBox::from_id_salt(("tower-common-choice",index))
                    .selected_text(tr(options.iter().find(|(v,_)|*v==preferences.common).map(|(_,s)|*s).unwrap_or("Manual")))
                    .show_ui(ui,|ui|{for (v,s) in options{ui.selectable_value(&mut preferences.common,v,tr(s));}});
                if live && preferences!=tower.preferences{*action=Some(GameCommand::TowerPreferences(preferences));}
            });
            ui.label(tr("Guardian / common floor preferences. Automatic choices are opt-in for this session and submit in the final 5 seconds."));
            if let Some(warning) = &tower.warning { ui.label(RichText::new(tr_dynamic(warning.clone())).color(WARN)); }
            if tower.active == Some(true) {
                let mut party:Vec<_> = hunt.pokemon_roster.iter().filter(|p|p.slot.is_some()).collect();
                party.sort_by_key(|p| p.slot);
                ui.horizontal_wrapped(|ui| {
                    for p in &party {
                        resource_chip(ui,&format!("{} · Lv {} · HP {}/{}",p.name,p.level,
                            p.hp.map(|n|n.to_string()).unwrap_or_else(||"—".into()),
                            p.max_hp.map(|n|n.to_string()).unwrap_or_else(||"—".into())));
                    }
                });
                if let Some(choice) = tower.choice.as_ref() {
                    let seconds = choice.deadline.saturating_sub(now.saturating_mul(1000)) / 1000;
                    ui.label(format!("{}: {}s",tr("Choose next floor bonus"),seconds));
                    ui.ctx().request_repaint_after(Duration::from_secs(1));
                    if live && tower.choice_available() && choice.deadline > now.saturating_mul(1000) {
                        let mut choose = |option:&str,pokemon_id:Option<u64>| {
                            *action=Some(GameCommand::TowerChoice {floor:choice.floor,deadline:choice.deadline,option:option.into(),pokemon_id});
                        };
                        ui.horizontal_wrapped(|ui| {
                            if choice.guardian {
                                if ui.button(tr("Heal 15%")).clicked() { choose("cura",None); }
                                for p in &party {
                                    if p.hp == Some(0) && ui.button(format!("{} {}",tr("Revive 5%"),p.name)).clicked() {
                                        choose("reviver",Some(p.id));
                                    } else if p.hp.is_some_and(|hp|hp>0) && !tower.aoe.contains(&p.id)
                                        && ui.button(format!("{} {}",tr("AoE"),p.name)).clicked() {
                                        choose("aoe",Some(p.id));
                                    }
                                }
                            } else {
                                if ui.button(tr("Damage +10%")).clicked() { choose("dano",None); }
                                if ui.button(tr("Defense +10%")).clicked() { choose("defesa",None); }
                            }
                        });
                    } else { ui.label(tr("Waiting for server choice resolution")); }
                }
                if let (Some(floor),Some(target)) = (tower.floor,tower.target) {
                    let key = ui.id().with(("tower-exit-confirm",index,floor,target));
                    let mut confirm = ui.ctx().data_mut(|d| d.get_temp::<bool>(key).unwrap_or(false));
                    ui.checkbox(&mut confirm,tr("Leaving ends today's run without refund"));
                    if ui.add_enabled(live && confirm && tower.leave_available(),egui::Button::new(tr("Leave Tower"))).clicked() {
                        *action=Some(GameCommand::TowerLeave {floor,target});
                        confirm=false;
                    }
                    ui.ctx().data_mut(|d|d.insert_temp(key,confirm));
                }
            } else if !tower.busy() {
                let key = ui.id().with(("tower-entry-target",index));
                let mut target = ui.ctx().data_mut(|d|d.get_temp::<u8>(key).unwrap_or(10));
                egui::ComboBox::from_id_salt(("tower-entry-target",index)).selected_text(format!("{} {}",tr("Target floor"),target))
                    .show_ui(ui,|ui|{ for n in tower::TARGETS { ui.selectable_value(&mut target,n,format!("{} {} · {} {}",tr("Floor"),n,n/10,tr("tokens"))); } });
                ui.ctx().data_mut(|d|d.insert_temp(key,target));
                let confirm_key = ui.id().with(("tower-entry-confirm",index,target));
                let mut confirm = ui.ctx().data_mut(|d|d.get_temp::<bool>(confirm_key).unwrap_or(false));
                ui.checkbox(&mut confirm, tr("Spend tokens once today; party is locked and leaving is final"));
                if tower.next_reset_ms.is_some_and(|reset|reset.saturating_sub(now.saturating_mul(1000)) < 30*60*1000) {
                    ui.label(RichText::new(tr("Daily reset is less than 30 minutes away")).color(WARN));
                }
                let ready = live && confirm && !view.busy && !view.raid.busy() && view.state_known && !view.auto && view.arena.is_none()
                    && tower.can_enter(target,hunt,now.saturating_mul(1000),Instant::now());
                if ui.add_enabled(ready,egui::Button::new(tr("Enter Tower"))).clicked() {
                    *action=Some(GameCommand::TowerStart(target));
                    confirm=false;
                }
                ui.ctx().data_mut(|d|d.insert_temp(confirm_key,confirm));
                ui.label(tr("Entry routes through Center; the original ordinary hunt is restored after the run when safe."));
            }
            ui.label(tr("Estimates assume one reward roll per cleared guardian floor; weekly prizes and other gains are excluded."));
            egui::CollapsingHeader::new(tr("Today's and tomorrow's guardians")).id_salt(("tower-guardians",index)).show(ui,|ui|{
                for (label,rotation) in [("Today",tower.rotation),("Tomorrow",tower.next_rotation)]{
                    let Some(rotation)=rotation else{continue;};
                    ui.label(RichText::new(tr(label)).strong());
                    for floor in (10..=100).step_by(10){
                        if let Some(guardian)=tower::guardian(rotation,floor){
                            let types=guardian.theme.iter().map(|s|atlas_type_name(s)).collect::<Vec<_>>().join(" / ");
                            ui.label(format!("{} {} · Lv {} · {} {}",tr("Floor"),floor,tower::floor_level(floor).unwrap_or(0),guardian.name,types));
                        }
                    }
                }
            });
            let id = ui.id().with(("tower-clear-limit", index));
            let mut cleared = ui.ctx().data_mut(|d| d.get_temp::<u8>(id).unwrap_or(100));
            ui.add(egui::Slider::new(&mut cleared, 0..=100).text(tr("Assumed cleared floor")));
            ui.ctx().data_mut(|d| d.insert_temp(id, cleared));
            for target in tower::TARGETS {
                let cost = tower::cost(target).expect("valid target");
                let estimate = tower::value(target, cleared, &view.rmt_gem_prices);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("{} {} · Lv {}", tr("Floor"),target,
                        tower::floor_level(target).unwrap_or_default())).strong());
                    resource_chip(ui, &format!("{} {}", cost, tr("tokens")));
                    ui.label(value_text(estimate.as_ref(), 1.0));
                    ui.label(format!("{}/{}", value_text(estimate.as_ref(), cost as f64), tr("token")));
                    if let (Some(price), Some(v)) = (token_price(view, tower::TOKEN_ID), estimate.as_ref().filter(|v| v.priced_drops > 0 || v.total_drops == 0)) {
                        ui.label(format!("{}: {:+.2} {}", tr("Net (priced loot)"),v.expected_gems - cost as f64 * price,tr("Gems")));
                    }
                    if tokens < cost { ui.label(RichText::new(tr("Not enough tokens")).color(WARN)); }
                });
                if let Some((historical,n))=tower::historical_value(target,&view.tower_runs,&view.rmt_gem_prices){
                    ui.label(format!("{} (n={}): {} · {}/{}",tr("Completion-adjusted estimate"),n,
                        value_text(Some(&historical),1.0),value_text(Some(&historical),cost as f64),tr("token")));
                }
                egui::CollapsingHeader::new(tr("Expected reward quantities")).id_salt(("tower-quantities",target)).show(ui, |ui| {
                    if let Some(qty) = tower::quantities(target, cleared) {
                        for (i, quantity) in qty.into_iter().enumerate() {
                            let name = crate::native_items::display_name(catalog,tower::REWARD_IDS[i]);
                            let name = if name.starts_with("Item #") { tower::REWARD_NAMES[i].to_owned() } else { name };
                            ui.label(format!("{}: {:.6}",name,quantity));
                        }
                    }
                });
                ui.separator();
            }
            ui.label(tr("Weekly ranking: 50 diamonds (1st), 20 (2nd–10th), 5 (11th–100th); not included in gem estimates."));
            ui.label(format!("{}: {:?}",tr("Unlocked Tower milestones"),tower.milestones));
            egui::CollapsingHeader::new(tr("Tower run history")).id_salt(("tower-history",index)).show(ui,|ui|{
                if view.tower_runs.is_empty() { ui.label(tr("No completed Tower runs recorded")); }
                for run in view.tower_runs.iter().rev().take(20) {
                    ui.label(format!("{} {} / {} · {}{}",
                        tr("Cleared floor"),run.cleared_floor,run.target,run.reason,if run.partial {" (partial log)"}else{""}));
                    for (&id,&qty) in &run.drops {
                        ui.label(format!("{} ×{}",crate::native_items::display_name(catalog,id),qty));
                    }
                    if let Some(ms)=run.duration_ms {ui.label(format!("{}: {}s",tr("Duration"),ms/1000));}
                }
            });
        });
}

fn draw_raid_panel(ui:&mut egui::Ui,view:&BossView,hunt:&HuntView,now:u64,index:usize,live:bool,action:&mut Option<GameCommand>) {
    egui::CollapsingHeader::new(tr("Gigantamax Raid")).id_salt(("gigantamax-raid",index))
        .default_open(true).show(ui,|ui|{
            let raid=&view.raid;
            let now=raid.now_ms(now.saturating_mul(1000));
            if let Some(warning)=&raid.warning {ui.label(RichText::new(tr_dynamic(warning.clone())).color(WARN));}
            let Some(edition)=raid.edition.as_deref() else {ui.label(tr("Waiting for Raid information"));return;};
            ui.horizontal_wrapped(|ui|{
                resource_chip(ui,raid.name.as_deref().unwrap_or(edition));
                if let Some(number)=raid.number {resource_chip(ui,&format!("#{}",number));}
                if let Some(n)=raid.participants{resource_chip(ui,&format!("{}: {}",tr("Registered players"),n));}
                if let Some(hp)=raid.hp{resource_chip(ui,&format!("HP {}",hp));}
                for kind in &raid.types{resource_chip(ui,&atlas_type_name(kind));}
            });
            let phase=raid.phase(now);
            if let Some(schedule)=raid.schedule.as_ref() {
                let (label,deadline)=match phase{
                    Some(raid::Phase::Before)=>("Registration opens",schedule.opens),
                    Some(raid::Phase::Registration)=>("Registration closes",schedule.closes),
                    Some(raid::Phase::Preparation)=>("Battle starts",schedule.battle),
                    Some(raid::Phase::Portal)=>("Broadcast starts",schedule.broadcast),
                    Some(raid::Phase::Battle)=>("Battle in progress",schedule.ends),
                    Some(raid::Phase::Result)=>("Result available",schedule.ends),
                    _=>("Raid ended",schedule.ends),
                };
                let left=deadline.saturating_sub(now)/1000;
                ui.label(format!("{} · {:02}h {:02}m {:02}s",tr(label),left/3600,left/60%60,left%60));
                ui.ctx().request_repaint_after(Duration::from_secs(1));
            }
            let tokens=hunt.items.get(&raid::TOKEN_ID).copied().unwrap_or(0);
            ui.label(format!("{}: {} · {}: 1",tr("Boss Tokens"),tokens,tr("Entry cost")));
            if raid.busy(){ui.label(tr("Waiting for Raid action confirmation"));}
            if raid.registered==Some(false) {
                let key=ui.id().with(("raid-register-confirm",index,edition));
                let mut confirm=ui.ctx().data_mut(|d|d.get_temp::<bool>(key).unwrap_or(false));
                ui.checkbox(&mut confirm,tr("Spend one Boss Token on this weekly Raid"));
                let ready=live&&confirm&&!view.tower.busy()&&!view.busy&&!view.auto&&view.arena.is_none()
                    &&view.state_known&&raid.can_register(edition,hunt,now);
                if ui.add_enabled(ready,egui::Button::new(tr("Register for Raid"))).clicked(){
                    *action=Some(GameCommand::RaidRegister(edition.into()));confirm=false;
                }
                ui.ctx().data_mut(|d|d.insert_temp(key,confirm));
            }else if raid.registered==Some(true){
                ui.label(RichText::new(tr("Registered")).color(GOOD));
                egui::CollapsingHeader::new(tr("Raid party")).id_salt(("raid-party",index,edition)).show(ui,|ui|{
                    let key=ui.id().with(("raid-team-draft",index,edition));
                    let mut ids=ui.ctx().data_mut(|d|d.get_temp::<Vec<u64>>(key).unwrap_or_else(||raid.team.clone()));
                    let editable=live&&raid.can_edit_team(edition,now)&&hunt.roster_ready;
                    ui.add_enabled_ui(editable,|ui|{
                        if ui.button(tr("Reload server party")).clicked(){ids=raid.team.clone();}
                        if ui.button(tr("Use current hunt party")).clicked(){ids.clear();}
                        if ids.is_empty(){ui.label(tr("Empty selection uses the current hunt party."));}
                        let mut shift=None;
                        for (i,id) in ids.iter().enumerate(){
                            let name=hunt.pokemon_roster.iter().find(|p|p.id==*id)
                                .map(|p|p.name.clone()).unwrap_or_else(||format!("#{}",id));
                            ui.horizontal_wrapped(|ui|{
                                ui.label(format!("{}. {}",i+1,name));
                                if ui.add_enabled(i>0,egui::Button::new(tr("Up"))).clicked(){shift=Some((i,i-1));}
                                if ui.add_enabled(i+1<ids.len(),egui::Button::new(tr("Down"))).clicked(){shift=Some((i,i+1));}
                            });
                        }
                        if let Some((a,b))=shift{ids.swap(a,b);}
                        let query_key=ui.id().with(("raid-party-search",index));
                        let mut query=ui.ctx().data_mut(|d|d.get_temp::<String>(query_key).unwrap_or_default());
                        ui.add(egui::TextEdit::singleline(&mut query).hint_text(tr("Search Pokémon")));
                        ui.ctx().data_mut(|d|d.insert_temp(query_key,query.clone()));
                        let q=query.trim().to_lowercase();
                        egui::ScrollArea::vertical().id_salt(("raid-team-list",index)).max_height(180.0).show(ui,|ui|{
                            for p in hunt.pokemon_roster.iter().filter(|p|q.is_empty()||p.name.to_lowercase().contains(&q)){
                                let mut selected=ids.contains(&p.id);
                                let enabled=selected||ids.len()<raid::MAX_TEAM;
                                if ui.add_enabled(enabled,egui::Checkbox::new(&mut selected,format!("{} · Lv {}",p.name,p.level))).changed(){
                                    if selected{ids.push(p.id);}else{ids.retain(|id|*id!=p.id);}
                                }
                            }
                        });
                        if ui.add_enabled(raid::valid_team(&ids)&&ids!=raid.team,egui::Button::new(tr("Save Raid party"))).clicked(){
                            *action=Some(GameCommand::RaidTeam{edition:edition.into(),ids:ids.clone()});
                        }
                    });
                    ui.ctx().data_mut(|d|d.insert_temp(key,ids));
                });
            }
            if let Some(result)=&raid.result{
                let (xp,farm)=raid::split_bonus(result.bonus_pct);
                ui.label(format!("{} · +{}% XP · +{}% {}",if result.defeated{tr("Boss defeated")}else{tr("Boss survived")},xp,farm,tr("Farm")));
                if let Some(until)=result.bonus_until{
                    let left=until.saturating_sub(now)/1000;
                    ui.label(format!("{}: {}h {}m",tr("Bonus remaining"),left/3600,left/60%60));
                }
                if let Some(damage)=result.damage{ui.label(format!("{}: {}",tr("Your damage"),damage));}
                if let Some(rank)=result.rank{ui.label(format!("{}: {}",tr("Rank"),rank));}
                egui::CollapsingHeader::new(tr("Top Raid participants")).id_salt(("raid-leaders",index)).show(ui,|ui|{
                    for (i,(name,damage)) in result.leaders.iter().enumerate(){ui.label(format!("{}. {} · {}",i+1,name,damage));}
                });
            }
            let key=ui.id().with(("raid-hp-simulation",index));
            let mut hp=ui.ctx().data_mut(|d|d.get_temp::<u8>(key).unwrap_or(50));
            ui.add(egui::Slider::new(&mut hp,0..=100).suffix("%").text(tr("Boss HP remaining")));
            ui.ctx().data_mut(|d|d.insert_temp(key,hp));
            let (xp,farm)=raid::bonus(f64::from(hp)/100.0);
            ui.label(format!("{}: +{}% XP · +{}% {} / 12h",tr("Simulated bonus"),xp,farm,tr("Farm")));
            ui.label(tr("Raid rewards are temporary bonuses, not direct gem loot. They are excluded from direct loot rankings."));
        });
}

fn draw_token_optimizer(ui: &mut egui::Ui, view: &BossView, hunt: &HuntView, now: u64, index: usize) {
    egui::CollapsingHeader::new(tr("Boss Token optimizer"))
        .id_salt(("token-optimizer",index)).default_open(true).show(ui, |ui| {
            let tokens = hunt.items.get(&tower::TOKEN_ID).copied().unwrap_or(0);
            ui.label(format!("{}: {}", tr("Boss Tokens"), tokens));
            if let Some(price) = token_price(view,tower::TOKEN_ID) {
                ui.label(format!("{}: {} {}",tr("7d market price per token"),format_gems(price),tr("Gems")));
            } else { ui.label(tr("No reliable market price for Boss Token; showing gross gameplay value.")); }
            ui.label(tr("Ranked by priced gross loot per token at full success; partial prices and win rates are shown separately."));
            ui.label(tr("Gigantamax Raid: 1 token for up to +20% XP and +5% farm for 12 hours (not direct loot)."));
            let mut rows: Vec<(String,u64,BossAttemptValue,Option<f64>)> = Vec::new();
            for entry in &view.catalog {
                if entry.token_id != tower::TOKEN_ID || entry.tokens_per_entry == 0
                    || !hunt.trainer_level.is_some_and(|level| level >= entry.min_level) { continue; }
                if let Some(v) = entry.expected_value_at(now,&view.rmt_gem_prices).filter(|v| v.priced_drops > 0) {
                    rows.push((entry.name.clone(),entry.tokens_per_entry,v,view.win_rate(&entry.key)));
                }
            }
            for target in tower::TARGETS {
                if let Some(v) = tower::value(target,target,&view.rmt_gem_prices).filter(|v| v.priced_drops > 0) {
                    rows.push((format!("{} {}",tr("Tower floor"),target),u64::from(target/10),v,None));
                }
            }
            rows.sort_by(|a,b| (b.2.expected_gems/b.1 as f64).total_cmp(&(a.2.expected_gems/a.1 as f64)));
            if rows.is_empty() { ui.label(tr("Waiting for priced rewards and eligibility information")); }
            if let Some(best)=rows.iter().find(|(name,cost,_,_)| tokens>=*cost &&
                (!name.starts_with(tr("Tower floor")) || (view.tower.enabled==Some(true)&&view.tower.used_today==Some(false)&&view.tower.active==Some(false)))) {
                ui.label(format!("{}: {} · {}/{}",tr("Best available theoretical gross value"),best.0,
                    value_text(Some(&best.2),best.1 as f64),tr("token")));
            }
            if view.tower.used_today==Some(true)||view.tower.enabled==Some(false){
                ui.label(tr("Tower is unavailable today; its theoretical rows remain visible for planning."));
            }
            for (name,cost,value,rate) in rows {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&name).strong());
                    ui.label(format!("{} {}",cost,tr("tokens")));
                    ui.label(format!("{}/{}",value_text(Some(&value),cost as f64),tr("token")));
                    if tokens < cost { ui.label(RichText::new(tr("Not enough tokens")).color(WARN)); }
                    if let Some(rate) = rate {
                        ui.label(format!("{}: {:.1}% · ~{} {}/{}",tr("Recorded win rate"),rate*100.0,
                            format_gems(value.expected_gems*rate/cost as f64),tr("Gems"),tr("token")));
                    }
                    if let Some(target)=name.strip_prefix(tr("Tower floor")).and_then(|s|s.trim().parse::<u8>().ok()){
                        if let Some((adjusted,n))=tower::historical_value(target,&view.tower_runs,&view.rmt_gem_prices){
                            ui.label(format!("{} (n={}): {}/{}",tr("Completion-adjusted estimate"),n,value_text(Some(&adjusted),cost as f64),tr("token")));
                        }
                    }
                });
            }
        });
}

pub(super) fn draw_boss_panel(app: &mut ControllerApp, ui: &mut egui::Ui) {
    let index = app.workspace.automation_account;
    if app.runtimes[index].game.native.is_none() {
        draw_native_missing_panel(
            app, ui, Some(index),
            tr("Start this account to manage server-native boss farming"),
        );
        return;
    }

    request_item_catalog(app);
    ensure_boss_combat_reference(app);
    let (view, hunt, live, restock_enabled) = {
        let native = app.runtimes[index].game.native.as_ref().expect("checked above");
        let snapshot = native.snapshot();
        (
            native.boss_snapshot(),
            native.hunt_snapshot(),
            snapshot.phase == "Online",
            snapshot.native_restock.enabled,
        )
    };
    let now = view.now_seconds();
    let until_rotation = seconds_until_boss_rotation(now);
    if until_rotation <= 60 {
        ui.ctx().request_repaint_after(Duration::from_secs(until_rotation.max(1)));
    }

    if let (Some(key), Some(repeat)) =
        (view.request_key.as_deref(), view.request_repeat) {
        let same = app.workspace.boss_start_pending[index].as_ref()
            .is_some_and(|(pending, mode, _)| pending == key && *mode == repeat);
        if !same {
            app.workspace.boss_start_pending[index] =
                Some((key.to_owned(), repeat, Instant::now()));
        }
    } else if app.workspace.boss_start_pending[index].as_ref().is_some_and(
        |(key, repeat, at)| {
            !live ||
            view.arena.as_deref() == Some(key.as_str()) ||
            (*repeat && view.auto && view.auto_key.as_deref() == Some(key.as_str())) ||
            (!view.busy && at.elapsed() > Duration::from_millis(500)) ||
            at.elapsed() > Duration::from_secs(5)
        },
    ) {
        app.workspace.boss_start_pending[index] = None;
    }
    if app.workspace.boss_stop_pending[index].is_some_and(|at|
        !live || (!view.phase.starts_with("Stopping") &&
            at.elapsed() > Duration::from_millis(500))) {
        app.workspace.boss_stop_pending[index] = None;
    }
    if app.workspace.boss_leave_pending[index].is_some_and(|at|
        !live || (!view.phase.starts_with("Leaving") &&
            at.elapsed() > Duration::from_millis(500))) {
        app.workspace.boss_leave_pending[index] = None;
    }
    let pending_start = app.workspace.boss_start_pending[index].as_ref()
        .map(|(key, repeat, _)| (key.clone(), *repeat));
    let mut action = None;

    egui::ScrollArea::vertical()
        .id_salt(("boss-farm", index))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new(tr("Boss Farm"))
                    .size(crate::app::typography::SECTION_TITLE)
                    .strong()
                    .color(TEXT),
            );
            if !live {
                ui.label(
                    RichText::new(tr("Game disconnected. Boss controls will become available after reconnection."))
                        .size(crate::app::typography::CAPTION)
                        .color(WARN),
                );
            }
            ui.add_space(10.0);
            let tab_key=ui.id().with(("boss-manager-tab",index));
            let mut tab=ui.ctx().data_mut(|d|d.get_temp::<u8>(tab_key).unwrap_or(0));
            ui.horizontal_wrapped(|ui|{
                for (i,label) in [(0,"Legendary Bosses"),(1,"Eternal Tower"),(2,"Gigantamax Raids"),(3,"Token Optimizer")]{
                    ui.selectable_value(&mut tab,i,tr(label));
                }
            });
            if view.tower.busy() && tab!=1 {
                ui.horizontal_wrapped(|ui|{
                    ui.label(RichText::new(tr("Tower run active")).color(WARN));
                    if ui.button(tr("Open Tower")).clicked(){tab=1;}
                });
            }
            if (view.busy||view.auto||view.arena.is_some())&&tab!=0{
                ui.horizontal_wrapped(|ui|{
                    ui.label(RichText::new(tr("Legendary boss active")).color(WARN));
                    if ui.button(tr("Open bosses")).clicked(){tab=0;}
                });
            }
            ui.ctx().data_mut(|d|d.insert_temp(tab_key,tab));
            ui.separator();
            if tab==1{
                draw_tower_planner(ui, &view, &hunt, now, index, app.inventory_catalog.as_deref(), live, &mut action);
            }else if tab==2{
                draw_raid_panel(ui, &view, &hunt, now, index, live, &mut action);
            }else if tab==3{
                draw_token_optimizer(ui, &view, &hunt, now, index);
            }else{
            // Keep status and history prominent without forcing a horizontal
            // canvas. Status needs less width; History gets the remaining room.
            let summary_width = ui.available_width();
            if summary_width >= 640.0 {
                let gap = ui.spacing().item_spacing.x;
                let status_width = (summary_width * 0.40).clamp(260.0, 360.0);
                let history_width = (summary_width - status_width - gap).max(260.0);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(status_width);
                        egui::ScrollArea::vertical()
                            .id_salt(("boss-status-top", index))
                            .max_height(210.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                draw_boss_status_card(
                                    app, ui, index, &view, &hunt, live, &mut action,
                                );
                            });
                    });
                    ui.vertical(|ui| {
                        ui.set_width(history_width);
                        egui::ScrollArea::vertical()
                            .id_salt(("boss-history-top", index))
                            .max_height(210.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                draw_boss_history_card(app, ui, index, &view, now);
                            });
                    });
                });
            } else {
                egui::ScrollArea::vertical()
                    .id_salt(("boss-status-top", index))
                    .max_height(190.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        draw_boss_status_card(
                            app, ui, index, &view, &hunt, live, &mut action,
                        );
                    });
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .id_salt(("boss-history-top", index))
                    .max_height(190.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        draw_boss_history_card(app, ui, index, &view, now);
                    });
            }
            ui.add_space(10.0);

            // Hunt Atlas-style master/detail selection: boss cards on the
            // left, selected combat and entry information on the right.
            if !view.catalog_ready {
                egui::Frame::new()
                    .fill(PANEL)
                    .stroke(Stroke::new(1.0, BORDER))
                    .corner_radius(10.0)
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(tr("Waiting for the server's playable boss catalog."))
                                .size(crate::app::typography::CAPTION).color(MUTED),
                        );
                    });
            } else if view.catalog.is_empty() {
                egui::Frame::new()
                    .fill(PANEL)
                    .stroke(Stroke::new(1.0, BORDER))
                    .corner_radius(10.0)
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(tr("No playable boss arenas are currently advertised by the server."))
                                .size(crate::app::typography::CAPTION).color(MUTED),
                        );
                    });
            } else {
                let reference = app.hunt_reference.clone();
                let selected = &mut app.workspace.boss_selected[index];
                let filters = &mut app.workspace.boss_filters[index];
                if !view.catalog.iter().any(|entry| entry.key == *selected) {
                    let preferred = view.arena.as_deref()
                        .or_else(|| if view.auto { view.auto_key.as_deref() } else { None })
                        .or(view.request_key.as_deref())
                        .or_else(|| pending_start.as_ref().map(|(key, _)| key.as_str()));
                    *selected = preferred
                        .and_then(|key| view.catalog.iter()
                            .find(|entry| entry.key == key)
                            .map(|entry| entry.key.clone()))
                        .unwrap_or_else(|| view.catalog[0].key.clone());
                }
                let desktop = ui.available_width() >= 880.0;
                if desktop {
                    let gap = ui.spacing().item_spacing.x;
                    let total_width = ui.available_width();
                    let list_width = (total_width * 0.36).clamp(290.0, 430.0);
                    let details_width = (total_width - list_width - gap).max(0.0);
                    ui.horizontal_top(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(list_width);
                            draw_boss_catalog(
                                ui, &view, &hunt, live,
                                pending_start.as_ref().map(|(key, _)| key.as_str()),
                                selected, now, filters,
                            );
                        });
                        ui.vertical(|ui| {
                            ui.set_width(details_width);
                            if let Some(entry) = view.catalog.iter()
                                .find(|entry| entry.key == *selected) {
                                draw_boss_details(
                                    ui, entry, &view, &hunt, live,
                                    reference.as_deref(),
                                    app.inventory_catalog.as_deref(),
                                    restock_enabled,
                                    pending_start.as_ref().map(|(key, repeat)| (key.as_str(), *repeat)),
                                    &mut action,
                                    now,
                                );
                            }
                        });
                    });
                } else {
                    draw_boss_catalog(
                        ui, &view, &hunt, live,
                        pending_start.as_ref().map(|(key, _)| key.as_str()),
                        selected, now, filters,
                    );
                    ui.add_space(8.0);
                    if let Some(entry) = view.catalog.iter()
                        .find(|entry| entry.key == *selected) {
                        draw_boss_details(
                            ui, entry, &view, &hunt, live,
                            reference.as_deref(),
                            app.inventory_catalog.as_deref(),
                            restock_enabled,
                                    pending_start.as_ref().map(|(key, repeat)| (key.as_str(), *repeat)),
                                    &mut action,
                            now,
                        );
                    }
                }
            }

            egui::CollapsingHeader::new(tr("Non-playable boss gallery")).id_salt(("boss-gallery",index)).show(ui,|ui|{
                for row in view.gallery.iter().filter(|row|!view.catalog.iter().any(|b|b.key==row.key)){
                    ui.label(format!("{} · {}",row.name,tr("No playable arena")));
                }
                if let Some(reference)=app.hunt_reference.as_deref(){
                    let gallery_dex:std::collections::BTreeSet<_>=view.gallery.iter().filter_map(|r|r.species_id)
                        .chain(view.catalog.iter().filter_map(|r|r.species_id)).collect();
                    let mut events:Vec<_>=reference.species.iter().filter(|(id,_)|**id<=1025
                        &&crate::native_atlas::is_legendary_or_mythical(**id)&&!gallery_dex.contains(*id)).collect();
                    events.sort_by_key(|(id,_)|**id);
                    if !events.is_empty(){
                        ui.label(tr("Other legendary / mythical species (no advertised arena)"));
                        ui.horizontal_wrapped(|ui|{for (_,species) in events{resource_chip(ui,&species.name);}});
                    }
                }
            });
            }
            if let Some(command) = action.take() {
                let notice = match &command {
                    GameCommand::BossStart { repeat: true, .. } => tr("Boss farming requested"),
                    GameCommand::BossStart { repeat: false, .. } => tr("Boss fight requested"),
                    GameCommand::BossStop => tr("Boss stop queued"),
                    GameCommand::BossLeave => tr("Boss leave queued"),
                    _ => tr("Boss command queued"),
                };
                let pending = command.clone();
                let result = app.runtimes[index].game.native.as_ref()
                    .expect("native still present")
                    .send_command(command);
                match result {
                    Ok(()) => {
                        app.workspace.boss_action_error[index] = None;
                        match pending {
                            GameCommand::BossStart { key, repeat } => {
                                app.workspace.boss_start_pending[index] =
                                    Some((key, repeat, Instant::now()));
                            }
                            GameCommand::BossStop => {
                                app.workspace.boss_stop_pending[index] = Some(Instant::now());
                            }
                            GameCommand::BossLeave => {
                                app.workspace.boss_leave_pending[index] = Some(Instant::now());
                            }
                            _ => {}
                        }
                        app.set_status(notice, false);
                    }
                    Err(error) => {
                        app.workspace.boss_action_error[index] = Some(tr_dynamic(error.clone()));
                        match pending {
                            GameCommand::BossStart { .. } =>
                                app.workspace.boss_start_pending[index] = None,
                            GameCommand::BossStop =>
                                app.workspace.boss_stop_pending[index] = None,
                            GameCommand::BossLeave =>
                                app.workspace.boss_leave_pending[index] = None,
                            _ => {}
                        }
                        app.set_status(error, true);
                    }
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::{
        boss_card_state, boss_name_limit, history_range, leave_confirmation_valid,
        filtered_bosses, loot_age, BossCardState, BossFilters, BossSort, BOSS_HISTORY_PAGE_SIZE,
    };
    use crate::native_boss::{BossEntry, BossView};
    use crate::native_hunts::HuntView;
    use std::sync::Arc;

    fn boss_entry() -> BossEntry {
        BossEntry {
            key: "bronze".into(),
            name: "Bronze Boss".into(),
            min_level: 20,
            token_id: 500,
            token_name: "Boss Token".into(),
            tokens_per_entry: 2,
            ..Default::default()
        }
    }

    fn ready_hunt() -> HuntView {
        HuntView {
            trainer_level: Some(30),
            items: Arc::new([(500, 4)].into()),
            ..Default::default()
        }
    }

    #[test]
    fn catalog_search_and_eligibility_keep_the_active_boss_visible() {
        let first = boss_entry();
        let mut second = first.clone();
        second.key = "other".into();
        second.name = "Other".into();
        second.token_id = 999;
        let mut view = BossView { catalog: vec![first.clone(), second.clone()], ..Default::default() };
        let hunt = ready_hunt();
        let mut filters = BossFilters { query: "oThEr".into(), ..Default::default() };
        assert_eq!(filtered_bosses(&view, &hunt, None, 0, &filters)[0].key, second.key);
        filters.eligible = true;
        assert!(filtered_bosses(&view, &hunt, None, 0, &filters).is_empty());
        view.arena = Some(second.key.clone());
        assert_eq!(filtered_bosses(&view, &hunt, None, 0, &filters)[0].key, second.key);
        filters = BossFilters { sort: BossSort::Attempts, ..Default::default() };
        assert_eq!(filtered_bosses(&view, &hunt, None, 0, &filters)[0].key, first.key);
    }

    #[test]
    fn boss_names_use_compact_labels_in_narrow_workspaces() {
        assert_eq!(boss_name_limit(180.0), 16);
        assert_eq!(boss_name_limit(280.0), 24);
        assert_eq!(boss_name_limit(480.0), 42);
    }

    #[test]
    fn history_pages_are_bounded_and_clamped() {
        let mut page = 0;
        assert_eq!(history_range(&mut page, 0), 0..0);
        assert_eq!(history_range(&mut page, BOSS_HISTORY_PAGE_SIZE + 2), 0..15);
        page = 1;
        assert_eq!(history_range(&mut page, BOSS_HISTORY_PAGE_SIZE + 2), 15..17);
        page = 99;
        assert_eq!(history_range(&mut page, 5), 0..5);
        assert_eq!(page, 0);
    }

    #[test]
    fn leave_confirmation_requires_the_same_live_arena() {
        assert!(leave_confirmation_valid(true, Some("arena-a"), Some("arena-a")));
        assert!(!leave_confirmation_valid(true, Some("arena-b"), Some("arena-a")));
        assert!(!leave_confirmation_valid(false, Some("arena-a"), Some("arena-a")));
        assert!(!leave_confirmation_valid(true, None, Some("arena-a")));
        assert!(!leave_confirmation_valid(true, Some("arena-a"), None));
    }

    #[test]
    fn history_relative_age_never_underflows() {
        assert_eq!(loot_age(100, 200), "<1m");
        assert_eq!(loot_age(59, 0), "<1m");
        assert_eq!(loot_age(60, 0), "1m");
        assert_eq!(loot_age(3600, 0), "1h");
        assert_eq!(loot_age(86400, 0), "1d");
    }

    #[test]
    fn card_state_prioritizes_runtime_activity_over_eligibility() {
        let entry = boss_entry();
        let hunt = ready_hunt();
        let mut view = BossView { state_known: true, ..Default::default() };

        assert_eq!(
            boss_card_state(&entry, &view, &hunt, true, None),
            BossCardState::Ready,
        );

        view.arena = Some(entry.key.clone());
        assert_eq!(
            boss_card_state(&entry, &view, &hunt, true, None),
            BossCardState::Fighting,
        );

        view.arena = None;
        view.auto = true;
        view.auto_key = Some(entry.key.clone());
        assert_eq!(
            boss_card_state(&entry, &view, &hunt, true, None),
            BossCardState::Farming,
        );

        view.auto = false;
        view.auto_key = None;
        view.arena = Some("other".into());
        assert_eq!(
            boss_card_state(&entry, &view, &hunt, true, None),
            BossCardState::OtherBossActive,
        );

        view.arena = None;
        view.busy = true;
        view.phase = "Returning to saved hunt".into();
        assert_eq!(
            boss_card_state(&entry, &view, &hunt, true, None),
            BossCardState::OperationBusy,
        );
        view.busy = false;
        view.phase.clear();

        assert_eq!(
            boss_card_state(&entry, &view, &hunt, true, Some("bronze")),
            BossCardState::Requested,
        );
        assert_eq!(
            boss_card_state(&entry, &view, &hunt, false, Some("bronze")),
            BossCardState::Offline,
        );
    }

    #[test]
    fn card_state_explains_level_and_token_blocks() {
        let entry = boss_entry();
        let view = BossView { state_known: true, ..Default::default() };
        let mut hunt = ready_hunt();

        hunt.trainer_level = None;
        assert_eq!(
            boss_card_state(&entry, &view, &hunt, true, None),
            BossCardState::LevelUnavailable,
        );

        hunt.trainer_level = Some(10);
        assert_eq!(
            boss_card_state(&entry, &view, &hunt, true, None),
            BossCardState::LevelRequired,
        );

        hunt.trainer_level = Some(30);
        hunt.items = Arc::new([(500, 1)].into());
        assert_eq!(
            boss_card_state(&entry, &view, &hunt, true, None),
            BossCardState::TokensMissing,
        );
    }
}
