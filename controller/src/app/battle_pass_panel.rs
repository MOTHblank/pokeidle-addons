//! All-account battle pass workspace. No network requests originate in the UI.
use super::*;
use crate::native_battle_pass::{BattlePassView, BonusStatus, ClaimStatus, Reward};

fn duration(ms: u64) -> String {
    let minutes = ms.div_ceil(60_000);
    let (days, hours, mins) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    if days > 0 { format!("{days}d {hours}h") }
    else { format!("{hours:02}h {mins:02}m") }
}

fn claim_label(status: ClaimStatus) -> (&'static str, Color32) {
    match status {
        ClaimStatus::Claimed => ("Claimed", GOOD),
        ClaimStatus::Pending => ("Pending", WARN),
        ClaimStatus::Locked => ("Premium required", MUTED),
        ClaimStatus::Ineligible => ("Requires trainer level 10", MUTED),
        ClaimStatus::Unknown => ("Waiting for server", MUTED),
    }
}

fn boost_name(key: &str) -> &str {
    match key {
        "xp" => tr("Trainer XP boost"),
        "pokexp" => tr("Pokémon XP boost"),
        "loot" => tr("Loot boost"),
        "captura" => tr("Capture boost"),
        "shiny" => tr("Shiny boost"),
        _ => key,
    }
}

fn reward_label(reward: Reward) -> String {
    match reward {
        Reward::Coins(n) => format!("{} {}", format_hunt_amount(n as f64), tr("Coins")),
        Reward::Item(name, n) => format!("{n} × {}", tr(name)),
        Reward::Boost(key, h) => format!("{} · {h}h", boost_name(key)),
        Reward::Vip(d) => format!("VIP · {d}d"),
    }
}

fn draw_track(ui: &mut egui::Ui, title: &str, status: ClaimStatus, rewards: &[Reward], view: &BattlePassView) {
    let (label, color) = claim_label(status);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(tr(title)).strong().color(TEXT));
        ui.label(RichText::new(tr(label)).color(color));
    });
    for &reward in rewards {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(reward_label(reward)).color(TEXT));
            // Unclaimed gifts don't start a timer. Once claimed, show the
            // server's current matching bonus, not a guessed claim timestamp.
            if status == ClaimStatus::Claimed {
                if let Some(bonus) = view.bonus(reward) {
                    let (label, color) = match bonus {
                        BonusStatus::Active(ms) => (format!("{} · {}", tr("Active"), duration(ms)), GOOD),
                        BonusStatus::Paused(ms) => (format!("{} · {}", tr("Paused"), duration(ms)), WARN),
                        BonusStatus::Inactive => (tr("Inactive").to_owned(), MUTED),
                        BonusStatus::Unknown => (tr("Bonus status unavailable").to_owned(), MUTED),
                    };
                    ui.label(RichText::new(label).color(color))
                        .on_hover_text(tr("Current bonus from all sources; the server does not identify the grant source."));
                }
            }
        });
    }
}

pub(super) fn draw_battle_pass_panel(app: &mut ControllerApp, ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        let mut enabled = app.preferences.auto_battle_pass;
        if ui.checkbox(&mut enabled, tr("Automatically claim daily rewards")).changed() {
            let mut next = app.preferences;
            next.auto_battle_pass = enabled;
            app.save_app_preferences(next);
        }
        ui.label(RichText::new(tr("Applies to all connected accounts, even when minimized.")).color(MUTED));
    });
    ui.add_space(8.0);
    egui::ScrollArea::vertical().id_salt("battle_pass_accounts").show(ui, |ui| {
        for index in 0..app.accounts.len() {
            let native = app.runtimes[index].game.native.as_ref();
            let view = native.and_then(|session| session.battle_pass_snapshot());
            let name = view.as_ref().and_then(|v| v.nick.as_deref()).unwrap_or(&app.accounts[index].name);
            egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.0, BORDER))
                .inner_margin(12.0).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(name).strong().size(16.0).color(TEXT));
                        if let Some(view) = view.as_ref() {
                            let tier = if view.premium { "Premium" } else { "Free" };
                            ui.label(RichText::new(tr(tier)).color(if view.premium { WARN } else { MUTED }));
                            if view.premium {
                                ui.label(RichText::new(duration(view.premium_remaining_ms)).color(MUTED));
                            }
                            ui.label(RichText::new(format!("{} {}/30", tr("Day"), view.step)).color(ACCENT));
                            ui.label(RichText::new(format!("{} {}", tr("Resets in"), duration(view.remaining_day_ms))).color(MUTED));
                        }
                    });
                    let Some(view) = view.as_ref() else {
                        let message = if !app.accounts[index].enabled { "Account disabled" }
                            else if native.is_some() { "Waiting for server" } else { "Account offline" };
                        ui.label(RichText::new(tr(message)).color(MUTED));
                        return;
                    };
                    if view.waiting_for_confirmation {
                        ui.label(RichText::new(tr("Claim sent; waiting for confirmation")).color(WARN));
                    }
                    ui.add_space(6.0);
                    draw_track(ui, "Free reward", view.free, view.free_rewards, view);
                    if view.vip != ClaimStatus::Locked {
                        ui.separator();
                        draw_track(ui, "Premium reward", view.vip, view.vip_rewards, view);
                    }
                });
            ui.add_space(8.0);
        }
    });
}
