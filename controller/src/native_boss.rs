//! Server-native boss farming, safe hunt round trips and a bounded loot journal.
//! Boss repetition/healing is entirely owned by PokéIdle. Starting from a hunt
//! first routes through the Hunt Atlas Center destination, then enters the boss
//! from Center; all travel therefore shares one retry/give-up policy.
use crate::config::{data_root, GameProfile};
use crate::native_gameplay::GameCommand;
use crate::native_hunt_navigation::HuntNavigator;
use crate::native_hunts::HuntView;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub mod tower;
pub mod raid;

const MAX_LOOT: usize = 500;
/// Upstream v1.408.7 enforces the same ten-second gap for manual boss
/// challenges and automatic repetition. Keep a local gate so a queued
/// controller request does not hammer the entry command while the server is
/// deliberately cooling down.
const BOSS_NEXT_FIGHT_DELAY: Duration = Duration::from_secs(10);
// Match shared/dia-sazonal.mjs: its seasonal date advances six hours before Brasília midnight.
const SECONDS_PER_DAY: i64 = 86_400;
const SEASONAL_DAY_UTC_SHIFT_SECONDS: i64 = 3 * 60 * 60;
// 2026-11-17, the ROTACAO_BOSS_DIA_ZERO in shared/bosses-lendarios.mjs.
const BOSS_REWARD_ROTATION_START_DAY: i64 = 20_774;
const RMT_PRICE_REFRESH_INTERVAL: Duration = Duration::from_secs(300);
const RMT_PRICE_RETRY_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq)]
pub struct BossCatalogDrop {
    pub item_id: u64,
    pub name: Option<String>,
    pub chance: Option<f64>,
    pub quantity_range: Option<(u64, u64)>,
}

impl BossCatalogDrop {
    pub fn average_quantity(&self) -> f64 {
        self.quantity_range
            .map(|(min, max)| (min as f64 + max as f64) / 2.0)
            .unwrap_or(1.0)
    }

    pub fn expected_quantity(&self) -> Option<f64> {
        match (self.chance, self.quantity_range) {
            (Some(chance), _) if chance.is_finite() && chance >= 0.0 => {
                Some(chance.clamp(0.0, 1.0) * self.average_quantity())
            }
            (None, Some((min, max))) => Some((min as f64 + max as f64) / 2.0),
            _ => None,
        }
    }

    fn parse(raw: &Value) -> Option<Self> {
        let item_id = raw.get("itemId")
            .or_else(|| raw.get("item_id"))
            .or_else(|| raw.get("id"))
            .and_then(Value::as_u64)
            .filter(|id| *id > 0)?;
        let name = raw.get("nome")
            .or_else(|| raw.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let chance = raw.get("chance")
            .and_then(Value::as_f64)
            .filter(|c| c.is_finite() && *c >= 0.0);
        let quantity_range = match raw.get("qtd").or_else(|| raw.get("quantidade")) {
            Some(Value::Array(arr)) if !arr.is_empty() => {
                let min = arr.first().and_then(Value::as_u64);
                let max = arr.get(1).and_then(Value::as_u64).or(min);
                match (min, max) {
                    (Some(a), Some(b)) => Some((a.min(b), a.max(b))),
                    _ => None,
                }
            }
            Some(Value::Number(n)) => n.as_u64().map(|q| (q, q)),
            _ => None,
        };
        Some(Self {
            item_id,
            name,
            chance,
            quantity_range,
        })
    }

    fn parse_list(raw: Option<&Value>) -> Vec<Self> {
        raw.and_then(Value::as_array)
            .map(|items| items.iter().filter_map(Self::parse).collect())
            .unwrap_or_default()
    }

    fn parse_by_reward(raw: Option<&Value>) -> BTreeMap<String, Vec<Self>> {
        let mut map = BTreeMap::new();
        if let Some(obj) = raw.and_then(Value::as_object) {
            for (reward, list) in obj {
                let parsed = Self::parse_list(Some(list));
                if !parsed.is_empty() {
                    map.insert(reward.clone(), parsed);
                }
            }
        }
        map
    }

    fn merge_missing(target: &mut Vec<Self>, extra: &[Self]) {
        if extra.is_empty() {
            return;
        }
        if target.is_empty() {
            *target = extra.to_vec();
            return;
        }
        for src in extra {
            if let Some(dst) = target.iter_mut().find(|d| d.item_id == src.item_id) {
                if dst.chance.is_none() {
                    dst.chance = src.chance;
                }
                if dst.quantity_range.is_none() {
                    dst.quantity_range = src.quantity_range;
                }
                if dst.name.is_none() {
                    dst.name = src.name.clone();
                }
            } else {
                target.push(src.clone());
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RmtItemPrice {
    pub avg_gems: Option<f64>,
    pub gem_units: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BossAttemptValue {
    pub expected_gems: f64,
    pub priced_drops: usize,
    pub total_drops: usize,
    pub unknown_chance_drops: usize,
    pub unpriced_drops: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BossEntry {
    pub key: String,
    pub name: String,
    pub min_level: u32,
    /// Explicit upstream denominator for the team-strength penalty.
    pub team_level: Option<u32>,
    pub token_id: u64,
    pub token_name: String,
    pub tokens_per_entry: u64,
    /// Number of full-strength team Pokémon required to remove the server's
    /// boss damage penalty. Upstream currently advertises 5 in bossesJogaveis.
    pub team_ideal: u32,
    /// Region/trio/reward metadata introduced by upstream v1.408.7. The
    /// server catalog remains authoritative for which bosses are playable;
    /// known keys only provide presentation fallbacks when these fields are
    /// absent from the welcome payload.
    pub region: Option<String>,
    pub trio: Option<String>,
    pub reward: Option<String>,
    pub region_order: Option<u8>,
    pub trio_position: Option<u8>,
    /// Pokémon species used for artwork/status when exposed by the boss catalog.
    pub species_id: Option<u64>,
    /// Authoritative battle types from bossesJogaveis, with bossesCatalogo
    /// as a welcome-time fallback for older payload shapes.
    pub types: Vec<String>,
    /// Static/fallback drop list from the server boss catalog.
    pub drops: Vec<BossCatalogDrop>,
    /// Daily rotating drop lists keyed by reward tier ("tm", "mega", "tickets").
    pub drops_by_reward: BTreeMap<String, Vec<BossCatalogDrop>>,
}
impl BossEntry {
    fn species_id(raw: &Value) -> Option<u64> {
        ["pokeId", "pokemonId", "speciesId", "dex"].into_iter()
            .find_map(|field| raw.get(field).and_then(Value::as_u64))
            .map(crate::native_hunts::canonical_species_id)
            .filter(|id| *id > 0)
    }

    /// shared/bosses-lendarios.mjs v1.408.7: the boss now always fights at
    /// its region's fixed unlock level. Team composition can still affect the
    /// boss damage penalty, but it no longer changes this combat level.
    pub fn fight_level(&self) -> u32 {
        self.min_level.max(1)
    }

    /// Upstream boss team penalty:
    /// strength = Σ min(1, pokemon level / boss level)
    /// damage   = 3 ^ max(0, team_ideal - strength)
    pub fn team_strength(&self, hunt: &HuntView) -> Option<f64> {
        if !hunt.roster_ready { return None; }
        let boss_level = f64::from(self.team_level.unwrap_or_else(|| self.fight_level()).max(1));
        Some(hunt.pokemon_roster.iter()
            .filter(|pokemon| pokemon.slot.is_some() && pokemon.level > 0)
            .map(|pokemon| (f64::from(pokemon.level) / boss_level).min(1.0))
            .sum())
    }

    pub fn damage_multiplier(&self, hunt: &HuntView) -> Option<f64> {
        let strength = self.team_strength(hunt)?;
        // Zero only occurs in synthetic/default entries; the live upstream
        // default and advertised value are both five.
        let ideal = if self.team_ideal == 0 { 5 } else { self.team_ideal };
        let deficit = (f64::from(ideal) - strength).max(0.0);
        Some(3.0_f64.powf(deficit))
    }

    /// Resolve the current trio reward exactly like shared/bosses-lendarios.mjs.
    /// Each region keeps its three boss positions, but their rewards rotate
    /// on the upstream seasonal-day boundary (18:00 Brasília, UTC-3),
    /// starting with the 2026-11-17 seasonal date.
    pub fn reward_at(&self, unix_seconds: u64) -> Option<&str> {
        let Some(position) = self.trio_position else {
            return self.reward.as_deref();
        };
        let Ok(unix_seconds) = i64::try_from(unix_seconds) else {
            return self.reward.as_deref();
        };
        let seasonal_day = (unix_seconds + SEASONAL_DAY_UTC_SHIFT_SECONDS)
            .div_euclid(SECONDS_PER_DAY);
        let rotation_day =
            (seasonal_day - BOSS_REWARD_ROTATION_START_DAY).rem_euclid(3);
        let reward_index = (i64::from(position) - rotation_day).rem_euclid(3);
        Some(match reward_index {
            0 => "tm",
            1 => "mega",
            _ => "tickets",
        })
    }

    pub fn drops_at(&self, unix_seconds: u64) -> &[BossCatalogDrop] {
        if let Some(reward) = self.reward_at(unix_seconds) {
            if let Some(drops) = self.drops_by_reward.get(reward) {
                if !drops.is_empty() {
                    return drops.as_slice();
                }
            }
        }
        self.drops.as_slice()
    }

    pub fn expected_value_at(
        &self,
        unix_seconds: u64,
        rmt_prices: &BTreeMap<u64, RmtItemPrice>,
    ) -> Option<BossAttemptValue> {
        let drops = self.drops_at(unix_seconds);
        if drops.is_empty() {
            return None;
        }
        let mut out = BossAttemptValue {
            total_drops: drops.len(),
            ..Default::default()
        };
        for drop in drops {
            let Some(expected_qty) = drop.expected_quantity() else {
                out.unknown_chance_drops += 1;
                continue;
            };
            let Some(avg_gems) = rmt_prices
                .get(&drop.item_id)
                .and_then(|price| price.avg_gems)
                .filter(|gems| gems.is_finite() && *gems > 0.0)
            else {
                out.unpriced_drops += 1;
                continue;
            };
            out.expected_gems += expected_qty * avg_gems;
            out.priced_drops += 1;
        }
        Some(out)
    }

    fn upstream_region_level(region_order: u8) -> u32 {
        match region_order {
            0 => 300,
            1 => 650,
            step => 300u32.saturating_add(
                350u32.saturating_mul(u32::from(step).saturating_pow(3))
            ),
        }
    }

    fn upstream_region_meta(key: &str)
        -> Option<(&'static str, &'static str, &'static str, u8, u8)> {
        Some(match key {
            "articuno" => ("kanto", "Legendary Birds Trio", "tm", 0, 0),
            "moltres" => ("kanto", "Legendary Birds Trio", "mega", 0, 1),
            "zapdos" => ("kanto", "Legendary Birds Trio", "tickets", 0, 2),
            "suicune" => ("johto", "Legendary Beasts Trio", "tm", 1, 0),
            "entei" => ("johto", "Legendary Beasts Trio", "mega", 1, 1),
            "raikou" => ("johto", "Legendary Beasts Trio", "tickets", 1, 2),
            "groudon" => ("hoenn", "Weather Trio", "tm", 2, 0),
            "kyogre" => ("hoenn", "Weather Trio", "mega", 2, 1),
            "rayquaza" => ("hoenn", "Weather Trio", "tickets", 2, 2),
            "dialga" => ("sinnoh", "Creation Trio", "tm", 3, 0),
            "palkia" => ("sinnoh", "Creation Trio", "mega", 3, 1),
            "dex487" => ("sinnoh", "Creation Trio", "tickets", 3, 2),
            "reshiram" => ("unova", "\"Tao\" Trio", "tm", 4, 0),
            "zekrom" => ("unova", "\"Tao\" Trio", "mega", 4, 1),
            "kyurem" => ("unova", "\"Tao\" Trio", "tickets", 4, 2),
            "xerneas" => ("kalos", "Aura Trio", "tm", 5, 0),
            "yveltal" => ("kalos", "Aura Trio", "mega", 5, 1),
            "zygarde" => ("kalos", "Aura Trio", "tickets", 5, 2),
            "solgaleo" => ("alola", "Light Trio", "tm", 6, 0),
            "lunala" => ("alola", "Light Trio", "mega", 6, 1),
            "necrozma" => ("alola", "Light Trio", "tickets", 6, 2),
            "zacian_crowned_sword" => ("galar", "Combat Trio", "tm", 7, 0),
            "zamazenta_crowned_shield" => ("galar", "Combat Trio", "mega", 7, 1),
            "eternatus" => ("galar", "Combat Trio", "tickets", 7, 2),
            "okidogi" => ("paldea", "Loyal Trio", "tm", 8, 0),
            "munkidori" => ("paldea", "Loyal Trio", "mega", 8, 1),
            "fezandipiti" => ("paldea", "Loyal Trio", "tickets", 8, 2),
            _ => return None,
        })
    }

    fn parse(raw: &Value) -> Option<Self> {
        let key = raw.get("key")?.as_str()?.trim();
        if key.is_empty() || key.len() > 128 ||
            !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') {
            return None;
        }
        let fallback = Self::upstream_region_meta(key);
        let entry = raw.get("entrada")?;
        let token_id = entry.get("itemId")?.as_u64()?;
        let tokens_per_entry = entry.get("qtd")?.as_u64()?;
        if token_id == 0 || tokens_per_entry == 0 { return None; }
        let min_level = raw.get("minNivelTreinador")
            .or_else(|| raw.get("nivel"))
            .or_else(|| raw.get("level"))
            .and_then(Value::as_u64)
            .map(|value| value.min(u32::MAX as u64) as u32)
            .or_else(|| fallback.map(|meta| Self::upstream_region_level(meta.3)))
            .unwrap_or(0);
        Some(Self {
            key: key.to_owned(),
            name: raw.get("nome").or_else(|| raw.get("name"))
                .and_then(Value::as_str).unwrap_or(key).to_owned(),
            min_level,
            team_level: raw.get("teamLevel").and_then(Value::as_u64)
                .filter(|v| *v > 0 && *v <= u32::MAX as u64).map(|v| v as u32),
            token_id,
            token_name: entry.get("nome").and_then(Value::as_str)
                .unwrap_or("Boss Token").to_owned(),
            tokens_per_entry,
            team_ideal: raw.get("equipeIdeal").or_else(|| raw.get("teamIdeal"))
                .and_then(Value::as_u64)
                .filter(|value| *value > 0 && *value <= u32::MAX as u64)
                .map(|value| value as u32)
                .unwrap_or(5),
            region: ["regiao", "region"].into_iter().find_map(|field|
                raw.get(field).and_then(Value::as_str)
                    .map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned))
                .or_else(|| fallback.map(|meta| meta.0.to_owned())),
            trio: raw.get("trio").and_then(Value::as_str)
                .map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned)
                .or_else(|| fallback.map(|meta| meta.1.to_owned())),
            reward: ["premio", "reward"].into_iter().find_map(|field|
                raw.get(field).and_then(Value::as_str)
                    .map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned))
                .or_else(|| fallback.map(|meta| meta.2.to_owned())),
            region_order: raw.get("degrau").or_else(|| raw.get("regionIndex"))
                .and_then(Value::as_u64).map(|value| value.min(u8::MAX as u64) as u8)
                .or_else(|| fallback.map(|meta| meta.3)),
            trio_position: raw.get("posicao").or_else(|| raw.get("position"))
                .and_then(Value::as_u64).map(|value| value.min(u8::MAX as u64) as u8)
                .or_else(|| fallback.map(|meta| meta.4)),
            species_id: Self::species_id(raw),
            types: ["type1", "type2"].into_iter().filter_map(|field|
                raw.get(field).and_then(Value::as_str)
                    .map(str::trim).filter(|kind| !kind.is_empty())
                    .map(str::to_ascii_uppercase)
            ).collect(),
            drops: {
                let mut drops = BossCatalogDrop::parse_list(raw.get("drops"));
                let detail = BossCatalogDrop::parse_list(raw.get("dropsDetalhe"));
                BossCatalogDrop::merge_missing(&mut drops, &detail);
                drops
            },
            drops_by_reward: {
                let mut map = BossCatalogDrop::parse_by_reward(raw.get("dropsPorPremio"));
                let detail_map = BossCatalogDrop::parse_by_reward(raw.get("dropsDetalhePorPremio"));
                for (reward, extra) in detail_map {
                    let entry = map.entry(reward).or_default();
                    BossCatalogDrop::merge_missing(entry, &extra);
                }
                map
            },
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BossDrop {
    pub item_id: u64,
    pub quantity: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BossLoot {
    pub at: u64,
    pub key: String,
    pub boss: String,
    pub drops: Vec<BossDrop>,
}

/// Cumulative observations since journal migration; old retained wins seed the totals.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct BossStatistics {
    pub victories: u64,
    pub defeats: u64,
    pub quantities: BTreeMap<u64, u64>,
    pub drop_encounters: BTreeMap<u64, u64>,
    pub observed_entries:u64,
    pub observed_tokens:BTreeMap<u64,u64>,
    pub observed_wins:u64,
    pub observed_losses:u64,
    pub observed_exits:u64,
    pub observed_drops:BTreeMap<u64,u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
struct BossJournal {
    entries: Vec<BossLoot>,
    statistics: BTreeMap<String, BossStatistics>,
    #[serde(default)]
    tower_runs: Vec<tower::TowerRun>,
}

impl BossJournal {
    fn record_victory(&mut self, item: BossLoot) {
        record_victory(&mut self.statistics, &item);
        self.entries.push(item);
        if self.entries.len() > MAX_LOOT { self.entries.remove(0); }
    }
    fn record_defeat(&mut self, key: &str) {
        let stats = self.statistics.entry(key.to_owned()).or_default();
        stats.defeats = stats.defeats.saturating_add(1);
    }
    fn from_legacy(entries: Vec<BossLoot>) -> Self {
        let mut journal = Self::default();
        for item in entries { journal.record_victory(item); }
        journal
    }
}

fn record_victory(statistics: &mut BTreeMap<String, BossStatistics>, item: &BossLoot) {
    if item.key.is_empty() { return; }
    let stats = statistics.entry(item.key.clone()).or_default();
    stats.victories = stats.victories.saturating_add(1);
    let mut seen = std::collections::BTreeSet::new();
    for drop in &item.drops {
        let quantity = stats.quantities.entry(drop.item_id).or_default();
        *quantity = quantity.saturating_add(drop.quantity);
        if seen.insert(drop.item_id) {
            let count = stats.drop_encounters.entry(drop.item_id).or_default();
            *count = count.saturating_add(1);
        }
    }
}

fn track_entry(stats:&mut BossStatistics,item_id:u64,cost:u64){
    stats.observed_entries=stats.observed_entries.saturating_add(1);
    let tokens=stats.observed_tokens.entry(item_id).or_default();
    *tokens=tokens.saturating_add(cost);
}
fn track_outcome(stats:&mut BossStatistics,kind:&str,drops:&[BossDrop]){
    match kind {
        "bossMorto"=>{stats.observed_wins=stats.observed_wins.saturating_add(1);
            for drop in drops{let qty=stats.observed_drops.entry(drop.item_id).or_default();*qty=qty.saturating_add(drop.quantity);}}
        "bossPerdeu"=>stats.observed_losses=stats.observed_losses.saturating_add(1),
        "bossSaiu"=>stats.observed_exits=stats.observed_exits.saturating_add(1),
        _=>{}
    }
}

#[derive(Clone, Debug)]
pub struct BossGalleryEntry {pub key:String,pub name:String,pub species_id:Option<u64>}
#[derive(Clone, Debug, Default)]
pub struct BossView {
    pub statistics: Arc<BTreeMap<String, BossStatistics>>,
    pub catalog_ready: bool,
    pub state_known: bool,
    pub catalog: Vec<BossEntry>,
    pub gallery: Vec<BossGalleryEntry>,
    pub auto: bool,
    pub auto_key: Option<String>,
    pub arena: Option<String>,
    pub request_key: Option<String>,
    pub request_repeat: Option<bool>,
    pub busy: bool,
    pub can_stop: bool,
    pub phase: String,
    pub original_hunt: Option<String>,
    pub cooldown_until: Option<Instant>,
    pub warning: Option<String>,
    pub storage_warning: Option<String>,
    /// Shared with the disk writer; available without waiting for the game socket.
    pub write_status: Arc<Mutex<LootWriteStatus>>,
    pub log: Arc<Vec<BossLoot>>,
    /// 7-day RMT market average gem prices keyed by itemId.
    pub rmt_prices_ready: bool,
    pub rmt_gem_prices: BTreeMap<u64, RmtItemPrice>,
    pub server_victories: Option<BTreeMap<String, u64>>,
    pub server_clock: Option<(u64, Instant)>,
    pub tower: tower::TowerView,
    pub tower_runs: Arc<Vec<tower::TowerRun>>,
    pub raid: raid::RaidView,
}

impl BossView {
    pub fn now_seconds(&self) -> u64 {
        self.server_clock.map(|(ms, seen)| {
            ms.saturating_add(seen.elapsed().as_millis() as u64) / 1000
        }).unwrap_or_else(|| SystemTime::now().duration_since(UNIX_EPOCH)
            .unwrap_or_default().as_secs())
    }

    pub fn win_rate(&self, key: &str) -> Option<f64> {
        let stats = self.statistics.get(key)?;
        let tracked=stats.observed_wins.saturating_add(stats.observed_losses).saturating_add(stats.observed_exits);
        if tracked>0{return Some(stats.observed_wins as f64/tracked as f64);}
        let encounters = stats.victories.saturating_add(stats.defeats);
        (encounters > 0).then(|| stats.victories as f64 / encounters as f64)
    }
}

#[derive(Default, Debug)]
pub struct LootWriteStatus {
    pub unsaved: bool,
    pub warning: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage { Starting, Cancelling, Running, Returning }
struct Trip {
    key: String,
    original: Option<String>,
    repeat: bool,
    stage: Stage,
    confirmed: bool,
    ended: bool,
    stop_pending: bool,
    recovering: bool,
    dispatched_at: Option<Instant>,
    resume_stop: bool,
    stop_requested_at: Option<Instant>,
}

#[derive(Default)]
struct LogGate { busy: Mutex<bool>, ready: Condvar }
struct LogLease(Arc<LogGate>);
impl LogGate {
    fn acquire(self: &Arc<Self>) -> LogLease {
        let mut busy = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        while *busy {
            busy = self.ready.wait(busy).unwrap_or_else(|e| e.into_inner());
        }
        *busy = true;
        LogLease(Arc::clone(self))
    }
}
impl Drop for LogLease {
    fn drop(&mut self) {
        let mut busy = self.0.busy.lock().unwrap_or_else(|e| e.into_inner());
        *busy = false;
        self.0.ready.notify_one();
    }
}
fn gate(profile: GameProfile) -> Arc<LogGate> {
    static GATES: OnceLock<[Arc<LogGate>; 4]> = OnceLock::new();
    Arc::clone(&GATES.get_or_init(||
        std::array::from_fn(|_| Arc::new(LogGate::default())))[profile.index()])
}
fn log_path(profile: GameProfile, nick: &str) -> Result<PathBuf, String> {
    // Same stable per-profile/per-player namespace approach as battle history.
    let mut hash = 0xcbf29ce484222325u64;
    for byte in nick.to_lowercase().bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    Ok(data_root()?.join("Boss").join(format!("{}-{hash:016x}.json", profile.name())))
}
fn save_log(path: &PathBuf, entries: &BossJournal) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Boss log directory: {e}"))?;
    }
    let data = serde_json::to_vec(entries).map_err(|e| format!("Boss log encoding: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, data).map_err(|e| format!("Boss log staging: {e}"))?;
    fs::rename(&tmp, path).map_err(|e| format!("Boss log save: {e}"))
}

/// Never overwrite a journal that could not be read. Damaged JSON is moved
/// aside before a new journal is allowed to use the original path.
fn load_log(path: &PathBuf) -> Result<(BossJournal, Option<String>), String> {
    // On Windows reading a directory can succeed with empty bytes. Never
    // quarantine or rename anything except an actual regular journal file.
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound =>
            return Ok((BossJournal::default(), None)),
        Err(error) => return Err(format!(
            "Boss loot journal metadata unavailable (original preserved): {error}"
        )),
    };
    if !metadata.file_type().is_file() {
        return Err("Boss loot journal path is not a regular file (original preserved)".into());
    }
    let data = match fs::read(path) {
        Ok(data) => data,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound =>
            return Ok((BossJournal::default(), None)),
        Err(error) => return Err(format!(
            "Boss loot journal cannot be read (original preserved): {error}"
        )),
    };
    match serde_json::from_slice::<BossJournal>(&data).or_else(|_| {
        serde_json::from_slice::<Vec<BossLoot>>(&data).map(BossJournal::from_legacy)
    }) {
        Ok(entries) => Ok((entries, None)),
        Err(error) => {
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH)
                .unwrap_or_default().as_nanos();
            for attempt in 0..1000 {
                let backup = path.with_extension(format!(
                    "json.corrupt-{stamp}-{attempt}"
                ));
                if backup.exists() { continue; }
                fs::rename(path, &backup).map_err(|move_error| format!(
                    "Boss loot JSON is invalid ({error}); could not preserve it separately: {move_error}"
                ))?;
                let warning =
                    "Damaged boss loot history was preserved in a backup file. New victories use a fresh journal.".to_owned();
                crate::logging::warn(&format!("{warning} {}", backup.display()));
                return Ok((BossJournal::default(), Some(warning)));
            }
            Err(format!(
                "Boss loot JSON is invalid ({error}); no unused backup name available"
            ))
        }
    }
}
struct LootWriter {
    entries: Arc<Mutex<BossJournal>>,
    wake: Option<mpsc::SyncSender<()>>,
    worker: Option<thread::JoinHandle<()>>,
    status: Arc<Mutex<LootWriteStatus>>,
}
impl LootWriter {
    fn start(profile: GameProfile, nick: &str) -> Result<(Self, BossJournal, Option<String>), String> {
        // Ownership survives a previous disconnected socket until its last
        // asynchronous write finishes; no new reader can race an old writer.
        let lease = gate(profile).acquire();
        let legacy_path = log_path(profile, nick)?;
        // A separate versioned path prevents an older controller from treating
        // the new object-format journal as corrupt. Preserve its original array.
        let path = legacy_path.with_extension("stats-v1.json");
        let read_path = match fs::symlink_metadata(&path) {
            Ok(_) => &path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => &legacy_path,
            Err(error) => return Err(format!("Boss statistics journal metadata unavailable: {error}")),
        };
        let (existing, load_warning) = load_log(read_path)?;
        let mut existing = existing;
        let excess = existing.entries.len().saturating_sub(MAX_LOOT);
        existing.entries.drain(..excess);
        let entries = Arc::new(Mutex::new(existing.clone()));
        let writer_entries = Arc::clone(&entries);
        let status = Arc::new(Mutex::new(LootWriteStatus::default()));
        let writer_status = Arc::clone(&status);
        let (wake, rx) = mpsc::sync_channel(1);
        let worker = thread::Builder::new().name("moth-boss-loot".into()).spawn(move || {
            let _lease = lease;
            let mut pending = false;
            let mut disconnected = false;
            let mut failures = 0u8;
            loop {
                if !pending {
                    if rx.recv().is_err() { break; }
                    pending = true;
                }
                // Coalesce all victory notifications; the full document is
                // serialized only by this worker, never by the game socket.
                while rx.try_recv().is_ok() {}
                let result = writer_entries.lock()
                    .map_err(|_| "Boss loot snapshot lock poisoned".to_owned())
                    .and_then(|entries| save_log(&path, &entries));
                match result {
                    Ok(()) => {
                        if let Ok(mut state) = writer_status.lock() {
                            state.unsaved = false;
                            state.warning = None;
                        }
                        pending = false;
                        failures = 0;
                    }
                    Err(error) => {
                        crate::logging::warn(&error);
                        if let Ok(mut state) = writer_status.lock() {
                            state.unsaved = true;
                            state.warning = Some(error.clone());
                        }
                        failures = failures.saturating_add(1);
                        // A closed game worker must not hang application exit
                        // indefinitely on a permanently read-only filesystem.
                        if disconnected && failures >= 3 { break; }
                        if disconnected {
                            thread::sleep(Duration::from_millis(250));
                        } else {
                            // New victories must not defeat the backoff and
                            // cause repeated disk writes on the game worker.
                            let deadline = Instant::now() +
                                Duration::from_secs(1u64 << failures.min(5));
                            loop {
                                let remaining = deadline.saturating_duration_since(Instant::now());
                                if remaining.is_zero() { break; }
                                match rx.recv_timeout(remaining) {
                                    Ok(()) => {}, // coalesce without an early retry
                                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                                        disconnected = true;
                                        break;
                                    }
                                }
                            }
                        }
                        // Keep the latest snapshot pending even without any
                        // new victories; retry a failed write automatically.
                    }
                }
            }
        }).map_err(|e| format!("Could not start boss loot writer: {e}"))?;
        Ok((Self { entries, wake: Some(wake), worker: Some(worker), status },
            existing, load_warning))
    }
    fn observed_entry(&self,key:&str,id:u64,cost:u64){
        if let Ok(mut journal)=self.entries.lock(){
            track_entry(journal.statistics.entry(key.into()).or_default(),id,cost);
            if let Ok(mut state)=self.status.lock(){state.unsaved=true;}
            if let Some(wake)=self.wake.as_ref(){let _=wake.try_send(());}
        }
    }
    fn observed_outcome(&self,key:&str,kind:&str,drops:&[BossDrop]){
        if let Ok(mut journal)=self.entries.lock(){
            track_outcome(journal.statistics.entry(key.into()).or_default(),kind,drops);
            if let Ok(mut state)=self.status.lock(){state.unsaved=true;}
            if let Some(wake)=self.wake.as_ref(){let _=wake.try_send(());}
        }
    }
    fn append_tower(&self, run:tower::TowerRun) {
        if let Ok(mut journal) = self.entries.lock() {
            journal.tower_runs.push(run);
            if journal.tower_runs.len() > 365 { journal.tower_runs.remove(0); }
            if let Ok(mut state) = self.status.lock() { state.unsaved = true; }
            if let Some(wake) = self.wake.as_ref() { let _ = wake.try_send(()); }
        }
    }
    fn append(&self, item: BossLoot) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.record_victory(item);
            if let Ok(mut state) = self.status.lock() { state.unsaved = true; }
            if let Some(wake) = self.wake.as_ref() { let _ = wake.try_send(()); }
        }
    }
}
impl LootWriter {
    fn record_defeat(&self, key: &str) {
        if let Ok(mut journal) = self.entries.lock() {
            journal.record_defeat(key);
            if let Ok(mut state) = self.status.lock() { state.unsaved = true; }
            if let Some(wake) = self.wake.as_ref() { let _ = wake.try_send(()); }
        }
    }
}
impl Drop for LootWriter {
    fn drop(&mut self) {
        // Dropped only on the game worker. Close the queue and join its final
        // bounded persistence attempt before that worker is considered done.
        self.wake.take();
        if let Some(worker) = self.worker.take() {
            if worker.join().is_err() {
                crate::logging::warn("Boss loot writer panicked during shutdown");
            }
        }
    }
}

pub struct BossManager {
    pub view: BossView,
    trip: Option<Trip>,
    writer: Option<LootWriter>,
    observed_entry: Option<String>,
    rmt_prices_fetched_at: Option<Instant>,
    rmt_prices_requested_at: Option<Instant>,
}
impl BossManager {
    pub fn new(profile: GameProfile, nick: &str) -> Self {
        // A read-only or damaged data directory must never prevent an
        // authenticated game connection from starting. Farming still works;
        // the UI explicitly explains when loot persistence is unavailable.
        let (writer, log, storage_warning) = match LootWriter::start(profile, nick) {
            Ok((writer, log, warning)) => (Some(writer), log, warning),
            Err(error) => {
                crate::logging::warn(&format!("Boss loot journal unavailable: {error}"));
                (None, BossJournal::default(), Some(
                    "Boss loot journal is unavailable; new drops will not survive restart".into()))
            }
        };
        let write_status = writer.as_ref()
            .map(|writer| Arc::clone(&writer.status)).unwrap_or_default();
        Self {
            view: BossView {
                log: Arc::new(log.entries), statistics: Arc::new(log.statistics),
                tower_runs: Arc::new(log.tower_runs),
                storage_warning, write_status, ..Default::default()
            },
            trip: None,
            writer,
            observed_entry: None,
            rmt_prices_fetched_at: None,
            rmt_prices_requested_at: None,
        }
    }

    pub fn next_market_refresh(&mut self, now: Instant, allow_query: bool) -> Option<Value> {
        if !self.view.catalog_ready || !allow_query {
            return None;
        }
        if self.rmt_prices_fetched_at
            .is_some_and(|at| now.duration_since(at) < RMT_PRICE_REFRESH_INTERVAL)
        {
            return None;
        }
        if self.rmt_prices_requested_at
            .is_some_and(|at| now.duration_since(at) < RMT_PRICE_RETRY_INTERVAL)
        {
            return None;
        }
        self.rmt_prices_requested_at = Some(now);
        Some(serde_json::json!({ "t": "market.medias" }))
    }
    pub fn publish(&self, shared: &Arc<Mutex<BossView>>) {
        if let Ok(mut state) = shared.lock() {
            *state = self.view.clone();
            state.busy = self.trip.is_some();
            if let Some(trip) = self.trip.as_ref().filter(|trip|
                matches!(trip.stage, Stage::Starting | Stage::Running) &&
                !trip.confirmed && !trip.ended && !trip.stop_pending) {
                state.request_key = Some(trip.key.clone());
                state.request_repeat = Some(trip.repeat);
            } else {
                state.request_key = None;
                state.request_repeat = None;
            }
            state.can_stop = self.view.auto || self.trip.as_ref().is_some_and(|trip|
                !trip.recovering && (trip.stage == Stage::Starting ||
                    (trip.repeat && trip.stage == Stage::Running)));
        }
    }
    pub fn start(&mut self, key: &str, repeat: bool, hunt: &HuntView,
                 navigator: &mut HuntNavigator, now: Instant) -> Result<(), String> {
        if self.view.tower.busy() { return Err("Finish the Tower run before entering a boss".into()); }
        if self.trip.is_some() { return Err("A boss trip is already in progress".into()); }
        if self.view.auto || self.view.arena.is_some() {
            return Err("A boss encounter or server repetition is already active".into());
        }
        if !self.view.catalog_ready {
            return Err("Waiting for the server boss catalog".into());
        }
        if !self.view.state_known {
            return Err("Waiting for authoritative server boss state".into());
        }
        let boss = self.view.catalog.iter().find(|b| b.key == key)
            .ok_or_else(|| "This boss does not have a playable server arena".to_owned())?;
        if hunt.trainer_level.unwrap_or(0) < boss.min_level {
            return Err(format!("Trainer level {} required for {}", boss.min_level, boss.name));
        }
        let tokens = hunt.items.get(&boss.token_id).copied().unwrap_or(0);
        if tokens < boss.tokens_per_entry {
            return Err(format!("Not enough {} to enter {}", boss.token_name, boss.name));
        }
        if !hunt.in_center && hunt.hunt_slug.is_none() {
            return Err("Start from a regular hunt or the Pokémon Center".into());
        }
        let original = if hunt.in_center { None } else { hunt.hunt_slug.clone() };
        if original.as_ref().is_some_and(|slug|
            !hunt.catalog_ready || !hunt.hunts.iter().any(|entry| entry.slug == *slug)) {
            return Err("Current hunt is not confirmed in the server's travel catalog".into());
        }
        self.trip = Some(Trip {
            key: key.to_owned(), original: original.clone(), repeat,
            stage: Stage::Starting, confirmed: false, ended: false,
            stop_pending: false, recovering: false, dispatched_at: None,
            resume_stop: false, stop_requested_at: None,
        });
        self.view.original_hunt = original;
        self.view.warning = None;
        if hunt.in_center {
            self.view.phase = "At Pokémon Center; entering boss".into();
            navigator.boss(key.to_owned(), repeat, now);
        } else {
            self.view.phase = "Returning to Pokémon Center before boss entry".into();
            navigator.center(now);
        }
        Ok(())
    }
    fn cancel_pending_entry(
        &mut self, navigator: &mut HuntNavigator, hunt: &HuntView, now: Instant
    ) {
        let original = self.trip.as_ref().and_then(|trip| trip.original.clone());
        let center_sent = navigator.center_command_sent();
        navigator.cancel();
        match (original, hunt.in_center, center_sent) {
            (Some(slug), true, _) => {
                navigator.select(slug, now);
                if let Some(trip) = self.trip.as_mut() { trip.stage = Stage::Returning; }
                self.view.phase = "Boss cancelled; returning to saved hunt".into();
            }
            (Some(_), false, true) => {
                // An accepted Center command can finish after cancellation.
                // Keep the return target alive until the location settles.
                if let Some(trip) = self.trip.as_mut() {
                    trip.stage = Stage::Cancelling;
                    trip.stop_requested_at = Some(now);
                }
                self.view.phase = "Boss cancelled; checking Center travel".into();
            }
            _ => {
                self.trip = None;
                self.view.original_hunt = None;
                self.view.phase = "Boss request cancelled before entry".into();
            }
        }
    }

    pub fn stop(&mut self, navigator: &mut HuntNavigator,
                _hunt: &HuntView, now: Instant) -> Option<GameCommand> {
        if self.trip.is_none() && self.view.auto {
            self.view.phase = "Stopping server boss repetition".into();
            return self.view.auto_key.clone().map(|key|
                GameCommand::BossAuto { active: false, key });
        }
        if self.trip.as_ref()?.stage == Stage::Starting {
            self.cancel_pending_entry(navigator, _hunt, now);
            return None;
        }
        if matches!(self.trip.as_ref()?.stage, Stage::Cancelling | Stage::Returning) {
            return None;
        }
        let trip = self.trip.as_mut()?;
        trip.ended = true;
        // A Start that is waiting for confirmation may still be queued for a
        // Hunt Atlas-style retry. Stop must retire that destination first.
        navigator.cancel();
        if !trip.repeat { return None; }
        trip.stop_pending = true;
        trip.stop_requested_at = Some(now);
        self.view.phase = "Stopping boss repetition; waiting for the arena to clear".into();
        Some(GameCommand::BossAuto { active: false, key: trip.key.clone() })
    }
    pub fn leave(&mut self, navigator: &mut HuntNavigator,
                 hunt: &HuntView, now: Instant) -> Vec<GameCommand> {
        let mut commands = Vec::new();
        // Preserve pending Center state until cancel_pending_entry reads it.
        if self.trip.as_ref().is_some_and(|trip| trip.stage == Stage::Starting) {
            self.cancel_pending_entry(navigator, hunt, now);
            return commands;
        }
        if self.trip.as_ref().is_some_and(|trip|
            matches!(trip.stage, Stage::Cancelling | Stage::Returning)) {
            return commands;
        }
        navigator.cancel();
        if let Some(trip) = self.trip.as_mut() {
            trip.ended = true;
            if trip.repeat {
                commands.push(GameCommand::BossAuto { active: false, key: trip.key.clone() });
            }
        }
        if self.trip.is_none() && self.view.auto {
            if let Some(key) = self.view.auto_key.as_ref() {
                commands.push(GameCommand::BossAuto { active: false, key: key.clone() });
            }
        }
        commands.push(GameCommand::BossExit);
        self.view.phase = "Leaving boss arena; return to hunt pending".into();
        commands
    }
    fn record_observed_outcome(&mut self,key:&str,kind:&str,drops:&[BossDrop]){
        if self.observed_entry.as_deref()!=Some(key){return;}
        self.observed_entry=None;
        track_outcome(Arc::make_mut(&mut self.view.statistics).entry(key.into()).or_default(),kind,drops);
        if let Some(writer)=&self.writer{writer.observed_outcome(key,kind,drops);}
    }

    pub fn ingest(&mut self, frame: &Value) {
        self.view.tower.ingest(frame);
        self.view.raid.ingest(frame);
        if let Some(raw) = frame.get("estado").and_then(|s| s.get("servidorAgora"))
            .or_else(|| frame.get("servidorAgora")).and_then(Value::as_u64).filter(|v| *v > 0) {
            let ms = if (1_000_000_000..10_000_000_000).contains(&raw) {
                raw.saturating_mul(1000)
            } else { raw };
            self.view.server_clock = Some((ms, Instant::now()));
        }
        if let Some(mut run) = self.view.tower.take_completed() {
            run.finished_at = self.view.now_seconds();
            let runs = Arc::make_mut(&mut self.view.tower_runs);
            runs.push(run.clone());
            if runs.len() > 365 { runs.remove(0); }
            if let Some(writer) = &self.writer { writer.append_tower(run); }
        }
        if frame.get("t").and_then(Value::as_str) == Some("welcome") {
            self.view.server_victories = None;
            self.view.gallery=frame.get("bossesCatalogo").and_then(Value::as_array).into_iter().flatten()
                .filter_map(|row|Some(BossGalleryEntry{
                    key:row.get("key")?.as_str()?.to_owned(),
                    name:row.get("name").or_else(||row.get("nome")).and_then(Value::as_str)?.to_owned(),
                    species_id:BossEntry::species_id(row),
                })).collect();
            if let Some(available) = frame.get("bossesJogaveis").and_then(Value::as_array) {
                let gallery = frame.get("bossesCatalogo").and_then(Value::as_array);
                self.view.catalog = available.iter().filter_map(BossEntry::parse).map(|mut boss| {
                    // Current upstream sends type1/type2 on the playable
                    // boss record. Keep the gallery fallback because the
                    // browser client intentionally supports both shapes.
                    if let Some(meta) = gallery.and_then(|rows| rows.iter().find(|row|
                        row.get("key").and_then(Value::as_str) == Some(boss.key.as_str())
                    )) {
                        if boss.types.is_empty() {
                            boss.types = ["type1", "type2"].into_iter().filter_map(|field|
                                meta.get(field).and_then(Value::as_str)
                                    .map(str::trim).filter(|kind| !kind.is_empty())
                                    .map(str::to_ascii_uppercase)
                            ).collect();
                        }
                        if boss.species_id.is_none() {
                            boss.species_id = BossEntry::species_id(meta);
                        }
                        for field in ["drops", "dropsDetalhe"] {
                            let extra = BossCatalogDrop::parse_list(meta.get(field));
                            BossCatalogDrop::merge_missing(&mut boss.drops, &extra);
                        }
                        for field in ["dropsPorPremio", "dropsDetalhePorPremio"] {
                            let extra_map = BossCatalogDrop::parse_by_reward(meta.get(field));
                            for (reward, extra) in extra_map {
                                let entry = boss.drops_by_reward.entry(reward).or_default();
                                BossCatalogDrop::merge_missing(entry, &extra);
                            }
                        }
                    }
                    boss
                }).collect();
                self.view.catalog.sort_by_key(|boss|
                    (boss.region_order.unwrap_or(u8::MAX),
                     boss.trio_position.unwrap_or(u8::MAX)));
                self.view.catalog_ready = true;
            }
        }
        if frame.get("t").and_then(Value::as_str) == Some("market")
            && matches!(frame.get("aba").and_then(Value::as_str), Some("medias") | Some("itens"))
        {
            if let Some(medias) = frame.get("medias").and_then(Value::as_object) {
                let mut parsed = BTreeMap::new();
                for (id_str, entry) in medias {
                    let Ok(item_id) = id_str.parse::<u64>() else { continue; };
                    if item_id == 0 { continue; }
                    let orb = entry.get("orb");
                    let avg_gems = orb
                        .and_then(|o| o.get("media"))
                        .and_then(Value::as_f64)
                        .filter(|v| v.is_finite() && *v > 0.0);
                    let gem_units = orb
                        .and_then(|o| o.get("unidades"))
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    parsed.insert(item_id, RmtItemPrice { avg_gems, gem_units });
                }
                self.view.rmt_gem_prices = parsed;
                self.view.rmt_prices_ready = true;
                self.rmt_prices_fetched_at = Some(Instant::now());
            }
        }
        let prior_arena = self.view.arena.clone();
        if let Some(boss) = frame.get("estado").and_then(|state| state.get("boss")) {
            if let Some(victories) = boss.get("vitorias").and_then(Value::as_object) {
                self.view.server_victories = Some(victories.iter().filter_map(|(key, v)|
                    v.as_u64().map(|count| (key.clone(), count))).collect());
            }
            self.view.state_known = boss.is_object();
            self.view.auto = boss.get("auto").and_then(Value::as_bool).unwrap_or(false);
            self.view.auto_key = boss.get("autoKey").and_then(Value::as_str).map(str::to_owned);
            self.view.arena = boss.get("arena").and_then(|arena| arena.get("key"))
                .and_then(Value::as_str).map(str::to_owned);
            if self.view.arena.is_some() {
                self.view.cooldown_until = None;
            }
            if let Some(trip) = self.trip.as_mut() {
                if trip.stage == Stage::Running {
                    if trip.repeat {
                        if self.view.auto &&
                            self.view.auto_key.as_deref() == Some(trip.key.as_str()) {
                            trip.confirmed = true;
                        }
                        // A fresh authoritative boss state after Stop is enough
                        // to settle the request, even if Start was never acked.
                        if !self.view.auto && (trip.confirmed || trip.stop_pending) {
                            trip.ended = true;
                            trip.stop_pending = false;
                        }
                    } else if self.view.arena.as_deref() == Some(trip.key.as_str()) {
                        trip.confirmed = true;
                    }
                }
            }
        }
        // A terminal snapshot may already have cleared the arena before its
        // keyless event is consumed. Use the preceding arena only once.
        let mut prior_terminal_arena = if self.view.arena.is_none() { prior_arena } else { None };
        if let Some(events) = frame.get("ev").and_then(Value::as_array) {
            for event in events {
                match event.get("k").and_then(Value::as_str) {
                    Some("bossMorto") => {
                        // batalha events are newer than the last estado snapshot.
                        // If the server omits an immediate estado.boss delta after
                        // the encounter ends, retaining arena would make Overview
                        // report a boss fight indefinitely during a normal hunt.
                        let ended_key = event.get("key").and_then(Value::as_str);
                        let active_key = self.view.arena.clone().or_else(|| prior_terminal_arena.take());
                        let context_key = active_key.as_deref()
                            .or_else(|| self.trip.as_ref().map(|trip| trip.key.as_str()));
                        let matches_context = context_key.is_none() ||
                            ended_key.is_none_or(|key| context_key == Some(key));
                        if active_key.is_some() && matches_context {
                            self.view.arena = None;
                        }
                        // A delayed victory may contain legitimate loot, but must
                        // not change the active/requested encounter's cooldown.
                        if matches_context {
                            self.view.cooldown_until =
                                Some(Instant::now() + BOSS_NEXT_FIGHT_DELAY);
                        }
                        let drops = event.get("drops").and_then(Value::as_array)
                            .into_iter().flatten().filter_map(|drop| {
                                let item_id = drop.get("itemId")?.as_u64()?;
                                let quantity = drop.get("qtd")?.as_u64()?;
                                (item_id > 0 && quantity > 0)
                                    .then_some(BossDrop { item_id, quantity })
                            }).collect();
                        let entry = BossLoot {
                            at: self.view.now_seconds(),
                            key: ended_key.or(active_key.as_deref()).unwrap_or("").to_owned(),
                            boss: event.get("nome").and_then(Value::as_str)
                                .or_else(|| ended_key.or(active_key.as_deref()).and_then(|key|
                                    self.view.catalog.iter().find(|entry| entry.key == key).map(|entry| entry.name.as_str())))
                                .unwrap_or("Boss").to_owned(),
                            drops,
                        };
                        self.record_observed_outcome(&entry.key,"bossMorto",&entry.drops);
                        if frame.get("estado").and_then(|s|s.get("boss")).and_then(|s|s.get("vitorias")).is_none()
                            && !entry.key.is_empty() {
                            if let Some(victories)=self.view.server_victories.as_mut(){
                                let n=victories.entry(entry.key.clone()).or_default();*n=n.saturating_add(1);
                            }
                        }
                        record_victory(Arc::make_mut(&mut self.view.statistics), &entry);
                        let log = Arc::make_mut(&mut self.view.log);
                        log.push(entry.clone());
                        if log.len() > MAX_LOOT { log.remove(0); }
                        if let Some(writer) = &self.writer { writer.append(entry); }
                        if let Some(trip) = self.trip.as_mut() {
                            if matches_context && !trip.repeat && trip.stage == Stage::Running &&
                                trip.confirmed && ended_key.or(active_key.as_deref())
                                    == Some(trip.key.as_str()) {
                                trip.ended = true;
                            }
                        }
                    }
                    Some("bossPerdeu") | Some("bossSaiu") => {
                        let ended_key = event.get("key").and_then(Value::as_str);
                        let active_key = self.view.arena.clone().or_else(|| prior_terminal_arena.take());
                        let matches_arena = active_key.as_deref().is_some_and(|active|
                            ended_key.is_none_or(|key| key == active));
                        if active_key.is_some() && !matches_arena { continue; }
                        let matches_trip = self.trip.as_ref().is_some_and(|trip|
                            trip.stage == Stage::Running && trip.confirmed &&
                            ended_key.or(active_key.as_deref()) == Some(trip.key.as_str()));
                        if matches_arena { self.view.arena = None; }
                        if matches_arena || matches_trip || self.trip.is_none() {
                            self.view.cooldown_until =
                                Some(Instant::now() + BOSS_NEXT_FIGHT_DELAY);
                        }
                        if matches_trip {
                            if let Some(trip) = self.trip.as_mut() {
                                if !trip.repeat { trip.ended = true; }
                            }
                        }
                        if let Some(key)=ended_key.or(active_key.as_deref()){
                            self.record_observed_outcome(key,event.get("k").and_then(Value::as_str).unwrap_or(""),&[]);
                        }
                        if (matches_arena || matches_trip || self.trip.is_none()) &&
                            event.get("k").and_then(Value::as_str) == Some("bossPerdeu") {
                            if let Some(key) = ended_key.or(active_key.as_deref())
                                .filter(|key| !key.is_empty()) {
                                let stats = Arc::make_mut(&mut self.view.statistics)
                                    .entry(key.to_owned()).or_default();
                                stats.defeats = stats.defeats.saturating_add(1);
                                if let Some(writer) = &self.writer { writer.record_defeat(key); }
                            }
                        }
                    }
                    Some("bossEntrou") => {
                        prior_terminal_arena = None;
                        let key = event.get("key").and_then(Value::as_str);
                        let expected = self.view.arena.as_deref()
                            .or_else(|| self.trip.as_ref().map(|trip| trip.key.as_str()));
                        if expected.is_some() && key.is_some() && key != expected { continue; }
                        if event.get("retomada").and_then(Value::as_bool)!=Some(true) {
                            if let Some(key)=key.or(expected).map(str::to_owned) {
                                if self.observed_entry.as_deref()!=Some(key.as_str()) {
                                    if let Some((id,cost))=self.view.catalog.iter().find(|b|b.key==key)
                                        .map(|b|(b.token_id,b.tokens_per_entry)){
                                        track_entry(Arc::make_mut(&mut self.view.statistics).entry(key.clone()).or_default(),id,cost);
                                        if let Some(writer)=&self.writer{writer.observed_entry(&key,id,cost);}
                                        self.observed_entry=Some(key);
                                    }
                                }
                            }
                        }
                        self.view.cooldown_until = None;
                        if let Some(trip) = self.trip.as_mut() {
                            if trip.stage == Stage::Running &&
                                key.is_none_or(|key| key == trip.key) {
                                trip.confirmed = true;
                            }
                        }
                    }
                    Some("bossAuto") => {
                        if let Some(active) = event.get("ativo").and_then(Value::as_bool) {
                            self.view.auto = active;
                            if let Some(trip) = self.trip.as_mut() {
                                if trip.repeat && trip.stage == Stage::Running {
                                    if active { trip.confirmed = true; }
                                    else if trip.confirmed || trip.stop_pending {
                                        trip.ended = true;
                                        trip.stop_pending = false;
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    /// Boss entry is a two-step Hunt Atlas trip: reach Center first, then use
    /// the same navigator to enter the requested arena/repetition.
    pub fn next_action(&mut self, hunt: &HuntView,
                       navigator: &mut HuntNavigator, now: Instant) -> Option<GameCommand> {
        if self.trip.as_ref()?.recovering { return None; }

        if self.trip.as_ref().is_some_and(|trip| trip.resume_stop) {
            let trip = self.trip.as_mut().expect("trip still present");
            trip.resume_stop = false;
            // Fresh command, only after the new authenticated welcome confirms
            // the server is still repeating the same boss we were stopping.
            return Some(GameCommand::BossAuto { active:false, key:trip.key.clone() });
        }

        if let Some(key) = self.trip.as_ref()
            .filter(|trip| trip.confirmed)
            .map(|trip| trip.key.clone()) {
            navigator.confirm_boss(&key);
        }

        if self.trip.as_ref().is_some_and(|trip| trip.stage == Stage::Cancelling) {
            if hunt.in_center {
                let original = self.trip.as_ref().and_then(|trip| trip.original.clone());
                if let Some(original) = original {
                    navigator.select(original, now);
                    if let Some(trip) = self.trip.as_mut() { trip.stage = Stage::Returning; }
                    self.view.phase = "Boss cancelled; returning to saved hunt".into();
                }
            } else if self.trip.as_ref().and_then(|trip| trip.stop_requested_at)
                .is_some_and(|at| now.saturating_duration_since(at) >= Duration::from_secs(60)) {
                self.view.warning = Some("Cancelled boss Center travel was never confirmed".into());
                self.trip = None;
                self.view.original_hunt = None;
            }
            return None;
        }

        if self.trip.as_ref().is_some_and(|trip| trip.stage == Stage::Starting) {
            if navigator.give_up_failed() {
                self.view.warning = Some(
                    crate::native_hunt_navigation::GIVE_UP_FAILED_NOTICE.into());
                return None;
            }
            if !hunt.in_center {
                if !navigator.center_pending() {
                    navigator.center(now);
                }
                self.view.phase = "Returning to Pokémon Center before boss entry".into();
                return navigator.next_action(hunt, now);
            }
            if !navigator.boss_pending() {
                let trip = self.trip.as_ref().expect("trip still present");
                navigator.boss(trip.key.clone(), trip.repeat, now);
                self.view.phase = "At Pokémon Center; entering boss".into();
            }
        }

        let awaiting_entry = self.trip.as_ref().is_some_and(|trip|
            matches!(trip.stage, Stage::Starting | Stage::Running) &&
            !trip.confirmed && !trip.ended && !trip.stop_pending);
        if awaiting_entry {
            if self.view.cooldown_until.is_some_and(|until| until > now) {
                self.view.phase = "Waiting for boss cooldown".into();
                return None;
            }
            self.view.cooldown_until = None;
            let command = navigator.next_action(hunt, now)?;
            let (key, repeat) = match &command {
                GameCommand::BossEnter(key) => (key.as_str(), false),
                GameCommand::BossAuto { active: true, key } => (key.as_str(), true),
                _ => {
                    navigator.cancel();
                    self.view.warning = Some(
                        "Boss destination was replaced by another navigation request".into());
                    self.view.phase = "Boss entry cancelled".into();
                    self.trip = None;
                    self.view.original_hunt = None;
                    return None;
                }
            };
            let matches_trip = self.trip.as_ref().is_some_and(|trip|
                trip.key == key && trip.repeat == repeat);
            if !matches_trip {
                navigator.cancel();
                self.view.warning = Some(
                    "Boss destination no longer matches the active request".into());
                self.view.phase = "Boss entry cancelled".into();
                self.trip = None;
                self.view.original_hunt = None;
                return None;
            }

            let first_dispatch = self.trip.as_ref()
                .is_some_and(|trip| trip.dispatched_at.is_none());
            if first_dispatch {
                // Recheck only before the first actual send. Once accepted,
                // the token can disappear from inventory before the entry
                // event arrives, and that must not cancel a valid request.
                let allowed = self.view.catalog.iter().find(|boss| boss.key == key)
                    .is_some_and(|boss| hunt.trainer_level.unwrap_or(0) >= boss.min_level &&
                        hunt.items.get(&boss.token_id).copied().unwrap_or(0) >= boss.tokens_per_entry);
                if !allowed {
                    navigator.cancel();
                    self.view.warning = Some(
                        "Boss tokens or requirements changed before entry; request cancelled".into());
                    self.view.phase = "Boss entry cancelled".into();
                    self.trip = None;
                    self.view.original_hunt = None;
                    return None;
                }
                if let Some(trip) = self.trip.as_mut() {
                    trip.stage = Stage::Running;
                    trip.dispatched_at = Some(now);
                    self.view.phase = if trip.repeat {
                        "Starting boss farm from Pokémon Center".into()
                    } else {
                        "Starting boss fight from Pokémon Center".into()
                    };
                }
            }
            return Some(command);
        }

        let trip = self.trip.as_mut()?;
        if trip.stage == Stage::Running && trip.stop_pending &&
            trip.stop_requested_at.is_some_and(|at|
                now.saturating_duration_since(at) >= Duration::from_secs(20)) &&
            !self.view.auto && self.view.arena.is_none() && hunt.in_center {
            // A missing Stop event must not strand a trip forever when the
            // last authoritative state reports no repetition or arena.
            trip.stop_pending = false;
            self.view.warning = Some(
                "Boss Stop was not acknowledged; server currently reports no active boss".into()
            );
        }
        if trip.stage == Stage::Running && trip.ended && !trip.stop_pending &&
            !self.view.auto && hunt.in_center && self.view.arena.is_none() {
            if let Some(original) = trip.original.as_ref() {
                if !hunt.catalog_ready || !hunt.hunts.iter().any(|entry| entry.slug == *original) {
                    self.view.warning = Some("Original hunt is no longer available; return manually".into());
                    self.view.phase = "Boss run complete; return destination unavailable".into();
                    self.trip = None;
                    self.view.original_hunt = None;
                    return None;
                }
                navigator.select(original.clone(), now);
                trip.stage = Stage::Returning;
                self.view.phase = "Returning to saved hunt".into();
            } else {
                self.trip = None;
                self.view.original_hunt = None;
                self.view.phase = "Boss run complete at Pokémon Center".into();
            }
        }
        if let Some(trip) = self.trip.as_ref() {
            if trip.stage == Stage::Returning &&
                !hunt.in_center && hunt.hunt_slug == trip.original {
                self.trip = None;
                self.view.original_hunt = None;
                self.view.phase = "Boss run complete; original hunt restored".into();
            }
        }
        None
    }
    pub fn active(&self) -> bool { self.trip.is_some() }

    /// A disconnected socket never replays a boss-enter/start command. Keep
    /// only an already-started trip's return target until the new welcome
    /// establishes the server's current arena, auto state and location.
    pub fn on_disconnect(&mut self, _navigator: &HuntNavigator, _hunt: &HuntView) {
        if let Some(trip) = self.trip.as_mut() {
            if trip.stage == Stage::Starting {
                // The boss command is emitted only after this stage changes to
                // Running, so a disconnect here proves nothing was sent.
                self.trip = None;
                self.view.original_hunt = None;
                self.view.warning = Some(
                    "Boss request cancelled before entry because the connection dropped".into());
                self.view.phase = "Boss trip interrupted".into();
            } else {
                trip.recovering = true;
                self.view.warning = Some(
                    "Connection interrupted; verifying boss state before restoring saved hunt".into());
                self.view.phase = "Verifying boss state after reconnect".into();
            }
        }
        self.view.catalog_ready = false;
        self.view.state_known = false;
        self.view.server_victories = None;
        self.view.server_clock = None;
        self.view.tower.on_disconnect();
        self.view.raid = raid::RaidView::default();
        self.view.catalog.clear();
        self.view.gallery.clear();
        self.observed_entry=None;
        self.view.auto = false;
        self.view.auto_key = None;
        self.view.arena = None;
        self.view.cooldown_until = None;
        self.rmt_prices_requested_at = None;
    }

    /// Called ONLY after a fresh, authenticated welcome from the same socket
    /// owner. Resume passive monitoring or the final hunt return; never restart
    /// a battle or enable repetition on an unconfirmed network reconnection.
    pub fn recover_on_welcome(&mut self, hunt: &HuntView) {
        let Some(trip) = self.trip.as_mut() else { return; };
        if !trip.recovering { return; }
        trip.recovering = false;
        self.view.warning = None;
        if !self.view.state_known {
            self.view.warning = Some(
                "Server boss state unavailable after reconnect; return requires manual review".into());
            self.trip = None;
            self.view.original_hunt = None;
            self.view.phase = "Boss trip interrupted".into();
            return;
        }
        if self.view.auto {
            if self.view.auto_key.as_deref() != Some(trip.key.as_str()) {
                self.view.warning = Some(
                    "Another boss repetition is active; saved hunt return was cancelled".into());
                self.trip = None;
                self.view.original_hunt = None;
                self.view.phase = "Boss trip interrupted".into();
                return;
            }
            trip.stage = Stage::Running;
            trip.confirmed = true;
            trip.resume_stop = trip.stop_pending;
            trip.ended = trip.stop_pending;
            self.view.phase = if trip.resume_stop {
                "Stopping boss repetition after reconnect".into()
            } else {
                "Server boss repetition resumed after reconnect".into()
            };
        } else if let Some(arena) = self.view.arena.as_deref() {
            if arena != trip.key.as_str() {
                self.view.warning = Some(
                    "Another boss encounter is active; saved hunt return was cancelled".into());
                self.trip = None;
                self.view.original_hunt = None;
                self.view.phase = "Boss trip interrupted".into();
                return;
            }
            trip.stage = Stage::Running;
            trip.confirmed = true;
            // The server is no longer repeating. Wait for the existing arena
            // to clear, even if its victory/loss event occurred while offline.
            trip.ended = true;
            trip.stop_pending = false;
            self.view.phase = "Waiting for boss encounter after reconnect".into();
        } else if hunt.in_center {
            trip.stage = Stage::Running;
            trip.ended = true;
            trip.stop_pending = false;
            self.view.phase = "Restoring saved hunt after reconnect".into();
        } else if trip.original.as_deref() == hunt.hunt_slug.as_deref()
            && trip.original.is_some() {
            self.trip = None;
            self.view.original_hunt = None;
            self.view.phase = "Original hunt already restored after reconnect".into();
        } else {
            self.trip = None;
            self.view.original_hunt = None;
            self.view.warning = Some(
                "Game location changed during reconnection; automatic return cancelled".into());
            self.view.phase = "Boss trip interrupted".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use crate::native_hunts::HuntEntry;
    fn manager() -> BossManager {
        let mut manager = BossManager {
            view: BossView::default(),
            trip: None,
            writer: None,
            observed_entry: None,
            rmt_prices_fetched_at: None,
            rmt_prices_requested_at: None,
        };
        manager.ingest(&json!({"t":"welcome","bossesJogaveis":[{
            "key":"bronze","nome":"Bronze Boss",
            "minNivelTreinador":20,
            "entrada":{"itemId":500,"qtd":2,"nome":"Bronze Boss Token"}
        }],"estado":{"boss":{"auto":false,"arena":null}}}));
        manager
    }
    fn hunt() -> HuntView {
        let mut view = HuntView::default();
        view.hunt_slug = Some("bulbasaur".into());
        view.hunts = Arc::new(vec![HuntEntry { slug: "bulbasaur".into(), ..Default::default() }]);
        view.catalog_ready = true;
        view.trainer_level = Some(22);
        view.items = Arc::new([(500,5)].into());
        view
    }
    #[test]
    fn playable_boss_types_use_server_payload_and_catalog_fallback() {
        let mut direct=manager();
        direct.ingest(&json!({"t":"welcome","bossesJogaveis":[{
            "key":"kyogre","nome":"Kyogre","type1":"water",
            "entrada":{"itemId":500,"qtd":1}
        }],"estado":{"boss":{"auto":false,"arena":null}}}));
        assert_eq!(direct.view.catalog[0].types,vec!["WATER"]);

        let mut fallback=manager();
        fallback.ingest(&json!({"t":"welcome",
            "bossesCatalogo":[{"key":"regice","type1":"ICE"}],
            "bossesJogaveis":[{
                "key":"regice","nome":"Regice",
                "entrada":{"itemId":500,"qtd":1}
            }],"estado":{"boss":{"auto":false,"arena":null}}}));
        assert_eq!(fallback.view.catalog[0].types,vec!["ICE"]);
    }

    #[test]
    fn catalog_preserves_additional_detailed_rewards_and_team_level() {
        let entry = BossEntry::parse(&json!({
            "key":"articuno", "minNivelTreinador":300, "teamLevel":600,
            "entrada":{"itemId":70000,"qtd":1},
            "drops":[{"itemId":1}],
            "dropsDetalhe":[{"itemId":1,"chance":0.5},{"itemId":2,"chance":0.25}]
        })).unwrap();
        assert_eq!(entry.drops.len(), 2);
        assert_eq!(entry.drops[0].chance, Some(0.5));
        let mut hunt = HuntView::default();
        hunt.roster_ready = true;
        hunt.pokemon_roster = Arc::new(vec![crate::native_hunts::PokemonInfo {
            level:300, slot:Some(0), ..Default::default()
        }]);
        assert_eq!(entry.team_strength(&hunt), Some(0.5));
        assert_eq!(entry.fight_level(), 300);
    }

    #[test]
    fn observed_entries_include_abandoned_runs_without_mixing_legacy_loot(){
        let mut manager=manager();
        manager.ingest(&json!({"ev":[{"k":"bossEntrou","key":"bronze"},{"k":"bossEntrou","key":"bronze"}]}));
        manager.ingest(&json!({"ev":[{"k":"bossSaiu","key":"bronze"}]}));
        let stats=&manager.view.statistics["bronze"];
        assert_eq!(stats.observed_entries,1);
        assert_eq!(stats.observed_tokens.get(&500),Some(&2));
        assert_eq!(stats.observed_exits,1);
        assert_eq!(manager.view.win_rate("bronze"),Some(0.0));
    }
    #[test]
    fn lifetime_victories_are_separate_from_local_journal() {
        let mut manager = manager();
        manager.ingest(&json!({"estado":{"boss":{"vitorias":{"bronze":42},"auto":false,"arena":null}}}));
        assert_eq!(manager.view.server_victories.as_ref().unwrap().get("bronze"), Some(&42));
        assert!(manager.view.statistics.is_empty());
        manager.ingest(&json!({"estado":{"boss":{"auto":false,"arena":null}}}));
        assert_eq!(manager.view.server_victories.as_ref().unwrap().get("bronze"), Some(&42));
    }

    #[test]
    fn boss_team_penalty_matches_upstream_formula() {
        let boss=BossEntry::parse(&json!({
            "key":"articuno","nome":"Articuno","equipeIdeal":5,
            "entrada":{"itemId":500,"qtd":1}
        })).unwrap();
        let mut hunt=HuntView::default();
        assert_eq!(boss.damage_multiplier(&hunt),None,
            "partial roster must not invent a team penalty");

        hunt.roster_ready=true;
        hunt.pokemon_roster=Arc::new((0..5).map(|slot|
            crate::native_hunts::PokemonInfo {
                level:300, slot:Some(slot), ..Default::default()
            }).collect());
        assert!((boss.team_strength(&hunt).unwrap()-5.0).abs()<1e-9);
        assert!((boss.damage_multiplier(&hunt).unwrap()-1.0).abs()<1e-9);

        hunt.pokemon_roster=Arc::new((0..4).map(|slot|
            crate::native_hunts::PokemonInfo {
                level:300, slot:Some(slot), ..Default::default()
            }).collect());
        assert!((boss.damage_multiplier(&hunt).unwrap()-3.0).abs()<1e-9);

        hunt.pokemon_roster=Arc::new(vec![
            crate::native_hunts::PokemonInfo {
                level:300, slot:Some(0), ..Default::default()
            },
            crate::native_hunts::PokemonInfo {
                level:150, slot:Some(1), ..Default::default()
            },
        ]);
        assert!((boss.team_strength(&hunt).unwrap()-1.5).abs()<1e-9);
        let expected=3.0_f64.powf(3.5);
        assert!((boss.damage_multiplier(&hunt).unwrap()-expected).abs()<1e-9);
    }

    #[test]
    fn legendary_boss_rewards_follow_upstream_brasilia_daily_rotation() {
        let parse = |key: &str| BossEntry::parse(&json!({
            "key":key,
            "entrada":{"itemId":500,"qtd":1}
        })).expect("playable legendary boss");

        let articuno = parse("articuno");
        let moltres = parse("moltres");
        let zapdos = parse("zapdos");
        // The upstream seasonal date changes to 2026-11-17 at
        // 2026-11-16 18:00 Brasília (21:00 UTC).
        const START: u64 = 1_794_862_800;

        // The previous reward day remains active through 17:59:59 Brasília.
        assert_eq!(articuno.reward_at(START - 1), Some("mega"));
        assert_eq!(articuno.reward_at(START), Some("tm"));
        assert_eq!(moltres.reward_at(START), Some("mega"));
        assert_eq!(zapdos.reward_at(START), Some("tickets"));

        // Position zero rotates backwards through the same three rewards.
        assert_eq!(articuno.reward_at(START + 86_400), Some("tickets"));
        assert_eq!(moltres.reward_at(START + 86_400), Some("tm"));
        assert_eq!(zapdos.reward_at(START + 86_400), Some("mega"));
        assert_eq!(articuno.reward_at(START + 172_800), Some("mega"));
    }

    #[test]
    fn boss_level_and_region_metadata_follow_v14087_contract() {
        let boss=BossEntry::parse(&json!({
            "key":"articuno","nome":"Articuno",
            "entrada":{"itemId":500,"qtd":1}
        })).expect("playable boss");
        assert_eq!(boss.fight_level(),300,
            "boss combat level is now fixed to the region requirement");
        assert_eq!(boss.region.as_deref(),Some("kanto"));
        assert_eq!(boss.trio.as_deref(),Some("Legendary Birds Trio"));
        assert_eq!(boss.reward.as_deref(),Some("tm"));
        assert_eq!(boss.region_order,Some(0));
        assert_eq!(boss.trio_position,Some(0));

        let mega=BossEntry::parse(&json!({
            "key":"moltres","minNivelTreinador":300,
            "entrada":{"itemId":500,"qtd":1}
        })).unwrap();
        let tickets=BossEntry::parse(&json!({
            "key":"fezandipiti","minNivelTreinador":179500,
            "entrada":{"itemId":500,"qtd":1}
        })).unwrap();
        assert_eq!(mega.reward.as_deref(),Some("mega"));
        assert_eq!(mega.trio_position,Some(1));
        assert_eq!(tickets.region.as_deref(),Some("paldea"));
        assert_eq!(tickets.reward.as_deref(),Some("tickets"));
        assert_eq!(tickets.trio_position,Some(2));
        assert_eq!(tickets.fight_level(),179_500);
    }

    #[test]
    fn controller_queues_entry_until_the_ten_second_boss_gap_expires() {
        let mut manager = manager();
        let mut navigator = HuntNavigator::default();
        manager.ingest(&json!({"ev":[{
            "k":"bossMorto","key":"previous","nome":"Previous","drops":[]
        }]}));
        let now = Instant::now();
        let mut view = hunt();
        view.in_center = true;
        manager.start("bronze", false, &view, &mut navigator, now).unwrap();
        assert!(manager.next_action(&view, &mut navigator, now).is_none());
        assert_eq!(manager.view.phase,"Waiting for boss cooldown");
        assert!(matches!(
            manager.next_action(&view, &mut navigator, now + Duration::from_secs(11)),
            Some(GameCommand::BossEnter(key)) if key == "bronze"
        ));
    }

    #[test]
    fn terminal_boss_events_clear_stale_arena_without_clobbering_a_new_fight() {
        let mut manager = manager();
        manager.ingest(&json!({"t":"estado","estado":{"boss":{
            "auto":false,"arena":{"key":"bronze"}
        }}}));
        assert_eq!(manager.view.arena.as_deref(), Some("bronze"));

        // A delayed terminal event from another boss must not erase a newer
        // encounter, but the matching terminal event must immediately retire it.
        manager.ingest(&json!({"t":"batalha","ev":[{
            "k":"bossMorto","key":"other","nome":"Other","drops":[]
        }]}));
        assert_eq!(manager.view.arena.as_deref(), Some("bronze"));
        manager.ingest(&json!({"t":"batalha","ev":[{
            "k":"bossMorto","key":"bronze","nome":"Bronze Boss","drops":[]
        }]}));
        assert_eq!(manager.view.arena, None);

        manager.ingest(&json!({"t":"estado","estado":{"boss":{
            "auto":false,"arena":{"key":"bronze"}
        }}}));
        manager.ingest(&json!({"t":"batalha","ev":[{"k":"bossPerdeu"}]}));
        assert_eq!(manager.view.arena, None,
            "a terminal event without a key still ends the current encounter");

        manager.ingest(&json!({"t":"estado","estado":{"boss":{
            "auto":false,"arena":{"key":"bronze"}
        }}}));
        manager.ingest(&json!({"t":"batalha","ev":[{
            "k":"bossSaiu","key":"bronze"
        }]}));
        assert_eq!(manager.view.arena, None);
    }

    #[test]
    fn farm_routes_through_center_and_restores_exact_hunt() {
        let mut m = manager();
        let mut nav = HuntNavigator::default();
        let now = Instant::now();
        let mut h = hunt();
        m.start("bronze", true, &h, &mut nav, now).unwrap();
        assert!(matches!(m.next_action(&h, &mut nav, now), Some(GameCommand::Center)));
        h.in_center = true;
        nav.observe(&json!({"t":"estado","estado":{"noCentro":true}}), &h, now);
        assert!(matches!(m.next_action(&h, &mut nav, now),
            Some(GameCommand::BossAuto { active:true, .. })));
        m.ingest(&json!({"t":"estado","estado":{"boss":{"auto":true,
            "autoKey":"bronze","arena":{"key":"bronze"}}}}));
        m.ingest(&json!({"t":"batalha","ev":[{"k":"bossAuto","ativo":false}]}));
        m.ingest(&json!({"t":"estado","estado":{"boss":{"auto":false,"arena":null}}}));
        h.in_center = true;
        m.next_action(&h, &mut nav, now);
        assert_eq!(m.view.phase,"Returning to saved hunt");
        assert!(matches!(nav.next_action(&h, now), Some(GameCommand::Hunt(slug)) if slug=="bulbasaur"));
        h.in_center = false;
        m.next_action(&h, &mut nav, now);
        assert!(!m.active());
    }
    #[test]
    fn validates_unlocked_tokens_and_rejects_nonplayable_bosses() {
        let mut m = manager();
        let mut nav = HuntNavigator::default();
        let now = Instant::now();
        let mut h = hunt();
        assert!(m.start("missing", true, &h, &mut nav, now).is_err());
        h.items = Arc::new([(500,1)].into());
        assert!(m.start("bronze", true, &h, &mut nav, now).is_err());
        h.items = Arc::new([(500,5)].into());
        h.trainer_level = Some(10);
        assert!(m.start("bronze", true, &h, &mut nav, now).is_err());
        assert!(!m.active());
    }
    #[test]
    fn stop_waits_for_server_confirmation_before_returning() {
        let mut manager = manager();
        let mut nav = HuntNavigator::default();
        let now = Instant::now();
        let mut state = hunt();
        state.in_center = true;
        manager.start("bronze", true, &state, &mut nav, now).unwrap();
        assert!(matches!(manager.next_action(&state, &mut nav, now),
            Some(GameCommand::BossAuto { active:true, .. })));
        assert!(matches!(manager.stop(&mut nav, &state, now),
            Some(GameCommand::BossAuto { active:false, .. })));
        manager.next_action(&state, &mut nav, now);
        assert!(manager.active(), "must not return before the server stops");
        manager.ingest(&json!({"t":"batalha","ev":[{"k":"bossAuto","ativo":false}]}));
        manager.next_action(&state, &mut nav, now);
        assert!(!manager.active(), "center-started farm should finish after server ack");
    }
    #[test]
    fn leaving_external_server_repeat_disables_it_before_exit() {
        let mut manager = manager();
        let mut nav = HuntNavigator::default();
        manager.ingest(&json!({"t":"estado","estado":{"boss":{
            "auto":true,"autoKey":"bronze","arena":{"key":"bronze"}}}}));
        let commands = manager.leave(&mut nav, &hunt(), Instant::now());
        assert!(matches!(commands.first(),
            Some(GameCommand::BossAuto { active:false, .. })));
        assert!(matches!(commands.last(),Some(GameCommand::BossExit)));
    }
    #[test]
    fn return_after_socket_reconnect_never_restarts_boss() {
        let mut manager = manager();
        let mut nav = HuntNavigator::default();
        let now = Instant::now();
        let mut view = hunt();
        manager.start("bronze", true, &view, &mut nav, now).unwrap();
        view.in_center = true;
        assert!(matches!(manager.next_action(&view, &mut nav, now),
            Some(GameCommand::BossAuto {active:true,..})));
        manager.ingest(&json!({"t":"estado","estado":{"boss":{
            "auto":true,"autoKey":"bronze","arena":{"key":"bronze"}}}}));
        manager.on_disconnect(&nav, &view);
        assert!(manager.active());
        assert!(manager.next_action(&view, &mut nav, now).is_none());

        // Farm ended while offline. The new socket's full welcome is the
        // first authoritative evidence that returning is now safe.
        manager.ingest(&json!({"t":"welcome","bossesJogaveis":[{
            "key":"bronze","nome":"Bronze Boss",
            "entrada":{"itemId":500,"qtd":2,"nome":"Bronze Boss Token"}
        }],"estado":{"boss":{"auto":false,"arena":null}}}));
        let mut fresh = HuntNavigator::default();
        manager.recover_on_welcome(&view);
        assert!(manager.next_action(&view, &mut fresh, now).is_none());
        assert!(matches!(fresh.next_action(&view, now),
            Some(GameCommand::Hunt(slug)) if slug=="bulbasaur"));
        view.in_center = false;
        manager.next_action(&view, &mut fresh, now);
        assert!(!manager.active());
    }

    #[test]
    fn reconnect_while_auto_running_only_monitors_existing_server_farm() {
        let mut manager = manager();
        let mut nav = HuntNavigator::default();
        let now = Instant::now();
        let mut view = hunt();
        view.in_center = true;
        manager.start("bronze", true, &view, &mut nav, now).unwrap();
        assert!(matches!(manager.next_action(&view, &mut nav, now),
            Some(GameCommand::BossAuto {active:true,..})));
        manager.on_disconnect(&nav, &view);
        manager.ingest(&json!({"t":"welcome","bossesJogaveis":[{
            "key":"bronze","nome":"Bronze Boss",
            "entrada":{"itemId":500,"qtd":2,"nome":"Bronze Boss Token"}
        }],"estado":{"boss":{"auto":true,"autoKey":"bronze",
            "arena":{"key":"bronze"}}}}));
        let mut fresh = HuntNavigator::default();
        manager.recover_on_welcome(&view);
        assert!(manager.active());
        assert!(manager.next_action(&view, &mut fresh, now).is_none());
        manager.ingest(&json!({"t":"batalha","ev":[{"k":"bossAuto","ativo":false}]}));
        manager.ingest(&json!({"t":"estado","estado":{"boss":{
            "auto":false,"arena":null}}}));
        manager.next_action(&view, &mut fresh, now);
        assert!(!manager.active(), "a trip started at center should finish there");
    }

    #[test]
    fn requested_stop_survives_reconnect_without_restarting_farm() {
        let mut manager = manager();
        let mut navigator = HuntNavigator::default();
        let now = Instant::now();
        let mut view = hunt();
        view.in_center = true;
        manager.start("bronze", true, &view, &mut navigator, now).unwrap();
        assert!(matches!(manager.next_action(&view, &mut navigator, now),
            Some(GameCommand::BossAuto {active:true,..})));
        manager.ingest(&json!({"t":"estado","estado":{"boss":{
            "auto":true,"autoKey":"bronze","arena":{"key":"bronze"}}}}));
        assert!(matches!(manager.stop(&mut navigator, &view, now),
            Some(GameCommand::BossAuto {active:false,..})));
        manager.on_disconnect(&navigator, &view);
        manager.ingest(&json!({"t":"welcome","bossesJogaveis":[{
            "key":"bronze","nome":"Bronze Boss",
            "entrada":{"itemId":500,"qtd":2,"nome":"Bronze Boss Token"}
        }],"estado":{"boss":{"auto":true,"autoKey":"bronze",
            "arena":{"key":"bronze"}}}}));
        let mut fresh = HuntNavigator::default();
        manager.recover_on_welcome(&view);
        assert!(matches!(manager.next_action(&view, &mut fresh, now),
            Some(GameCommand::BossAuto {active:false,..})));
        assert!(manager.next_action(&view, &mut fresh, now).is_none());
        manager.ingest(&json!({"t":"batalha","ev":[{"k":"bossAuto","ativo":false}]}));
        manager.ingest(&json!({"t":"estado","estado":{"boss":{
            "auto":false,"arena":null}}}));
        manager.next_action(&view, &mut fresh, now);
        assert!(!manager.active());
    }

    #[test]
    fn lost_connection_before_boss_dispatch_cancels_pending_entry() {
        let mut manager = manager();
        let mut nav = HuntNavigator::default();
        let now = Instant::now();
        let mut view = hunt();
        manager.start("bronze", true, &view, &mut nav, now).unwrap();
        manager.on_disconnect(&nav, &view);
        view.in_center = true;
        manager.recover_on_welcome(&view);
        assert!(manager.next_action(&view, &mut nav, now).is_none());
        assert!(!manager.active());
    }

    #[test]
    fn disconnect_after_boss_dispatch_still_restores_saved_hunt() {
        let mut manager = manager();
        let mut nav = HuntNavigator::default();
        let now = Instant::now();
        let mut view = hunt();
        manager.start("bronze", true, &view, &mut nav, now).unwrap();
        assert!(matches!(manager.next_action(&view, &mut nav, now),
            Some(GameCommand::Center)));
        view.in_center = true;
        nav.observe(&json!({"t":"estado","estado":{"noCentro":true}}), &view, now);
        assert!(matches!(manager.next_action(&view, &mut nav, now),
            Some(GameCommand::BossAuto {active:true,..})));
        manager.on_disconnect(&nav, &view);
        assert!(manager.active());
        view.in_center = true;
        manager.ingest(&json!({"t":"welcome","bossesJogaveis":[{
            "key":"bronze","nome":"Bronze Boss",
            "entrada":{"itemId":500,"qtd":2,"nome":"Bronze Boss Token"}
        }],"estado":{"boss":{"auto":false,"arena":null}}}));
        let mut fresh = HuntNavigator::default();
        manager.recover_on_welcome(&view);
        assert!(manager.next_action(&view, &mut fresh, now).is_none());
        assert!(matches!(fresh.next_action(&view, now),
            Some(GameCommand::Hunt(slug)) if slug == "bulbasaur"));
        view.in_center = false;
        manager.next_action(&view, &mut fresh, now);
        assert!(!manager.active());
    }

    #[test]
    fn one_off_boss_victory_must_match_requested_boss() {
        let mut manager = manager();
        let mut nav = HuntNavigator::default();
        let now = Instant::now();
        let mut view = hunt();
        view.in_center = true;
        manager.start("bronze", false, &view, &mut nav, now).unwrap();
        assert!(matches!(manager.next_action(&view, &mut nav, now),
            Some(GameCommand::BossEnter(_))));
        manager.ingest(&json!({"t":"batalha","ev":[{"k":"bossMorto",
            "key":"other","nome":"Other Boss","drops":[]}]}));
        assert!(manager.active());
        assert!(!manager.trip.as_ref().unwrap().ended);
        manager.ingest(&json!({"t":"batalha","ev":[{"k":"bossEntrou","key":"bronze"}]}));
        manager.ingest(&json!({"t":"batalha","ev":[{"k":"bossMorto",
            "key":"bronze","nome":"Bronze Boss","drops":[]}]}));
        assert!(manager.trip.as_ref().unwrap().ended);
    }

    #[test]
    fn token_balance_is_rechecked_after_center_before_boss_entry() {
        let mut manager = manager();
        let mut navigator = HuntNavigator::default();
        let now = Instant::now();
        let mut view = hunt();
        manager.start("bronze", true, &view, &mut navigator, now).unwrap();
        assert!(matches!(manager.next_action(&view, &mut navigator, now),
            Some(GameCommand::Center)));
        view.in_center = true;
        navigator.observe(&json!({"t":"estado","estado":{"noCentro":true}}), &view, now);
        view.items = Arc::new([(500,0)].into());
        assert!(manager.next_action(&view, &mut navigator, now).is_none());
        assert_eq!(manager.view.phase, "Boss entry cancelled");
        assert!(!manager.active());
        assert!(navigator.next_action(&view, now).is_none());
    }
    #[test]
    fn unconfirmed_boss_start_retries_like_hunt_atlas() {
        let mut manager = manager();
        let mut navigator = HuntNavigator::default();
        let now = Instant::now();
        let mut view = hunt();
        view.in_center = true;
        manager.start("bronze", true, &view, &mut navigator, now).unwrap();
        assert!(matches!(manager.next_action(&view, &mut navigator, now),
            Some(GameCommand::BossAuto {active:true,..})));
        assert!(manager.next_action(&view, &mut navigator,
            now + Duration::from_millis(100)).is_none(),
            "the shared navigator must respect the Hunt Atlas retry cadence");
        assert!(matches!(manager.next_action(&view, &mut navigator,
            now + Duration::from_millis(350)),
            Some(GameCommand::BossAuto {active:true,..})));
        assert!(matches!(manager.next_action(&view, &mut navigator,
            now + Duration::from_secs(20)),
            Some(GameCommand::BossAuto {active:true,..})),
            "an unconfirmed boss destination keeps retrying just like a hunt change");
        assert!(manager.active());
    }
    #[test]
    fn cancel_before_boss_dispatch_does_not_leave_a_trip_running() {
        let mut manager = manager();
        let mut nav = HuntNavigator::default();
        let now = Instant::now();
        let view = hunt();
        manager.start("bronze", true, &view, &mut nav, now).unwrap();
        assert!(manager.stop(&mut nav, &view, now).is_none());
        assert!(!manager.active());
        assert!(nav.next_action(&view, now).is_none());
    }

    #[test]
    fn boss_center_leg_retries_on_hunt_atlas_cadence() {
        let mut manager = manager();
        let mut nav = HuntNavigator::default();
        let at = Instant::now();
        let view = hunt();
        manager.start("bronze", true, &view, &mut nav, at).unwrap();
        assert!(matches!(manager.next_action(&view, &mut nav, at),
            Some(GameCommand::Center)));
        assert!(manager.next_action(&view, &mut nav,
            at + Duration::from_millis(100)).is_none());
        assert!(matches!(manager.next_action(&view, &mut nav,
            at + Duration::from_millis(350)), Some(GameCommand::Center)));
    }

    #[test]
    fn published_boss_view_identifies_pending_destination_and_mode() {
        let mut manager = manager();
        let mut nav = HuntNavigator::default();
        let at = Instant::now();
        let view = hunt();
        let shared = Arc::new(Mutex::new(BossView::default()));
        manager.start("bronze", false, &view, &mut nav, at).unwrap();
        manager.publish(&shared);
        let published = shared.lock().unwrap().clone();
        assert_eq!(published.request_key.as_deref(), Some("bronze"));
        assert_eq!(published.request_repeat, Some(false));
        assert!(published.busy);
    }

    #[test]
    fn boss_start_waits_on_the_same_switch_gate_as_hunt_atlas() {
        let mut manager = manager();
        let mut nav = HuntNavigator::default();
        let at = Instant::now();
        let view = hunt();
        nav.observe(&json!({"t":"estado","estado":{
            "servidorAgora":1000000,
            "centroLivreEm":1003000,
            "trocaHuntLivreEm":1000000
        }}), &view, at);
        manager.start("bronze", true, &view, &mut nav, at).unwrap();
        assert!(manager.next_action(&view, &mut nav, at).is_none());
        assert!(manager.next_action(&view, &mut nav,
            at + Duration::from_millis(2999)).is_none());
        assert!(matches!(manager.next_action(&view, &mut nav,
            at + Duration::from_millis(3000)), Some(GameCommand::Center)));
    }

    #[test]
    fn blocked_boss_trip_gives_up_after_one_minute_then_enters_from_center() {
        let mut manager = manager();
        let mut nav = HuntNavigator::default();
        let at = Instant::now();
        let mut view = hunt();
        nav.observe(&json!({"t":"estado","estado":{
            "servidorAgora":1000000,
            "centroLivreEm":1100000,
            "trocaHuntLivreEm":1000000
        }}), &view, at);
        manager.start("bronze", true, &view, &mut nav, at).unwrap();
        assert!(manager.next_action(&view, &mut nav,
            at + Duration::from_secs(59)).is_none());
        assert!(matches!(manager.next_action(&view, &mut nav,
            at + Duration::from_secs(60)), Some(GameCommand::GiveUp)));

        view.in_center = true;
        nav.observe(&json!({"t":"estado","estado":{"noCentro":true}}),
            &view, at + Duration::from_secs(61));
        assert!(matches!(manager.next_action(&view, &mut nav,
            at + Duration::from_secs(61)),
            Some(GameCommand::BossAuto {active:true,..})));
    }

    #[test]
    fn stopping_boss_after_center_arrival_restores_original_hunt() {
        let mut m = manager();
        let mut nav = HuntNavigator::default();
        let now = Instant::now();
        let mut h = hunt();
        m.start("bronze", true, &h, &mut nav, now).unwrap();
        h.in_center = true;
        nav.observe(&json!({"t":"estado","estado":{"noCentro":true}}), &h, now);
        assert!(m.stop(&mut nav, &h, now).is_none());
        assert!(m.active());
        assert!(matches!(nav.next_action(&h, now),
            Some(GameCommand::Hunt(slug)) if slug == "bulbasaur"));
        h.in_center = false;
        m.next_action(&h, &mut nav, now);
        assert!(!m.active());
    }
    #[test]
    fn leave_before_boss_entry_restores_original_hunt() {
        let mut m = manager();
        let mut nav = HuntNavigator::default();
        let now = Instant::now();
        let mut h = hunt();
        m.start("bronze", true, &h, &mut nav, now).unwrap();
        h.in_center = true;
        assert!(m.leave(&mut nav, &h, now).is_empty());
        assert!(matches!(nav.next_action(&h, now),
            Some(GameCommand::Hunt(slug)) if slug == "bulbasaur"));
    }
    #[test]
    fn cancelling_after_center_command_waits_for_center_then_returns() {
        let mut m = manager();
        let mut nav = HuntNavigator::default();
        let now = Instant::now();
        let mut h = hunt();
        m.start("bronze", true, &h, &mut nav, now).unwrap();
        assert!(matches!(m.next_action(&h, &mut nav, now), Some(GameCommand::Center)));
        assert!(m.stop(&mut nav, &h, now).is_none());
        assert!(m.active(), "pending center arrival still needs restoration");
        assert!(m.next_action(&h, &mut nav, now).is_none());
        h.in_center = true;
        m.next_action(&h, &mut nav, now);
        assert!(matches!(nav.next_action(&h, now),
            Some(GameCommand::Hunt(slug)) if slug == "bulbasaur"));
        h.in_center = false;
        m.next_action(&h, &mut nav, now);
        assert!(!m.active());
    }
    #[test]
    fn canceled_pending_boss_request_never_emits_a_start() {
        let mut manager = manager();
        let mut nav = HuntNavigator::default();
        let at = Instant::now();
        let view = hunt();
        nav.observe(&json!({"t":"estado","estado":{
            "servidorAgora":1000000,
            "centroLivreEm":1003000,
            "trocaHuntLivreEm":1000000
        }}), &view, at);
        manager.start("bronze", true, &view, &mut nav, at).unwrap();
        assert!(manager.next_action(&view, &mut nav, at).is_none());
        assert!(manager.stop(&mut nav, &view, at).is_none());
        assert!(!manager.active());
        assert!(manager.next_action(&view, &mut nav,
            at + Duration::from_secs(3)).is_none());
    }

    #[test]
    fn stop_state_without_start_ack_finishes_when_server_is_inactive() {
        let mut manager = manager();
        let mut nav = HuntNavigator::default();
        let now = Instant::now();
        let mut view = hunt();
        view.in_center = true;
        manager.start("bronze", true, &view, &mut nav, now).unwrap();
        assert!(matches!(manager.next_action(&view, &mut nav, now),
            Some(GameCommand::BossAuto { active: true, .. })));
        assert!(matches!(manager.stop(&mut nav, &view, now),
            Some(GameCommand::BossAuto { active: false, .. })));
        manager.ingest(&json!({"t":"estado","estado":{"boss":{"auto":false,"arena":null}}}));
        manager.next_action(&view, &mut nav, now);
        assert!(!manager.active(), "authoritative inactive state must settle Stop");
    }

    #[test]
    fn stop_without_event_times_out_only_if_server_is_inactive() {
        let mut manager = manager();
        let mut nav = HuntNavigator::default();
        let now = Instant::now();
        let mut view = hunt();
        view.in_center = true;
        manager.start("bronze", true, &view, &mut nav, now).unwrap();
        manager.next_action(&view, &mut nav, now);
        manager.stop(&mut nav, &view, now);
        manager.next_action(&view, &mut nav, now + Duration::from_secs(19));
        assert!(manager.active());
        manager.next_action(&view, &mut nav, now + Duration::from_secs(20));
        assert!(!manager.active());
        assert!(manager.view.warning.as_deref().unwrap_or("").contains("not acknowledged"));
    }

    #[test]
    fn invalid_loot_json_is_quarantined_before_new_writes() {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)
            .unwrap_or_default().as_nanos();
        let root = std::env::temp_dir().join(format!(
            "moth-boss-corrupt-test-{}-{stamp}", std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("loot.json");
        let damaged = b"invalid boss journal, keep me";
        fs::write(&path, damaged).unwrap();
        let (loaded, warning) = load_log(&path).unwrap();
        assert!(loaded.entries.is_empty());
        assert!(warning.unwrap_or_default().contains("preserved"));
        assert!(!path.exists());
        let quarantined = fs::read_dir(&root).unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|candidate| candidate != &path)
            .expect("damaged journal backup");
        assert_eq!(fs::read(&quarantined).unwrap().as_slice(), &damaged[..]);
        let fresh = BossLoot {
            at: 1, key: "bronze".into(), boss: "Bronze Boss".into(), drops: vec![],
        };
        save_log(&path, &BossJournal::from_legacy(vec![fresh.clone()])).unwrap();
        assert_eq!(load_log(&path).unwrap().0.entries, vec![fresh]);
        assert_eq!(fs::read(&quarantined).unwrap(), damaged);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unreadable_journal_is_not_replaced_by_empty_history() {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)
            .unwrap_or_default().as_nanos();
        let root = std::env::temp_dir().join(format!(
            "moth-boss-directory-test-{}-{stamp}", std::process::id()));
        let journal = root.join("journal.json");
        fs::create_dir_all(&journal).unwrap();
        assert!(load_log(&journal).is_err());
        assert!(journal.is_dir(), "the invalid journal path must not be renamed");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unrelated_loss_does_not_end_confirmed_trip_or_set_cooldown() {
        let mut m = manager();
        let mut nav = HuntNavigator::default();
        let now = Instant::now();
        let mut view = hunt();
        view.in_center = true;
        m.start("bronze", false, &view, &mut nav, now).unwrap();
        assert!(matches!(m.next_action(&view, &mut nav, now), Some(GameCommand::BossEnter(_))));
        m.ingest(&json!({"ev":[{"k":"bossEntrou","key":"bronze"}]}));
        m.ingest(&json!({"ev":[{"k":"bossPerdeu","key":"other"}]}));
        assert!(!m.trip.as_ref().unwrap().ended);
        assert!(m.view.cooldown_until.is_none());
        m.ingest(&json!({"ev":[{"k":"bossPerdeu","key":"bronze"}]}));
        assert!(m.trip.as_ref().unwrap().ended);
        assert_eq!(m.view.statistics["bronze"].defeats, 1);
    }

    #[test]
    fn keyless_loss_in_terminal_snapshot_uses_preceding_arena() {
        let mut m = manager();
        m.ingest(&json!({"estado":{"boss":{"auto":false,"arena":{"key":"bronze"}}}}));
        m.ingest(&json!({"estado":{"boss":{"auto":false,"arena":null}},
            "ev":[{"k":"bossPerdeu"}]}));
        assert_eq!(m.view.statistics["bronze"].defeats, 1);
        assert!(m.view.cooldown_until.is_some());
    }

    #[test]
    fn journal_counts_outlive_retained_history_and_legacy_migrates() {
        let entry = BossLoot { at: 1, key: "bronze".into(), boss: "Bronze".into(),
            drops: vec![BossDrop { item_id: 70, quantity: 2 }, BossDrop { item_id: 70, quantity: 1 }] };
        let mut journal = BossJournal::from_legacy(vec![entry; MAX_LOOT + 1]);
        journal.record_defeat("bronze");
        assert_eq!(journal.entries.len(), MAX_LOOT);
        let stats = &journal.statistics["bronze"];
        assert_eq!(stats.victories, (MAX_LOOT + 1) as u64);
        assert_eq!(stats.defeats, 1);
        assert_eq!(stats.drop_encounters[&70], stats.victories);
        assert_eq!(stats.quantities[&70], stats.victories * 3);
        let bytes = serde_json::to_vec(&journal).unwrap();
        assert_eq!(serde_json::from_slice::<BossJournal>(&bytes).unwrap(), journal);
    }

    #[test]
    fn loot_uses_confirmed_boss_death_events_only() {
        let mut m = manager();
        m.ingest(&json!({"t":"batalha","ev":[{"k":"morte","drops":[{"itemId":3,"qtd":1}]}]}));
        assert!(m.view.log.is_empty());
        m.ingest(&json!({"t":"batalha","ev":[{"k":"bossMorto","key":"bronze",
            "nome":"Bronze Boss","drops":[{"itemId":70,"qtd":2}]}]}));
        assert_eq!(m.view.log[0].drops,vec![BossDrop {item_id:70,quantity:2}]);
    }

    #[test]
    fn boss_drops_and_expected_gem_value_rotate_daily_and_use_rmt_averages() {
        let mut m = manager();
        m.ingest(&json!({
            "t": "welcome",
            "bossesJogaveis": [{
                "key": "articuno",
                "nome": "Articuno",
                "entrada": {"itemId": 500, "qtd": 1},
                "dropsPorPremio": {
                    "tm": [{"itemId": 59194, "nome": "Elemental Piece", "chance": 0.005}],
                    "mega": [{"itemId": 70014, "nome": "Mega Fragment", "chance": 0.0065}],
                    "tickets": [{"itemId": 70001, "nome": "Mystic Ticket", "qtd": [1, 3]}]
                }
            }],
            "bossesCatalogo": [{
                "key": "articuno",
                "dropsDetalhePorPremio": {
                    "tickets": [{"itemId": 70001, "chance": 0.02}]
                }
            }]
        }));
        m.ingest(&json!({
            "t": "market",
            "aba": "medias",
            "dias": 7,
            "medias": {
                "59194": {"orb": {"media": 1000.0, "unidades": 12}, "gold": {"media": 50000.0, "unidades": 3}},
                "70014": {"orb": {"media": 2000.0, "unidades": 4}},
                "70001": {"orb": {"media": 500.0, "unidades": 9}}
            }
        }));
        assert!(m.view.rmt_prices_ready);
        let articuno = &m.view.catalog[0];
        // 2026-11-16 18:00 Brasília (21:00 UTC): articuno has "tm".
        const START: u64 = 1_794_862_800;
        let tm_val = articuno.expected_value_at(START, &m.view.rmt_gem_prices).unwrap();
        assert!((tm_val.expected_gems - 5.0).abs() < 1e-9);
        assert_eq!(tm_val.priced_drops, 1);

        // Previous day: articuno had "mega".
        let mega_val = articuno.expected_value_at(START - 1, &m.view.rmt_gem_prices).unwrap();
        assert!((mega_val.expected_gems - 13.0).abs() < 1e-9);

        // Next day: articuno has "tickets", with qtd [1, 3] (avg 2.0) * 0.02 * 500 = 20.0 gems.
        let ticket_val = articuno.expected_value_at(START + 86_400, &m.view.rmt_gem_prices).unwrap();
        assert!((ticket_val.expected_gems - 20.0).abs() < 1e-9);
    }

    #[test]
    fn market_refresh_respects_catalog_gate_and_cooldowns() {
        let mut m = BossManager {
            view: BossView::default(),
            trip: None,
            writer: None,
            observed_entry: None,
            rmt_prices_fetched_at: None,
            rmt_prices_requested_at: None,
        };
        let t0 = Instant::now();
        assert!(m.next_market_refresh(t0, true).is_none(), "waits for catalog");
        m.ingest(&json!({
            "t": "welcome",
            "bossesJogaveis": [{"key": "articuno", "entrada": {"itemId": 500, "qtd": 1}}]
        }));
        assert!(m.next_market_refresh(t0, false).is_none(), "respects allow_query=false");
        assert_eq!(m.next_market_refresh(t0, true), Some(json!({"t": "market.medias"})));
        assert!(m.next_market_refresh(t0 + Duration::from_secs(5), true).is_none());
        assert_eq!(
            m.next_market_refresh(t0 + Duration::from_secs(16), true),
            Some(json!({"t": "market.medias"})),
        );
        m.ingest(&json!({
            "t": "market",
            "aba": "medias",
            "medias": {"59194": {"orb": {"media": 100.0, "unidades": 1}}}
        }));
        assert!(m.next_market_refresh(Instant::now(), true).is_none(), "fresh for 5m");
    }
}
