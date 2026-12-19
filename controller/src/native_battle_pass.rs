//! Daily battle-pass state and safe claim scheduling.
//! Protocol reference: pokeidle-upstream/shared/passe-batalha.mjs and app.js
//! (estado.passe, loja, passe.resgatar and passe.resgate).
use serde_json::{Value, json};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DAY_MS: u64 = 86_400_000;
const BRASILIA_OFFSET: u64 = 10_800_000;
const MIN_LEVEL: u64 = 10;
const RETRY_AFTER: Duration = Duration::from_secs(60);

fn pass_day(ms: u64) -> u64 {
    ms.saturating_sub(BRASILIA_OFFSET) / DAY_MS
}
fn wall_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reward {
    Coins(u32),
    Item(&'static str, u32),
    Boost(&'static str, u32),
    Vip(u32),
}
use Reward::{Boost, Coins, Item, Vip};
const ULTRA: &str = "Ultra Ball";
const BEAST: &str = "Beast Ball";
const REVIVE: &str = "Revive";
const MAX_REVIVE: &str = "Max Revive";
const GOLDEN: &str = "Golden Potion";
const ROPE: &str = "Escape Rope";
const TOKEN: &str = "Boss Token";

/// Current upstream 30-day track. Hours for Boost, days for Vip.
/// Keep both tracks: premium owners also receive the free reward.
const TRACK: [(&[Reward], &[Reward]); 30] = [
    (&[Coins(250_000)], &[Vip(3), Coins(500_000)]),
    (&[Item(ULTRA, 30)], &[Item(ULTRA, 60), Item(BEAST, 10)]),
    (&[Boost("xp", 1)], &[Boost("xp", 3)]),
    (&[Item(REVIVE, 50)], &[Item(REVIVE, 100), Item(MAX_REVIVE, 10)]),
    (&[Coins(500_000)], &[Coins(1_000_000), Boost("loot", 1)]),
    (&[Item(BEAST, 10)], &[Item(BEAST, 25)]),
    (&[Coins(1_000_000), Boost("loot", 1)], &[Coins(3_000_000), Boost("xp", 6), Boost("pokexp", 6), Boost("loot", 6)]),
    (&[Item(ULTRA, 50)], &[Item(ULTRA, 100), Boost("captura", 1)]),
    (&[Boost("pokexp", 1)], &[Boost("pokexp", 3)]),
    (&[Coins(750_000)], &[Vip(3), Coins(1_500_000)]),
    (&[Item(MAX_REVIVE, 10)], &[Item(MAX_REVIVE, 30)]),
    (&[Item(BEAST, 15)], &[Item(BEAST, 40)]),
    (&[Boost("captura", 1)], &[Boost("captura", 3), Boost("shiny", 3)]),
    (&[Coins(1_500_000), Boost("xp", 2)], &[Coins(4_000_000), Boost("loot", 6)]),
    (&[Item(GOLDEN, 10)], &[Item(GOLDEN, 20), Boost("xp", 3)]),
    (&[Coins(1_000_000)], &[Coins(2_000_000)]),
    (&[Item(BEAST, 25)], &[Item(BEAST, 50)]),
    (&[Boost("shiny", 1)], &[Boost("shiny", 3)]),
    (&[Item(ULTRA, 100)], &[Item(ULTRA, 200), Boost("loot", 2)]),
    (&[Coins(1_250_000)], &[Vip(3), Coins(2_500_000)]),
    (&[Coins(2_000_000), Boost("captura", 2)], &[Coins(5_000_000), Boost("captura", 6), Boost("loot", 6)]),
    (&[Item(BEAST, 30)], &[Item(BEAST, 60)]),
    (&[Boost("loot", 2)], &[Boost("loot", 6)]),
    (&[Item(MAX_REVIVE, 20)], &[Item(MAX_REVIVE, 40), Item(ROPE, 5)]),
    (&[Coins(1_500_000)], &[Coins(3_000_000), Boost("pokexp", 6)]),
    (&[Boost("pokexp", 2)], &[Boost("xp", 6)]),
    (&[Item(BEAST, 40)], &[Item(BEAST, 80)]),
    (&[Coins(3_000_000), Boost("shiny", 2)], &[Coins(7_000_000), Boost("shiny", 6), Boost("captura", 6)]),
    (&[Item(ROPE, 3), Boost("xp", 3)], &[Vip(3), Boost("captura", 6), Boost("shiny", 6)]),
    (&[Item(TOKEN, 1), Coins(5_000_000), Item(BEAST, 50)], &[Boost("shiny", 12), Coins(10_000_000), Item(BEAST, 100), Boost("captura", 12), Vip(7)]),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimStatus { Claimed, Pending, Locked, Ineligible, Unknown }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BonusStatus { Active(u64), Paused(u64), Inactive, Unknown }

#[derive(Clone, Debug, Default)]
struct PassState {
    last_free: Option<u64>,
    last_vip: Option<u64>,
    step: u8,
    premium_until: u64,
}
impl PassState {
    fn parse(raw: &Value) -> Self {
        Self {
            last_free: raw["ultimo"].as_u64(),
            last_vip: raw["ultimoVip"].as_u64(),
            step: raw["degrau"].as_u64().filter(|n| *n <= 30).unwrap_or(0) as u8,
            premium_until: raw["vipAte"].as_u64().unwrap_or(0),
        }
    }
    fn step_today(&self, today: u64) -> u8 {
        if self.step == 0 { return 1; }
        if self.last_free == Some(today) { self.step }
        else if today.checked_sub(1).is_some_and(|yesterday| self.last_free == Some(yesterday)) {
            self.step % 30 + 1
        } else { 1 }
    }
}

#[derive(Clone, Debug)]
pub struct BattlePassView {
    pub step: u8,
    pub premium: bool,
    pub premium_remaining_ms: u64,
    pub free: ClaimStatus,
    pub vip: ClaimStatus,
    pub remaining_day_ms: u64,
    pub nick: Option<String>,
    pub free_rewards: &'static [Reward],
    pub vip_rewards: &'static [Reward],
    pub waiting_for_confirmation: bool,
    now_ms: u64,
    shop: Option<Value>,
}
impl BattlePassView {
    /// The game reports combined current shop boost expiry, not which source
    /// granted it. Never fabricate claim-specific expiry from reward duration.
    pub fn bonus(&self, reward: Reward) -> Option<BonusStatus> {
        let shop = self.shop.as_ref();
        match reward {
            Boost(key, _) => {
                let Some(shop) = shop else { return Some(BonusStatus::Unknown); };
                if let Some(ms) = shop["boostsPausados"][key].as_u64().filter(|n| *n > 0) {
                    return Some(BonusStatus::Paused(ms));
                }
                // A known shop without this active boost is inactive, just
                // as the upstream client treats absent boost entries.
                Some(match shop["boosts"][key].as_u64().filter(|n| *n > self.now_ms) {
                    Some(until) => BonusStatus::Active(until - self.now_ms),
                    None => BonusStatus::Inactive,
                })
            }
            Vip(_) => Some(match shop.and_then(|v| v.get("vipAte")).and_then(Value::as_u64) {
                Some(until) if until > self.now_ms => BonusStatus::Active(until - self.now_ms),
                Some(_) => BonusStatus::Inactive,
                None if shop.and_then(|v| v.get("vip")).and_then(Value::as_bool) == Some(false) => BonusStatus::Inactive,
                _ => BonusStatus::Unknown,
            }),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Attempt {
    day: u64,
    free: bool,
    vip: bool,
    revision: u64,
    at: Instant,
}

#[derive(Default)]
pub struct BattlePass {
    state: Option<PassState>,
    server_clock: Option<(u64, Instant)>,
    level: Option<u64>,
    admin: bool,
    nick: Option<String>,
    shop: Option<Value>,
    revision: u64,
    attempt: Option<Attempt>,
}

impl BattlePass {
    fn now_ms(&self, now: Instant) -> u64 {
        self.server_clock.map(|(ms, at)| ms.saturating_add(now.saturating_duration_since(at).as_millis() as u64))
            .unwrap_or_else(wall_ms)
    }

    // Welcome/full state establishes knowledge anew; omitted delta fields
    // are unchanged. Upstream replaces top-level estado fields as a unit.
    pub fn ingest(&mut self, frame: &Value, now: Instant) {
        if let Some(state) = frame.get("estado").filter(|v| v.is_object()) {
            let full = frame["t"] == "welcome" || state["cheio"] == true;
            if full {
                self.state = None;
                self.server_clock = None;
                self.level = None;
                self.admin = false;
                self.nick = None;
                self.shop = None;
            }
            if let Some(ms) = state["servidorAgora"].as_u64() {
                self.server_clock = Some((ms, now));
            }
            if let Some(level) = state["level"].as_u64() { self.level = Some(level); }
            if let Some(admin) = state["admin"].as_bool() { self.admin = admin; }
            if let Some(nick) = state["nick"].as_str().filter(|s| !s.trim().is_empty()) {
                self.nick = Some(nick.to_owned());
            }
            if let Some(raw) = state.get("passe") {
                self.state = if raw.is_object() || raw.is_null() { Some(PassState::parse(raw)) } else { None };
                self.revision = self.revision.wrapping_add(1);
            } else if full {
                // The official client treats an absent pass on full state as
                // an untouched streak; never do this for a delta.
                self.state = Some(PassState::default());
                self.revision = self.revision.wrapping_add(1);
            }
            if let Some(shop) = state.get("loja") {
                self.shop = shop.is_object().then(|| json!({
                    "boosts": shop["boosts"],
                    "boostsPausados": shop["boostsPausados"],
                    "vipAte": shop["vipAte"],
                    "vip": shop["vip"],
                }));
            }
        }

        // Claim receipt can precede the estado delta. Mark only tracks the
        // server actually confirms, so a delayed delta cannot trigger spam.
        if frame["t"] == "passe" {
            let today = pass_day(self.now_ms(now));
            let resgate = &frame["resgate"];
            if let (Some(step), Some(rewards), Some(state)) = (
                resgate["degrau"].as_u64().filter(|n| (1..=30).contains(n)),
                resgate["premios"].as_array(), self.state.as_mut()
            ) {
                let day = self.attempt.filter(|a| now.saturating_duration_since(a.at) <= RETRY_AFTER)
                    .map(|a| a.day).unwrap_or(today);
                let free = rewards.iter().any(|r| r["trilha"] == "free");
                let vip = rewards.iter().any(|r| r["trilha"] == "vip");
                if free && day == today {
                    state.last_free = Some(day);
                    state.step = step as u8;
                }
                if vip && day == today { state.last_vip = Some(day); }
            }
        }
    }

    pub fn view(&self, now: Instant) -> Option<BattlePassView> {
        let state = self.state.as_ref()?;
        let now_ms = self.now_ms(now);
        let today = pass_day(now_ms);
        let step = state.step_today(today);
        let premium = state.premium_until > now_ms;
        let eligible = self.admin || self.level.is_some_and(|n| n >= MIN_LEVEL);
        let available = if eligible { ClaimStatus::Pending }
            else if self.level.is_some() { ClaimStatus::Ineligible } else { ClaimStatus::Unknown };
        let free = if state.last_free == Some(today) { ClaimStatus::Claimed } else { available };
        let vip = if state.last_vip == Some(today) { ClaimStatus::Claimed }
            else if premium { available } else { ClaimStatus::Locked };
        let (free_rewards, vip_rewards) = TRACK[step as usize - 1];
        let waiting_for_confirmation = self.attempt.is_some_and(|a| {
            a.day == today && ((a.free && free == ClaimStatus::Pending) || (a.vip && vip == ClaimStatus::Pending))
                && now.saturating_duration_since(a.at) < RETRY_AFTER
        });
        Some(BattlePassView {
            step, premium, premium_remaining_ms: state.premium_until.saturating_sub(now_ms),
            free, vip, remaining_day_ms: ((today + 1) * DAY_MS + BRASILIA_OFFSET).saturating_sub(now_ms),
            nick: self.nick.clone(), free_rewards, vip_rewards, waiting_for_confirmation,
            now_ms, shop: self.shop.clone(),
        })
    }

    /// Worker-owned claim scheduling: no dependency on page visibility.
    /// A retry requires a fresh authoritative pass snapshot and a cooldown.
    pub fn next_claim(&mut self, enabled: bool, now: Instant) -> Option<Value> {
        if !enabled || self.server_clock.is_none() { return None; }
        let view = self.view(now)?;
        let free = view.free == ClaimStatus::Pending;
        let vip = view.vip == ClaimStatus::Pending;
        if !free && !vip { return None; }
        let day = pass_day(view.now_ms);
        if self.attempt.is_some_and(|a| a.day == day
            && ((free && a.free) || (vip && a.vip))
            && (now.saturating_duration_since(a.at) < RETRY_AFTER || a.revision == self.revision)) {
            return None;
        }
        self.attempt = Some(Attempt {day, free, vip, revision: self.revision, at: now});
        Some(json!({"t": "passe.resgatar"}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TODAY: u64 = 21_000;
    const NOW: u64 = TODAY * DAY_MS + BRASILIA_OFFSET + 1_000;
    fn state(raw: Value, level: u64) -> Value {
        json!({"t":"welcome","estado":{"servidorAgora":NOW,"level":level,"passe":raw}})
    }
    #[test]
    fn streak_reset_wrap_and_brasilia_boundary() {
        assert_eq!(pass_day(NOW - 1_001), TODAY - 1);
        assert_eq!(pass_day(NOW - 1_000), TODAY);
        let p = |last,step| PassState { last_free:Some(last),step,..Default::default() };
        assert_eq!(p(TODAY, 30).step_today(TODAY), 30);
        assert_eq!(p(TODAY-1, 30).step_today(TODAY), 1);
        assert_eq!(p(TODAY-1, 12).step_today(TODAY), 13);
        assert_eq!(p(TODAY-2, 12).step_today(TODAY), 1);
    }
    #[test]
    fn free_and_premium_claims_and_eligibility() {
        let now = Instant::now();
        let mut pass = BattlePass::default();
        assert!(pass.next_claim(true,now).is_none());
        pass.ingest(&state(json!({}), 9), now);
        assert_eq!(pass.view(now).unwrap().free,ClaimStatus::Ineligible);
        assert!(pass.next_claim(true,now).is_none());
        pass.ingest(&state(json!({"ultimo":TODAY,"degrau":3,"vipAte":NOW+DAY_MS}), 10),now);
        let view = pass.view(now).unwrap();
        assert_eq!((view.free,view.vip),(ClaimStatus::Claimed,ClaimStatus::Pending));
        assert_eq!(view.free_rewards,&[Boost("xp",1)]);
        assert_eq!(view.vip_rewards,&[Boost("xp",3)]);
        assert!(pass.next_claim(false,now).is_none());
        assert_eq!(pass.next_claim(true,now),Some(json!({"t":"passe.resgatar"})));
        assert!(pass.next_claim(true,now).is_none());
        pass.ingest(&json!({"t":"passe","resgate":{"degrau":3,"premios":[{"trilha":"vip"}]}}), now);
        assert_eq!(pass.view(now).unwrap().vip,ClaimStatus::Claimed);
        assert!(pass.next_claim(true,now).is_none());
    }
    #[test]
    fn delta_and_retry_require_fresh_state() {
        let now = Instant::now();
        let mut pass = BattlePass::default();
        pass.ingest(&state(json!({}), 10),now);
        assert!(pass.next_claim(true,now).is_some());
        let later = now + RETRY_AFTER + Duration::from_secs(1);
        pass.ingest(&json!({"t":"estado","estado":{"level":11}}),later);
        assert!(pass.next_claim(true,later).is_none());
        pass.ingest(&json!({"t":"estado","estado":{"passe":{}}}),later);
        assert!(pass.next_claim(true,later).is_some());
        pass.ingest(&json!({"t":"estado","estado":{"passe":{"ultimo":TODAY,"degrau":1}}}),later);
        assert!(pass.next_claim(true,later).is_none());
    }
    #[test]
    fn rollover_reopens_both_tracks_without_replaying_yesterday() {
        let now = Instant::now();
        let mut pass = BattlePass::default();
        pass.ingest(&state(json!({"ultimo":TODAY,"ultimoVip":TODAY,"degrau":30,"vipAte":NOW+DAY_MS*2}),10),now);
        assert!(pass.next_claim(true,now).is_none());
        let midnight = now + Duration::from_millis(DAY_MS - 1000);
        let view = pass.view(midnight).unwrap();
        assert_eq!((view.step,view.free,view.vip),(1,ClaimStatus::Pending,ClaimStatus::Pending));
        assert!(pass.next_claim(true,midnight).is_some());
        assert!(pass.next_claim(true,midnight).is_none());
    }
    #[test]
    fn no_claim_before_server_clock_and_fresh_connection_state() {
        let now = Instant::now();
        let mut pass = BattlePass::default();
        pass.ingest(&json!({"t":"welcome","estado":{"level":10,"passe":{}}}),now);
        assert!(pass.next_claim(true,now).is_none());
        pass.ingest(&json!({"t":"estado","estado":{"servidorAgora":NOW}}), now);
        assert!(pass.next_claim(true,now).is_some());
        pass.ingest(&state(json!({"ultimo":TODAY,"degrau":1}),10),now+RETRY_AFTER);
        assert!(pass.next_claim(true,now+RETRY_AFTER).is_none());
    }
    #[test]
    fn timed_rewards_follow_shop_state_and_expire_without_packets() {
        let now = Instant::now();
        let mut pass = BattlePass::default();
        let frame = json!({"t":"welcome","estado":{"servidorAgora":NOW,"level":10,
            "passe":{"ultimo":TODAY,"degrau":3},"loja":{"boosts":{"xp":NOW+1000},"boostsPausados":{"shiny":60000}}}});
        pass.ingest(&frame,now);
        assert_eq!(pass.view(now).unwrap().bonus(Boost("xp",1)),Some(BonusStatus::Active(1000)));
        assert_eq!(pass.view(now).unwrap().bonus(Boost("shiny",1)),Some(BonusStatus::Paused(60000)));
        assert_eq!(pass.view(now+Duration::from_secs(2)).unwrap().bonus(Boost("xp",1)),Some(BonusStatus::Inactive));
        assert_eq!(pass.view(now).unwrap().bonus(Vip(3)),Some(BonusStatus::Unknown));
    }
}
