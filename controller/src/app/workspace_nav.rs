//! Workspace navigation, toolbar actions and account switching presentation.
use super::*;

/// Shared compact toolbar for both single-row and wrapped headers.
pub(super) fn draw_header_actions(app: &mut ControllerApp, ui: &mut egui::Ui) {
    if ui.add(
        egui::Button::new(RichText::new(tr("Launch enabled")).strong().size(crate::app::typography::SECONDARY))
            .fill(ACCENT.linear_multiply(0.8))
            .stroke(Stroke::new(1.0, ACCENT))
            .corner_radius(8.0),
    ).on_hover_text(tr("Start all enabled accounts")).clicked() {
        app.launch_enabled();
    }
    if ui.add(
        egui::Button::new(RichText::new(tr("Stop all")).strong().size(crate::app::typography::SECONDARY))
            .fill(BAD.linear_multiply(0.14))
            .stroke(Stroke::new(1.0, BAD.linear_multiply(0.55)))
            .corner_radius(8.0),
    ).on_hover_text(tr("Stop all running accounts")).clicked() {
        app.stop_all();
    }
    if app.recording.as_ref().is_some_and(RecordingSession::is_running)
        && ui.add(
            egui::Button::new(RichText::new(tr("Stop diagnostics")).strong().size(crate::app::typography::SECONDARY))
                .fill(WARN.linear_multiply(0.14))
                .stroke(Stroke::new(1.0, WARN.linear_multiply(0.55)))
                .corner_radius(8.0),
        ).on_hover_text(tr("Stop the active developer diagnostics recording and keep its capture"))
        .clicked()
    {
        if let Some(recording) = app.recording.as_mut() { recording.stop(); }
        app.diagnostics_enabled = false;
        app.diagnostics = None;
        app.set_status(tr("Diagnostics recording stopped").to_owned(), false);
    }
    #[cfg(windows)]
    if ui.add(
        egui::Button::new(RichText::new(tr("To tray")).size(crate::app::typography::SECONDARY))
            .fill(PANEL)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(8.0),
    ).on_hover_text(tr("Hide this window in the system tray; click the tray icon to restore it"))
    .clicked() {
        if app.tray.is_some() {
            app.tray_hidden.store(true, Ordering::Relaxed);
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Visible(false));
            logging::info("controller window hidden to system tray");
        } else {
            app.set_status(tr("System tray is unavailable; the window cannot be hidden.").to_owned(), true);
        }
    }
}

fn seasonal_type_for_header(app:&ControllerApp,selected:Option<usize>)->Option<String>{
    let live_type=|index:usize|->Option<String>{
        let native=app.runtimes.get(index)?.game.native.as_ref()?;
        let status=native.snapshot();
        if status.phase!="Online" ||
            status.last_received.is_none_or(|at|at.elapsed()>Duration::from_secs(90)){
            return None;
        }
        native.hunt_snapshot().seasonal_type
    };
    selected.and_then(live_type)
        .or_else(||(0..app.runtimes.len()).find_map(live_type))
}

/// The seasonal type changes only at the game's daily rollover.
/// Cache the small display value in egui's temporary UI memory so ordinary
/// repaints never lock the native session or clone its full HuntView.
#[derive(Clone)]
struct SeasonalBadgeCache {
    selected: Option<usize>,
    checked_at: Instant,
    kind: Option<String>,
}
const SEASONAL_BADGE_REFRESH: Duration = Duration::from_secs(60);

fn cached_seasonal_type_for_header(
    app:&ControllerApp,ui:&egui::Ui,selected:Option<usize>
)->Option<String>{
    let id=egui::Id::new("moth-seasonal-day-header");
    let now=Instant::now();
    let existing=ui.ctx().data(|data|data.get_temp::<SeasonalBadgeCache>(id));
    if let Some(cache)=existing.as_ref(){
        if cache.selected==selected &&
            now.saturating_duration_since(cache.checked_at)<SEASONAL_BADGE_REFRESH {
            return cache.kind.clone();
        }
    }
    // No independent timer or network poll: a normal UI paint checks the
    // already-published native snapshot no more than once per minute.
    let kind=seasonal_type_for_header(app,selected);
    ui.ctx().data_mut(|data|data.insert_temp(id,SeasonalBadgeCache{
        selected,checked_at:now,kind:kind.clone(),
    }));
    kind
}

pub(super) fn draw_seasonal_day_badge(
    app:&ControllerApp,ui:&mut egui::Ui,selected:Option<usize>
){
    let Some(kind)=cached_seasonal_type_for_header(app,ui,selected) else{return};
    let base=hunt_panel::atlas_type_color(kind.as_str());
    let fg=hunt_panel::atlas_type_text_color(base);
    let name=hunt_panel::components::atlas_type_name(kind.as_str());
    let response=egui::Frame::new()
        .fill(base)
        .stroke(Stroke::new(1.0,base.gamma_multiply(0.84)))
        .corner_radius(6.0)
        .inner_margin(Margin::symmetric(10,6))
        .show(ui,|ui|{
            // Keep the badge card-sized even when the header has lots of spare
            // horizontal room. It may still flex between these bounds so the
            // compact layout remains natural at narrower window widths.
            ui.set_min_width(76.0);
            ui.set_max_width(108.0);
            ui.set_min_height(38.0);
            ui.vertical_centered(|ui|{
                ui.label(RichText::new(name).size(crate::app::typography::SECONDARY).strong().color(fg));
                ui.label(RichText::new("2x").size(crate::app::typography::SECTION_TITLE).strong().color(fg));
            });
        }).response;
    response.on_hover_text(if pt_br(){
        "Dia sazonal · Pokémon deste tipo ficam 2x mais fortes nas hunts do mapa."
    }else{
        "Seasonal day · Pokémon of this type are 2x stronger in map hunts."
    });
}

/// Same compact account navigation is reused by every native data page and
/// the account manager. Clicking one account changes the workspace selection,
/// not the running game. Status always reflects the real native session.
pub(super) fn draw_account_switcher(
    app: &ControllerApp,
    ui: &mut egui::Ui,
    selected: Option<usize>,
    include_all: bool,
) -> Option<usize> {
    let mut next = selected;
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(8.0)
        .inner_margin(Margin::symmetric(9, 7))
        .show(ui, |ui| {
            let button_width = if ui.available_width() < 780.0 { 112.0 } else { 128.0 };
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("ACCOUNT")).size(crate::app::typography::CAPTION).strong().color(DIM));
                if include_all {
                    let is_all = selected.is_none();
                    if ui.add_sized([105.0, 34.0],
                        egui::Button::new(RichText::new(tr("All accounts")).size(crate::app::typography::SECONDARY))
                            .fill(if is_all { ACCENT.linear_multiply(0.20) } else { PANEL_ALT })
                            .stroke(Stroke::new(1.0, if is_all { ACCENT } else { BORDER }))
                            .corner_radius(6.0)).clicked() {
                        next = None;
                    }
                }
                for index in 0..app.runtimes.len() {
                    let slot = &app.runtimes[index].game;
                    let profile = slot.profile;
                    let (state, color) = if let Some(native) = slot.native.as_ref() {
                        let snapshot = native.snapshot();
                        match snapshot.phase.as_str() {
                            "Online" if snapshot.last_received
                                .is_some_and(|at| at.elapsed() <= Duration::from_secs(90)) =>
                                (tr("Online"), GOOD),
                            "Online" => (tr("Stale"), WARN),
                            "NeedsLogin" => (tr("Sign-in required"), WARN),
                            "Reconnecting" => (tr("Reconnecting"), WARN),
                            "Offline" => (tr("Offline"), DIM),
                            _ => (tr("Waiting for data"), WARN),
                        }
                    } else if slot.stopping {
                        (tr("Stopping"), WARN)
                    } else if slot.shutdown_failed {
                        (tr("Stop failed"), BAD)
                    } else if app.runtimes[index].session.cached_native_busy || app.runtimes[index].session.native_verifying
                        || app.runtimes[index].session.native_handoff_busy || slot.handoff_closing {
                        (tr("Starting"), WARN)
                    } else if slot.child.is_some() || slot.orphaned_pid.is_some() {
                        (tr("Firefox"), WARN)
                    } else if !app.accounts[index].enabled {
                        (tr("Disabled"), DIM)
                    } else {
                        (tr("Offline"), DIM)
                    };
                    let selected_here = selected == Some(index);
                    let name = compact_text(&app.accounts[index].name, 15);
                    let text = format!("{}\n{}",name,state);
                    let response = ui.add_sized([button_width, 40.0],
                        egui::Button::new(RichText::new(text).size(crate::app::typography::CAPTION)
                            .color(if selected_here { TEXT } else { MUTED }))
                            .fill(if selected_here {
                                ACCENT.linear_multiply(0.20)
                            } else {
                                PANEL_ALT
                            })
                            .stroke(Stroke::new(1.0, if selected_here { ACCENT }
                                else if color == GOOD { GOOD.linear_multiply(0.45) }
                                else if color == WARN { WARN.linear_multiply(0.45) }
                                else { BORDER }))
                            .corner_radius(6.0));
                    super::ui_icons::paint(ui,egui::Rect::from_center_size(
                        egui::pos2(response.rect.left()+7.0,response.rect.top()+7.0),egui::vec2(9.0,9.0)),
                        super::ui_icons::Icon::Dot,color);
                    if response.on_hover_text(format!("{} · {}", profile.label(), state)).clicked() {
                        next = Some(index);
                    }
                }
            });
        });
    next
}

pub(super) fn draw_sidebar(app: &mut ControllerApp, ui: &mut egui::Ui) {
    egui::Panel::left("sidebar")
        .resizable(false)
        .default_size(206.0)
        .frame(
            egui::Frame::new()
                .fill(PANEL)
                .stroke(Stroke::new(1.0, BORDER))
                .inner_margin(16.0),
        )
        .show(ui, |ui| {
            ui.label(
                RichText::new("MOTH")
                    .font(FontId::proportional(crate::app::typography::HEADING))
                    .strong()
                    .color(TEXT),
            );
            ui.label(
                RichText::new("POKEIDLE")
                    .font(FontId::proportional(crate::app::typography::CAPTION))
                    .strong()
                    .color(ACCENT),
            );
            ui.add_space(22.0);

            section_label(ui, tr("WORKSPACE"));

            if sidebar_button(ui, tr("Dashboard"), app.workspace.panel_tab == PanelTab::Overview).clicked() {
                app.workspace.panel_tab = PanelTab::Overview;
            }

            if sidebar_button(ui, &format!("  ·  {}", tr("Hunt Atlas")), app.workspace.panel_tab == PanelTab::Hunts).clicked() {
                app.workspace.panel_tab = PanelTab::Hunts;
            }
            if sidebar_button(ui, &format!("  ·  {}", tr("Boss Farm")), app.workspace.panel_tab == PanelTab::Boss).clicked() {
                app.workspace.panel_tab = PanelTab::Boss;
            }

            if sidebar_button(ui, &format!("  ·  {}", tr("Battle Pass")), app.workspace.panel_tab == PanelTab::BattlePass).clicked() {
                app.workspace.panel_tab = PanelTab::BattlePass;
            }

            if sidebar_button(ui, tr("Accounts"),
                app.workspace.panel_tab == PanelTab::Accounts &&
                app.workspace.accounts_section == AccountsSection::Profiles).clicked() {
                app.workspace.panel_tab = PanelTab::Accounts;
                app.workspace.accounts_section = AccountsSection::Profiles;
            }
            if sidebar_button(ui, "  ·  Twitch",
                app.workspace.panel_tab == PanelTab::Accounts &&
                app.workspace.accounts_section == AccountsSection::Twitch).clicked() {
                app.workspace.panel_tab = PanelTab::Accounts;
                app.workspace.accounts_section = AccountsSection::Twitch;
            }
            if sidebar_button(ui, "  ·  Kick",
                app.workspace.panel_tab == PanelTab::Accounts &&
                app.workspace.accounts_section == AccountsSection::Kick).clicked() {
                app.workspace.panel_tab = PanelTab::Accounts;
                app.workspace.accounts_section = AccountsSection::Kick;
            }

            if sidebar_button(ui, tr("Automation"), app.workspace.panel_tab == PanelTab::Automation).clicked() {
                app.workspace.panel_tab = PanelTab::Automation;
            }

            if sidebar_button(ui, tr("Logs"), false).clicked() {
                app.open_logs();
            }

            // This does not query a sampler: the indicator is a cheap state check.
            let recording = app.recording.as_ref()
                .is_some_and(|session| session.is_running());
            let recording_label = recording.then(|| format!("{} · REC", tr("Diagnostics")));
            let diagnostics_name = recording_label.as_deref().unwrap_or(tr("Diagnostics"));
            if sidebar_button(ui, diagnostics_name,
                app.workspace.panel_tab == PanelTab::Diagnostics).clicked() {
                app.workspace.panel_tab = PanelTab::Diagnostics;
            }

            if sidebar_button(ui, tr("Options"), app.workspace.panel_tab == PanelTab::Options).clicked() {
                app.workspace.panel_tab = PanelTab::Options;
            }

            // Global start/stop actions are in the header; avoid a duplicate
            // control set that crowds the persistent navigation.
            ui.add_space(18.0);

            egui::Frame::new()
                .fill(PANEL_ALT)
                .stroke(Stroke::new(1.0, BORDER))
                .corner_radius(10.0)
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(tr("CONNECTIONS"))
                            .size(crate::app::typography::CAPTION)
                            .strong()
                            .color(DIM),
                    );
                    ui.add_space(7.0);
                    let active: Vec<_> = app.runtimes.iter().map(|runtime| &runtime.game)
                        .filter(|game| game.child.is_some() || game.orphaned_pid.is_some())
                        .collect();
                    let native_online = app.runtimes.iter().map(|runtime| &runtime.game).filter(|game|
                        game.native.as_ref().is_some_and(|native|
                            native.snapshot().phase == "Online")).count();
                    let mode = if active.is_empty() {
                        tr("STOPPED")
                    } else if active.iter().all(|game| game.headless) {
                        tr("HIDDEN")
                    } else if active.iter().all(|game| !game.headless) {
                        tr("VISIBLE")
                    } else {
                        tr("MIXED")
                    };
                    let connected = active.iter()
                        .filter(|game| game.monitor.as_ref().is_some_and(|monitor| monitor.health().heartbeat_is_fresh()))
                        .count();
                    runtime_row(ui, tr("PokéIdle"), &format!("{native_online}/4 online"),
                        if native_online>0 {GOOD} else {MUTED});
                    runtime_row(ui, "Firefox", mode, if active.is_empty() { MUTED } else { GOOD });
                    if !active.is_empty() {
                        runtime_row(ui, tr("Firefox login"), &format!("{connected}/{} {}", active.len(), tr("Connected")),
                            if connected == active.len() { GOOD } else { MUTED });
                    }
                });

            ui.add_space(12.0);
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                ui.add_space(6.0);
                draw_credits(app, ui);
                ui.add_space(10.0);
                ui.label(
                    RichText::new(if cfg!(windows) { tr("Moth Controller · Windows") } else { tr("Moth Controller · Linux") })
                        .size(crate::app::typography::CAPTION)
                        .color(DIM),
                );
            });
        });
}

pub(super) fn draw_instance_section(app: &mut ControllerApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr("ACCOUNT OVERVIEW"))
            .font(FontId::proportional(crate::app::typography::METRIC)).strong().color(TEXT));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.selectable_label(app.workspace.dashboard_session_view, tr("Session")).clicked() {
                app.workspace.dashboard_session_view = true;
            }
            if ui.selectable_label(!app.workspace.dashboard_session_view, tr("Summary")).clicked() {
                app.workspace.dashboard_session_view = false;
            }
        });
    });
    ui.add_space(9.0);

    egui::ScrollArea::vertical()
        .id_salt("instances_page")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let profiles: Vec<usize> = GameProfile::ALL.iter()
                .map(|profile| profile.index())
                .filter(|index| app.accounts[*index].enabled)
                .collect();

            if profiles.is_empty() && app.workspace.selected_details.is_none() {
                ui.label(RichText::new(tr(
                    "No accounts enabled. Open Account Manager to add or enable one."
                )).size(crate::app::typography::CONTROL).color(DIM));
            } else {
                // The dashboard matches the React manager: aggregate metrics
                // above a responsive grid of account cards. Details replace
                // the grid rather than leaving an empty two-column workspace.
                if app.workspace.selected_details.is_none() {
                    // Freeze one display sample per enabled account for this
                    // frame. Totals, cards and status widgets share it, rather
                    // than each cloning a large live hunt/roster snapshot.
                    let samples: [Option<OverviewAccountSample>; 4] =
                        std::array::from_fn(|index| {
                            app.accounts[index].enabled.then(||
                                OverviewAccountSample::capture(&app.runtimes[index].game))
                        });
                    let totals = collect_overview_totals(app, &profiles, &samples);
                    draw_overview_totals(ui, &totals);
                    ui.add_space(12.0);
                    let gap = 12.0;
                    let available = ui.available_width();
                    let columns = if available >= 800.0 { 2 } else { 1 };
                    let card_width = if columns == 2 {
                        (available - gap) / 2.0
                    } else { available };
                    for chunk in profiles.chunks(columns) {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for index in chunk {
                                ui.allocate_ui_with_layout(
                                    egui::vec2(card_width, 0.0),
                                    Layout::top_down(Align::Min),
                                    |ui| draw_overview_card(
                                        app, ui, *index, card_width,
                                        samples[*index].as_ref().expect("enabled account sampled"),
                                    ),
                                );
                            }
                        });
                        ui.add_space(10.0);
                    }
                }

                if let Some(index) = app.workspace.selected_details {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!(
                            "{} {}", tr("Details for"),
                            app.account_name(app.runtimes[index].game.profile)
                        )).size(crate::app::typography::SECTION_TITLE).strong().color(TEXT));
                        ui.add_space(8.0);
                        if ui.selectable_label(!app.workspace.dashboard_show_history, tr("Live details")).clicked() {
                            app.workspace.dashboard_show_history = false;
                        }
                        if ui.selectable_label(app.workspace.dashboard_show_history, tr("History")).clicked() {
                            app.workspace.dashboard_show_history = true;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button(tr("Hide details")).clicked() {
                                app.workspace.selected_details = None;
                            }
                        });
                    });
                    ui.add_space(8.0);
                    if app.workspace.selected_details == Some(index) {
                        let width = ui.available_width().min(900.0);
                        ui.allocate_ui_with_layout(
                            egui::vec2(width, 0.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                if app.workspace.dashboard_show_history {
                                    draw_history_panel(app, ui, index);
                                } else {
                                    draw_game_details(app, ui, index, width);
                                }
                            },
                        );
                    }
                }
            }

            ui.add_space(10.0);
            ui.collapsing(tr("Technical details"), |ui| {
                draw_runtime_section(app, ui);
            });
        });
}

