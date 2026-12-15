//! Eternal Tower planning, explicit player commands and run reconciliation.
//! Constants mirror the in-game rules in upstream shared/torre.mjs.
//! Paid entry is dispatched once; a reconnect never replays it.
use super::{BossAttemptValue, RmtItemPrice};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use crate::{native_hunts::HuntView, native_hunt_navigation::HuntNavigator};
use std::{collections::BTreeMap, time::{Duration, Instant}};

pub const TOKEN_ID: u64 = 70000;
pub const TARGETS: [u8; 7] = [10, 20, 30, 40, 50, 60, 100];
pub const REWARD_IDS: [u64; 6] = [40530, 59194, 70014, 70015, 70090, 70095];
pub const REWARD_NAMES: [&str; 6] = [
    "AoE TM Disk Piece", "TM Disk Piece", "Mega Stone Fragment",
    "Mega Shiny Stone Fragment", "Mystic Ticket", "Safari Ticket",
];
// Shared TM/mega, shiny mega/safari, and mystic probabilities (fractions).
const CHANCES: [[f64; 3]; 10] = [
    [0.01,0.005,0.000005], [0.02,0.0075,0.00001],
    [0.025,0.01,0.000015], [0.03,0.0125,0.00002],
    [0.035,0.0175,0.000025], [0.045,0.0225,0.00003],
    [0.055,0.0275,0.00004], [0.065,0.0325,0.00005],
    [0.075,0.0425,0.0001], [0.105,0.0775,0.0005],
];
pub const ROTATIONS: [&str; 6] = [
    "Kanto / Johto", "Hoenn", "Sinnoh", "Unova", "Kalos / Alola", "Galar / Paldea",
];

pub fn cost(target: u8) -> Option<u64> {
    TARGETS.contains(&target).then_some(u64::from(target / 10))
}

pub fn floor_level(floor: u8) -> Option<u32> {
    if !(1..=100).contains(&floor) { return None; }
    if floor == 100 { return Some(20_000); }
    if floor == 1 { return Some(20); }
    let mut level = 40;
    for n in 3..=floor {
        let step = match n { 0..=10 => 40, 11..=30 => 80,
            31..=60 => 160, 61..=90 => 220, _ => 500 };
        level += if n % 10 == 0 { 2 * step } else { step };
    }
    Some(level)
}

pub fn floor_chances(floor: u8) -> Option<[f64; 6]> {
    if floor == 0 || floor > 100 || floor % 10 != 0 { return None; }
    let [standard, shiny, mystic] = CHANCES[usize::from(floor / 10 - 1)];
    Some([standard, standard, standard, shiny, mystic, shiny])
}

/// One roll per guardian floor, conditional on clearing that floor.
/// Client probabilities do not establish server-side roll multiplicity.
/// A caller can cap the reached floor; the entry cost never changes.
pub fn quantities(target: u8, cleared_floor: u8) -> Option<[f64; 6]> {
    cost(target)?;
    let mut out = [0.0; 6];
    for floor in (10..=target.min(cleared_floor)).step_by(10) {
        for (sum, chance) in out.iter_mut().zip(floor_chances(floor)?) { *sum += chance; }
    }
    Some(out)
}

pub fn value(target: u8, cleared_floor: u8, prices: &BTreeMap<u64, RmtItemPrice>) -> Option<BossAttemptValue> {
    let quantities = quantities(target, cleared_floor)?;
    let mut out = BossAttemptValue::default();
    for (id, quantity) in REWARD_IDS.into_iter().zip(quantities) {
        if quantity <= 0.0 { continue; }
        out.total_drops += 1;
        if let Some(price) = prices.get(&id).and_then(|p| p.avg_gems)
            .filter(|p| p.is_finite() && *p > 0.0) {
            out.expected_gems += quantity * price;
            out.priced_drops += 1;
        } else { out.unpriced_drops += 1; }
    }
    Some(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage { ToCenter, AwaitEntry, Running, Return }
#[derive(Clone, Debug)]
struct Trip {
    stage: Stage, target: u8, original: Option<String>, since: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TowerChoice {
    pub floor: u8,
    pub deadline: u64,
    pub guardian: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TowerRun {
    pub target: u8,
    pub cleared_floor: u8,
    pub day: Option<String>,
    pub reason: String,
    pub finished_at: u64,
    pub partial: bool,
    pub drops: BTreeMap<u64,u64>,
    pub duration_ms: Option<u64>,
    pub xp: Option<u64>,
    pub captures: Option<u64>,
    pub kills: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct TowerView {
    pub enabled: Option<bool>,
    pub used_today: Option<bool>,
    pub active: Option<bool>,
    pub rotation: Option<u8>,
    pub next_rotation: Option<u8>,
    pub next_reset_ms: Option<u64>,
    pub floor: Option<u8>,
    pub target: Option<u8>,
    pub best_floor: Option<u8>,
    pub weekly_rank: Option<u64>,
    pub milestones: Vec<u8>,
    pub choice: Option<TowerChoice>,
    pub aoe: Vec<u64>,
    pub current_run: Option<TowerRun>,
    pub status: String,
    pub warning: Option<String>,
    trip: Option<Trip>,
    completed: Option<TowerRun>,
    last_choice: Option<(u8,u64)>,
    leave_sent: bool,
    requested_at: Option<Instant>,
    received_at: Option<Instant>,
}
fn floor(v: &Value, field: &str) -> Option<u8> {
    v.get(field)?.as_u64().filter(|n| (1..=100).contains(n)).map(|n| n as u8)
}
fn rotation(v: &Value, field: &str) -> Option<u8> {
    v.get(field)?.as_u64().filter(|n| (1..=6).contains(n)).map(|n| n as u8)
}

impl TowerView {
    pub fn next_info(&mut self, now: Instant, allow: bool) -> Option<Value> {
        if !allow || (self.enabled != Some(true) && self.trip.is_none()) { return None; }
        let interval = if self.trip.as_ref().is_some_and(|t| t.stage == Stage::AwaitEntry) { 5 }
            else if self.active == Some(true) { 15 } else { 60 };
        if self.received_at.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(interval))
            || self.requested_at.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(5)) {
            return None;
        }
        self.requested_at = Some(now);
        Some(json!({"t":"torre.info"}))
    }

    pub fn on_disconnect(&mut self) {
        let trip = self.trip.take().filter(|t| t.stage != Stage::ToCenter);
        let mut run = self.current_run.take();
        if let Some(run) = run.as_mut() { run.partial = true; }
        *self = Self::default();
        self.trip = trip;
        self.current_run = run;
        if self.trip.is_some() { self.status = "Checking Tower state after reconnect".into(); }
    }

    pub fn take_completed(&mut self) -> Option<TowerRun> { self.completed.take() }
    pub fn busy(&self) -> bool { self.active == Some(true) || self.trip.is_some() }
    pub fn choice_available(&self) -> bool {
        self.active == Some(true) && self.choice.as_ref().is_some_and(|c|
            self.last_choice != Some((c.floor,c.deadline)))
    }
    pub fn leave_available(&self) -> bool { self.active == Some(true) && !self.leave_sent }
    pub fn allows_navigation(&self) -> bool {
        !self.busy() || (self.active != Some(true)
            && self.trip.as_ref().is_some_and(|t| t.stage == Stage::ToCenter))
    }
    fn fresh_info(&self, now: Instant, server_ms: u64) -> bool {
        self.received_at.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(90))
            && self.next_reset_ms.is_some_and(|reset| reset > server_ms)
    }
    pub fn can_enter(&self, target: u8, hunt: &HuntView, server_ms: u64, now: Instant) -> bool {
        self.enabled == Some(true) && self.active == Some(false) && self.used_today == Some(false)
            && self.fresh_info(now, server_ms)
            && cost(target).is_some_and(|c| hunt.items.get(&TOKEN_ID).copied().unwrap_or(0) >= c)
            && hunt.roster_ready && hunt.pokemon_roster.iter().any(|p| p.slot.is_some() && p.hp.is_some_and(|hp| hp > 0))
    }
    pub fn start(&mut self, target: u8, hunt: &HuntView, navigator: &mut HuntNavigator,
        server_ms: u64, now: Instant) -> Result<(),String> {
        if self.busy() || !self.can_enter(target,hunt,server_ms,now) {
            return Err("Tower entry requires fresh availability, tokens and a living party".into());
        }
        let original = if hunt.in_center { None } else {
            let slug = hunt.hunt_slug.as_ref().filter(|slug| hunt.catalog_ready
                && hunt.hunts.iter().any(|h| &h.slug == *slug))
                .ok_or("Start Tower from a confirmed regular hunt or Pokémon Center")?;
            Some(slug.clone())
        };
        navigator.cancel();
        if !hunt.in_center { navigator.center(now); }
        self.trip = Some(Trip { stage:Stage::ToCenter,target,original,since:now });
        self.warning = None;
        self.status = "Preparing Tower entry at Pokémon Center".into();
        Ok(())
    }

    pub fn next_action(&mut self, hunt: &HuntView, navigator: &mut HuntNavigator,
        server_ms: u64, now: Instant) -> Option<Value> {
        let stage = self.trip.as_ref()?.stage;
        let target = self.trip.as_ref()?.target;
        match stage {
            Stage::ToCenter => {
                if self.active == Some(true) || navigator.give_up_failed() {
                    self.trip = None;
                    navigator.cancel();
                    self.warning = Some("Tower entry cancelled before spending tokens".into());
                    return None;
                }
                if !hunt.in_center { return None; }
                if !self.can_enter(target,hunt,server_ms,now) {
                    // Refresh expired information, but never send a paid command
                    // while the server's availability or inventory is unknown.
                    self.warning = Some("Tower availability changed before entry; no tokens spent by this request".into());
                    self.trip.as_mut()?.stage = Stage::Return;
                    return None;
                }
                navigator.cancel();
                let trip = self.trip.as_mut()?;
                trip.stage = Stage::AwaitEntry;
                trip.since = now;
                self.status = "Tower entry sent; waiting for server confirmation".into();
                self.requested_at = None;
                self.received_at = None;
                Some(json!({"t":"torre.entrar","alvo":target}))
            }
            Stage::AwaitEntry => {
                if self.active == Some(true) {
                    self.trip.as_mut()?.stage = Stage::Running;
                    self.status = "Tower in progress".into();
                } else if self.active == Some(false) && self.received_at.is_some_and(|at|
                    at >= self.trip.as_ref().unwrap().since) {
                    let since = self.trip.as_ref()?.since;
                    if self.used_today == Some(true) || (self.used_today == Some(false)
                        && now.saturating_duration_since(since) >= Duration::from_secs(20)
                        && self.received_at.is_some_and(|at| at.saturating_duration_since(since) >= Duration::from_secs(20))) {
                        self.trip.as_mut()?.stage = Stage::Return;
                        self.status = "Tower entry reconciled; no automatic retry".into();
                    }
                }
                None
            }
            Stage::Running => {
                if self.active == Some(false) {
                    self.trip.as_mut()?.stage = Stage::Return;
                    self.status = "Tower ended; restoring original hunt when safe".into();
                }
                None
            }
            Stage::Return => {
                if self.active != Some(false) { return None; }
                // Require Center before restoring a saved ordinary hunt. Do not
                // force a travel command against an unrelated live encounter.
                let original = self.trip.as_ref()?.original.clone();
                if let Some(slug) = original {
                    if hunt.hunt_slug.as_deref() == Some(slug.as_str()) && !hunt.in_center {
                        self.trip = None;
                        self.status = "Original hunt restored".into();
                    } else if hunt.in_center && hunt.catalog_ready
                        && hunt.hunts.iter().any(|h| h.slug == slug && hunt.is_hunt_unlocked(h)) {
                        navigator.select(slug,now);
                        self.trip = None;
                        self.status = "Original hunt return queued".into();
                    } else if hunt.in_center && hunt.catalog_ready {
                        self.trip = None;
                        self.warning = Some("Original hunt is no longer available; staying at Center".into());
                    }
                } else {
                    self.trip = None;
                    self.status = "Tower finished".into();
                }
                None
            }
        }
    }

    pub fn choose(&mut self, floor:u8, deadline:u64, option:&str, pokemon_id:Option<u64>,
        hunt:&HuntView, server_ms:u64) -> Result<Value,String> {
        let choice = self.choice.as_ref().filter(|c| c.floor == floor && c.deadline == deadline)
            .ok_or("Tower choice is no longer current")?;
        if !self.choice_available() || server_ms >= deadline {
            return Err("Tower choice expired or was already submitted".into());
        }
        if !(if choice.guardian { ["cura","reviver","aoe"].contains(&option) }
            else { ["dano","defesa"].contains(&option) }) {
            return Err("Invalid option for this Tower floor".into());
        }
        let targeted = matches!(option,"reviver"|"aoe");
        if targeted != pokemon_id.is_some() { return Err("Invalid Tower Pokémon target".into()); }
        if let Some(id) = pokemon_id {
            if !hunt.roster_ready || !hunt.pokemon_roster.iter().any(|p| p.id == id && p.slot.is_some()
                && if option == "reviver" { p.hp == Some(0) }
                else { p.hp.is_some_and(|hp| hp > 0) && !self.aoe.contains(&id) }) {
                return Err("Tower Pokémon is no longer eligible".into());
            }
        }
        self.last_choice = Some((floor,deadline));
        let mut payload = json!({"t":"torre.escolher","opcao":option});
        if let Some(id) = pokemon_id { payload["pokemonId"] = json!(id); }
        Ok(payload)
    }

    pub fn leave(&mut self, floor:u8, target:u8) -> Result<Value,String> {
        if !self.leave_available() || self.floor != Some(floor) || self.target != Some(target) {
            return Err("Tower exit confirmation no longer matches the active run".into());
        }
        self.leave_sent = true;
        self.status = "Tower exit sent; waiting for confirmation".into();
        Ok(json!({"t":"torre.sair"}))
    }

    pub fn ingest(&mut self, frame: &Value) {
        if frame.get("t").and_then(Value::as_str) == Some("welcome") {
            self.on_disconnect();
            self.enabled = frame.get("torre").and_then(|t| t.get("ligada")).and_then(Value::as_bool);
        }
        if frame.get("t").and_then(Value::as_str) == Some("torre") {
            if let Some(info) = frame.get("info").filter(|v| v.is_object()) {
                self.enabled = info.get("ligada").and_then(Value::as_bool);
                self.used_today = info.get("usadaHoje").and_then(Value::as_bool);
                self.active = info.get("ativa").and_then(Value::as_bool);
                self.rotation = rotation(info, "rotacao");
                self.next_rotation = rotation(info, "rotacaoAmanha");
                self.next_reset_ms = info.get("proximaVirada").and_then(Value::as_u64);
                self.floor = info.get("hoje").and_then(|v| floor(v, "andar"));
                self.target = info.get("hoje").and_then(|v| floor(v, "alvo"));
                self.best_floor = info.get("recordeSemana").and_then(|v| floor(v,"andar"));
                self.weekly_rank = info.get("recordeSemana").and_then(|v| v.get("posicao")).and_then(Value::as_u64);
                self.milestones = info.get("marcos").and_then(Value::as_array).into_iter().flatten()
                    .filter_map(Value::as_u64).filter(|v| [20,60,100].contains(v)).map(|v| v as u8).collect();
                self.received_at = Some(Instant::now());
            }
        }
        if let Some(state) = frame.get("estado").and_then(|s| s.get("torre")) {
            if state.is_null() { self.active = Some(false); self.choice = None; }
            else if state.is_object() {
                self.active = Some(true);
                self.floor = floor(state, "andar").or(self.floor);
                self.target = floor(state, "alvo").or(self.target);
                if let Some(raw) = state.get("aoe").and_then(Value::as_array) {
                    self.aoe = raw.iter().filter_map(Value::as_u64).collect();
                }
                self.choice = state.get("escolha").and_then(|c| parse_choice(c,self.floor));
            }
        }
        if let Some(events) = frame.get("ev").and_then(Value::as_array) {
            for event in events {
                match event.get("k").and_then(Value::as_str) {
                    Some("torreEntrou") => {
                        self.active = Some(true);
                        self.used_today = Some(true);
                        self.floor = floor(event,"andar");
                        self.target = floor(event,"alvo");
                        self.leave_sent = false;
                        self.last_choice = None;
                        let day = event.get("dia").and_then(Value::as_str).map(str::to_owned);
                        let resumed = event.get("retomada").and_then(Value::as_bool) == Some(true);
                        if !resumed || self.current_run.as_ref().is_none_or(|r| r.day != day || r.target != self.target.unwrap_or(0)) {
                            self.current_run = Some(TowerRun { target:self.target.unwrap_or(0),day,partial:resumed,..Default::default() });
                        }
                    }
                    Some("torreLimpo") => {
                        if let Some(run) = self.current_run.as_mut() {
                            run.cleared_floor = run.cleared_floor.max(floor(event,"andar").unwrap_or(0));
                        }
                        self.choice = event.get("escolha").and_then(|c| parse_choice(c,floor(event,"andar")));
                    }
                    Some("torreEscolha") => { self.choice = None; }
                    Some("torreAndar") => {
                        self.floor = floor(event,"andar").or(self.floor);
                        self.choice = None;
                    }
                    Some("torreChefe") => {
                        if self.current_run.is_none() {
                            self.current_run = Some(TowerRun { target:self.target.unwrap_or(0),partial:true,..Default::default() });
                        }
                        if let Some(run) = self.current_run.as_mut() {
                            for drop in event.get("drops").and_then(Value::as_array).into_iter().flatten() {
                                if let (Some(id),Some(qty)) = (drop.get("itemId").and_then(Value::as_u64),
                                    drop.get("qtd").and_then(Value::as_u64)) {
                                    if id > 0 && qty > 0 {
                                        let count = run.drops.entry(id).or_default();
                                        *count = count.saturating_add(qty);
                                    }
                                } else { run.partial = true; }
                            }
                        }
                    }
                    Some("torreFim") => {
                        self.active = Some(false);
                        self.used_today = Some(true);
                        self.received_at = None;
                        self.choice = None;
                        self.leave_sent = false;
                        if let Some(mut run) = self.current_run.take() {
                            run.reason = event.get("motivo").and_then(Value::as_str).unwrap_or("unknown").into();
                            run.target = floor(event,"alvo").unwrap_or(run.target);
                            if let Some(max) = floor(event,"andarMax") {
                                let cleared = if matches!(run.reason.as_str(),"alvo"|"topo") { max } else { max.saturating_sub(1) };
                                run.cleared_floor = run.cleared_floor.max(cleared);
                            }
                            run.duration_ms = event.get("tempoMs").and_then(Value::as_u64);
                            if let Some(summary) = event.get("resumo") {
                                run.xp = summary.get("xp").and_then(Value::as_u64);
                                run.captures = summary.get("capturas").and_then(Value::as_u64);
                                run.kills = summary.get("abates").and_then(Value::as_u64);
                            }
                            self.completed = Some(run);
                        }
                    }
                    Some("torreMarco" | "torrePremio") => { self.received_at = None; }
                    _ => {}
                }
            }
        }
        if self.active == Some(true) && self.current_run.is_none() {
            self.current_run = Some(TowerRun { target:self.target.unwrap_or(0),partial:true,..Default::default() });
        }
    }
}

fn parse_choice(raw:&Value, floor:Option<u8>) -> Option<TowerChoice> {
    let guardian = match raw.get("tipo")?.as_str()? { "chefe" => true, "comum" => false, _ => return None };
    Some(TowerChoice { floor:floor?, deadline:raw.get("ate")?.as_u64().filter(|v| *v > 0)?, guardian })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn entry_is_dispatched_once_and_not_replayed_after_reconnect() {
        let mut view = TowerView::default();
        view.ingest(&json!({"t":"welcome","torre":{"ligada":true}}));
        view.ingest(&json!({"t":"torre","info":{"ligada":true,"ativa":false,"usadaHoje":false,"rotacao":1,"proximaVirada":200000}}}));
        let mut hunt = HuntView { in_center:true, roster_ready:true,
            items:std::sync::Arc::new([(TOKEN_ID,10)].into()), ..Default::default() };
        hunt.pokemon_roster = std::sync::Arc::new(vec![crate::native_hunts::PokemonInfo { id:1,slot:Some(0),hp:Some(100),..Default::default() }]);
        let now = Instant::now();
        let mut nav = HuntNavigator::default();
        assert!(view.start(20,&hunt,&mut nav,100000,now).is_ok());
        assert_eq!(view.next_action(&hunt,&mut nav,100000,now),Some(json!({"t":"torre.entrar","alvo":20})));
        assert!(view.next_action(&hunt,&mut nav,100000,now).is_none());
        view.on_disconnect();
        view.ingest(&json!({"t":"welcome","torre":{"ligada":true}}));
        assert!(view.next_action(&hunt,&mut nav,100000,now).is_none());
        assert!(view.busy());
    }

    #[test]
    fn tower_choices_are_bound_to_floor_deadline_and_target() {
        let mut view = TowerView::default();
        view.ingest(&json!({"estado":{"torre":{"andar":10,"alvo":20,"escolha":{"tipo":"chefe","ate":200000}}}}));
        let hunt = HuntView::default();
        assert!(view.choose(10,200000,"dano",None,&hunt,100000).is_err());
        assert!(view.choose(9,200000,"cura",None,&hunt,100000).is_err());
        assert_eq!(view.choose(10,200000,"cura",None,&hunt,100000).unwrap(),json!({"t":"torre.escolher","opcao":"cura"}));
        assert!(view.choose(10,200000,"cura",None,&hunt,100000).is_err());
    }

    #[test]
    fn completed_run_keeps_confirmed_loot_and_partial_clear() {
        let mut view = TowerView::default();
        view.ingest(&json!({"ev":[{"k":"torreEntrou","andar":1,"alvo":20,"dia":"2026-12-15"},{"k":"torreChefe","drops":[{"itemId":40530,"qtd":1}]},{"k":"torreLimpo","andar":10},{"k":"torreFim","motivo":"derrota","andarMax":15,"alvo":20}]}));
        let run = view.take_completed().unwrap();
        assert_eq!(run.cleared_floor,14);
        assert_eq!(run.drops.get(&40530),Some(&1));
        assert!(!run.partial);
        assert!(view.take_completed().is_none());
    }

    #[test]
    fn costs_and_levels_match_upstream() {
        assert_eq!(cost(100), Some(10));
        assert_eq!(cost(70), None);
        assert_eq!(floor_level(10), Some(400));
        assert_eq!(floor_level(100), Some(20_000));
        assert_eq!(floor_level(0), None);
    }
    #[test]
    fn cumulative_rewards_cap_at_paid_target_and_cleared_floor() {
        let total = quantities(100,100).unwrap();
        for (actual, expected) in total.into_iter().zip([0.465,0.465,0.465,0.255,0.000795,0.255]) {
            assert!((actual-expected).abs() < 1e-12, "{actual} != {expected}");
        }
        assert_eq!(quantities(10,100), quantities(100,10));
        assert_eq!(quantities(100,9), Some([0.0;6]));
        assert_eq!(quantities(70,70), None);
    }
    #[test]
    fn incomplete_prices_are_not_treated_as_zero_value() {
        let prices = [(40530,RmtItemPrice { avg_gems:Some(100.0), gem_units:10 })].into();
        let result = value(20,20,&prices).unwrap();
        assert!((result.expected_gems-3.0).abs() < 1e-9);
        assert_eq!(result.priced_drops,1);
        assert_eq!(result.unpriced_drops,5);
    }
    #[test]
    fn tower_info_and_events_are_independent_of_legendary_bosses() {
        let mut view = TowerView::default();
        assert!(view.next_info(Instant::now(),true).is_none());
        view.ingest(&json!({"t":"welcome","torre":{"ligada":true}}));
        assert_eq!(view.next_info(Instant::now(),true),Some(json!({"t":"torre.info"})));
        view.ingest(&json!({"t":"torre","info":{"ligada":true,"rotacao":2,"ativa":false,"usadaHoje":false}}));
        assert_eq!(view.rotation,Some(2));
        assert_eq!(view.used_today,Some(false));
        view.ingest(&json!({"ev":[{"k":"torreEntrou","andar":1,"alvo":20}]}));
        assert_eq!(view.active,Some(true));
        view.ingest(&json!({"estado":{"boss":{"arena":null}}}));
        assert_eq!(view.active,Some(true));
        view.ingest(&json!({"ev":[{"k":"torreFim","andarMax":20}]}));
        assert_eq!(view.active,Some(false));
        assert_eq!(view.used_today,Some(true));
    }
}
