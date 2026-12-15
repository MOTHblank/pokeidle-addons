//! Eternal Tower planning and read-only server status.
//! Constants mirror the in-game rules in upstream shared/torre.mjs.
//! No entry or choice command is sent by the planner.
use super::{BossAttemptValue, RmtItemPrice};
use serde_json::{json, Value};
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
        if !allow || self.enabled != Some(true) { return None; }
        let interval = if self.active == Some(true) { 15 } else { 60 };
        if self.received_at.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(interval))
            || self.requested_at.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(5)) {
            return None;
        }
        self.requested_at = Some(now);
        Some(json!({"t":"torre.info"}))
    }

    pub fn ingest(&mut self, frame: &Value) {
        if frame.get("t").and_then(Value::as_str) == Some("welcome") {
            *self = Self::default();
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
            if state.is_null() { self.active = Some(false); }
            else if state.is_object() {
                self.active = Some(true);
                self.floor = floor(state, "andar").or(self.floor);
                self.target = floor(state, "alvo").or(self.target);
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
                    }
                    Some("torreAndar") => { self.floor = floor(event,"andar").or(self.floor); }
                    Some("torreFim") => {
                        self.active = Some(false);
                        self.used_today = Some(true);
                        self.received_at = None;
                    }
                    Some("torreMarco" | "torrePremio") => { self.received_at = None; }
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
