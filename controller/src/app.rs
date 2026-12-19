use crate::accounts;
use crate::icon;
use crate::config::{AccountConfig, Config, GameProfile, KickStreamPreferences, UiOptions};
use crate::preferences::AppPreferences;
use crate::settings_backup::SettingsBackup;
use crate::single_instance::{RestoreSignal, SingleInstance};
use crate::{alerts, startup};
use crate::firefox;
use crate::kick::KickStream;
use crate::native_kick::KickSupervisor;
use crate::logging;
use crate::native_background::NativeSession;
use crate::native_gameplay::GameCommand;
use crate::native_hunts::{self, HuntView};
use crate::native_capture_config::CatchSettings;
use crate::native_items::{self, ItemCatalog};
use crate::native_visuals::{Kind as SpriteKind, VisualCache};
use crate::native_atlas::{self, Reference as AtlasReference};
// Views borrow cached state; only ControllerApp owns sessions, monitors,
// worker channels and their scheduling. Rendering must not add polling loops.
mod hunt_panel;
mod boss_panel;
mod battle_pass_panel;
mod market_panel;
mod kick_panel;
mod twitch_panel;
mod translations;
mod localization;
mod workspace_nav;
mod workspace_state;
mod options_panel;
mod overview_panel;
mod automation_panel;
mod automation_game;
mod automation_manager;
mod automation_details;
mod automation_browser;
mod automation_streams;
mod automation_capture;
mod automation_restock;
mod automation_widgets;
mod runtime_panel;
mod diagnostics_panel;
mod accounts_panel;
mod status_widgets;
mod ui_icons;
mod typography;
mod account_state;
mod account_runtime;
mod connection_events;
mod session_actions;

// Each shared symbol is intentional: no wildcard panel imports.
use localization::{pt_br, localize_status, tr_dynamic, tr};
use workspace_nav::{draw_header_actions, draw_account_switcher, draw_seasonal_day_badge, draw_sidebar, draw_instance_section};
use options_panel::draw_options_panel;
use workspace_state::WorkspaceState;
use account_runtime::AccountRuntime;
use overview_panel::{OverviewAccountSample, collect_overview_totals, draw_overview_totals, request_item_catalog, draw_native_missing_panel, format_hunt_amount, draw_overview_card, selected_restock_stock, OverviewCombatState, overview_combat_state, draw_history_panel, workspace_tab_button};
use automation_panel::draw_automation_panel;
use boss_panel::draw_boss_panel;
use automation_game::draw_game_automation_contents;
use automation_details::draw_game_details;
use automation_browser::draw_browser_controls;
use automation_streams::draw_stream_bonus_details;
use automation_capture::{auto_catch_setting_label, draw_native_automation};
use automation_restock::{restock_fields_equal, draw_overview_restock};
use automation_widgets::{detail_stat_line, resource_chip, automation_badge, bonus_chip};
use runtime_panel::{draw_runtime_section, draw_credits};
use diagnostics_panel::draw_diagnostics_panel;
use crate::diagnostics::{DiagnosticsSampler, should_sample, SAMPLE_INTERVAL};
use crate::diagnostics_recording::RecordingSession;
use accounts_panel::draw_accounts_panel;
use status_widgets::{status_chip, status_badge, runtime_chip, runtime_row, section_label, sidebar_button, compact_text};
use kick_panel::{multikick_link, open_kick_channels_in_regular_browser};
use hunt_panel::HuntSubtab;
use crate::monitor::{
    Health, MonitorHandle, MonitorPace, MONITOR_HEARTBEAT_INTERVAL,
    MONITOR_POLL_INTERVAL, MONITOR_TAB_INTERVAL,
};
use crate::update::{self, SharedUpdateStatus};
use serde_json::json;
use eframe::egui::{self, Align, Color32, FontId, Layout, Margin, RichText, Stroke};
use std::collections::VecDeque;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use std::sync::atomic::{AtomicBool,AtomicU64, Ordering};

use std::sync::Arc;
#[cfg(windows)]
use tray_icon::{
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

static PT_BR: AtomicBool = AtomicBool::new(true);

// OS process shutdown must outlive the eframe window. Worker registration
// ensures that dropping the UI never silently abandons an owned Firefox Child.
// Finished handles are pruned on registration, so frequent Stop/Start cycles
// do not accumulate completed thread state indefinitely.
static FIREFOX_SHUTDOWN_WORKERS:
    std::sync::OnceLock<std::sync::Mutex<Vec<std::thread::JoinHandle<()>>>> =
    std::sync::OnceLock::new();

fn track_firefox_shutdown(worker: std::thread::JoinHandle<()>) {
    let registry = FIREFOX_SHUTDOWN_WORKERS
        .get_or_init(|| std::sync::Mutex::new(Vec::new()));
    let mut workers = registry.lock().unwrap_or_else(|poison| poison.into_inner());
    workers.retain(|old| !old.is_finished());
    workers.push(worker);
}

fn finish_firefox_shutdown_after_window() {
    if let Some(registry) = FIREFOX_SHUTDOWN_WORKERS.get() {
        let workers = std::mem::take(
            &mut *registry.lock().unwrap_or_else(|poison| poison.into_inner())
        );
        // eframe has already returned; this cannot freeze the window.
        for worker in workers {
            if worker.join().is_err() {
                logging::error("Firefox shutdown worker panicked on application exit");
            }
        }
    }
}

// Redraw cached information more often without triggering additional BiDi reads.
const UI_REPAINT_INTERVAL: Duration = Duration::from_secs(5);
const UI_BACKGROUND_REPAINT_INTERVAL: Duration = Duration::from_secs(60);
const AUTH_PROGRESS_REPAINT_INTERVAL: Duration = Duration::from_secs(1);
// Display-only data can be sampled together; native automation and session
// transitions have their own workers/wake-ups and are not paced by this timer.
const UI_NATIVE_REPAINT_INTERVAL: Duration = Duration::from_secs(2);
const UI_MULTI_ACCOUNT_REPAINT_INTERVAL: Duration = Duration::from_secs(4);
// Worker completions may arrive in bursts (multiple accounts, Twitch/Kick,
// auth handoff and persistence jobs). They only need to make the UI responsive,
// not turn the immediate-mode renderer into a 60 FPS event consumer.
// request_repaint_after is coalesced by egui to the earliest outstanding
// deadline, so a burst becomes at most one visible frame per 100 ms.
const UI_WORKER_REPAINT_DELAY: Duration = Duration::from_millis(100);

// On Windows, the process returned by Command::spawn can be only Firefox's
// launcher. It may exit before the real profile-owning browser is visible to
// WMI. Keep the slot owned while that launcher -> browser transition settles;
// otherwise a second launch can inherit the same profile and collide with the
// still-active single BiDi session.
const FIREFOX_PROFILE_RECONCILE_GRACE: Duration = Duration::from_secs(5);
const FIREFOX_PROFILE_RECONCILE_RETRY: Duration = Duration::from_millis(500);

#[derive(Clone, Copy)]
struct FirefoxProfileReconcile {
    deadline: Instant,
    next_check: Instant,
}

#[track_caller]
fn request_worker_repaint(ctx: &egui::Context) {
    ctx.request_repaint_after(UI_WORKER_REPAINT_DELAY);
}

fn ui_repaint_interval(
    background: bool,
    auth_in_progress: bool,
    native_detail: bool,
    multi_account_overview: bool,
) -> Duration {
    // Login fallback needs a short UI heartbeat because BiDi may become
    // ready without a channel notification. Never batch this case.
    if auth_in_progress { AUTH_PROGRESS_REPAINT_INTERVAL }
    else if background { UI_BACKGROUND_REPAINT_INTERVAL }
    else if multi_account_overview { UI_MULTI_ACCOUNT_REPAINT_INTERVAL }
    else if native_detail { UI_NATIVE_REPAINT_INTERVAL }
    else { UI_REPAINT_INTERVAL }
}

// eframe/egui reports native window focus via ViewportInfo. Treat missing
// focus information as foreground instead of disabling live monitoring on
// platforms where the OS cannot report it.
fn controller_is_background(hidden_in_tray: bool, focused: Option<bool>) -> bool {
    hidden_in_tray || focused == Some(false)
}

/// Tray state has precedence over focus. The two toggles are independent:
/// disabling blur throttling need not disable the tray resource-saving mode.
fn reduce_updates_for_window(
    hidden_in_tray: bool,
    focused: Option<bool>,
    options: UiOptions,
) -> bool {
    if hidden_in_tray {
        options.reduce_updates_in_tray
    } else {
        options.reduce_updates_unfocused && controller_is_background(false, focused)
    }
}

fn monitor_pace_for_slot(
    expanded: Option<usize>,
    index: usize,
    enabled: bool,
    background: bool,
) -> MonitorPace {
    if background {
        MonitorPace::Background
    } else if enabled && expanded == Some(index) {
        MonitorPace::Detailed
    } else {
        MonitorPace::Compact
    }
}

// Normal throttling, an old heartbeat, and transient BiDi probe failures
// must not encourage a Firefox restart. Only a confirmed session-slot
// failure or an existing Firefox profile with no monitor offers repair.
fn monitor_repair_available(
    running: bool,
    last_error: Option<&str>,
    orphaned_without_monitor: bool,
) -> bool {
    running
        && (orphaned_without_monitor
            || last_error.is_some_and(|error| {
                error.contains("Maximum number of active sessions")
            }))
}

#[cfg(test)]
mod shutdown_lifecycle_tests {
    use super::*;

    #[test]
    fn stopping_keeps_process_ownership_unavailable_to_launch() {
        let mut slot = GameSlot::new(GameProfile::ALL[0]);
        assert!(!slot.is_running());
        slot.stopping = true;
        assert!(slot.is_running());
        assert_eq!(slot.health().state, "Stopping");
        slot.stopping = false;
        slot.shutdown_failed = true;
        assert!(slot.is_running());
        assert_eq!(slot.health().state, "Stop failed");
        slot.shutdown_failed = false;
        assert!(!slot.is_running());
    }

    #[test]
    fn firefox_pid_reconciliation_keeps_launch_locked() {
        let mut slot = GameSlot::new(GameProfile::ALL[0]);
        let now = Instant::now();
        slot.profile_reconcile = Some(FirefoxProfileReconcile {
            deadline: now + FIREFOX_PROFILE_RECONCILE_GRACE,
            next_check: now + FIREFOX_PROFILE_RECONCILE_RETRY,
        });
        assert!(slot.is_running());
        slot.profile_reconcile = None;
        assert!(!slot.is_running());
    }

    #[test]
    fn shutdown_worker_finishes_after_window_closes() {
        let complete = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&complete);
        track_firefox_shutdown(std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            flag.store(true, Ordering::Release);
        }));
        finish_firefox_shutdown_after_window();
        assert!(complete.load(Ordering::Acquire));
    }
}

#[cfg(test)]
mod adaptive_monitor_ui_tests {
    use super::{
        controller_is_background, monitor_pace_for_slot, monitor_repair_available,
        reduce_updates_for_window, MonitorPace, UiOptions,
    };

    #[test]
    fn inactive_window_and_system_tray_share_background_mode() {
        assert!(!controller_is_background(false, Some(true)));
        assert!(!controller_is_background(false, None)); // unknown: don't throttle
        assert!(controller_is_background(false, Some(false))); // alt-tab
        assert!(controller_is_background(true, Some(true))); // tray override
        assert!(controller_is_background(true, Some(false)));
        assert!(controller_is_background(true, None));
    }

    #[test]
    fn background_update_switches_are_independent_and_default_to_old_behavior() {
        let default = UiOptions::default();
        assert!(reduce_updates_for_window(false, Some(false), default));
        assert!(reduce_updates_for_window(true, Some(true), default));
        assert!(!reduce_updates_for_window(false, Some(true), default));

        let normal_unfocused = UiOptions {
            reduce_updates_unfocused: false,
            reduce_updates_in_tray: true,
        atlas_aoe_enabled: [false;4],
        };
        assert!(!reduce_updates_for_window(false, Some(false), normal_unfocused));
        assert!(reduce_updates_for_window(true, Some(false), normal_unfocused));

        let full_speed_tray = UiOptions {
            reduce_updates_unfocused: true,
            reduce_updates_in_tray: false,
        atlas_aoe_enabled: [false;4],
        };
        assert!(reduce_updates_for_window(false, Some(false), full_speed_tray));
        assert!(!reduce_updates_for_window(true, Some(false), full_speed_tray));

        let full_speed_everywhere = UiOptions {
            reduce_updates_unfocused: false,
            reduce_updates_in_tray: false,
        atlas_aoe_enabled: [false;4],
        };
        for hidden in [true, false] {
            for focused in [Some(true), Some(false), None] {
                assert!(!reduce_updates_for_window(hidden, focused, full_speed_everywhere));
            }
        }
    }

    #[test]
    fn only_the_visible_expanded_account_gets_fast_polling() {
        assert_eq!(monitor_pace_for_slot(Some(2), 2, true, false), MonitorPace::Detailed);
        assert_eq!(monitor_pace_for_slot(Some(2), 1, true, false), MonitorPace::Compact);
        assert_eq!(monitor_pace_for_slot(Some(2), 2, false, false), MonitorPace::Compact);
        assert_eq!(monitor_pace_for_slot(None, 2, true, false), MonitorPace::Compact);
        for index in 0..4 {
            assert_eq!(
                monitor_pace_for_slot(Some(2), index, true, true),
                MonitorPace::Background
            );
        }
        // The expanded selection remains set while focus is lost, but no
        // account may keep five-second polling.
        let background = controller_is_background(false, Some(false));
        for index in 0..4 {
            assert_eq!(
                monitor_pace_for_slot(Some(2), index, true, background),
                MonitorPace::Background
            );
        }
        assert_eq!(
            monitor_pace_for_slot(Some(2), 2, true, controller_is_background(false, Some(true))),
            MonitorPace::Detailed
        );
    }

    #[test]
    fn transient_monitor_failures_do_not_prompt_firefox_restart() {
        // Normal compact, expanded, and background monitoring never requires
        // a restart merely because its most recent reading is stale.
        assert!(!monitor_repair_available(true, None, false));
        for error in [
            "IO error: A connection attempt failed (os error 10060)",
            "Firefox has no PokéIdle app context",
            "BiDi command 7 timed out while waiting for its response",
            "IO error: An established connection was aborted (os error 10053)",
        ] {
            assert!(!monitor_repair_available(true, Some(error), false), "{error}");
        }

        // The repair button remains for actual session exhaustion or an
        // existing Firefox process whose monitor no longer exists.
        assert!(monitor_repair_available(
            true, Some("Maximum number of active sessions"), false
        ));
        assert!(monitor_repair_available(true, None, true));
        assert!(!monitor_repair_available(
            false, Some("Maximum number of active sessions"), true
        ));
    }
}

const BG: Color32 = Color32::from_rgb(11, 13, 18);
const PANEL: Color32 = Color32::from_rgb(17, 20, 27);
const PANEL_ALT: Color32 = Color32::from_rgb(22, 26, 34);
const BORDER: Color32 = Color32::from_rgb(43, 49, 61);
const TEXT: Color32 = Color32::from_rgb(235, 238, 245);
const MUTED: Color32 = Color32::from_rgb(151, 159, 174);
const DIM: Color32 = Color32::from_rgb(103, 112, 129);
const ACCENT: Color32 = Color32::from_rgb(123, 97, 255);
const GOOD: Color32 = Color32::from_rgb(72, 201, 142);
const WARN: Color32 = Color32::from_rgb(245, 180, 72);
const BAD: Color32 = Color32::from_rgb(235, 91, 91);

struct GameSlot {
    profile: GameProfile,
    native: Option<NativeSession>,
    handoff_closing: bool,
    // A shutdown worker owns the browser until its completion is reconciled.
    stopping: bool,
    // Failed cleanup retains ownership until an explicit Stop retry succeeds.
    shutdown_failed: bool,
    child: Option<Child>,
    monitor: Option<MonitorHandle>,
    headless: bool,
    orphaned_pid: Option<u32>,
    // Firefox's spawned launcher can exit before the real profile PID appears.
    // While this is set, the slot remains owned and refresh_processes retries
    // profile discovery instead of permitting a duplicate launch.
    profile_reconcile: Option<FirefoxProfileReconcile>,
    // User explicitly chose visible Firefox; never auto-handoff this browser.
    browser_only: bool,
}

impl GameSlot {
    fn new(profile: GameProfile) -> Self {
        Self {
            profile,
            native: None,
            handoff_closing: false,
            stopping: false,
            shutdown_failed: false,
            child: None,
            monitor: None,
            headless: true,
            orphaned_pid: None,
            profile_reconcile: None,
            browser_only: false,
        }
    }

    fn is_running(&mut self) -> bool {
        if self.native.is_some() || self.handoff_closing || self.stopping ||
            self.shutdown_failed { return true; }
        if let Some(child) = self.child.as_mut() {
            // On an OS inspection error, conservatively keep ownership rather
            // than offer a duplicate launch into a potentially locked profile.
            match child.try_wait() {
                Ok(None) | Err(_) => return true,
                Ok(Some(_)) => {}
            }
        }
        if let Some(pid) = self.orphaned_pid {
            if firefox::process_alive(pid) {
                return true;
            }
            // Do not unlock the slot merely because one observed Firefox PID
            // disappeared. The profile owner can transition to another PID.
            self.orphaned_pid = None;
            self.schedule_profile_reconcile();
            return true;
        }
        // A live monitor also owns Firefox's one BiDi session. Even if process
        // discovery is between launcher and browser PIDs, never launch over it.
        self.profile_reconcile.is_some() || self.monitor.is_some()
    }

    fn schedule_profile_reconcile(&mut self) {
        let now = Instant::now();
        self.profile_reconcile = Some(FirefoxProfileReconcile {
            deadline: now + FIREFOX_PROFILE_RECONCILE_GRACE,
            next_check: now + FIREFOX_PROFILE_RECONCILE_RETRY,
        });
    }

    fn health(&self) -> Health {
        self.health_with_native(None)
    }

    // Overview builds a single native sample per enabled account and shares it
    // between totals, health projection and cards. Other callers use the normal
    // live snapshots rather than retaining UI state in the native worker.
    fn health_with_native(
        &self,
        native_sample: Option<(&crate::native_background::NativeSnapshot, &HuntView)>,
    ) -> Health {
        if self.stopping || self.shutdown_failed {
            let mut health = Health::default();
            health.state = if self.stopping { "Stopping" } else { "Stop failed" }.into();
            return health;
        }
        if self.handoff_closing {
            let mut health = Health::default();
            health.state = "Connecting".into();
            return health;
        }
        if let Some(native) = self.native.as_ref() {
            let owned = native_sample.is_none().then(|| (native.snapshot(), native.hunt_snapshot()));
            let (state, view) = native_sample.unwrap_or_else(|| {
                let (state, view) = owned.as_ref().expect("native sample available");
                (state, view)
            });
            let mut health = Health::default();
            health.state = if state.phase == "Online" { "Running".into() }
                else { state.phase.clone() };
            // Project the same authoritative native account domains used by
            // Hunts / Inventory. A Firefox Bridge snapshot is not required.
            health.activity = if view.in_center { "Center".into() }
                else if view.hunt_slug.is_some() { "Hunting".into() }
                else { "Online".into() };
            health.active_pokemon = view.active_pokemon.as_ref()
                .map(|pokemon| pokemon.name.clone()).unwrap_or_default();
            health.pokemon_level = view.active_pokemon.as_ref()
                .map(|pokemon| pokemon.level.to_string()).unwrap_or_default();
            health.pokemon_xp = view.active_pokemon.as_ref()
                .and_then(|pokemon| pokemon.xp).map(|xp| xp.to_string())
                .unwrap_or_default();
            health.fallen_count = view.pokemon_roster.iter()
                .filter(|pokemon| pokemon.hp == Some(0)).count()
                .min(u32::MAX as usize) as u32;
            health.ball_stock = view.balls.iter().map(|(id, qty)| {
                format!("{}: {}", view.ball_names.get(id)
                    .map(String::as_str).unwrap_or("Ball"), qty)
            }).collect();
            health.autocatch_rate = format!("{} throws · {} captures",
                state.native_throws, state.captures);
            health.autocatch_restock = state.native_restock.phase.clone();
            health.xp_bonuses.clear();
            if view.bonuses.twitch_pct > 0.0 {
                health.xp_bonuses.push(format!("Twitch +{:.0}% XP", view.bonuses.twitch_pct));
            }
            if view.bonuses.kick_xp_pct > 0.0 {
                health.xp_bonuses.push(format!("Kick +{:.0}% XP", view.bonuses.kick_xp_pct));
            }
            if view.bonuses.guild_pct > 0.0 {
                health.xp_bonuses.push(format!("Guild +{:.0}%", view.bonuses.guild_pct));
            }
            if view.bonuses.guild_boost_active {
                health.xp_bonuses.push("Guild +10%".into());
            }
            if view.bonuses.trainer_event_pct > 0.0 {
                health.xp_bonuses.push(format!("Event +{:.0}% trainer XP", view.bonuses.trainer_event_pct));
            }
            if view.bonuses.pokemon_event_pct > 0.0 {
                health.xp_bonuses.push(format!("Event +{:.0}% Pokémon XP", view.bonuses.pokemon_event_pct));
            }
            // Existing widgets consume hunt_atlas, but never claim a
            // speculative rate is a measured one.
            health.hunt_atlas = json!({
                "huntSlug": view.hunt_slug.clone(),
                "xpH": if view.measurements.valid_trainer {
                    Some(view.measurements.trainer_xp_h)
                } else { None },
                "coinsH": if view.measurements.valid_gold {
                    Some(view.measurements.gold_net_h)
                } else { None },
                "xpMeasured": view.measurements.valid_trainer,
            });
            health.bridge_connected = state.phase == "Online";
            health.bridge_snapshot_ok = state.phase == "Online";
            health.autocatch_on = state.native_auto_catch;
            health.autocatch_balls_used = state.native_throws.min(u32::MAX as u64) as u32;
            health.autocatch_captures = state.captures.min(u32::MAX as u64) as u32;
            health.twitch_linked = state.twitch_linked;
            health.twitch_login = state.twitch_login.clone().unwrap_or_default();
            health.stream_bonuses = state.stream_bonuses;
            if health.stream_bonuses.server_now_ms == 0 {
                health.stream_bonuses.server_now_ms = view.server_now.map(|value|
                    if (1_000_000_000..10_000_000_000).contains(&value) {
                        value.saturating_mul(1_000)
                    } else { value }
                ).unwrap_or(0);
            }
            health.game_ready = state.phase == "Online";
            health.logged_in = state.phase == "Online";
            health.hunt_slug = view.hunt_slug.clone().or(state.hunt_slug.clone()).unwrap_or_default();
            health.hunt = view.hunts.iter()
                .find(|hunt| hunt.slug == health.hunt_slug)
                .map(|hunt| hunt.name.clone())
                .unwrap_or_else(|| health.hunt_slug.clone());
            health.player_level = view.trainer_level.or(state.trainer_level).unwrap_or_default();
            health.player_total_xp = view.trainer_xp.or(state.trainer_xp);
            health.player_xp = health.player_total_xp.map(|xp| xp.to_string()).unwrap_or_default();
            health.gold = view.gold.or(state.gold).unwrap_or_default();
            health.orbs = view.orbs.or(state.orbs).unwrap_or_default();
            health.last_successful_probe_at = state.last_received;
            health.last_heartbeat_at = state.last_received;
            health.last_error = state.error.clone();
            return health;
        }
        // The launcher process can exit while the exact-profile Firefox process
        // and its BiDi session remain alive. Preserve live monitoring in that case.
        if let Some(monitor) = self.monitor.as_ref() {
            return monitor.health();
        }
        if self.orphaned_pid.is_some() {
            let mut health = Health::default();
            health.state = "Existing Firefox".to_string();
            return health;
        }
        Health::default()
    }
}

#[derive(Clone, Debug, Default)]
struct IdleProgressTracker {
    last_xp: Option<String>,
    last_level: Option<u32>,
    last_balls_used: Option<u32>,
    last_ball_stock: Vec<String>,
    unchanged_since: Option<Instant>,
    last_sample_at: Option<Instant>,
    warning: bool,
}

impl IdleProgressTracker {
    /// Progress is evaluated only when a new successful BiDi sample arrives.
    /// Re-rendering the same sample must never produce a false inactivity alert.
    fn observe(&mut self, health: &Health) -> bool {
        let Some(sample_at) = health.last_successful_probe_at else {
            return false;
        };
        if self.last_sample_at == Some(sample_at) {
            return self.warning;
        }

        let xp = health.player_xp.clone();
        let level = health.player_level;
        let balls_used = health.autocatch_balls_used;
        let changed = self.last_xp.as_ref() != Some(&xp)
            || self.last_level != Some(level)
            || self.last_balls_used != Some(balls_used)
            || ball_stock_decreased(&self.last_ball_stock, &health.ball_stock);

        if changed || self.unchanged_since.is_none() {
            self.last_xp = Some(xp);
            self.last_level = Some(level);
            self.last_balls_used = Some(balls_used);
            self.unchanged_since = Some(sample_at);
            self.warning = false;
        } else {
            self.warning = self.unchanged_since.is_some_and(|since| {
                sample_at.duration_since(since) >= Duration::from_secs(5 * 60)
            });
        }

        self.last_ball_stock = health.ball_stock.clone();
        self.last_sample_at = Some(sample_at);
        self.warning
    }
}

/// Estimate earned trainer XP per hour from a short rolling history.
/// Samples are cumulative XP and monotonic timestamps, never UI redraws.
/// A four-to-six-sample window smooths combat bursts without endless averaging.
#[derive(Debug, Default, Clone)]
struct XpRateTracker {
    samples: VecDeque<(Instant, u64)>,
    rate_per_hour: Option<f64>,
}

impl XpRateTracker {
    const MAX_SAMPLES: usize = 6;
    const MAX_WINDOW: Duration = Duration::from_secs(20 * 60);

    fn observe(&mut self, health: &Health) -> Option<f64> {
        if !health.telemetry_is_fresh() || !health.logged_in || !health.bridge_snapshot_ok {
            *self = Self::default();
            return None;
        }
        let (Some(at), Some(total)) =
            (health.last_successful_probe_at, health.player_total_xp)
        else {
            *self = Self::default();
            return None;
        };

        if let Some(&(previous_at, previous_total)) = self.samples.back() {
            // Ignore cached UI redraws and older readings.
            if at <= previous_at {
                return self.rate_per_hour;
            }
            // A reset, character switch, or unexpected counter decrease
            // must never produce an absurd negative rate.
            if total < previous_total
                || at.duration_since(previous_at) > Self::MAX_WINDOW
            {
                // A long gap would blend inactive time into the rate. Begin
                // again instead of displaying an unreliable average.
                self.samples.clear();
                self.rate_per_hour = None;
            }
        }
        self.samples.push_back((at, total));
        while self.samples.len() > Self::MAX_SAMPLES
            || self.samples.front().is_some_and(|(old_at, _)|
                at.duration_since(*old_at) > Self::MAX_WINDOW
                && self.samples.len() > 2)
        {
            self.samples.pop_front();
        }

        self.rate_per_hour = self.samples.front().zip(self.samples.back())
            .and_then(|(&(start_at, start_total), &(end_at, end_total))| {
                let seconds = end_at.duration_since(start_at).as_secs_f64();
                if seconds < 60.0 { return None; }
                let earned = end_total.checked_sub(start_total)?;
                Some((earned as f64 * 3600.0) / seconds)
            });
        self.rate_per_hour
    }
}

#[cfg(test)]
mod xp_rate_tests {
    use super::{Health, XpRateTracker};
    use std::time::{Duration, Instant};

    fn sample(at: Instant, total: Option<u64>) -> Health {
        let mut health = Health::default();
        health.state = "Running".into();
        health.logged_in = true;
        health.bridge_snapshot_ok = true;
        health.player_total_xp = total;
        health.last_successful_probe_at = Some(at);
        health
    }

    #[test]
    fn rate_normalizes_elapsed_time_and_ignores_ui_redraws() {
        let now = Instant::now();
        let mut tracker = XpRateTracker::default();
        let baseline = sample(now - Duration::from_secs(180), Some(1500));
        assert_eq!(tracker.observe(&baseline), None);
        assert_eq!(tracker.observe(&baseline), None);
        let next = sample(now, Some(1620));
        assert_eq!(tracker.observe(&next), Some(2400.0));
        assert_eq!(tracker.observe(&next), Some(2400.0));
        assert_eq!(tracker.observe(&baseline), Some(2400.0));
    }

    #[test]
    fn gains_are_smoothed_across_readings_and_level_ups() {
        let now = Instant::now();
        let mut tracker = XpRateTracker::default();
        tracker.observe(&sample(now - Duration::from_secs(240), Some(9800)));
        assert_eq!(tracker.observe(&sample(now - Duration::from_secs(120), Some(10100))), Some(9000.0));
        // No progress in the latest interval lowers the rolling rate.
        assert_eq!(tracker.observe(&sample(now, Some(10100))), Some(4500.0));
        // A genuine counter reset creates a new baseline.
        assert_eq!(tracker.observe(&sample(now + Duration::from_secs(1), Some(50))), None);
    }

    #[test]
    fn stale_or_missing_game_data_clears_rate() {
        let now = Instant::now();
        let mut tracker = XpRateTracker::default();
        tracker.observe(&sample(now - Duration::from_secs(180), Some(20)));
        tracker.observe(&sample(now, Some(40)));
        assert_eq!(tracker.observe(&sample(now, None)), None);
        assert_eq!(tracker.observe(&sample(now, Some(50))), None);
        let mut disconnected = sample(now, Some(70));
        disconnected.state = "Reconnecting".into();
        assert_eq!(tracker.observe(&disconnected), None);
        assert_eq!(tracker.observe(&sample(now, Some(70))), None);
    }

    #[test]
    fn long_gap_does_not_produce_misleading_exp_rate() {
        let now = Instant::now();
        let mut tracker = XpRateTracker::default();
        tracker.samples.push_back((now - Duration::from_secs(25 * 60), 1000));
        tracker.rate_per_hour = Some(5000.0);
        assert_eq!(tracker.observe(&sample(now, Some(4000))), None);
        assert_eq!(tracker.samples.len(), 1);
    }


}

#[cfg(test)]
mod idle_progress_tests {
    use super::{Health, IdleProgressTracker};
    use std::time::{Duration, Instant};

    #[test]
    fn unchanged_rendering_does_not_create_an_idle_warning() {
        let base = Instant::now() - Duration::from_secs(11 * 60);
        let mut sample = Health::default();
        sample.player_xp = "100".to_string();
        sample.player_level = 5;
        sample.last_successful_probe_at = Some(base);
        let mut tracker = IdleProgressTracker::default();

        assert!(!tracker.observe(&sample));
        for _ in 0..100 {
            assert!(!tracker.observe(&sample));
        }
        sample.last_successful_probe_at = Some(base + Duration::from_secs(5 * 60));
        assert!(tracker.observe(&sample));
        sample.player_xp = "101".to_string();
        sample.last_successful_probe_at = Some(base + Duration::from_secs(10 * 60));
        assert!(!tracker.observe(&sample));
    }
}

fn ball_stock_decreased(previous: &[String], current: &[String]) -> bool {
    previous.iter().any(|before| {
        let Some((before_name, before_count)) = before.rsplit_once(' ') else {
            return false;
        };
        let Ok(before_count) = before_count.parse::<u64>() else {
            return false;
        };

        let after_count = current
            .iter()
            .find_map(|item| {
                let (name, count) = item.rsplit_once(' ')?;
                if name == before_name {
                    count.parse::<u64>().ok()
                } else {
                    None
                }
            })
            .unwrap_or(0);

        after_count < before_count
    })
}

#[derive(Clone, Debug, Default)]
struct AccountSetup {
    profile_ready: bool,
    setup_complete: bool,
    check_error: Option<String>,
}

struct UiEvent {
    at: Instant,
    message: String,
    is_error: bool,
}

#[cfg(windows)]
struct TrayRuntime {
    _icon: TrayIcon,
    stop_worker: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

#[cfg(windows)]
impl TrayRuntime {
    fn new(ctx: egui::Context, hidden: Arc<AtomicBool>, exit_requested: Arc<AtomicBool>) -> Result<Self, String> {
        let menu = Menu::new();
        let show_item = MenuItem::new("Mostrar / Show Moth", true, None);
        let separator = PredefinedMenuItem::separator();
        let quit_item = MenuItem::new("Sair / Exit", true, None);

        menu.append(&show_item)
            .map_err(|error| format!("could not add tray Show menu item: {error}"))?;
        menu.append(&separator)
            .map_err(|error| format!("could not add tray separator: {error}"))?;
        menu.append(&quit_item)
            .map_err(|error| format!("could not add tray Exit menu item: {error}"))?;

        let icon = TrayIconBuilder::new()
            .with_id("moth-pokeidle-controller")
            .with_guid(0x5e1e_5540_9723_4d63_9a92_7a9a_a6bd_a74d)
            .with_tooltip("Moth · PokéIdle")
            .with_icon(make_tray_icon()?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|error| format!("could not create system tray icon: {error}"))?;

        let tray_id = icon.id().clone();
        let show_id = show_item.id().clone();
        let quit_id = quit_item.id().clone();
        let stop_worker = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop_worker);

        let worker = std::thread::Builder::new()
            .name("moth-tray-events".to_string())
            .spawn(move || {
                while !worker_stop.load(Ordering::Acquire) {
                    while let Ok(event) = TrayIconEvent::receiver().try_recv() {
                        match event {
                            TrayIconEvent::Click {
                                id,
                                button: MouseButton::Left,
                                button_state: MouseButtonState::Up,
                                ..
                            } if id == tray_id => {
                                restore_from_tray(&ctx, &hidden);
                            }
                            TrayIconEvent::DoubleClick {
                                id,
                                button: MouseButton::Left,
                                ..
                            } if id == tray_id => {
                                restore_from_tray(&ctx, &hidden);
                            }
                            _ => {}
                        }
                    }

                    while let Ok(event) = MenuEvent::receiver().try_recv() {
                        if event.id == show_id {
                            restore_from_tray(&ctx, &hidden);
                        } else if event.id == quit_id {
                            exit_requested.store(true, Ordering::Release);
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            ctx.request_repaint();
                        }
                    }

                    std::thread::sleep(Duration::from_millis(100));
                }
            })
            .map_err(|error| format!("could not start tray event worker: {error}"))?;

        Ok(Self {
            _icon: icon,
            stop_worker,
            worker: Some(worker),
        })
    }

    fn shutdown(&mut self) {
        self.stop_worker.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(windows)]
impl Drop for TrayRuntime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(windows)]
fn restore_from_tray(ctx: &egui::Context, hidden: &AtomicBool) {
    hidden.store(false, Ordering::Relaxed);
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    ctx.request_repaint();
}

#[cfg(windows)]
fn make_tray_icon() -> Result<tray_icon::Icon, String> {
    const SIZE: u32 = 32;
    tray_icon::Icon::from_rgba(icon::rgba(SIZE), SIZE, SIZE)
        .map_err(|error| format!("could not create tray icon image: {error}"))
}

// Every worker completion wakes the application event pump, even when its
// window is unfocused or hidden in the tray. Bursts are intentionally
// coalesced: control-plane completion must be prompt, but it must not become a
// frame clock when several accounts publish at once.
struct WakeSender<T> {
    sender: Sender<T>,
    ctx: egui::Context,
}
impl<T> Clone for WakeSender<T> {
    fn clone(&self) -> Self {
        Self { sender: self.sender.clone(), ctx: self.ctx.clone() }
    }
}
impl<T> WakeSender<T> {
    #[track_caller]
    fn send(&self, event: T) -> Result<(), mpsc::SendError<T>> {
        self.sender.send(event)?;
        request_worker_repaint(&self.ctx);
        Ok(())
    }
}
fn wake_channel<T>(ctx: &egui::Context) -> (WakeSender<T>, Receiver<T>) {
    let (sender, receiver) = mpsc::channel();
    (WakeSender { sender, ctx: ctx.clone() }, receiver)
}

#[cfg(test)]
mod ui_repaint_tests {
    use super::*;

    #[test]
    fn multi_account_overview_batches_nonessential_redraws() {
        assert_eq!(ui_repaint_interval(false, false, true, true), Duration::from_secs(4));
        assert_eq!(ui_repaint_interval(false, false, true, false), Duration::from_secs(2));
        assert_eq!(ui_repaint_interval(false, false, false, false), Duration::from_secs(5));
    }

    #[test]
    fn authentication_and_background_pacing_take_precedence() {
        assert_eq!(ui_repaint_interval(false, true, true, true), Duration::from_secs(1));
        assert_eq!(ui_repaint_interval(true, false, true, true), Duration::from_secs(60));
        assert_eq!(ui_repaint_interval(true, true, true, true), Duration::from_secs(1));
    }
}

#[cfg(test)]
mod lifecycle_wake_tests {
    use super::*;
    #[test]
    fn background_worker_events_reach_the_pump_without_render_polling() {
        let ctx=egui::Context::default();
        let (tx,rx)=wake_channel(&ctx);
        let worker=tx.clone();
        std::thread::spawn(move||worker.send(42usize).unwrap()).join().unwrap();
        assert_eq!(rx.try_recv().unwrap(),42);
    }
}

struct KickTokenLoadedEvent {
    index: usize,
    revision: u64,
    result: Result<Option<String>, String>,
}

struct NativeHandoffEvent {
    index: usize,
    generation: u64,
    result: Result<serde_json::Value, String>,
    cache_warning: Option<String>,
}

struct CachedNativeEvent {
    index: usize,
    generation: u64,
    existing_firefox: bool,
    /// True only when the protected cache is missing/unreadable or PokéIdle
    /// explicitly rejected the saved authorization. Transient network/TLS/
    /// welcome failures must not open Firefox.
    browser_required: bool,
    result: Result<Option<NativeSession>, String>,
}

/// The authenticated Rust game WebSocket must be confirmed before
/// the complete Firefox process may close.
struct NativeVerifiedEvent {
    index: usize,
    generation: u64,
    result: Result<NativeSession, String>,
    cache_warning: Option<String>,
}

/// The child process and monitor are owned exclusively by the shutdown worker.
/// Returning them to the UI on error preserves ownership for retry/recovery.
struct NativeBrowserClosedEvent {
    index: usize,
    generation: u64,
    native: NativeSession,
    cache_warning: Option<String>,
    child: Option<Child>,
    orphaned_pid: Option<u32>,
    monitor: Option<MonitorHandle>,
    result: Result<(), String>,
}

/// Explicit Stop transfers exclusive process ownership to one worker per account.
struct FirefoxStopOwnership {
    child: Option<Child>,
    orphaned_pid: Option<u32>,
    monitor: Option<MonitorHandle>,
}

struct FirefoxStoppedEvent {
    index: usize,
    generation: u64,
    ownership: FirefoxStopOwnership,
    result: Result<(), String>,
}

#[derive(Clone, Copy)]
enum AfterStop {
    Native { headless: bool },
    Firefox,
    Unmonitored(ProfileAction),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PanelTab { Overview, Hunts, Boss, BattlePass, Accounts, Automation, Diagnostics, Options }

#[derive(Clone, Copy, PartialEq, Eq)]
enum OptionsSection { General, Appearance, Performance, Notifications, Updates, Data }

#[derive(Clone, Copy, PartialEq, Eq)]
enum AccountsSection { Profiles, Twitch, Kick }

/// Profile commands are application actions, not sidebar presentation state.
#[derive(Clone, Copy)]
enum ProfileAction {
    GoogleSignIn,
    Folder,
}


/// Account-local automation workspaces. Keep the selected section while
/// switching accounts; the scroll position is isolated per account/section.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AutomationSection { Capture, Game, Market }
#[derive(Clone,Default)]
struct AutomationDraft {
    initialized: bool,
    hp_limit: f64,
    lock_grade: f64,
}
impl AutomationDraft {
    fn from_server(value:&serde_json::Value) -> Self {
        let colecao = crate::native_automation::effective_auto_colecao(value);
        let lock_grade = colecao.get("nota")
            .and_then(|n| n.get("min"))
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(crate::native_automation::AUTO_LOCK_NOTA_MIN);
        Self { initialized:true,
            hp_limit:value.get("hpLimiar").and_then(serde_json::Value::as_f64).unwrap_or(0.0),
            lock_grade }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum HuntRanking { TrainerXp, PokemonXp, Gold }

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptureSaveOrigin { Editor, Toggle, Restock }

// Failed Restock writes remain unsaved without spinning on invalid settings.
// Transient vault errors retry at 1, 2, 4 and 8 seconds; then pause until
// the user edits the selection or begins a new session.
#[derive(Clone,Copy,Default,Debug)]
struct RestockSaveRetry {
    failures:u8,
    next:Option<Instant>,
    blocked:bool,
}
impl RestockSaveRetry {
    fn ready(self,now:Instant)->bool {
        !self.blocked && self.next.is_none_or(|at|now>=at)
    }
    fn failed(&mut self,retryable:bool,now:Instant)->Option<Duration> {
        self.failures=self.failures.saturating_add(1);
        self.next=None;
        // The persistence layer categorizes OS vault failures explicitly.
        // Never interpret error text to decide whether an operation is safe
        // to retry (especially across platforms and languages).
        if !retryable || self.failures>=5 {
            self.blocked=true;
            return None;
        }
        let delay=Duration::from_secs(1u64 << (self.failures-1));
        self.next=Some(now+delay);
        Some(delay)
    }
}

struct CaptureSavedEvent {
    index:usize,
    generation:u64,
    request_id:u64,
    config:CatchSettings,
    origin:CaptureSaveOrigin,
    result:Result<(),crate::native_auth::CaptureSaveFailure>
}
pub struct ControllerApp {
    // Shared coordination and worker channels; each account owns its runtime.
    workspace: WorkspaceState,
    runtimes: [AccountRuntime; 4],
    lifecycle_ctx: egui::Context,
    native_handoff_tx: WakeSender<NativeHandoffEvent>,
    native_handoff_rx: Receiver<NativeHandoffEvent>,
    native_verified_tx: WakeSender<NativeVerifiedEvent>,
    native_verified_rx: Receiver<NativeVerifiedEvent>,
    native_closed_tx: WakeSender<NativeBrowserClosedEvent>,
    native_closed_rx: Receiver<NativeBrowserClosedEvent>,
    firefox_stopped_tx: WakeSender<FirefoxStoppedEvent>,
    firefox_stopped_rx: Receiver<FirefoxStoppedEvent>,
    cached_native_tx: WakeSender<CachedNativeEvent>,
    cached_native_rx: Receiver<CachedNativeEvent>,
    kick_token_tx: WakeSender<KickTokenLoadedEvent>,
    kick_token_rx: Receiver<KickTokenLoadedEvent>,
    ui_options: UiOptions,
    preferences: AppPreferences,
    restore_signal: Arc<RestoreSignal>,
    last_alert: [Option<Instant>; 4],
    last_native_phase: [Option<String>; 4],
    disconnection_alerts: [alerts::DisconnectAlertState; 4],
    last_notification_inspection: Option<Instant>,
    hunt_reference: Option<Arc<AtlasReference>>,
    hunt_reference_error: Option<String>,
    hunt_reference_busy: bool,
    hunt_reference_tx: WakeSender<Result<AtlasReference,String>>,
    hunt_reference_rx: Receiver<Result<AtlasReference,String>>,
    capture_save_tx: WakeSender<CaptureSavedEvent>,
    capture_save_rx: Receiver<CaptureSavedEvent>,
    inventory_catalog: Option<Arc<ItemCatalog>>,
    visuals: VisualCache,
    inventory_catalog_error: Option<String>,
    inventory_catalog_busy: bool,
    inventory_catalog_tx: WakeSender<Result<ItemCatalog,String>>,
    inventory_catalog_rx: Receiver<Result<ItemCatalog,String>>,
    accounts: [AccountConfig; 4],
    status: String,
    status_error: bool,
    events: VecDeque<UiEvent>,
    // Exists only while explicitly enabled on the focused Diagnostics tab.
    diagnostics: Option<DiagnosticsSampler>,
    // Session-only gate. Opening Diagnostics never starts OS sampling by itself.
    diagnostics_enabled: bool,
    // Explicit developer capture only; never spawned by opening Options.
    recording: Option<RecordingSession>,
    account_setup_checked_at: Option<Instant>,
    update_status: SharedUpdateStatus,
    #[cfg(windows)]
    tray: Option<TrayRuntime>,
    #[cfg(windows)]
    tray_hidden: Arc<AtomicBool>,
    #[cfg(windows)]
    tray_exit_requested: Arc<AtomicBool>,
}

impl ControllerApp {
    pub fn new(cc: &eframe::CreationContext<'_>, restore_signal: Arc<RestoreSignal>) -> Self {
        let preferences = AppPreferences::load().unwrap_or_else(|error| {
            logging::warn(&format!("application options load failed: {error}"));
            AppPreferences::default()
        });
        typography::install_fonts(&cc.egui_ctx);
        apply_visual_preferences(&cc.egui_ctx, preferences);
        PT_BR.store(preferences.language_pt_br, Ordering::Relaxed);

        logging::init();
        logging::info(&format!(
            "Moth native controller v{} · verified TLS provider initialized: {}",
            env!("CARGO_PKG_VERSION"),
            rustls::crypto::CryptoProvider::get_default().is_some()
        ));
        logging::info("controller UI initialized with egui/eframe");
        #[cfg(windows)]
        if preferences.start_with_windows {
            // Re-register the current executable path on every launch. This
            // self-heals the startup entry after moving a portable build or
            // switching from portable to the per-user installer.
            if let Err(error) = startup::set_start_with_windows(true) {
                logging::warn(&format!("could not refresh Windows startup registration: {error}"));
            }
        }
        let update_status = update::start_update_check(preferences.check_updates_on_start);
        let (native_handoff_tx, native_handoff_rx) = wake_channel(&cc.egui_ctx);
        let (cached_native_tx, cached_native_rx) = wake_channel(&cc.egui_ctx);
        let (native_closed_tx, native_closed_rx) = wake_channel(&cc.egui_ctx);
        let (firefox_stopped_tx, firefox_stopped_rx) = wake_channel(&cc.egui_ctx);
        let (native_verified_tx, native_verified_rx) = wake_channel(&cc.egui_ctx);
        let (hunt_reference_tx, hunt_reference_rx) = wake_channel(&cc.egui_ctx);
        let (capture_save_tx,capture_save_rx)=wake_channel(&cc.egui_ctx);
        let (inventory_catalog_tx,inventory_catalog_rx)=wake_channel(&cc.egui_ctx);
        let (kick_token_tx,kick_token_rx)=wake_channel(&cc.egui_ctx);

        #[cfg(windows)]
        let tray_hidden = Arc::new(AtomicBool::new(false));
        #[cfg(windows)]
        let tray_exit_requested = Arc::new(AtomicBool::new(false));
        #[cfg(windows)]
        let tray = match TrayRuntime::new(
            cc.egui_ctx.clone(), Arc::clone(&tray_hidden), Arc::clone(&tray_exit_requested)
        ) {
            Ok(tray) => Some(tray),
            Err(error) => {
                logging::warn(&format!("system tray initialization failed: {error}"));
                None
            }
        };

        let mut kick_channels = Config::load_kick_channels().unwrap_or_else(|error| {
            logging::warn(&error);
            std::array::from_fn(|_| String::new())
        });
        let mut kick_preferences = Config::load_kick_stream_preferences()
            .unwrap_or_else(|error| {
                logging::warn(&error);
                std::array::from_fn(|_| KickStreamPreferences::default())
            });

        let mut workspace = WorkspaceState::default();
        workspace.twitch_favorites = Config::load_twitch_favorites().unwrap_or_else(|error| {
            logging::warn(&error);
            std::array::from_fn(|_| Vec::new())
        });
        let mut app = Self {
            workspace,
            runtimes: std::array::from_fn(|index| AccountRuntime::new(
                index,
                std::mem::take(&mut kick_channels[index]),
                std::mem::take(&mut kick_preferences[index]),
            )),
            lifecycle_ctx: cc.egui_ctx.clone(),
            native_handoff_tx,
            native_handoff_rx,
            native_verified_tx,
            native_verified_rx,
            native_closed_tx,
            native_closed_rx,
            firefox_stopped_tx,
            firefox_stopped_rx,
            cached_native_tx,
            cached_native_rx,
            kick_token_tx,
            kick_token_rx,
            ui_options: Config::load_ui_options().unwrap_or_else(|error| {
                logging::warn(&format!("controller options load failed: {error}"));
                UiOptions::default()
            }),
            preferences,
            restore_signal,
            last_alert: [None; 4],
            last_native_phase: std::array::from_fn(|_| None),
            disconnection_alerts: [alerts::DisconnectAlertState::default(); 4],
            last_notification_inspection: None,
            hunt_reference: None,
            hunt_reference_error: None,
            hunt_reference_busy: false,
            hunt_reference_tx,
            hunt_reference_rx,
            capture_save_tx,
            capture_save_rx,
            inventory_catalog: None,
            visuals: VisualCache::default(),
            inventory_catalog_error: None,
            inventory_catalog_busy: false,
            inventory_catalog_tx,
            inventory_catalog_rx,
            accounts: Config::load_accounts().unwrap_or_else(|error| {
                logging::warn(&format!("account configuration load failed: {error}"));
                std::array::from_fn(|i| AccountConfig::default_for(
                    GameProfile::from_index(i).expect("valid account slot")
                ))
            }),
            status: "Ready · launch only the profiles you need".to_string(),
            status_error: false,
            events: VecDeque::new(),
            diagnostics: None,
            diagnostics_enabled: false,
            recording: None,
            account_setup_checked_at: None,
            update_status,
            #[cfg(windows)]
            tray,
            #[cfg(windows)]
            tray_hidden,
            #[cfg(windows)]
            tray_exit_requested,
        };
        #[cfg(windows)]
        if app.preferences.start_minimized && app.tray.is_some() {
            app.tray_hidden.store(true, Ordering::Relaxed);
            cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        // Explicitly opt-in. Never auto-launch an enabled account by default.
        if app.preferences.launch_enabled_on_start {
            app.launch_enabled();
        }
        app
    }

    // A session transition is serialized with in-flight encrypted writes.
    // Reset old UI acknowledgements only after the vault boundary is crossed.
    fn invalidate_capture_session(&mut self,index:usize) {
        self.runtimes[index].invalidate_session();
    }

    // Native game recovery signals wake the control-plane pump directly.
    // Display refresh throttling never blocks an expired-login transition.
    fn adopt_native_session(&mut self, index: usize, session: NativeSession) {
        // A successfully adopted native session is authoritative proof that
        // browser authentication is not currently required. Clear any stale
        // fallback bit here centrally, including the path where native auth
        // succeeded but Firefox cleanup failed and was closed manually later.
        self.runtimes[index].session.require_browser_login = false;
        // Adopted sessions have independent settings lifetimes even when the
        // user reauthenticates without explicitly stopping the old session.
        self.invalidate_capture_session(index);
        let ctx = self.lifecycle_ctx.clone();
        session.set_phase_waker(Arc::new(move || request_worker_repaint(&ctx)));
        // Historical forecasts remain dormant for users who have never opened
        // Hunt Atlas; reuse the already-loaded guide if it exists.
        if let Some(reference)=self.hunt_reference.as_ref() {
            session.enable_background_forecasts(
                Arc::clone(reference),self.ui_options.atlas_aoe_enabled[index]);
        }
        session.set_twitch_favorites(self.workspace.twitch_favorites[index].clone());
        session.set_auto_battle_pass(self.preferences.auto_battle_pass);
        self.runtimes[index].game.native = Some(session);
        // Native roster publications bypass the UI redraw cadence entirely.
        // Attach them even if Kick was already running before game login.
        if let Some(kick)=self.runtimes[index].kick.kick_monitor.as_ref() {
            if let Some(game)=self.runtimes[index].game.native.as_ref() {
                game.set_kick_roster_publisher(kick.roster_publisher());
            }
        }
    }

    fn idle_warning_for(&mut self, index: usize, health: &Health) -> bool {
        let tracker = &mut self.runtimes[index].telemetry.idle_progress;
        let eligible = health.telemetry_is_fresh()
            && health.game_ready
            && health.logged_in
            && health.bridge_connected
            && health.activity == "Hunting"
            && !health.player_xp.is_empty();

        if !eligible {
            *tracker = IdleProgressTracker::default();
            return false;
        }

        tracker.observe(health)
    }

    fn set_status(&mut self, message: impl Into<String>, error: bool) {
        self.status = message.into();
        self.status_error = error;
        self.events.push_front(UiEvent {
            at: Instant::now(),
            message: self.status.clone(),
            is_error: error,
        });
        self.events.truncate(80);
        if error {
            logging::warn(&self.status);
        }
        alerts::maybe_notify(&self.status, error, self.preferences, &mut self.last_alert);
    }

    fn inspect_notification_transitions(&mut self) {
        if !self.preferences.notifications_enabled || self.preferences.quiet_notifications {
            self.last_notification_inspection = None;
            return;
        }
        let now = Instant::now();
        if self.last_notification_inspection
            .is_some_and(|previous| now.duration_since(previous) < Duration::from_secs(15)) {
            return;
        }
        self.last_notification_inspection = Some(now);
        for index in 0..self.runtimes.len() {
            let game = &self.runtimes[index].game;
            let phase = if game.stopping { None }
                else { game.native.as_ref().map(|native| native.snapshot().phase) };
            let was_online = self.last_native_phase[index].as_deref() == Some("Online");
            let changed = self.last_native_phase[index].as_deref() != phase.as_deref();
            if changed && phase.as_deref() == Some("NeedsLogin") {
                alerts::maybe_notify_kind(alerts::AlertKind::Auth,
                    self.preferences, &mut self.last_alert);
            }
            // A dropped native session can leave no process handles at all.
            // Keep observing a previously-online account until the user
            // explicitly Stops it or it recovers.
            let still_active = !game.stopping && (game.native.is_some()
                || game.child.is_some() || game.orphaned_pid.is_some()
                || was_online || self.disconnection_alerts[index].pending());
            if self.disconnection_alerts[index].observe(
                was_online, phase.as_deref(), still_active, now) {
                alerts::maybe_notify_kind(alerts::AlertKind::Disconnect,
                    self.preferences, &mut self.last_alert);
            }
            self.last_native_phase[index] = phase;
        }
    }

    fn accounts_have_live_work(&self) -> bool {
        self.runtimes.iter().any(|runtime| {
            let game = &runtime.game;
            let session = &runtime.session;
            game.child.is_some() || game.orphaned_pid.is_some() || game.native.is_some()
                || game.stopping || game.handoff_closing
                || session.cached_native_busy || session.native_handoff_busy
                || runtime.kick.kick_monitor.is_some()
        })
    }

    fn restore_existing_window(&mut self, ctx: &egui::Context) {
        if !self.restore_signal.take() { return; }
        #[cfg(windows)]
        self.tray_hidden.store(false, Ordering::Release);
        // Use viewport commands rather than recreating the native window or
        // restarting any authenticated account workers.
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn handle_window_close(&mut self, ctx: &egui::Context) {
        if !ctx.input(|input| input.viewport().close_requested())
            || self.workspace.exit_approved { return; }
        let explicit_tray_exit = self.tray_exit_requested.swap(false, Ordering::AcqRel);

        if !explicit_tray_exit && self.preferences.close_to_tray && self.tray.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.tray_hidden.store(true, Ordering::Relaxed);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            return;
        }

        if self.preferences.confirm_exit_with_accounts && self.accounts_have_live_work() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.workspace.exit_confirmation = true;
            #[cfg(windows)]
            if explicit_tray_exit && self.hidden_in_tray() {
                restore_from_tray(ctx, &self.tray_hidden);
            }
        }
    }

    fn draw_exit_confirmation(&mut self, ctx: &egui::Context) {
        if !self.workspace.exit_confirmation { return; }
        let mut approve = false;
        let mut cancel = false;
        egui::Window::new(tr("Exit Moth Controller?"))
            .collapsible(false).resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label(tr("Active accounts and automations will be stopped."));
                ui.horizontal(|ui| {
                    if ui.button(tr("Cancel")).clicked() { cancel = true; }
                    if ui.button(tr("Exit and stop accounts")).clicked() { approve = true; }
                });
            });
        if cancel { self.workspace.exit_confirmation = false; }
        if approve {
            self.workspace.exit_confirmation = false;
            self.workspace.exit_approved = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl Drop for ControllerApp {
    fn drop(&mut self) {
        if let Some(recording) = self.recording.as_mut() { recording.stop(); }
        #[cfg(windows)]
        if let Some(tray) = self.tray.as_mut() {
            tray.shutdown();
        }

        for slot in self.runtimes.iter_mut().map(|runtime| &mut runtime.game) {
            if let Some(mut child) = slot.child.take() {
                let account_name = self.accounts[slot.profile.index()].name.clone();
                let monitor = slot.monitor.take();
                logging::info(&format!(
                    "controller exiting; scheduling {} Firefox PID {} for shutdown",
                    account_name, child.id()
                ));
                // A process owned by this controller is closed independently of
                // the egui window teardown. Do not join or perform BiDi waits here.
                // In-flight explicit Stop/handoff workers already own their
                // handles and continue without this receiver.
                match std::thread::Builder::new()
                    .name(format!("moth-exit-{}", slot.profile.name()))
                    .spawn(move || {
                        if let Err(error) = firefox::stop_child(&mut child, monitor.as_ref()) {
                            logging::error(&format!("{} exit shutdown failed: {}", account_name, error));
                        }
                        if let Some(monitor) = monitor { monitor.stop(); }
                    }) {
                    Ok(worker) => track_firefox_shutdown(worker),
                    Err(error) => logging::error(&format!(
                        "could not schedule Firefox exit cleanup: {error}"
                    )),
                }
            } else if let Some(monitor) = slot.monitor.take() {
                monitor.stop();
            }
            // Recovered processes are intentionally not owned by this controller
            // instance. Only an explicit Stop action may close those browsers.
        }
    }
}

impl eframe::App for ControllerApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // eframe 0.36 calls logic even when the native window is hidden.
        // Keep lifecycle/event processing here so tray mode never depends on
        // painting a frame just to drain worker completions.
        self.restore_existing_window(ctx);
        self.handle_window_close(ctx);
        self.refresh_processes();
        self.inspect_notification_transitions();
        self.sync_pokeidle_kick_streamers();
        if self.account_setup_checked_at
            .map(|when| when.elapsed() >= Duration::from_secs(5 * 60))
            .unwrap_or(true)
        {
            self.refresh_account_setup();
        }
        let background = self.controller_in_background(ctx);
        self.sync_monitor_paces(background);
        if background {
            // Hidden/unfocused windows may not execute ui(), so keep a very
            // cheap control-plane heartbeat alive without requesting paints.
            ctx.request_repaint_after(UI_BACKGROUND_REPAINT_INTERVAL);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Explicit developer capture may follow other pages, but ordinary
        // diagnostics never starts it or leaves any background worker.
        let recording_frame_start = self.recording.as_ref()
            .is_some_and(RecordingSession::is_running).then(Instant::now);
        // The clock is not even queried outside active diagnostics. This
        // measures the paint/UI pass; control-plane work now lives in logic().
        let diagnostics_frame_start = (self.diagnostics_enabled
            && self.workspace.panel_tab == PanelTab::Diagnostics
            && self.diagnostics.as_ref().is_none_or(|sampler| !sampler.paused)
            && {
                let hidden = self.tray_hidden.load(Ordering::Relaxed);
                should_sample(true, hidden, ui.ctx().input(|input| input.viewport().focused))
            }).then(Instant::now);
        // Drain replies from requests made on the previous UI frame before
        // resetting the current frame's Pokémon sprite usage.
        self.visuals.poll(ui.ctx());
        self.visuals.begin_frame();

        let diagnostics_preflight = diagnostics_frame_start.map(|start| start.elapsed());
        // Native workers publish state independently of the display timer.
        // Batch normal redraws; tray/background retains its cheaper cadence.
        let background = self.controller_in_background(ui.ctx());
        // Firefox's BiDi monitor may become ready without emitting a channel
        // reply. Give temporary sign-ins a lightweight progress heartbeat even
        // when the tray's ordinary display timer is 30 seconds.
        let auth_in_progress = self.runtimes.iter().map(|runtime| &runtime.game).enumerate().any(|(i,slot)|
            self.accounts[i].enabled && slot.monitor.is_some() &&
            slot.native.is_none() && !slot.browser_only);
        let native_detail = self.runtimes.iter().map(|runtime| &runtime.game).any(|game| game.native.is_some())
            && (matches!(self.workspace.panel_tab, PanelTab::Hunts | PanelTab::Boss | PanelTab::BattlePass | PanelTab::Automation)
                || self.workspace.panel_tab == PanelTab::Overview);
        // Multiple overview cards are costly to rebuild; one batched sample
        // every four seconds is enough while their native workers run normally.
        // Direct user interactions still repaint immediately through egui.
        let multi_account_overview = self.workspace.panel_tab == PanelTab::Overview
            && self.workspace.selected_details.is_none()
            && self.accounts.iter().filter(|account| account.enabled).take(2).count() == 2;
        draw_sidebar(self, ui);

        // Live diagnostics is a session-only explicit action. Leaving the page
        // turns it off rather than silently rearming it when the user returns.
        if self.workspace.panel_tab != PanelTab::Diagnostics {
            self.diagnostics_enabled = false;
        }
        // Ignore background-refresh settings: an unfocused or tray-hidden
        // window must never keep live sampling.
        let tray_hidden = self.tray_hidden.load(Ordering::Relaxed);
        let focused = ui.ctx().input(|input| input.viewport().focused);
        let diagnostics_active = self.diagnostics_enabled && should_sample(
            self.workspace.panel_tab == PanelTab::Diagnostics, tray_hidden, focused
        );
        if !diagnostics_active {
            // This frees the short history and CPU baseline immediately.
            self.diagnostics = None;
        }
        let frame_start = diagnostics_frame_start.filter(|_| diagnostics_active);

        egui::Panel::top("header")
            .frame(egui::Frame::new().fill(BG).inner_margin(Margin::symmetric(20, 13)))
            .show(ui, |ui| {
                // On smaller windows give actions their own row instead of
                // allowing right-aligned buttons to overlap the page title.
                let compact = ui.available_width() < 780.0;
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(tr(match self.workspace.panel_tab {
                            PanelTab::Overview => "Overview",
                            PanelTab::Hunts => "Hunt Atlas",
                            PanelTab::Boss => "Boss Farm",
                            PanelTab::BattlePass => "Battle Pass",
                            PanelTab::Accounts => "Accounts",
                            PanelTab::Automation => "Automation",
                            PanelTab::Diagnostics => "Diagnostics",
                            PanelTab::Options => "Options",
                        }))
                            .font(FontId::proportional(crate::app::typography::DISPLAY))
                            .strong()
                            .color(TEXT),
                    );
                    if !compact {
                        ui.add_space(12.0);
                        ui.label(RichText::new(tr("PokéIdle controller"))
                            .size(crate::app::typography::CONTROL).color(MUTED));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            draw_header_actions(self, ui);
                        });
                    }
                });
                if compact {
                    ui.add_space(5.0);
                    ui.horizontal_wrapped(|ui| draw_header_actions(self, ui));
                }
            });

        egui::Panel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(PANEL)
                    .stroke(Stroke::new(1.0, BORDER))
                    .inner_margin(Margin::symmetric(24, 11)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let dot_color = if self.status_error { BAD } else { GOOD };
                    ui_icons::show(ui,ui_icons::Icon::Dot,12.0,dot_color);
                    ui.add_space(6.0);
                    let localized = localize_status(self.status.clone());
                    ui.add(egui::Label::new(
                        RichText::new(&localized)
                            .size(crate::app::typography::CONTROL)
                            .color(if self.status_error { TEXT } else { MUTED }),
                    ).truncate()).on_hover_text(localized);
                });
            });

        let diagnostics_panel_start = frame_start.map(|_| Instant::now());
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(Margin::symmetric(16, 10)))
            .show(ui, |ui| {
                // Accounts has its own full page with an account selector.
                // All other native workspaces share the same compact strip.
                let active = match self.workspace.panel_tab {
                    PanelTab::Overview => Some(self.workspace.selected_details),
                    PanelTab::Hunts if self.workspace.hunt_subtab == HuntSubtab::Compare => None,
                    PanelTab::Hunts => Some(Some(self.workspace.hunt_account)),
                    PanelTab::Boss => Some(Some(self.workspace.automation_account)),
                    PanelTab::Automation => Some(Some(self.workspace.automation_account)),
                    _ => None,
                };
                if let Some(selected) = active {
                    let mut next=selected;
                    ui.horizontal(|ui|{
                        next = draw_account_switcher(
                            self, ui, selected, self.workspace.panel_tab == PanelTab::Overview
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                            draw_seasonal_day_badge(self,ui,selected);
                        });
                    });
                    if next != selected {
                        if let Some(index) = next {
                            self.select_workspace_account(index);
                            if self.workspace.panel_tab == PanelTab::Overview {
                                self.workspace.selected_details = Some(index);
                            }
                        } else if self.workspace.panel_tab == PanelTab::Overview {
                            self.workspace.selected_details = None;
                        }
                    }
                    ui.add_space(6.0);
                }
                match self.workspace.panel_tab {
                    PanelTab::Overview => draw_instance_section(self, ui),
                    PanelTab::Hunts => hunt_panel::draw_hunt_atlas_panel(self, ui),
                    PanelTab::Boss => draw_boss_panel(self, ui),
                    PanelTab::BattlePass => battle_pass_panel::draw_battle_pass_panel(self, ui),
                    PanelTab::Accounts => draw_accounts_panel(self, ui),
                    PanelTab::Automation => draw_automation_panel(self, ui),
                    PanelTab::Diagnostics => draw_diagnostics_panel(self, ui, diagnostics_active),
                    PanelTab::Options => draw_options_panel(self, ui),
                }
            });
        self.draw_exit_confirmation(ui.ctx());
        let diagnostics_panel_elapsed = diagnostics_panel_start.map(|start| start.elapsed());

        // Keep exactly the Pokémon art used by Overview this frame (at most
        // two sprites per account). Hunt Atlas and other tabs keep none.
        self.visuals.end_frame();

        // Only keep Explorer results for the account actually being viewed.
        // Rankings can be rebuilt on demand; holding all four accounts'
        // destination copies throughout Overview/Automation wastes RAM.
        let active_explorer=if self.workspace.panel_tab==PanelTab::Hunts &&
            self.workspace.hunt_subtab==HuntSubtab::Explorer {
            Some(self.workspace.hunt_account)
        } else {None};
        for (index,results) in self.runtimes.iter_mut().map(|runtime| &mut runtime.hunt.atlas_results).enumerate() {
            if active_explorer!=Some(index) {results.release();}
        }
        let active_rankings=if self.workspace.panel_tab==PanelTab::Hunts &&
            self.workspace.hunt_subtab==HuntSubtab::Recommendations {
            Some(self.workspace.hunt_account)
        } else {None};
        for (index,results) in self.runtimes.iter_mut().map(|runtime| &mut runtime.hunt.hunt_rankings).enumerate() {
            if active_rankings!=Some(index) {results.release();}
        }

        // If the user leaves Accounts while editing the name, persist it
        // without needing to close a dialog that no longer exists.
        if self.workspace.panel_tab != PanelTab::Accounts {
            self.save_dirty_account_names();
        }
        if let (Some(start), Some(sampler)) = (frame_start, self.diagnostics.as_mut()) {
            sampler.record_frame(start.elapsed(), diagnostics_preflight, diagnostics_panel_elapsed);
        }
        if let (Some(start), Some(recording)) = (recording_frame_start, self.recording.as_mut()) {
            let page = match self.workspace.panel_tab {
                PanelTab::Overview => "Overview",
                PanelTab::Hunts => "Hunt Atlas",
                PanelTab::Boss => "Boss Farm",
                            PanelTab::BattlePass => "Battle Pass",
                PanelTab::Accounts => "Accounts",
                PanelTab::Automation => "Automation",
                PanelTab::Diagnostics => "Diagnostics",
                PanelTab::Options => "Options",
            };
            recording.note_ui_pass(page, start.elapsed());
            recording.note_repaint_causes(
                ui.ctx().repaint_causes().into_iter().map(|cause| {
                    format!("{}:{} {}", cause.file, cause.line, cause.reason)
                })
            );
        }
        // Decide *after* UI controls have been processed: clicking Pause must
        // not arm a new diagnostics-specific repaint timer.
        let diagnostics_running = diagnostics_active &&
            self.diagnostics.as_ref().is_some_and(|sampler| !sampler.paused);
        ui.ctx().request_repaint_after(if diagnostics_running {
            SAMPLE_INTERVAL
        } else {
            ui_repaint_interval(background, auth_in_progress, native_detail,
                multi_account_overview)
        });
    }
}

fn apply_visual_preferences(ctx: &egui::Context, preferences: AppPreferences) {
    configure_style(ctx);
    ctx.set_zoom_factor(preferences.ui_scale_percent as f32 / 100.0);
    ctx.global_style_mut(|style| {
        if preferences.compact_spacing {
            style.spacing.item_spacing = egui::vec2(5.0, 3.0);
            style.spacing.button_padding = egui::vec2(9.0, 5.0);
            style.spacing.interact_size.y = 26.0;
        }
        if preferences.reduce_motion { style.animation_time = 0.0; }
    });
}

fn configure_style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    // Keep reactive-mode semantics explicit. If this is ever enabled,
    // changing widget geometry/ids can create a self-sustaining repaint loop.
    ctx.options_mut(|options| options.repaint_on_widget_change = false);
    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(12.0, 7.0);
        style.spacing.interact_size.y = 30.0;

        style.text_styles = typography::text_styles();

        style.visuals.window_fill = PANEL;
        style.visuals.panel_fill = BG;
        style.visuals.faint_bg_color = PANEL_ALT;
        style.visuals.extreme_bg_color = BG;
        style.visuals.override_text_color = Some(TEXT);
        style.visuals.widgets.noninteractive.bg_fill = PANEL;
        style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        style.visuals.widgets.inactive.bg_fill = PANEL_ALT;
        style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(28, 33, 43);
        style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
        style.visuals.widgets.active.bg_fill = Color32::from_rgb(31, 36, 46);
        style.visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEXT);
        style.visuals.widgets.hovered.bg_stroke =
            Stroke::new(1.0, ACCENT.linear_multiply(0.40));
        style.visuals.widgets.active.bg_stroke =
            Stroke::new(1.0, ACCENT.linear_multiply(0.65));
        style.visuals.selection.bg_fill = ACCENT.linear_multiply(0.30);
        style.visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    });
}

pub fn run(instance: SingleInstance) -> Result<(), String> {
    let restore_signal = instance.signal();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Moth · PokéIdle")
            .with_app_id("moth-controller")
            .with_icon(egui::IconData {
                rgba: icon::rgba(icon::DEFAULT_ICON_SIZE),
                width: icon::DEFAULT_ICON_SIZE,
                height: icon::DEFAULT_ICON_SIZE,
            })
            .with_inner_size([1120.0, 720.0])
            .with_min_inner_size([800.0, 560.0]),
        ..Default::default()
    };

    let result = eframe::run_native(
        "Moth · PokéIdle",
        options,
        Box::new(move |cc| {
            restore_signal.attach_context(&cc.egui_ctx);
            Ok(Box::new(ControllerApp::new(cc, Arc::clone(&restore_signal))))
        }),
    );
    // Window is gone, but the controller process stays alive long enough to
    // finish each already-running browser close (including Stop mid-handoff).
    finish_firefox_shutdown_after_window();
    crate::native_background::finish_game_workers_after_window();
    // Do not permit a second controller until cleanup has really finished.
    drop(instance);
    result.map_err(|error| format!("could not start controller UI: {error}"))
}

fn format_pct(value: f32) -> String {
    if value.fract().abs() < 0.01 {
        format!("{:.0}", value)
    } else {
        format!("{:.1}", value)
    }
}

fn format_number(value: u64) -> String {
    let mut value = value.to_string();
    let mut i = value.len() as isize - 3;
    while i > 0 {
        value.insert(i as usize, ',');
        i -= 3;
    }
    value
}
