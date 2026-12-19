//! Native, account-scoped hunt intelligence. No DOM, Violentmonkey or polling.
//! Derived independently from server welcome, estado patches and batalha events.
//! Other-hunt projections are explicitly scenario comparisons, NOT combat forecasts.
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) use crate::native_species::{
    canonical_species_id,game_species_looktype,game_species_dex_sprite,game_species_id_by_name,
};
use crate::native_species::species_id_from_hunt_name;

#[derive(Clone, Debug, Default)]
pub struct HuntSpecies {
    pub id: u64,
    pub weight: f64,
}
#[derive(Clone, Debug, Default)]
pub struct HuntEntry {
    pub slug: String,
    pub name: String,
    pub area: String,
    pub region: String,
    pub level: u32,
    pub total_spawns: u32,
    // Retained for hunt artwork even when no current widget displays it.
    #[allow(dead_code)]
    pub looktype: Option<u64>,
    pub species: Vec<HuntSpecies>,
}
/// A hunt represents one species. Use the game's ID directly, rather than
/// treating its spawn list as a weighted draw or reading the current enemy.
pub fn representative_hunt_species(hunt: &HuntEntry) -> Option<u64> {
    hunt.species.iter().find(|species| species.id > 0)
        .map(|species| canonical_species_id(species.id))
        .or_else(|| species_id_from_hunt_name(&hunt.name))
        .or_else(|| species_id_from_hunt_name(&hunt.slug))
}

#[derive(Clone, Debug, Default)]
pub struct PokemonInfo {
    pub id: u64,
    pub species_id: Option<u64>,
    pub name: String,
    /// Team position from PokéIdle. None means the Pokémon is in the Center/depot.
    pub slot: Option<u64>,
    /// The starter ignores the normal trainer-level usability ceiling.
    pub starter: bool,
    pub level: u32,
    pub xp: Option<u64>,
    pub xp_level: Option<u64>,
    pub xp_next: Option<u64>,
    pub hp: Option<u64>,
    pub max_hp: Option<u64>,
    pub held_item_id: Option<u64>,
    pub power: Option<u64>,
    pub quality: Option<f64>,
    pub grade: Option<f64>,
    pub potency: Option<u64>,
    pub looktype: Option<u64>,
    pub shiny_looktype: Option<u64>,
    pub shiny: bool,
    pub iv_total: Option<u64>,
    pub ivs: [Option<u64>; 6],
    /// Stat refinement bonuses `[hp, atk, def, spAtk, spDef]` from `refino`.
    pub refino: [u32; 5],
    pub types: Vec<String>,
    /// Server-computed battle stats take precedence over reconstructed IV stats.
    pub battle_stats: Option<[f64; 6]>,
    /// AoE TM reaches multiple wild Pokémon in the hunt's 11×11 tile square.
    pub tm_aoe: bool,
    pub tm_elemental: Option<String>,
    pub tm_fisico: bool,
    pub zmove_inicial: bool,
}
/// Upstream shared/equipe-ordem.mjs: ten seconds between swaps.
pub(crate) const PARTY_MOVE_COOLDOWN:Duration=Duration::from_secs(10);
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct PartyMove {
    pub pokemon_id:u64,
    pub from_slot:u64,
    pub target_id:u64,
    pub slot:u64,
    pub sent:Instant,
}
impl PartyMove {
    /// Only the UI uses this optimistic projection; never mutate roster slots.
    pub(crate) fn display_slot(&self,member:&PokemonInfo)->u64 {
        if member.id==self.pokemon_id {self.slot}
        else if member.id==self.target_id {self.from_slot}
        else {member.slot.unwrap_or(u64::MAX)}
    }
    pub(crate) fn matches_roster(&self,roster:&[PokemonInfo])->bool {
        self.pokemon_id!=self.target_id && self.from_slot!=self.slot &&
        roster.iter().any(|p|p.id==self.pokemon_id && p.slot==Some(self.from_slot)) &&
        roster.iter().any(|p|p.id==self.target_id && p.slot==Some(self.slot)) &&
        roster.iter().filter(|p|p.slot==Some(self.from_slot)).count()==1 &&
        roster.iter().filter(|p|p.slot==Some(self.slot)).count()==1
    }
}
#[derive(Clone, Debug, Default)]
pub struct WildInfo {
    // These identifiers are retained for reliable target/artwork matching.
    #[allow(dead_code)]
    pub slot: u64,
    pub name: String,
    pub level: u32,
    #[allow(dead_code)]
    pub species_id: Option<u64>,
    pub hp: u64,
    pub max_hp: u64,
}
#[derive(Clone, Debug, Default)]
pub struct HuntBonuses {
    pub trainer_event_pct: f64,
    pub pokemon_event_pct: f64,
    pub guild_pct: f64,
    pub twitch_pct: f64,
    pub guild_boost_active: bool,
    pub vip_active: bool,
    /// Upstream shared/sacrificio.mjs: +20% XP while the altar boost lasts.
    pub sacrifice_xp_active: bool,
    pub trainer_event_known: bool,
    pub pokemon_event_known: bool,
    pub guild_known: bool,
    pub twitch_known: bool,
    pub guild_boost_known: bool,
    pub vip_known: bool,
    pub kick_xp_pct: f64,
    /// Server-authoritative XP factors from estado.bonusXp. When present,
    /// Hunt Atlas uses these instead of reconstructing the server formula.
    pub authoritative_trainer_xp_multiplier: Option<f64>,
    pub authoritative_pokemon_xp_multiplier: Option<f64>,
    pub shop_trainer_xp_multiplier: f64,
    pub shop_pokemon_xp_multiplier: f64,
    pub delayed_xp_multiplier: f64,
    /// Zero is an explicitly cleared boost; None denotes unknown state.
    pub delayed_xp_target: Option<u32>,
    pub shiny_sacrifice_active: bool,
    /// Timed Twitch/Kick capture and shiny redemptions currently active.
    pub live_capture_multiplier: f64,
    pub live_shiny_multiplier: f64,
    pub twitch_capture_active: bool,
    pub twitch_shiny_active: bool,
    pub kick_capture_active: bool,
    pub kick_shiny_active: bool,
    /// Store Loot Boost and active farming-event bonus, excluding guild ranking.
    pub extra_loot_pct:f64,
    /// Raid reward farm component (0..5%), kept separate from XP.
    pub raid_farm_pct:f64,
}
#[derive(Clone, Debug, Default)]
pub struct HuntMeasurements {
    pub seconds: f64,
    pub kills: u64,
    pub kills_h: f64,
    pub trainer_xp_h: f64,
    pub pokemon_xp_h: f64,
    pub gold_net_h: f64,
    /// Gross Coins paid in server-confirmed wild-death receipts, excluding sales.
    pub gold_gross_h: f64,
    pub valid_gross_gold: bool,
    pub valid_trainer: bool,
    pub valid_pokemon: bool,
    pub valid_gold: bool,
    pub window_samples: usize,
    /// Age of the most recent server-confirmed kill, rather than a state poll.
    pub last_battle_age_secs: Option<u64>,
    /// Age of the latest server-confirmed combat action or wild HP change.
    /// Unlike last_battle_age_secs, this detects activity during long fights.
    pub combat_event_age_secs: Option<u64>,
}
#[derive(Clone, Debug, Default)]
pub struct HuntSessionStats {
    pub duration_secs: u64,
    pub kills:u64,
    pub captures:u64,
    pub trainer_xp:u64,
    pub pokemon_xp:u64,
    pub combat_gold:u64,
    pub auto_sale_gold:u64,
    pub shiny_seen:u64,
    pub shiny_captured:u64,
    pub balls_used:BTreeMap<u64,u64>,
    pub ball_captures:u64,
    pub acquired:BTreeMap<String,u64>,
    pub recent_drops:Vec<(String,u64)>,
}
#[derive(Clone,Debug,Default)]
pub struct BallQuote {
    pub efficiency:Option<f64>,
    pub gold_price:Option<f64>,
    pub diamond_price:Option<f64>,
}
#[derive(Clone, Debug, Default)]
pub struct HuntView {
    pub account_nick: Option<String>,
    pub field_map: Option<String>,
    pub field_slug: Option<String>,
    pub field_init_timestamp: Option<u64>,
    /// Hunt→map identities learned from authoritative campo.init packets.
    /// Used only when the vendored pacing table has no slug mapping.
    pub learned_hunt_maps: Arc<BTreeMap<String,String>>,
    /// Changes only when a learned hunt→map identity changes. Forecast caching
    /// uses this to rebuild resolved pacing-profile keys, never as a substitute
    /// for the resolved profile itself.
    pub pacing_revision: u64,
    pub hunts: Arc<Vec<HuntEntry>>,
    pub hunt_slug: Option<String>,
    /// Stable representative sprite for the confirmed hunt. This is not
    /// cleared between kills or tied to the current wild target.
    pub hunt_art_species: Option<u64>,
    pub pending_hunt_slug: Option<String>,
    pub pending_center: bool,
    pub navigation_warning: Option<String>,
    pub in_center: bool,
    pub active_pokemon: Option<PokemonInfo>,
    pub pokemon_count: usize,
    pub pokemon_roster: Arc<Vec<PokemonInfo>>,
    /// Server-confirmed party slots are never mutated optimistically.
    pub party_move_pending: Option<PartyMove>,
    pub party_move_until: Option<Instant>,
    pub party_move_error: Option<String>,
    pub party_move_confirmed: bool,
    /// True only after a complete server-provided pokemons roster, not
    /// inferred from partial pkMud updates or a previously online session.
    pub roster_ready: bool,
    pub wild: Option<WildInfo>,
    pub balls: Arc<BTreeMap<u64, u64>>,
    pub ball_names: Arc<BTreeMap<u64, String>>,
    /// Catalog quotes are alternatives by currency, not additive costs.
    pub ball_quotes: Arc<BTreeMap<u64,BallQuote>>,
    pub outland_tier:Option<u8>,
    /// Server-provided Outland Bronze Boss Token probability (fraction per kill).
    pub boss_token_chance:Option<f64>,
    pub key_fragment_chance:Option<f64>,
    pub shiny_stone_fragment_chance:Option<f64>,
    pub bicycle_fragment_chance:Option<f64>,
    /// Equipped hunt bicycle. Its factor divides player walking duration only.
    /// None means on foot; combat cooldowns and wild movement are unaffected.
    pub bicycle_rarity:Option<String>,
    pub bicycle_factor:Option<f64>,
    /// Validated server-provided legacy (8) or current (40) Outland tiers.
    /// Absent catalogs use the current upstream 40-tier ladder.
    pub outland_catalog:Option<Vec<crate::native_atlas_models::OutlandTier>>,
    /// Awaiting authoritative tierOutland from the game (not socket send).
    pub pending_outland_tier:Option<u8>,
    pub outland_tier_error:Option<String>,
    pub items: Arc<BTreeMap<u64, u64>>,
    pub automation: Option<Value>,
    pub vip_until: Option<u64>,
    pub guild_boost_until: Option<u64>,
    pub server_now: Option<u64>,
    pub center_free_at: Option<u64>,
    pub diamonds: Option<u64>,
    pub orbs: Option<u64>,
    pub trainer_level: Option<u32>,
    pub trainer_xp: Option<u64>,
    pub gold: Option<u64>,
    /// Server-selected seasonal day type (estado.diaSazonal.tipo).
    /// Missing delta fields preserve the last confirmed value; disconnects clear it.
    pub seasonal_type: Option<String>,
    pub bonuses: HuntBonuses,
    /// Best Gym podium place (1/2/3) for each elemental type.
    pub gym_podium: Arc<BTreeMap<String,u8>>,
    /// Per-Pokédex-key defeat counts (`pokedex[key].k`) for Bestiary damage bonuses.
    pub pokedex_kills: Arc<BTreeMap<u64,u64>>,
    pub measurements: HuntMeasurements,
    pub session: HuntSessionStats,
    pub sample_quality: String,
    pub battle_kills: u64,
    pub captures: u64,
    pub catalog_ready: bool,
    pub last_error: Option<String>,
}
impl HuntView {
    pub fn outland_tiers(&self)->Vec<crate::native_atlas_models::OutlandTier>{
        self.outland_catalog.clone()
            .unwrap_or_else(crate::native_atlas_models::default_outland_tiers)
    }
    /// Resolve legacy saved tier numbers against the current ladder when the
    /// server does not explicitly provide the old eight-row catalog.
    pub fn resolve_outland_tier(&self,tier:u8)->Option<u8>{
        let rows=self.outland_tiers();
        if rows.iter().any(|row|row.id==tier){return Some(tier)}
        let canonical=crate::native_atlas_models::canonical_outland_tier(tier)?;
        rows.iter().any(|row|row.id==canonical).then_some(canonical)
    }
    pub fn active_outland_tier(&self)->Option<u8>{
        self.outland_tier.and_then(|tier|self.resolve_outland_tier(tier))
    }
    pub fn outland_tier_number(&self,tier:u8)->Option<u8>{
        let resolved=self.resolve_outland_tier(tier)?;
        self.outland_tiers().into_iter()
            .find(|row|row.id==resolved).map(|row|row.number)
    }
    pub fn outland_requirement(&self,tier:u8)->Option<(u32,f64)>{
        let resolved=self.resolve_outland_tier(tier)?;
        self.outland_tiers().into_iter().find(|row|row.id==resolved)
            .map(|row|(row.required_level,row.multiplier))
    }
    pub fn is_hunt_unlocked(&self, hunt: &HuntEntry) -> bool {
        self.trainer_level.is_none_or(|level| level >= hunt.level)
    }
    pub fn unlocked_hunts(&self) -> impl Iterator<Item = &HuntEntry> {
        self.hunts.iter().filter(|hunt| self.is_hunt_unlocked(hunt))
    }
    pub fn unlocked_hunt_count(&self) -> usize {
        self.unlocked_hunts().count()
    }
    pub fn unlocked_outland_tier(&self,tier:u8)->Option<f64>{
        let (level,mult)=self.outland_requirement(tier)?;
        (self.trainer_level? >= level).then_some(mult)
    }
    pub fn outland_rare_chances(&self)->crate::native_atlas_models::OutlandRareChances{
        crate::native_atlas_models::OutlandRareChances{
            boss_token:self.boss_token_chance,
            key_fragment:self.key_fragment_chance,
            shiny_stone_fragment:self.shiny_stone_fragment_chance,
            bicycle_fragment:self.bicycle_fragment_chance,
        }
    }
}
/// Refuse partial, reordered or malformed tables from a remote game message.
/// Do not mix an untrusted tier threshold with an unrelated multiplier.
fn parse_seasonal_type(raw:&Value)->Option<String>{
    let kind=raw.get("tipo").and_then(Value::as_str)?.trim().to_ascii_uppercase();
    matches!(kind.as_str(),
        "NORMAL"|"FIRE"|"WATER"|"ELECTRIC"|"GRASS"|"ICE"|
        "FIGHTING"|"POISON"|"GROUND"|"FLYING"|"PSYCHIC"|"BUG"|
        "ROCK"|"GHOST"|"DRAGON"|"DARK"|"STEEL"|"FAIRY"
    ).then_some(kind)
}

fn canonical_bicycle_rarity(raw:&str)->Option<String>{
    let folded=raw.trim().to_lowercase()
        .replace('í',"i").replace('á',"a").replace('é',"e")
        .replace('ó',"o").replace('ú',"u");
    matches!(folded.as_str(),"comum"|"incomum"|"rara"|"mitica"|"lendaria")
        .then_some(folded)
}
fn default_bicycle_factors()->BTreeMap<String,f64>{
    // shared/bicicletas.mjs: fatorPassoNaHunt = 1 + velocidadeDaRaridade.
    // These are hunt movement multipliers, not the smaller town-square bonuses.
    [("comum",2.0),("incomum",2.2),("rara",2.6),
     ("mitica",3.0),("lendaria",3.5)]
        .into_iter().map(|(rarity,factor)|(rarity.to_owned(),factor)).collect()
}
fn bicycle_factors_from_welcome(raw:Option<&Value>)->BTreeMap<String,f64>{
    let mut factors=default_bicycle_factors();
    for row in raw.and_then(|value|value.get("raridades"))
        .and_then(Value::as_array).into_iter().flatten() {
        let Some(rarity)=row.get("id").and_then(Value::as_str)
            .and_then(canonical_bicycle_rarity) else{continue};
        let Some(speed)=row.get("velocidade").and_then(Value::as_f64)
            .filter(|speed|speed.is_finite()&&(0.0..=3.0).contains(speed)) else{continue};
        factors.insert(rarity,1.0+speed);
    }
    factors
}
fn same_json_id(a:&Value,b:&Value)->bool{
    match (a.as_u64(),b.as_u64()) {
        (Some(a),Some(b))=>a==b,
        _=>a.as_str().zip(b.as_str()).is_some_and(|(a,b)|a==b),
    }
}
fn equipped_bicycle(raw:&Value,factors:&BTreeMap<String,f64>)
    ->(Option<String>,Option<f64>)
{
    let rarity=raw.get("equipadaRar").and_then(Value::as_str)
        .and_then(canonical_bicycle_rarity)
        .or_else(||{
            let equipped=raw.get("equipada")?;
            raw.get("lista").and_then(Value::as_array)?.iter()
                .find(|row|row.get("id").is_some_and(|id|same_json_id(id,equipped)))
                .and_then(|row|row.get("rar").or_else(||row.get("raridade")))
                .and_then(Value::as_str).and_then(canonical_bicycle_rarity)
        });
    let factor=rarity.as_ref().and_then(|rarity|factors.get(rarity)).copied()
        .filter(|factor|factor.is_finite()&&*factor>1.0);
    (rarity.filter(|_|factor.is_some()),factor)
}
fn parse_outland_catalog(raw:&Value)->Option<Vec<crate::native_atlas_models::OutlandTier>>{
    let rows=raw.as_array()?;
    let legacy=rows.len()==8;
    if !legacy&&rows.len()!=40{return None}
    let mut out=Vec::with_capacity(rows.len());
    for (index,row) in rows.iter().enumerate(){
        let tier=row.get("tier").and_then(Value::as_u64)?;
        let expected=if legacy{index as u64+1}else{101+index as u64};
        let number=row.get("numero").and_then(Value::as_u64)
            .unwrap_or(index as u64+1);
        let level=row.get("nivel").or_else(||row.get("level"))
            .and_then(Value::as_u64).and_then(|v|u32::try_from(v).ok())?;
        let mult=row.get("mult").or_else(||row.get("multiplier"))
            .and_then(Value::as_f64)?;
        if tier!=expected || number!=index as u64+1 || level==0 ||
            out.last().is_some_and(|previous:&crate::native_atlas_models::OutlandTier|
                level<=previous.required_level || mult<previous.multiplier) ||
            !mult.is_finite() || !(1.0..=100.0).contains(&mult) {return None}
        out.push(crate::native_atlas_models::OutlandTier{
            id:tier as u8,number:number as u8,required_level:level,multiplier:mult
        });
    }
    Some(out)
}
#[derive(Clone, Debug)]
struct Sample { at: Instant, trainer: Option<u64>, pokemon: Option<u64>, gold: Option<u64>, kills: u64 }
/// Server-confirmed reward receipts, independent of the cadence of estado.
/// Manager-style battle statistics must not depend on a full state refresh.
#[derive(Clone, Debug)]
struct BattleSample {
    at: Instant, trainer: u64, pokemon: u64, gold: u64, kills: u64,
    trainer_receipts: u64, pokemon_receipts: u64, gold_receipts: u64,
}
const WINDOW: Duration = Duration::from_secs(600);
const MIN_MEASUREMENT: f64 = 20.0;

pub struct HuntIntel {
    pub view: HuntView,
    pokemon: BTreeMap<u64, PokemonInfo>,
    roster_dirty: bool,
    active_id: Option<u64>,
    samples: VecDeque<Sample>,
    battle_samples: VecDeque<BattleSample>,
    battle_trainer: u64,
    battle_pokemon: u64,
    battle_trainer_receipts: u64,
    battle_pokemon_receipts: u64,
    battle_gold: u64,
    battle_gold_receipts: u64,
    last_battle_at: Option<Instant>,
    last_combat_at: Option<Instant>,
    session_kills: u64,
    session_start: Instant,
    recent_drops: VecDeque<(String,u64)>,
    pending_at: Option<Instant>,
    pending_outland_at: Option<Instant>,
    boost_multipliers: BTreeMap<String,f64>,
    store_boost_until:BTreeMap<String,u64>,
    server_clock_seen_at:Option<Instant>,
    // Upstream gates VIP-only features from estado.loja.vip. Keep that
    // capability bit independently from vipAte because some state payloads
    // omit the expiry entirely.
    vip_flag:Option<bool>,
    twitch_xp_until:u64,
    twitch_capture_until:u64,
    twitch_shiny_until:u64,
    twitch_reported_pct:f64,
    kick_xp_until:u64,
    kick_capture_until:u64,
    kick_shiny_until:u64,
    kick_reported_pct:f64,
    /// Raw server-authoritative XP snapshot; parts are expiry-filtered locally.
    bonus_xp:Option<Value>,
    raid_farm_reported_pct:f64,
    raid_farm_until:u64,
    bicycle_factors:BTreeMap<String,f64>,
    bicycle_state:Option<Value>,
}
impl HuntIntel {
    pub fn new() -> Self {
        Self {
            view: HuntView::default(), pokemon: BTreeMap::new(),
            roster_dirty: false, active_id: None,
            samples: VecDeque::new(), battle_samples: VecDeque::new(),
            battle_trainer: 0, battle_pokemon: 0,
            battle_trainer_receipts: 0, battle_pokemon_receipts: 0,
            battle_gold: 0, battle_gold_receipts: 0,
            last_battle_at: None, last_combat_at: None, session_kills: 0,
            session_start: Instant::now(),
            recent_drops: VecDeque::new(), pending_at: None,
            pending_outland_at: None,
            boost_multipliers:BTreeMap::new(),
            store_boost_until:BTreeMap::new(),
            server_clock_seen_at:None,
            vip_flag:None,
            twitch_xp_until:0,twitch_capture_until:0,twitch_shiny_until:0,
            twitch_reported_pct:0.0,
            kick_xp_until:0,kick_capture_until:0,kick_shiny_until:0,
            kick_reported_pct:0.0,bonus_xp:None,
            raid_farm_reported_pct:0.0,raid_farm_until:0,
            bicycle_factors:default_bicycle_factors(),bicycle_state:None,
        }
    }
    /// Produce a cheap UI snapshot: roster data is cloned only on the
    /// 1-second UI publish cadence, never once per high-rate game delta.
    pub fn snapshot(&mut self) -> HuntView {
        // Time-limited XP bonuses may end without another estado frame.
        self.refresh_timed_xp_bonuses(Instant::now());
        self.expire_outland_request(Instant::now());
        self.expire_party_move(Instant::now());
        self.view.session.duration_secs=self.session_start.elapsed().as_secs();
        self.view.measurements.last_battle_age_secs=self.last_battle_at
            .map(|at|at.elapsed().as_secs());
        self.view.measurements.combat_event_age_secs=self.last_combat_at
            .map(|at|at.elapsed().as_secs());
        if self.view.measurements.last_battle_age_secs.is_some_and(|age|age>180) {
            // Keeping the previous 10-minute average on screen when combat has
            // stopped makes a stale prediction look like live measurement.
            self.view.measurements.valid_trainer=false;
            self.view.measurements.valid_pokemon=false;
            self.view.measurements.valid_gold=false;
            self.view.measurements.valid_gross_gold=false;
            self.view.sample_quality="No confirmed kill in three minutes; measured pace expired".into();
        }
        if self.roster_dirty {
            self.view.pokemon_roster = Arc::new(self.pokemon.values().cloned().collect());
            self.roster_dirty = false;
        }
        self.view.clone()
    }
    pub(crate) fn request_party_move(&mut self,move_:PartyMove)->Result<(),String> {
        self.expire_party_move(move_.sent);
        if self.view.party_move_pending.is_some() ||
            self.view.party_move_until.is_some_and(|until|until>move_.sent) {
            return Err("Wait before changing party order again".into());
        }
        if !self.view.roster_ready ||
            self.pokemon.get(&move_.pokemon_id).and_then(|p|p.slot)!=Some(move_.from_slot) ||
            self.pokemon.get(&move_.target_id).and_then(|p|p.slot)!=Some(move_.slot) ||
            self.pokemon.values().filter(|p|p.slot==Some(move_.from_slot)).count()!=1 ||
            self.pokemon.values().filter(|p|p.slot==Some(move_.slot)).count()!=1 ||
            move_.pokemon_id==move_.target_id || move_.from_slot==move_.slot {
            return Err("Party changed; drag again using the current order".into());
        }
        self.view.party_move_pending=Some(move_);
        self.view.party_move_confirmed=false;
        self.view.party_move_until=Some(move_.sent+PARTY_MOVE_COOLDOWN);
        self.view.party_move_error=None;
        Ok(())
    }
    pub(crate) fn party_move_failed(&mut self,message:&str) {
        self.view.party_move_pending=None;
        self.view.party_move_confirmed=false;
        self.view.party_move_error=Some(message.into());
    }
    fn expire_party_move(&mut self,now:Instant) {
        if self.view.party_move_pending.is_some_and(|p|
            now.saturating_duration_since(p.sent)>=Duration::from_secs(8)) {
            self.party_move_failed("Party order was not confirmed by the game");
        }
        if self.view.party_move_until.is_some_and(|until|now>=until) {
            self.view.party_move_until=None;
        }
    }
    fn observe_party_move(&mut self,frame:&Value,now:Instant) {
        // Upstream emits aviso notices in battle events. Match only the
        // documented reorder refusals; never treat unrelated warnings as ack.
        let events=frame.get("ev").and_then(Value::as_array);
        for event in events.into_iter().flatten().chain(std::iter::once(frame)) {
            if event.get("k").or_else(||event.get("t")).and_then(Value::as_str)!=Some("aviso"){continue}
            match event.get("msg").and_then(Value::as_str) {
                Some("ev.ordemEquipeEspera") if self.view.party_move_pending.is_some()=>{
                    let seconds=event.get("params").and_then(|p|p.get("s"))
                        .and_then(|v|v.as_f64().or_else(||v.as_str()?.parse().ok()))
                        .filter(|s|s.is_finite()&&*s>0.0).unwrap_or(10.0).min(60.0);
                    self.view.party_move_until=Some(now+Duration::from_secs_f64(seconds));
                    self.party_move_failed("Wait before changing party order again");
                }
                Some("esse lugar da equipe está ocupado"|"esse pokemon não está mais com você")
                    if self.view.party_move_pending.is_some()=>{
                    self.party_move_failed("Party changed; drag again using the current order");
                }
                _=>{}
            }
        }
        if let Some(p)=self.view.party_move_pending {
            if self.pokemon.get(&p.pokemon_id).and_then(|p|p.slot)==Some(p.slot) &&
                self.pokemon.get(&p.target_id).and_then(|p|p.slot)==Some(p.from_slot) {
                self.view.party_move_pending=None;
                self.view.party_move_confirmed=true;
                self.view.party_move_error=None;
            }
        }
        self.expire_party_move(now);
    }
    pub fn reset_session(&mut self, now:Instant) {
        self.session_start=now;
        self.recent_drops.clear();
        self.view.session=HuntSessionStats::default();
    }
    /// Track an Outland selection only after validation, before socket write.
    /// The UI never overwrites outland_tier optimistically: a matching server
    /// state is the only confirmation that the setting took effect.
    pub fn request_outland_tier(&mut self,tier:u8,now:Instant)->Result<(),String>{
        let tier=self.view.resolve_outland_tier(tier)
            .ok_or("Unknown Outland tier")?;
        if self.view.outland_tier.is_none(){
            return Err("Waiting for server-reported Outland tier".into());
        }
        let level=self.view.trainer_level
            .ok_or("Trainer level not reported by the game")?;
        let threshold=self.view.outland_requirement(tier)
            .ok_or("Unknown Outland tier")?.0;
        if level<threshold {
            let number=self.view.outland_tier_number(tier).unwrap_or(tier);
            return Err(format!(
                "Outland {number} requires trainer level {threshold}"
            ));
        }
        if self.view.pending_outland_tier.is_some(){
            return Err("An Outland tier change is already awaiting confirmation".into());
        }
        if self.view.active_outland_tier()==Some(tier){
            return Err("Outland tier is already active".into());
        }
        self.view.pending_outland_tier=Some(tier);
        self.pending_outland_at=Some(now);
        self.view.outland_tier_error=None;
        Ok(())
    }
    pub fn outland_command_failed(&mut self,message:&str){
        self.view.pending_outland_tier=None;
        self.pending_outland_at=None;
        self.view.outland_tier_error=Some(message.into());
    }
    fn expire_outland_request(&mut self,now:Instant){
        if self.pending_outland_at.is_some_and(|at|
            now.saturating_duration_since(at)>Duration::from_secs(6)){
            self.outland_command_failed(
                "Outland tier change was not confirmed by the game. Retry."
            );
        }
    }
    /// Queue intent immediately so the UI shows Switching while awaiting
    /// the server's combat gate, without starting the send-confirmation timer.
    pub fn queue_hunt(&mut self, slug: &str) -> Result<(), String> {
        let Some(hunt) = self.view.catalog_ready.then(|| {
            self.view.hunts.iter().find(|h| h.slug == slug)
        }).flatten() else {
            return Err("Hunt not present in authoritative account catalog".into());
        };
        if !self.view.is_hunt_unlocked(hunt) {
            return Err(format!("Hunt requires trainer level {}", hunt.level));
        }
        self.view.pending_hunt_slug = Some(slug.to_owned());
        self.view.pending_center = false;
        self.view.navigation_warning = None;
        self.pending_at = None;
        self.view.last_error = None;
        Ok(())
    }
    pub fn queue_center(&mut self) {
        self.view.pending_hunt_slug = None;
        self.view.pending_center = true;
        self.view.navigation_warning = None;
        self.pending_at = None;
        self.view.last_error = None;
    }
    pub fn request_hunt(&mut self, slug: &str, now: Instant) -> Result<(), String> {
        self.queue_hunt(slug)?;
        self.pending_at = Some(now);
        Ok(())
    }
    pub fn cancel_hunt_intent(&mut self) {
        self.view.pending_hunt_slug = None;
        self.view.pending_center = false;
        self.view.navigation_warning = None;
        self.pending_at = None;
    }
    /// Only call after an explicit server sale receipt for this Pokémon.
    /// The server's next full roster is still the final source of truth.
    pub fn confirm_pokemon_sale(&mut self, id:u64) {
        if self.pokemon.remove(&id).is_some() {
            self.roster_dirty=true;
            self.view.pokemon_count=self.pokemon.len();
            if self.active_id==Some(id) {
                self.active_id=None;
                self.view.active_pokemon=None;
            }
        }
    }
    pub fn command_failed(&mut self, error: &str) {
        self.view.pending_hunt_slug = None;
        self.pending_at = None;
        self.view.last_error = Some(error.to_owned());
    }
    pub fn on_disconnect(&mut self) {
        // Automation writes must use a fresh authoritative snapshot after
        // reconnect; never reuse cached settings from a previous socket.
        self.view.automation=None;
        self.view.party_move_pending=None;
        self.view.party_move_confirmed=false;
        self.view.party_move_error=None;
        // Keep the local cooldown across reconnects; no request is replayed.
        self.view.seasonal_type=None;
        self.view.pokedex_kills=Arc::new(BTreeMap::new());
        self.view.bicycle_rarity=None;
        self.view.bicycle_factor=None;
        self.bicycle_state=None;
        // A reconnect must not classify the new game session from stale VIP
        // state. Auto PvP waits for one of the authoritative VIP signals.
        self.vip_flag=None;
        self.view.vip_until=None;
        self.view.bonuses.vip_known=false;
        self.view.bonuses.vip_active=false;
        self.view.bonuses.delayed_xp_target=None;
        self.view.bonuses.delayed_xp_multiplier=1.0;
        self.view.bonuses.shiny_sacrifice_active=false;
        self.bonus_xp=None;
        self.view.pending_outland_tier=None;
        self.pending_outland_at=None;
        self.view.outland_tier=None;
        self.view.boss_token_chance=None;
        self.view.key_fragment_chance=None;
        self.view.shiny_stone_fragment_chance=None;
        self.view.bicycle_fragment_chance=None;
        self.view.outland_catalog=None;
        self.view.outland_tier_error=None;
        self.view.pending_hunt_slug = None;
        self.view.pending_center = false;
        self.view.navigation_warning = None;
        self.pending_at = None;
        self.samples.clear();
        self.battle_samples.clear();
        self.battle_trainer = 0;
        self.battle_pokemon = 0;
        self.battle_trainer_receipts = 0;
        self.battle_pokemon_receipts = 0;
        self.battle_gold = 0;
        self.battle_gold_receipts = 0;
        self.session_kills = 0; // Reset the per-hunt *rate* baseline, not session totals.
        self.view.battle_kills = 0;
        self.last_battle_at = None;
        self.last_combat_at = None;
        self.view.wild = None;
        self.view.roster_ready = false;
        self.view.measurements = HuntMeasurements::default();
        self.view.sample_quality = "Reconnecting; collecting fresh measurements".into();
    }
    fn adopt_hunt(&mut self, slug: &str, now: Instant) {
        if self.view.hunt_slug.as_deref() != Some(slug) {
            self.view.hunt_slug = Some(slug.to_owned());
            self.view.hunt_art_species = self.view.hunts.iter()
                .find(|hunt| hunt.slug == slug)
                .and_then(representative_hunt_species)
                .or_else(|| species_id_from_hunt_name(slug));
            // A confirmed new location supersedes the previous Center state.
            self.view.in_center = false;
            self.samples.clear();
            self.battle_samples.clear();
            self.battle_trainer = 0;
            self.battle_pokemon = 0;
            self.battle_trainer_receipts = 0;
            self.battle_pokemon_receipts = 0;
        self.battle_gold = 0;
        self.battle_gold_receipts = 0;
            self.last_battle_at = None;
            self.last_combat_at = None;
            self.view.wild = None;
            self.battle_samples.push_back(BattleSample {
                at: now, trainer: 0, pokemon: 0, gold: 0, kills: 0,
                trainer_receipts: 0, pokemon_receipts: 0, gold_receipts: 0,
            });
            self.session_kills = 0;
            // Like Manager, keep accumulated session loot and XP across
            // confirmed hunt switches. Only this hunt's *rate* resets.
            self.view.battle_kills = 0;
            self.view.captures = 0;
            self.view.measurements = HuntMeasurements::default();
            self.view.sample_quality = "Warming up after hunt switch".into();
        }
        if self.view.pending_hunt_slug.as_deref() == Some(slug) {
            self.view.pending_hunt_slug = None;
            self.pending_at = None;
            self.view.last_error = None;
        }
    }
    fn num(record: &Value, key: &str) -> Option<u64> { record.get(key).and_then(Value::as_u64) }
    fn set_pokemon(&mut self, value: &Value) {
        let Some(id) = Self::num(value, "id") else { return };
        self.roster_dirty = true;
        let existing = self.pokemon.entry(id).or_insert_with(|| PokemonInfo {
            id, ..PokemonInfo::default()
        });
        if let Some(name) = value.get("nome").or_else(|| value.get("name")).and_then(Value::as_str) {
            existing.name = name.to_owned();
        }
        // An explicit null slot is authoritative: the Pokémon left the active
        // team. Missing slot on a partial pkMud patch preserves membership.
        if let Some(raw) = value.get("slot") {
            existing.slot = raw.as_u64();
        }
        if let Some(starter) = value.get("starter").and_then(Value::as_bool) {
            existing.starter = starter;
        }
        // Game roster frames may use pokeId while wild frames use speciesId.
        // Both are Pokédex IDs; the owned id is an account-local instance ID.
        if let Some(n) = Self::num(value, "speciesId")
            .or_else(|| Self::num(value, "pokeId")) {
            existing.species_id = Some(canonical_species_id(n));
        }
        if let Some(n) = Self::num(value, "level") { existing.level = n.min(u32::MAX as u64) as u32; }
        if let Some(n) = Self::num(value, "xp") { existing.xp = Some(n); }
        if let Some(n) = Self::num(value, "xpNivel") { existing.xp_level = Some(n); }
        if let Some(n) = Self::num(value, "xpProximo") { existing.xp_next = Some(n); }
        if let Some(n) = Self::num(value, "hp") { existing.hp = Some(n); }
        if let Some(n) = Self::num(value, "maxHp") { existing.max_hp = Some(n); }
        if let Some(raw) = value.get("heldItemId") {
            existing.held_item_id = raw.as_u64();
        }
        if let Some(n) = Self::num(value, "poder") { existing.power = Some(n); }
        if let Some(raw) = value.get("quality").or_else(|| value.get("qualidade")) {
            existing.quality = raw.as_f64();
        }
        if let Some(raw) = value.get("nota") { existing.grade = raw.as_f64(); }
        if let Some(n) = Self::num(value, "potencia") { existing.potency = Some(n); }
        if let Some(raw) = value.get("looktype") { existing.looktype = raw.as_u64(); }
        if let Some(raw) = value.get("lookShiny") { existing.shiny_looktype = raw.as_u64(); }
        if let Some(b) = value.get("shiny").and_then(Value::as_bool) { existing.shiny = b; }
        if let Some(types) = value.get("tipos").and_then(Value::as_array) {
            existing.types = types.iter().filter_map(Value::as_str).map(str::to_owned).collect();
        }
        if let Some(raw) = value.get("iv").or_else(|| value.get("ivTotal")) {
            existing.iv_total = raw.as_u64();
        }
        if let Some(ivs) = value.get("ivs") {
            for (i, field) in ["hp", "atk", "def", "spAtk", "spDef", "speed"].iter().enumerate() {
                if let Some(raw) = ivs.get(field) {
                    existing.ivs[i] = raw.as_u64();
                }
            }
        }
        if let Some(raw) = value.get("refino") {
            let parsed_str = raw.as_str().and_then(|s| serde_json::from_str::<Value>(s).ok());
            let source = parsed_str.as_ref().unwrap_or(raw);
            if source.is_null() {
                existing.refino = [0; 5];
            } else if let Some(obj) = source.as_object() {
                let mut next = [0u32; 5];
                for (i, field) in ["hp", "atk", "def", "spAtk", "spDef"].iter().enumerate() {
                    next[i] = obj.get(*field)
                        .and_then(Value::as_f64)
                        .filter(|v| v.is_finite() && *v > 0.0)
                        .map(|v| (v.floor() as u64).min(9999) as u32)
                        .unwrap_or(0);
                }
                existing.refino = next;
            }
        }
        if let Some(raw) = value.get("stats").and_then(Value::as_object) {
            let fields = ["hp", "atk", "def", "spAtk", "spDef", "speed"];
            let numbers = fields.map(|key|raw.get(key).and_then(Value::as_f64));
            if numbers.iter().all(|n|n.is_some_and(|v|v.is_finite()&&v>0.0)) {
                existing.battle_stats = Some(numbers.map(|n|n.unwrap_or(1.0)));
            }
        }
        if let Some(v) = value.get("tmAoe").or_else(||value.get("tm_aoe")) {
            existing.tm_aoe = v.as_bool()==Some(true) || v.as_u64()==Some(1)
                || v.as_str()==Some("true");
        }
        if let Some(v) = value.get("tmFisico") {
            existing.tm_fisico = v.as_bool()==Some(true);
        }
        if let Some(v) = value.get("zmoveInicial") {
            existing.zmove_inicial = v.as_bool()==Some(true);
        }
        if let Some(v) = value.get("tmElemental") {
            existing.tm_elemental = v.as_str().map(str::to_owned)
                .or_else(||v.as_u64().map(|n|n.to_string()));
        }
    }
    /// Merge full or partial server-confirmed wild state. A missing slot is
    /// not equivalent to an absent encounter; a new slot must not inherit
    /// the previous opponent's name/species.
    fn parse_wild(value: &Value, previous: Option<&WildInfo>) -> Option<WildInfo> {
        if !value.is_object() { return None; }
        let given_slot = Self::num(value, "slot");
        let same = previous.filter(|old|
            given_slot.is_none_or(|slot| slot == old.slot));
        let name = value.get("nome").or_else(|| value.get("name"))
            .and_then(Value::as_str).map(str::trim)
            .filter(|name| !name.is_empty()).map(str::to_owned)
            .or_else(|| same.map(|old| old.name.clone()))
            .unwrap_or_default();
        let species_id = Self::num(value, "speciesId")
            .or_else(|| Self::num(value, "pokeId"))
            .or_else(|| same.and_then(|old| old.species_id)).map(canonical_species_id);
        if name.is_empty() && species_id.is_none() { return None; }
        Some(WildInfo {
            slot: given_slot.or_else(|| same.map(|old| old.slot)).unwrap_or(0),
            name,
            species_id,
            level: Self::num(value, "level")
                .or_else(|| same.map(|old| old.level as u64))
                .unwrap_or(0).min(u32::MAX as u64) as u32,
            hp: Self::num(value, "hp")
                .or_else(|| same.map(|old| old.hp)).unwrap_or(0),
            max_hp: Self::num(value, "maxHp")
                .or_else(|| same.map(|old| old.max_hp)).unwrap_or(0),
        })
    }
    /// Prefer the game's clock when available, advancing it between packets.
    /// PokéIdle timestamps are epoch milliseconds; the client clock is a
    /// fallback when the server omits servidorAgora from its estado packets.
    fn xp_clock(&self, now:Instant)->u64 {
        match self.view.server_now {
            Some(server) => {
                // Accept epoch seconds as well as milliseconds if a protocol
                // revision changes the server clock's unit. Boost expiries
                // remain epoch milliseconds in the game's loja/guild state.
                let server_ms=if (1_000_000_000..10_000_000_000).contains(&server) {
                    server.saturating_mul(1_000)
                } else {server};
                server_ms.saturating_add(self.server_clock_seen_at
                    .map(|at|now.saturating_duration_since(at).as_millis() as u64)
                    .unwrap_or(0))
            },
            None => SystemTime::now().duration_since(UNIX_EPOCH)
                .unwrap_or_default().as_millis() as u64,
        }
    }
    fn refresh_timed_xp_bonuses(&mut self,now:Instant) {
        let level=self.view.trainer_level.unwrap_or(0);
        self.view.bonuses.delayed_xp_multiplier=catch_up_multiplier(
            self.view.bonuses.delayed_xp_target,level);
        let clock=self.xp_clock(now);
        self.view.bonuses.vip_active=match self.vip_flag {
            Some(false)=>false,
            Some(true)=>self.view.vip_until.is_none_or(|until|until>clock),
            None=>self.view.vip_until.is_some_and(|until|until>clock),
        };
        self.view.bonuses.guild_boost_active=self.view.guild_boost_until
            .is_some_and(|until|until>clock);
        // The server stores the redeemed Sacrifice boost as an epoch-ms
        // expiry in automation.sacrificio.ate. A missing field is not an
        // active boost; an expired one must stop affecting model XP even
        // if no new estado arrives.
        self.view.bonuses.sacrifice_xp_active=self.view.automation.as_ref()
            .and_then(|a|a.get("sacrificio"))
            .and_then(|s|s.get("ate"))
            .and_then(Value::as_u64)
            .is_some_and(|until|until>clock);
        self.view.bonuses.shiny_sacrifice_active=self.view.automation.as_ref()
            .and_then(|a|a.get("sacrificioShiny"))
            .is_some_and(|s|s.get("v").and_then(Value::as_u64)==Some(2)
                && s.get("ate").and_then(Value::as_u64).is_some_and(|until|until>clock));
        for (key,dest) in [
            ("xp",&mut self.view.bonuses.shop_trainer_xp_multiplier),
            ("pokexp",&mut self.view.bonuses.shop_pokemon_xp_multiplier)
        ] {
            let until=self.store_boost_until.get(key).copied().unwrap_or(0);
            *dest=if until>clock {
                self.boost_multipliers.get(key).copied().unwrap_or(1.0)
            }else{1.0};
        }
        self.view.bonuses.twitch_pct=if self.twitch_xp_until>clock {
            self.twitch_reported_pct
        }else{0.0};
        self.view.bonuses.kick_xp_pct=if self.kick_xp_until>clock {
            self.kick_reported_pct
        }else{0.0};

        // Since v1.408 the server publishes the exact XP multipliers used by
        // each kill. Mirror the official client's bonusXpAgora(): filter
        // expired timed parts, then retain any unexplained remainder so a new
        // server-side bonus never silently disappears from Atlas projections.
        let mut auth_tr=None;
        let mut auth_pk=None;
        if let Some(raw)=self.bonus_xp.as_ref().filter(|v|v.is_object()) {
            if let Some(parts)=raw.get("partes").and_then(Value::as_array) {
                let factor=|v:&Value,key:&str|v.get(key).and_then(Value::as_f64)
                    .filter(|n|n.is_finite()&&*n>0.0&&*n<=1000.0).unwrap_or(1.0);
                let all_tr=parts.iter().map(|p|factor(p,"tr")).product::<f64>();
                let all_pk=parts.iter().map(|p|factor(p,"pk")).product::<f64>();
                let total=|key:&str|raw.get(key).and_then(Value::as_f64)
                    .filter(|n|n.is_finite()&&*n>0.0).unwrap_or(1.0);
                let reported_tr=total("tr");
                let reported_pk=total("pk");
                let rem_tr=if all_tr>0.0 {reported_tr/all_tr}else{1.0};
                let rem_pk=if all_pk>0.0 {reported_pk/all_pk}else{1.0};
                let mut current_tr=rem_tr;
                let mut current_pk=rem_pk;
                for part in parts {
                    let active=part.get("ate").and_then(Value::as_u64)
                        .is_none_or(|until|until==0||until>clock);
                    if active {
                        if part.get("id").and_then(Value::as_str)==Some("atrasados")
                            && self.view.bonuses.delayed_xp_target.is_some() && level>0 {
                            let m=self.view.bonuses.delayed_xp_multiplier;
                            current_tr*=m;
                            current_pk*=m;
                        } else {
                            current_tr*=factor(part,"tr");
                            current_pk*=factor(part,"pk");
                        }
                    }
                }
                if current_tr.is_finite()&&current_tr>0.0 {
                    auth_tr=Some(current_tr);
                }
                if current_pk.is_finite()&&current_pk>0.0 {
                    auth_pk=Some(current_pk);
                }
            }
        }
        self.view.bonuses.authoritative_trainer_xp_multiplier=auth_tr;
        self.view.bonuses.authoritative_pokemon_xp_multiplier=auth_pk;

        self.view.bonuses.twitch_capture_active=self.twitch_capture_until>clock;
        self.view.bonuses.twitch_shiny_active=self.twitch_shiny_until>clock;
        self.view.bonuses.kick_capture_active=self.kick_capture_until>clock;
        self.view.bonuses.kick_shiny_active=self.kick_shiny_until>clock;
        self.view.bonuses.live_capture_multiplier=
            (if self.view.bonuses.twitch_capture_active {
                1.0+self.twitch_reported_pct/100.0
            }else{1.0})
            *(if self.view.bonuses.kick_capture_active {
                1.0+self.kick_reported_pct/100.0
            }else{1.0});
        self.view.bonuses.live_shiny_multiplier=
            (if self.view.bonuses.twitch_shiny_active {
                1.0+self.twitch_reported_pct/100.0
            }else{1.0})
            *(if self.view.bonuses.kick_shiny_active {
                1.0+self.kick_reported_pct/100.0
            }else{1.0});

        // Raid's reward has a separate farm component (max +5%). Newer
        // server snapshots can publish it alongside the raid XP part. Accept
        // the explicit percentage/total forms only; never infer farm from XP.
        let mut raid_farm=if self.raid_farm_reported_pct>0.0
            && (self.raid_farm_until==0||self.raid_farm_until>clock) {
            self.raid_farm_reported_pct
        } else {0.0};
        if let Some(raw)=self.bonus_xp.as_ref() {
            for part in raw.get("partes").and_then(Value::as_array)
                .into_iter().flatten() {
                if part.get("id").and_then(Value::as_str)!=Some("raid") {continue}
                let active=part.get("ate").and_then(Value::as_u64)
                    .is_none_or(|until|until==0||until>clock);
                if !active {continue}
                let direct=part.get("farmPct").or_else(||part.get("farm"))
                    .and_then(Value::as_f64);
                let from_total=part.get("total").and_then(Value::as_f64)
                    .map(|total|(total.clamp(0.0,25.0)*5.0/25.0).round());
                raid_farm=direct.or(from_total).unwrap_or(0.0).clamp(0.0,5.0);
                break;
            }
        }
        self.view.bonuses.raid_farm_pct=raid_farm;
    }
    fn merge_state(&mut self, state: &Value, now: Instant) {
        // Environmental combat modifiers. These fields are deliberately
        // tolerant because older/newer shards have used both scalar and
        // object wrappers for the seasonal type and Gym podium snapshot.
        let valid_type=|raw:&str|{
            let t=raw.trim().to_ascii_uppercase();
            matches!(t.as_str(),"NORMAL"|"FIRE"|"WATER"|"GRASS"|"ELECTRIC"|"ICE"|
                "FIGHTING"|"POISON"|"GROUND"|"FLYING"|"PSYCHIC"|"BUG"|"ROCK"|
                "GHOST"|"DRAGON"|"DARK"|"STEEL"|"FAIRY").then_some(t)
        };
        let seasonal_keys=["tipoSazonal","sazonalTipo","tipoDoDia","diaTipo"];
        let mut seasonal_seen=false;
        let mut seasonal=None;
        for key in seasonal_keys {
            if let Some(raw)=state.get(key) {
                seasonal_seen=true;
                seasonal=raw.as_str().and_then(&valid_type);
                break;
            }
        }
        for key in ["diaSazonal","sazonal"] {
            if seasonal_seen {break}
            if let Some(raw)=state.get(key) {
                seasonal_seen=true;
                seasonal=raw.as_str().and_then(&valid_type).or_else(||raw.get("tipo")
                    .and_then(Value::as_str).and_then(&valid_type));
            }
        }
        if seasonal_seen {self.view.seasonal_type=seasonal;}

        // State packets are deltas: only an explicit bicicleta field changes
        // the equipped bike. BookIdle follows the same merged-state contract.
        let is_full_state = state.get("cheio").and_then(Value::as_bool) == Some(true);
        if is_full_state {
            self.bicycle_state=None;
        }
        // Pokédex defeat counts (`pokedex[key].k`) feed Bestiary type bonuses.
        // Mirror shared/estado-delta.mjs: `cheio` or a full `pokedex` object
        // replaces the map, while `dexMud`/`dexFora` patch it incrementally.
        if let Some(raw_dex) = state.get("pokedex").and_then(Value::as_object) {
            let mut kills = BTreeMap::new();
            for (k_str, entry) in raw_dex {
                if let (Ok(key), Some(k)) = (k_str.parse::<u64>(), entry.get("k").and_then(Value::as_u64)) {
                    let canonical = canonical_species_id(key);
                    // Current spelling wins when a migration snapshot includes both.
                    if key != canonical && raw_dex.contains_key(&canonical.to_string()) { continue; }
                    if k > 0 { kills.insert(canonical, k); }
                }
            }
            self.view.pokedex_kills = Arc::new(kills);
        } else if is_full_state {
            self.view.pokedex_kills = Arc::new(BTreeMap::new());
        }
        if state.get("dexMud").is_some() || state.get("dexFora").is_some() {
            let kills = Arc::make_mut(&mut self.view.pokedex_kills);
            if let Some(mud) = state.get("dexMud").and_then(Value::as_object) {
                for (k_str, entry) in mud {
                    if let Ok(key) = k_str.parse::<u64>() {
                        let k = entry.get("k").and_then(Value::as_u64).unwrap_or(0);
                        let canonical = canonical_species_id(key);
                        if key != canonical && mud.contains_key(&canonical.to_string()) { continue; }
                        if k > 0 { kills.insert(canonical, k); } else { kills.remove(&canonical); }
                    }
                }
            }
            if let Some(fora) = state.get("dexFora").and_then(Value::as_array) {
                for item in fora {
                    let key = item.as_u64().or_else(|| item.as_str().and_then(|s| s.parse::<u64>().ok()));
                    if let Some(key) = key { kills.remove(&canonical_species_id(key)); }
                }
            }
        }
        if let Some(raw)=state.get("bicicleta") {
            let before=self.view.bicycle_factor.unwrap_or(1.0);
            if let Some(delta)=raw.as_object() {
                let mut merged=self.bicycle_state.take()
                    .filter(Value::is_object).unwrap_or_else(||serde_json::json!({}));
                // A changed equipped ID invalidates any previously merged
                // equipped rarity unless this same delta supplies its new value.
                // Otherwise an old equipadaRar can mask the rarity in lista.
                let equipped_id_changed=delta.get("equipada").is_some_and(|next| {
                    merged.get("equipada")
                        .is_none_or(|previous|!same_json_id(previous,next))
                });
                if equipped_id_changed && !delta.contains_key("equipadaRar") {
                    if let Some(target)=merged.as_object_mut() {
                        target.remove("equipadaRar");
                    }
                }
                if let Some(target)=merged.as_object_mut() {
                    for (key,value) in delta {
                        target.insert(key.clone(),value.clone());
                    }
                }
                self.bicycle_state=Some(merged);
            } else {
                self.bicycle_state=None;
            }
            let (rarity,factor)=self.bicycle_state.as_ref()
                .map(|bike|equipped_bicycle(bike,&self.bicycle_factors))
                .unwrap_or((None,None));
            self.view.bicycle_rarity=rarity;
            self.view.bicycle_factor=factor;
            let after=self.view.bicycle_factor.unwrap_or(1.0);
            if before.to_bits()!=after.to_bits() {
                // A measured KPH window spanning a bike change would mix two
                // movement speeds. Start a fresh baseline immediately.
                self.samples.clear();
                self.battle_samples.clear();
                self.battle_trainer=0;
                self.battle_pokemon=0;
                self.battle_trainer_receipts=0;
                self.battle_pokemon_receipts=0;
                self.battle_gold=0;
                self.battle_gold_receipts=0;
                self.last_battle_at=None;
                self.last_combat_at=None;
                self.battle_samples.push_back(BattleSample{
                    at:now,trainer:0,pokemon:0,gold:0,kills:self.session_kills,
                    trainer_receipts:0,pokemon_receipts:0,gold_receipts:0,
                });
                self.view.measurements=HuntMeasurements::default();
                self.view.sample_quality="Warming up after bicycle change".into();
            }
        }

        if let Some(raw)=state.get("ginasiosPodio").or_else(||state.get("ginasiosPodium")) {
            let mut podium=BTreeMap::new();
            if let Some(rows)=raw.as_object() {
                for (kind,place) in rows {
                    if let (Some(kind),Some(place))=(valid_type(kind),place.as_u64()
                        .filter(|place|(1..=3).contains(place))) {
                        podium.insert(kind,place as u8);
                    }
                }
            } else if let Some(rows)=raw.as_array() {
                for row in rows {
                    let kind=row.get("tipo").and_then(Value::as_str).and_then(&valid_type);
                    let place=row.get("lugar").or_else(||row.get("posicao"))
                        .and_then(Value::as_u64).filter(|place|(1..=3).contains(place));
                    if let (Some(kind),Some(place))=(kind,place) {
                        podium.insert(kind,place as u8);
                    }
                }
            }
            self.view.gym_podium=Arc::new(podium);
        } else if let Some(rows)=state.get("ginasios").and_then(Value::as_array) {
            // Legacy snapshot exposes only Gym leaders.
            self.view.gym_podium=Arc::new(rows.iter().filter_map(Value::as_str)
                .filter_map(&valid_type).map(|kind|(kind,1u8)).collect());
        }

        if let Some(raw)=state.get("bonusXp") {
            self.bonus_xp=raw.is_object().then(||raw.clone());
            if let Some(parts)=raw.get("partes").and_then(Value::as_array) {
                if let Some(target)=parts.iter().find(|p|p.get("id").and_then(Value::as_str)==Some("atrasados"))
                    .and_then(|p|p.get("alvo")).and_then(Value::as_u64)
                    .and_then(|n|u32::try_from(n).ok()) {
                    self.view.bonuses.delayed_xp_target=Some(target);
                }
            }
        }
        let direct_raid=state.get("raidFarmPct")
            .or_else(||state.get("bonusRaidFarmPct"))
            .and_then(Value::as_f64)
            .or_else(||state.get("raid").and_then(|raid|
                raid.get("farmPct").or_else(||raid.get("farm"))
                    .and_then(Value::as_f64)));
        if let Some(pct)=direct_raid.filter(|pct|pct.is_finite()) {
            self.raid_farm_reported_pct=pct.clamp(0.0,5.0);
            self.raid_farm_until=state.get("raidFarmAte")
                .or_else(||state.get("bonusRaidFarmAte"))
                .and_then(Value::as_u64)
                .or_else(||state.get("raid").and_then(|raid|
                    raid.get("ate").or_else(||raid.get("until"))
                        .and_then(Value::as_u64)))
                .unwrap_or(0);
        }

        // Switch hunt before applying its opponent. On a welcome, the same
        // state already includes the new wild encounter; do not clear it after.
        if let Some(slug) = state.get("huntSlug").and_then(Value::as_str) {
            self.adopt_hunt(slug, now);
        }
        if let Some(raw)=state.get("chanceBossToken") {
            self.view.boss_token_chance=raw.as_f64()
                .filter(|p|p.is_finite()&&(0.0..=1.0).contains(p));
        }
        if let Some(raw)=state.get("tierOutland")
            .or_else(||state.get("outlandTier"))
            .or_else(||state.get("outland_tier")) {
            self.view.outland_tier=raw.as_u64()
                .filter(|tier|crate::native_atlas_models::valid_outland_tier_id(*tier))
                .and_then(|tier|u8::try_from(tier).ok());
            let confirmed=self.view.outland_tier
                .and_then(|tier|self.view.resolve_outland_tier(tier));
            if confirmed.is_some() && self.view.pending_outland_tier==confirmed{
                self.view.pending_outland_tier=None;
                self.pending_outland_at=None;
                self.view.outland_tier_error=None;
            }
        }
        if let Some(nick) = state.get("nick").and_then(Value::as_str)
            .map(str::trim).filter(|nick|!nick.is_empty()) {
            self.view.account_nick = Some(nick.to_owned());
        }
        // State packets are deltas. Only replace the seasonal type when the
        // server actually includes diaSazonal; explicit null clears it.
        if let Some(raw)=state.get("diaSazonal") {
            self.view.seasonal_type=parse_seasonal_type(raw);
        }
        if let Some(value) = Self::num(state, "diamonds") { self.view.diamonds = Some(value); }
        if let Some(value) = Self::num(state, "orbs") { self.view.orbs = Some(value); }
        if let Some(value) = Self::num(state, "servidorAgora") {
            self.view.server_now = Some(value);
            self.server_clock_seen_at = Some(now);
        }
        if let Some(value) = Self::num(state, "centroLivreEm") { self.view.center_free_at = Some(value); }
        if let Some(value)=state.get("vipAte") {
            self.view.vip_until=value.as_u64();
            self.view.bonuses.vip_known=true;
        }
        if let Some(data) = state.get("automation") {
            if data.is_object() {
                let mut merged = self.view.automation.take()
                    .filter(Value::is_object).unwrap_or_else(||serde_json::json!({}));
                if let (Some(a), Some(b)) = (merged.as_object_mut(),data.as_object()) {
                    for (k,v) in b { a.insert(k.clone(),v.clone()); }
                }
                self.view.automation = Some(merged);
            }
        }
        for (key, target) in [
            ("balls", true), ("items", false)
        ] {
            if let Some(raw) = state.get(key).and_then(Value::as_object) {
                let inventory = raw.iter().filter_map(|(id,count)|{
                    Some((id.parse::<u64>().ok()?,count.as_u64()?))
                }).collect::<BTreeMap<_,_>>();
                if target { self.view.balls = Arc::new(inventory); }
                else { self.view.items = Arc::new(inventory); }
            }
        }
        if let Some(wild) = state.get("selvagem") {
            let previous = self.view.wild.clone();
            self.view.wild = Self::parse_wild(wild, previous.as_ref());
            // The first confirmed encounter also establishes combat activity.
            if self.view.wild.as_ref().is_some_and(|current| {
                previous.as_ref().is_none_or(|old|
                    old.slot != current.slot ||
                    old.species_id != current.species_id ||
                    old.name != current.name ||
                    old.hp != current.hp ||
                    old.max_hp != current.max_hp)
            }) {
                self.last_combat_at = Some(now);
            }
        }
        if let Some(level) = Self::num(state, "level") {
            self.view.trainer_level = Some(level.min(u32::MAX as u64) as u32);
        }
        if let Some(xp) = Self::num(state, "xp") { self.view.trainer_xp = Some(xp); }
        if let Some(gold) = Self::num(state, "gold") { self.view.gold = Some(gold); }
        if let Some(raw_id) = state.get("activeId") {
            let new_id=raw_id.as_u64().filter(|id|*id>0);
            if self.active_id != new_id {
                // Switching or clearing active Pokémon invalidates observed
                // Pokémon XP comparisons. An explicit null must clear it.
                self.samples.clear();
                self.battle_samples.clear();
                self.battle_trainer=0;
                self.battle_pokemon=0;
                self.battle_trainer_receipts=0;
                self.battle_pokemon_receipts=0;
                self.battle_gold=0;
                self.battle_gold_receipts=0;
                self.last_battle_at=None;
                self.last_combat_at=None;
                self.battle_samples.push_back(BattleSample{
                    at:now,trainer:0,pokemon:0,gold:0,kills:self.session_kills,
                    trainer_receipts:0,pokemon_receipts:0,gold_receipts:0,
                });
                self.view.measurements = HuntMeasurements::default();
            }
            self.active_id=new_id;
        }
        if let Some(center) = state.get("noCentro").and_then(Value::as_bool) {
            self.view.in_center = center;
            if center {
                self.view.wild = None;
                self.view.pending_center = false;
            }
        }
        if let Some(pokemons) = state.get("pokemons").and_then(Value::as_array) {
            self.view.roster_ready = true;
            // Even an empty authoritative depot must invalidate the previously
            // published Arc roster; otherwise sold Pokémon remain visible.
            self.pokemon.clear();
            self.roster_dirty=true;
            for p in pokemons { self.set_pokemon(p); }
        }
        if let Some(patches) = state.get("pkMud").and_then(Value::as_array) {
            for p in patches { self.set_pokemon(p); }
        }
        // The upstream estado-delta merger patches existing IDs only, then
        // removes pkFora IDs. Honor both so depot counts can fall as well as rise.
        if let Some(patches) = state.get("pkParcial").and_then(Value::as_array) {
            for p in patches {
                if Self::num(p, "id").is_some_and(|id| self.pokemon.contains_key(&id)) {
                    self.set_pokemon(p);
                }
            }
        }
        if let Some(removed) = state.get("pkFora").and_then(Value::as_array) {
            for id in removed.iter().filter_map(Value::as_u64) {
                if self.pokemon.remove(&id).is_some() {
                    self.roster_dirty = true;
                }
            }
        }
        self.view.pokemon_count = self.pokemon.len();
        self.view.active_pokemon = self.active_id.and_then(|id| self.pokemon.get(&id).cloned());
        if let Some(event) = state.get("evento") {
            if let Some(n) = event.get("xpTreinadorPct").and_then(Value::as_f64) {
                self.view.bonuses.trainer_event_pct = n;
                self.view.bonuses.trainer_event_known = true;
            }
            if let Some(n) = event.get("xpPokemonPct").and_then(Value::as_f64) {
                self.view.bonuses.pokemon_event_pct = n;
                self.view.bonuses.pokemon_event_known = true;
            }
        }
        if let Some(n) = state.get("guildBonusPct").and_then(Value::as_f64) {
            self.view.bonuses.guild_pct = n;
            self.view.bonuses.guild_known = true;
        }
        if let Some(twitch) = state.get("twitch") {
            // Since PokéIdle v1.400, Twitch matches Kick: pct is only the
            // configured reward amount. XP is active exclusively while the
            // independently redeemed bonus.xp expiry is in the future.
            if let Some(bonus)=twitch.get("bonus") {
                self.twitch_xp_until=bonus.get("xp").and_then(Value::as_u64).unwrap_or(0);
                self.twitch_capture_until=bonus.get("captura").and_then(Value::as_u64).unwrap_or(0);
                self.twitch_shiny_until=bonus.get("shiny").and_then(Value::as_u64).unwrap_or(0);
                self.view.bonuses.twitch_known=true;
            }
            if let Some(pct)=twitch.get("pct").and_then(Value::as_f64) {
                self.twitch_reported_pct=if pct.is_finite(){pct.max(0.0)}else{0.0};
                self.view.bonuses.twitch_known=true;
            }
        }
        // Preserve bonuses from a full welcome across partial estado deltas;
        // absent loja/kick fields are not evidence that a boost ended.
        if let Some(shop)=state.get("loja"){
            // The official client uses loja.vip to gate VIP Auto PvP and other
            // VIP-only controls. vipAte is useful for expiry display/timing,
            // but it is not guaranteed to be present in every state shape.
            if let Some(vip)=shop.get("vip").and_then(Value::as_bool) {
                self.vip_flag=Some(vip);
                self.view.bonuses.vip_known=true;
            }
            if let Some(boosts)=shop.get("boosts").and_then(Value::as_object){
                for (key,raw) in boosts{
                    if let Some(until)=raw.as_u64(){
                        self.store_boost_until.insert(key.clone(),until);
                    }
                }
            }
            if let Some(raw)=shop.get("vipAte"){
                self.view.vip_until=raw.as_u64();
                self.view.bonuses.vip_known=true;
            }
            if let Some(late)=shop.get("atrasados"){
                self.view.bonuses.delayed_xp_target=Some(late.get("alvo")
                    .and_then(Value::as_u64).and_then(|n|u32::try_from(n).ok()).unwrap_or(0));
            }
        }
        if let Some(kick)=state.get("kick"){
            if let Some(bonus)=kick.get("bonus") {
                self.kick_xp_until=bonus.get("xp").and_then(Value::as_u64).unwrap_or(0);
                self.kick_capture_until=bonus.get("captura").and_then(Value::as_u64).unwrap_or(0);
                self.kick_shiny_until=bonus.get("shiny").and_then(Value::as_u64).unwrap_or(0);
            }
            if let Some(pct)=kick.get("pct").and_then(Value::as_f64) {
                self.kick_reported_pct=if pct.is_finite(){pct.max(0.0)}else{0.0};
            }
        }
        let clock=self.xp_clock(now);
        let loot_expiry=self.store_boost_until.get("loot").copied().unwrap_or(0);
        let store_loot=if clock>0&&loot_expiry>clock {
            (self.boost_multipliers.get("loot").copied().unwrap_or(1.0)-1.0)*100.0
        }else{0.0};
        let farm_event=state.get("evento").and_then(|e|e.get("farmPct")
            .or_else(||e.get("lootPct"))).and_then(Value::as_f64).unwrap_or(0.0);
        self.view.bonuses.extra_loot_pct=store_loot+farm_event.max(0.0);
        if let Some(raw)=state.get("guild").and_then(|g|g.get("boostAte")){
            self.view.guild_boost_until=raw.as_u64();
            self.view.bonuses.guild_boost_known=true;
        }
        self.refresh_timed_xp_bonuses(now);
        self.sample(now);
    }
    fn catalog(&mut self, list: &[Value]) {
        let mut hunts = Vec::new();
        for item in list {
            let Some(slug) = item.get("slug").or_else(|| item.get("s"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty() && s.len() <= 128) else { continue };
            // Support full game entries and compact [species ID, weight]
            // entries; a partial catalog must not suppress hunt artwork.
            let mut species = item.get("especies").or_else(|| item.get("e"))
                .and_then(Value::as_array)
                .map(|entries| entries.iter().filter_map(|entry| {
                    let (id, weight) = if let Some(pair) = entry.as_array() {
                        (pair.first()?.as_u64()?,
                         pair.get(1).and_then(Value::as_f64).unwrap_or(1.0))
                    } else if let Some(id) = entry.as_u64() {
                        (id, 1.0)
                    } else {
                        (entry.get("pokeId").or_else(|| entry.get("speciesId"))
                            .or_else(|| entry.get("id")).and_then(Value::as_u64)?,
                         entry.get("pontos").or_else(|| entry.get("weight"))
                            .or_else(|| entry.get("peso")).and_then(Value::as_f64)
                            .unwrap_or(1.0))
                    };
                    (id > 0 && weight.is_finite())
                        .then_some(HuntSpecies { id: canonical_species_id(id), weight: weight.max(0.0) })
                }).collect::<Vec<_>>()).unwrap_or_default();
            // Some single-species hunts expose the ID directly rather than
            // as an array. Retain that explicit ID instead of name guessing.
            if species.is_empty() {
                let id = item.get("pokeId").or_else(|| item.get("speciesId"))
                    .or_else(|| item.get("especieId"))
                    .or_else(|| item.get("especie")).and_then(Value::as_u64)
                    .or_else(|| item.get("especie")
                        .and_then(|entry| entry.get("pokeId"))
                        .and_then(Value::as_u64));
                if let Some(id) = id.filter(|id| *id > 0) {
                    species.push(HuntSpecies { id: canonical_species_id(id), weight: 1.0 });
                }
            }
            hunts.push(HuntEntry {
                slug: slug.to_owned(),
                name: item.get("nome").or_else(||item.get("name"))
                    .or_else(||item.get("n"))
                    .and_then(Value::as_str).unwrap_or(slug).to_owned(),
                area: item.get("area").or_else(||item.get("a"))
                    .and_then(Value::as_str).unwrap_or("").to_owned(),
                region: item.get("regiao").or_else(||item.get("region"))
                    .or_else(||item.get("r"))
                    .and_then(Value::as_str).unwrap_or("").to_owned(),
                level: Self::num(item, "nivel")
                    .or_else(||Self::num(item,"level"))
                    .or_else(||Self::num(item,"nv"))
                    .unwrap_or(0).min(u32::MAX as u64) as u32,
                total_spawns: Self::num(item, "totalSpawns").unwrap_or(0).min(u32::MAX as u64) as u32,
                looktype: Self::num(item, "looktype"),
                species,
            });
        }
        self.view.catalog_ready = true;
        self.view.hunts = Arc::new(hunts);
        if let Some(slug) = self.view.hunt_slug.as_deref() {
            let resolved = self.view.hunts.iter()
                .find(|hunt| hunt.slug == slug)
                .and_then(representative_hunt_species)
                .or_else(|| species_id_from_hunt_name(slug));
            self.view.hunt_art_species = resolved.or(self.view.hunt_art_species);
        }
    }
    #[cfg(test)]
    pub fn ingest(&mut self, raw: &str, now: Instant) {
        let Ok(frame) = serde_json::from_str::<Value>(raw) else { return };
        self.ingest_value(&frame, now);
    }
    pub fn ingest_value(&mut self, frame: &Value, now: Instant) {
        match frame.get("t").and_then(Value::as_str) {
            Some("welcome") => {
                // A welcome replaces the account snapshot. Never carry timed
                // modifiers from a previous login when an older shard omits them.
                self.view.party_move_pending=None;
                self.view.party_move_confirmed=false;
                self.view.party_move_error=None;
                self.bonus_xp=None;
                self.view.bonuses.delayed_xp_target=None;
                self.view.bonuses.shiny_sacrifice_active=false;
                self.raid_farm_reported_pct=0.0;
                self.raid_farm_until=0;
                self.view.seasonal_type=None;
                self.view.bicycle_rarity=None;
                self.view.bicycle_factor=None;
                self.bicycle_state=None;
                self.bicycle_factors=bicycle_factors_from_welcome(frame.get("bicicletas"));
                self.view.gym_podium=Arc::new(BTreeMap::new());
                self.view.pokedex_kills=Arc::new(BTreeMap::new());
                self.twitch_xp_until=0;
                self.twitch_capture_until=0;
                self.twitch_shiny_until=0;
                self.kick_xp_until=0;
                self.kick_capture_until=0;
                self.kick_shiny_until=0;
                if let Some(boosts)=frame.get("tiposBoost").and_then(Value::as_array){
                    self.boost_multipliers=boosts.iter().filter_map(|row|{
                        let key=row.get("chave").and_then(Value::as_str)?;
                        let mult=row.get("mult").and_then(Value::as_f64)?;
                        (mult.is_finite()&&mult>=1.0).then_some((key.to_owned(),mult))
                    }).collect();
                }
                self.view.boss_token_chance=frame.get("chanceBossToken")
                    .and_then(Value::as_f64)
                    .filter(|p|p.is_finite()&&(0.0..=1.0).contains(p));
                let valid_prob=|v:Option<&Value>|v.and_then(Value::as_f64)
                    .filter(|p|p.is_finite()&&(0.0..=1.0).contains(p));
                self.view.key_fragment_chance=valid_prob(
                    frame.get("casas").and_then(|c|c.get("fragmento")).and_then(|f|f.get("chanceDrop")));
                self.view.shiny_stone_fragment_chance=valid_prob(
                    frame.get("shinyStone").and_then(|s|s.get("chanceDrop")));
                self.view.bicycle_fragment_chance=valid_prob(
                    frame.get("bicicletas").and_then(|b|b.get("fragmento")).and_then(|f|f.get("chanceDrop")));
                self.view.outland_catalog=frame.get("catalogoOutlandTiers")
                    .or_else(||frame.get("outlandTiers"))
                    .and_then(parse_outland_catalog);
                if let Some(catalog) = frame.get("catalogoBolas").and_then(Value::as_array) {
                    self.view.ball_names=Arc::new(catalog.iter().filter_map(|ball| {
                        Some((ball.get("id").and_then(Value::as_u64)?,
                            ball.get("nome").or_else(||ball.get("name"))
                                .and_then(Value::as_str)?.to_owned()))
                    }).collect());
                    self.view.ball_quotes=Arc::new(catalog.iter().filter_map(|ball|{
                        let id=ball.get("id").and_then(Value::as_u64)?;
                        let num=|keys:&[&str]|keys.iter().find_map(|key|
                            ball.get(*key).and_then(Value::as_f64)
                                .filter(|v|v.is_finite()&&*v>=0.0));
                        Some((id,BallQuote{
                            efficiency:num(&["catchRate","efficiency"]).filter(|v|*v>0.0),
                            gold_price:num(&["priceGold","precoGold","goldPrice"]),
                            diamond_price:num(&["priceDiamond","precoDiamantes","diamondPrice"]),
                        }))
                    }).collect());
                }
                if let Some(hunts) = frame.get("hunts").and_then(Value::as_array) {
                    self.catalog(hunts);
                }
                if let Some(state) = frame.get("estado") { self.merge_state(state, now); }
            }
            Some("estado") => {
                if let Some(state) = frame.get("estado") { self.merge_state(state, now); }
            }
            Some("campo.init") => {
                let map=frame.get("mapa").and_then(Value::as_str)
                    .map(str::trim).filter(|map|!map.is_empty());
                let slug=frame.get("slug").and_then(Value::as_str)
                    .map(str::trim).filter(|slug|!slug.is_empty());
                if let Some(map) = map {
                    self.view.field_map = Some(map.to_owned());
                }
                if let Some(slug) = slug {
                    self.view.field_slug = Some(slug.to_owned());
                    // campo.init is a second server-confirmed location signal.
                    // Accept it as the hunt only when it matches an unlocked
                    // catalog slug; arbitrary maps are not necessarily hunts.
                    if self.view.hunts.iter().any(|hunt| hunt.slug == slug) {
                        if let Some(map)=map {
                            let changed={
                                let learned=Arc::make_mut(&mut self.view.learned_hunt_maps);
                                if learned.get(slug).is_none_or(|old|old!=map) {
                                    learned.insert(slug.to_owned(),map.to_owned());
                                    true
                                }else{false}
                            };
                            if changed {
                                self.view.pacing_revision=self.view.pacing_revision.wrapping_add(1);
                            }
                        }
                        self.adopt_hunt(slug, now);
                        self.view.in_center = false;
                    }
                }
                if let Some(timestamp) = Self::num(&frame, "ts") {
                    self.view.field_init_timestamp = Some(timestamp);
                }
            }
            Some("batalha") => {
                if let Some(events) = frame.get("ev").and_then(Value::as_array) {
                    for e in events {
                        // Navigation/status events do not establish fighting.
                        // All other confirmed battle events do, even before a kill.
                        if e.get("k").and_then(Value::as_str).is_some_and(|kind|
                            !matches!(kind, "hunt" | "centro")
                        ) {
                            self.last_combat_at = Some(now);
                        }
                        match e.get("k").and_then(Value::as_str) {
                            Some("hunt") => if let Some(slug) = e.get("slug").and_then(Value::as_str) {
                                self.adopt_hunt(slug, now);
                                self.view.in_center = false;
                            },
                            Some("centro") => {
                                self.view.in_center = true;
                                self.view.pending_center = false;
                                self.view.wild = None;
                            },
                            Some("morte") if e.get("quem").and_then(Value::as_str) == Some("selvagem") => {
                                self.session_kills = self.session_kills.saturating_add(1);
                                self.last_battle_at=Some(now);
                                self.last_combat_at=Some(now);
                                self.view.battle_kills = self.session_kills;
                                let session=&mut self.view.session;
                                session.kills=session.kills.saturating_add(1);
                                // Battle receipts are authoritative even when the
                                // game sends no subsequent estado/pkMud delta.
                                if let Some(xp) = Self::num(e, "xpTreinador") {
                                    self.battle_trainer=self.battle_trainer.saturating_add(xp);
                                    self.battle_trainer_receipts=
                                        self.battle_trainer_receipts.saturating_add(1);
                                }
                                if let Some(xp) = Self::num(e, "xpPokemon") {
                                    self.battle_pokemon=self.battle_pokemon.saturating_add(xp);
                                    self.battle_pokemon_receipts=
                                        self.battle_pokemon_receipts.saturating_add(1);
                                }
                                // "ouro" is the actual kill payout, including the new
                                // converted loot bonus; "ouroVendaAuto" is a sale, not raw gold.
                                // Require a receipt for every kill in the observation window.
                                if let Some(gold) = Self::num(e, "ouro") {
                                    self.battle_gold=self.battle_gold.saturating_add(gold);
                                    self.battle_gold_receipts=
                                        self.battle_gold_receipts.saturating_add(1);
                                }
                                if self.battle_samples.is_empty() {
                                    self.battle_samples.push_back(BattleSample {
                                        at: now, trainer: 0, pokemon: 0, gold: 0, kills: 0,
                                        trainer_receipts: 0, pokemon_receipts: 0, gold_receipts: 0,
                                    });
                                }
                                self.battle_samples.push_back(BattleSample {
                                    at: now, trainer: self.battle_trainer,
                                    pokemon: self.battle_pokemon, gold: self.battle_gold,
                                    kills: self.session_kills,
                                    trainer_receipts: self.battle_trainer_receipts,
                                    pokemon_receipts: self.battle_pokemon_receipts,
                                    gold_receipts: self.battle_gold_receipts,
                                });
                                for (key,dest) in [
                                    ("xpTreinador",&mut session.trainer_xp),
                                    ("xpPokemon",&mut session.pokemon_xp),
                                    ("ouro",&mut session.combat_gold),
                                    ("ouroVendaAuto",&mut session.auto_sale_gold)
                                ] {
                                    *dest=dest.saturating_add(Self::num(e,key).unwrap_or(0));
                                }
                                if let Some(drops)=e.get("drops").and_then(Value::as_array) {
                                    for drop in drops {
                                        let item_id=Self::num(drop,"itemId")
                                            .or_else(||Self::num(drop,"id"));
                                        let name=if item_id==Some(crate::native_atlas_models::SACRIFICE_BONE_ID){
                                            Some("Sacrifice Bone")
                                        }else{
                                            drop.get("nome").or_else(||drop.get("name"))
                                                .and_then(Value::as_str)
                                                .map(str::trim).filter(|n|!n.is_empty())
                                        };
                                        let Some(name)=name else {continue};
                                        // Upstream session accounting defaults an omitted drop quantity to one.
                                        let quantity=Self::num(drop,"ganho").filter(|n|*n>0)
                                            .or_else(||Self::num(drop,"qtd").filter(|n|*n>0))
                                            .unwrap_or(1);
                                        let total=session.acquired.entry(name.to_owned()).or_default();
                                        *total=total.saturating_add(quantity);
                                        self.recent_drops.push_front((name.to_owned(),quantity));
                                        self.recent_drops.truncate(30);
                                    }
                                    session.recent_drops=self.recent_drops.iter().cloned().collect();
                                }
                            }
                            Some("bola") => {
                                let session=&mut self.view.session;
                                let captured=e.get("sucesso").and_then(Value::as_bool)==Some(true);
                                if let Some(ball_id)=Self::num(e,"ballId") {
                                    let total=session.balls_used.entry(ball_id).or_default();
                                    *total=total.saturating_add(1);
                                    if captured {
                                        session.ball_captures=session.ball_captures.saturating_add(1);
                                    }
                                }
                                let shiny=e.get("shiny").and_then(Value::as_bool)==Some(true);
                                if shiny {session.shiny_seen=session.shiny_seen.saturating_add(1);}
                                if captured {
                                    self.view.captures=self.view.captures.saturating_add(1);
                                    session.captures=session.captures.saturating_add(1);
                                    if shiny {session.shiny_captured=session.shiny_captured.saturating_add(1);}
                                }
                            }
                            Some("fugiu") if e.get("shiny").and_then(Value::as_bool)==Some(true) => {
                                self.view.session.shiny_seen=self.view.session.shiny_seen.saturating_add(1);
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
        if let Some(events) = frame.get("ev").and_then(Value::as_array) {
            for e in events {
                if e.get("k").and_then(Value::as_str) == Some("autoVendaDepot") {
                    if let Some(auto) = self.view.automation.as_mut().and_then(Value::as_object_mut) {
                        auto.insert(
                            "autoVendaDepot".into(),
                            Value::Bool(e.get("ativo").and_then(Value::as_bool) == Some(true)),
                        );
                    }
                }
            }
        }
        // Update battle-derived rates on every relevant server frame. Without
        // this, the old dashboard showed zero/blank XP until an estado arrived.
        self.refresh_battle_rates(now);
        self.expire_outland_request(now);
        self.observe_party_move(frame,now);
        if self.pending_at.is_some_and(|at| now.saturating_duration_since(at) > Duration::from_secs(20)) {
            self.command_failed("Hunt switch not confirmed by game server");
        }
    }
    fn refresh_battle_rates(&mut self, now: Instant) {
        while self.battle_samples.len() > 1 &&
            self.battle_samples.front().is_some_and(|sample|
                now.saturating_duration_since(sample.at) > WINDOW) {
            self.battle_samples.pop_front();
        }
        let (Some(first), Some(last)) =
            (self.battle_samples.front(), self.battle_samples.back()) else { return };
        let seconds = last.at.saturating_duration_since(first.at).as_secs_f64();
        if seconds < MIN_MEASUREMENT || last.kills <= first.kills { return; }
        let scale = 3600.0 / seconds;
        let kills = last.kills.saturating_sub(first.kills);
        let measurements = &mut self.view.measurements;
        measurements.seconds = seconds;
        measurements.kills = kills;
        measurements.kills_h = kills as f64 * scale;
        measurements.valid_trainer =
            last.trainer_receipts.saturating_sub(first.trainer_receipts)==kills;
        measurements.valid_pokemon =
            last.pokemon_receipts.saturating_sub(first.pokemon_receipts)==kills;
        if measurements.valid_trainer {
            measurements.trainer_xp_h =
                last.trainer.saturating_sub(first.trainer) as f64 * scale;
        }
        if measurements.valid_pokemon {
            measurements.pokemon_xp_h =
                last.pokemon.saturating_sub(first.pokemon) as f64 * scale;
        }
        measurements.valid_gross_gold =
            last.gold_receipts.saturating_sub(first.gold_receipts)==kills;
        if measurements.valid_gross_gold {
            measurements.gold_gross_h =
                last.gold.saturating_sub(first.gold) as f64 * scale;
        }
        measurements.window_samples = self.battle_samples.len();
        self.view.sample_quality = if kills < 5 {
            "Early estimate · fewer than five battles recorded".into()
        } else {
            "Recorded battles · last 10 minutes".into()
        };
    }
    fn sample(&mut self, now: Instant) {
        let item = Sample {
            at: now, trainer: self.view.trainer_xp,
            pokemon: self.view.active_pokemon.as_ref().and_then(|p| p.xp),
            gold: self.view.gold, kills: self.session_kills,
        };
        if self.samples.back().is_some_and(|old| now.saturating_duration_since(old.at) < Duration::from_secs(1)) {
            return;
        }
        self.samples.push_back(item);
        while self.samples.front().is_some_and(|old| now.saturating_duration_since(old.at) > WINDOW) {
            self.samples.pop_front();
        }
        let Some(first) = self.samples.front() else { return };
        let Some(last) = self.samples.back() else { return };
        let sec = last.at.saturating_duration_since(first.at).as_secs_f64();
        if sec < MIN_MEASUREMENT {
            // Preserve a more specific reset reason while the new measurement
            // window is warming up; the generic message must not erase it.
            if self.view.sample_quality != "Warming up after bicycle change" {
                self.view.sample_quality = "Warming up · minimum 20 seconds".into();
            }
            return;
        }
        let scale = 3600.0 / sec;
        let rate = |a: Option<u64>, b: Option<u64>| -> Option<f64> {
            let (Some(a), Some(b)) = (a, b) else { return None };
            if b < a { return None }
            Some((b - a) as f64 * scale)
        };
        let kills = last.kills.saturating_sub(first.kills);
        // Net gold may be negative after potions, restock purchases or other
        // spend; hiding decreases incorrectly shows "no data".
        let net_gold = match (first.gold, last.gold) {
            (Some(a),Some(b)) => Some((b as i128 - a as i128) as f64 * scale),
            _ => None
        };
        self.view.measurements = HuntMeasurements {
            seconds: sec, kills, kills_h: kills as f64 * scale,
            trainer_xp_h: rate(first.trainer, last.trainer).unwrap_or(0.0),
            pokemon_xp_h: rate(first.pokemon, last.pokemon).unwrap_or(0.0),
            gold_net_h: net_gold.unwrap_or(0.0),
            gold_gross_h: self.view.measurements.gold_gross_h,
            valid_gross_gold: self.view.measurements.valid_gross_gold,
            valid_trainer: rate(first.trainer, last.trainer).is_some(),
            valid_pokemon: rate(first.pokemon, last.pokemon).is_some(),
            valid_gold: net_gold.is_some(),
            window_samples: self.samples.len(),
            last_battle_age_secs: self.view.measurements.last_battle_age_secs,
            combat_event_age_secs: self.view.measurements.combat_event_age_secs,
        };
        self.view.sample_quality = if kills < 5 {
            "Early estimate · fewer than five battles recorded".into()
        } else { "Observed live · rolling 10-minute window".into() };
    }
}

/// Exact unboosted level XP formula used by PokéIdle. Trainer and Pokémon
/// rewards use separate multipliers, not the sum of the two channels.
/// Upstream shared/boost-atrasados.mjs, v1.542.6.
pub(crate) fn catch_up_multiplier(target:Option<u32>,level:u32)->f64 {
    if level==0 || !target.is_some_and(|n|level<n) {1.0}
    else if level<3000 {500.0} else {10.0}
}
pub fn base_xp(level: u32) -> f64 {
    let n = level as f64;
    if level <= 150 { (0.6 * n * n).floor() + 8.0 }
    else { (13_500.0 * (n / 150.0).powf(1.25)).floor() }
}
/// Actual base Coins per kill from shared/sell-value.mjs, capped at level 25k.
pub fn base_gold(level: u32) -> f64 {
    if level == 0 { return 0.0; }
    let exponent = (6000.0_f64 / 36.0).ln() / 5000.0_f64.ln();
    (36.0 * (level.min(25_000) as f64).powf(exponent)).round().max(1.0)
}
/// Since 15 Oct 2026 the ordinary loot value is credited as Coins at death,
/// not dropped as NPC-sellable items. This matches ouroDoAbate in the game's
/// shared/recompensa-hunt.mjs; boosts multiply only the converted loot part.
pub fn gross_gold_per_kill(level: u32, loot_boost_pct: f64) -> f64 {
    if level == 0 { return 0.0; }
    let base = base_gold(level);
    let cap = base_gold(25_000);
    let target_base = if level <= 25_000 {
        base
    } else {
        cap * (level as f64 / 25_000.0).powf(0.30)
    };
    let loot = (target_base * 1.15).round().max(base) - base;
    let bonus = if loot_boost_pct.is_finite() { loot_boost_pct.max(0.0) } else { 0.0 };
    base + (loot * (1.0 + bonus / 100.0)).round()
}
/// A comparable *scenario* at the presently observed kill pace. Not an
/// estimate of a different hunt's actual DPS, travel or XP bonuses.
pub fn atlas_pace_scenario(hunt: &HuntEntry, measured_kills_h: f64) -> Option<(f64, f64)> {
    if measured_kills_h <= 0.0 || hunt.level == 0 { return None }
    Some((base_xp(hunt.level) * measured_kills_h,
        gross_gold_per_kill(hunt.level, 0.0) * measured_kills_h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn boss_token_chance_uses_authoritative_welcome_and_state_value() {
        let now=Instant::now();
        let mut intel=HuntIntel::new();
        intel.ingest_value(&json!({"t":"welcome","chanceBossToken":0.0002,
            "estado":{"level":150}}),now);
        assert_eq!(intel.snapshot().boss_token_chance,Some(0.0002));
        intel.ingest_value(&json!({"t":"estado","estado":{"chanceBossToken":0.0003}}),now);
        assert_eq!(intel.snapshot().boss_token_chance,Some(0.0003));
        intel.ingest_value(&json!({"t":"estado","estado":{"chanceBossToken":2.0}}),now);
        assert_eq!(intel.snapshot().boss_token_chance,None);
        intel.on_disconnect();
        assert_eq!(intel.snapshot().boss_token_chance,None);
    }

    #[test]
    fn bicycle_fallbacks_match_upstream_hunt_speed_not_town_square_speed() {
        let factors=default_bicycle_factors();
        for (rarity,expected) in [
            ("comum",2.0),("incomum",2.2),("rara",2.6),
            ("mitica",3.0),("lendaria",3.5)
        ] {
            assert_eq!(factors.get(rarity).copied(),Some(expected),"{rarity}");
        }
    }
    #[test]
    fn bicycle_snapshot_uses_equipped_rarity_and_live_speed_table() {
        let mut intel=HuntIntel::new();
        let now=Instant::now();
        intel.ingest_value(&json!({"t":"welcome",
            "bicicletas":{"raridades":[
                {"id":"comum","velocidade":1.0},
                {"id":"incomum","velocidade":1.2},
                {"id":"rara","velocidade":1.6},
                {"id":"mitica","velocidade":2.0},
                {"id":"lendaria","velocidade":2.5}
            ]},
            "estado":{"bicicleta":{"equipadaRar":"rara"}}}),now);
        assert_eq!(intel.view.bicycle_rarity.as_deref(),Some("rara"));
        assert_eq!(intel.view.bicycle_factor,Some(2.6));

        // Older state shapes can identify the equipped item through lista.
        intel.view.measurements.valid_trainer=true;
        intel.ingest_value(&json!({"t":"estado","estado":{"bicicleta":{
            "equipada":7,"lista":[{"id":7,"rar":"mitica"}]
        }}}),now);
        assert_eq!(intel.view.bicycle_rarity.as_deref(),Some("mitica"));
        assert_eq!(intel.view.bicycle_factor,Some(3.0));
        assert!(!intel.view.measurements.valid_trainer);
        assert_eq!(intel.view.sample_quality,"Warming up after bicycle change");

        // A partial game-state delta without bicicleta must retain the
        // confirmed mythical bike; only an explicit null clears it.
        intel.ingest_value(&json!({"t":"estado","estado":{"gold":1}}),now);
        assert_eq!(intel.view.bicycle_rarity.as_deref(),Some("mitica"));
        assert_eq!(intel.view.bicycle_factor,Some(3.0));
        intel.ingest_value(&json!({"t":"estado","estado":{"bicicleta":null}}),now);
        assert_eq!(intel.view.bicycle_rarity,None);
        assert_eq!(intel.view.bicycle_factor,None);
    }
    #[test]
    fn bicycle_partial_delta_keeps_inventory_for_equipped_id_lookup() {
        let mut intel=HuntIntel::new();
        let now=Instant::now();
        intel.ingest_value(&json!({"t":"welcome","estado":{"bicicleta":{
            "equipada":7,"lista":[
                {"id":7,"rar":"comum"},{"id":8,"rar":"lendaria"}
            ]
        }}}),now);
        // No welcome bicycle table: use upstream's hunt-speed fallback,
        // not the smaller town-square speed bonuses.
        assert_eq!(intel.view.bicycle_factor,Some(2.0));
        intel.ingest_value(&json!({"t":"estado","estado":{"bicicleta":{
            "equipada":8
        }}}),now);
        assert_eq!(intel.view.bicycle_rarity.as_deref(),Some("lendaria"));
        assert_eq!(intel.view.bicycle_factor,Some(3.5));
    }
    #[test]
    fn live_pokemon_retains_server_stats_and_tms() {
        let mut intel=HuntIntel::new();
        let now=Instant::now();
        intel.ingest_value(&json!({"t":"estado","estado":{
            "pokemons":[{"id":9,"speciesId":6,"level":150,
                "stats":{"hp":1000,"atk":200,"def":100,"spAtk":300,"spDef":120,"speed":140},
                "tmAoe":true,"tmElemental":"FIRE"}],
            "activeId":9
        }}),now);
        let lead=intel.view.active_pokemon.as_ref().unwrap();
        assert!(lead.tm_aoe);
        assert_eq!(lead.tm_elemental.as_deref(),Some("FIRE"));
        assert_eq!(lead.battle_stats.unwrap()[3],300.0);
    }
    #[test]
    fn catch_up_and_shiny_sacrifice_follow_partial_state_and_expiry() {
        let mut intel=HuntIntel::new();
        let now=Instant::now();
        intel.ingest_value(&json!({"t":"welcome","estado":{
            "level":2999,"servidorAgora":1000,"loja":{"atrasados":{"alvo":4000}},
            "automation":{"sacrificioShiny":{"v":2,"ate":2000}},
            "bonusXp":{"tr":1500,"pk":1500,"partes":[
                {"id":"atrasados","tr":500,"pk":500,"alvo":4000},
                {"id":"other","tr":3,"pk":3}
            ]}
        }}),now);
        assert_eq!(intel.view.bonuses.delayed_xp_multiplier,500.0);
        assert_eq!(intel.view.bonuses.authoritative_trainer_xp_multiplier,Some(1500.0));
        assert!(intel.view.bonuses.shiny_sacrifice_active);
        intel.ingest_value(&json!({"t":"estado","estado":{"level":3000}}),now);
        assert_eq!(intel.view.bonuses.delayed_xp_multiplier,10.0);
        assert_eq!(intel.view.bonuses.authoritative_trainer_xp_multiplier,Some(30.0));
        intel.refresh_timed_xp_bonuses(now+Duration::from_secs(2));
        assert!(!intel.view.bonuses.shiny_sacrifice_active);
        intel.ingest_value(&json!({"t":"estado","estado":{"level":4000}}),now);
        assert_eq!(intel.view.bonuses.delayed_xp_multiplier,1.0);
        assert_eq!(intel.view.bonuses.authoritative_trainer_xp_multiplier,Some(3.0));
        intel.ingest_value(&json!({"t":"estado","estado":{"loja":{"atrasados":null}}}),now);
        assert_eq!(intel.view.bonuses.delayed_xp_target,Some(0));
    }
    #[test]
    fn sacrifice_xp_boost_tracks_partial_states_and_server_expiry() {
        let mut intel=HuntIntel::new();
        let now=Instant::now();
        intel.ingest_value(&json!({"t":"welcome","estado":{
            "servidorAgora":1000,"automation":{"sacrificio":{"ate":2000}}
        }}),now);
        assert!(intel.view.bonuses.sacrifice_xp_active);
        intel.ingest_value(&json!({"t":"estado","estado":{"xp":200}}),now);
        assert!(intel.view.bonuses.sacrifice_xp_active);
        intel.refresh_timed_xp_bonuses(now+Duration::from_millis(1001));
        assert!(!intel.view.bonuses.sacrifice_xp_active);
        intel.ingest_value(&json!({"t":"estado","estado":{
            "servidorAgora":2100,"automation":{"sacrificio":{"ate":3000}}
        }}),now);
        assert!(intel.view.bonuses.sacrifice_xp_active);
    }
    #[test]
    fn live_atlas_modifiers_parse_authoritative_state_and_expire() {
        let mut intel=HuntIntel::new();
        let now=Instant::now();
        let clock=1_800_000_000_000u64;
        intel.ingest_value(&json!({"t":"welcome","estado":{
            "servidorAgora":clock,
            "tipoSazonal":"fire",
            "ginasiosPodio":{"FIRE":2,"FLYING":3},
            "bonusXp":{"tr":1.32,"pk":1.21,"partes":[
                {"id":"evento","tr":1.2,"pk":1.1},
                {"id":"raid","tr":1.1,"pk":1.1,"ate":clock+5000,"farmPct":2}
            ]},
            "twitch":{"pct":15,"bonus":{"captura":clock+5000,"shiny":clock+5000}},
            "kick":{"pct":15,"bonus":{"captura":clock+5000}}
        }}),now);
        assert_eq!(intel.view.seasonal_type.as_deref(),Some("FIRE"));
        assert_eq!(intel.view.gym_podium.get("FIRE"),Some(&2));
        assert!((intel.view.bonuses.authoritative_trainer_xp_multiplier.unwrap()-1.32).abs()<1e-10);
        assert!((intel.view.bonuses.live_capture_multiplier-1.15*1.15).abs()<1e-10);
        assert!((intel.view.bonuses.live_shiny_multiplier-1.15).abs()<1e-10);
        assert_eq!(intel.view.bonuses.raid_farm_pct,2.0);
        intel.refresh_timed_xp_bonuses(now+Duration::from_secs(6));
        assert!((intel.view.bonuses.authoritative_trainer_xp_multiplier.unwrap()-1.2).abs()<1e-10);
        assert_eq!(intel.view.bonuses.live_capture_multiplier,1.0);
        assert_eq!(intel.view.bonuses.raid_farm_pct,0.0);
    }
    #[test]
    fn partial_state_does_not_cancel_active_shop_boost() {
        let mut intel=HuntIntel::new();
        let now=Instant::now();
        intel.ingest_value(&json!({"t":"welcome",
            "tiposBoost":[{"chave":"xp","mult":2.0}],
            "estado":{"servidorAgora":100,"loja":{"boosts":{"xp":300}}}
        }),now);
        assert_eq!(intel.view.bonuses.shop_trainer_xp_multiplier,2.0);
        intel.ingest_value(&json!({"t":"estado","estado":{
            "servidorAgora":200,"xp":1000
        }}),now);
        assert_eq!(intel.view.bonuses.shop_trainer_xp_multiplier,2.0);
        intel.ingest_value(&json!({"t":"estado","estado":{
            "servidorAgora":301
        }}),now);
        assert_eq!(intel.view.bonuses.shop_trainer_xp_multiplier,1.0);
    }
    #[test]
    fn party_move_requires_both_authoritative_slots_and_respects_cooldown() {
        let mut intel=HuntIntel::new();
        let now=Instant::now();
        intel.ingest_value(&serde_json::json!({"t":"welcome","estado":{"activeId":42,
            "pokemons":[{"id":42,"slot":0},{"id":7,"slot":2},{"id":99,"slot":null}]}}),now);
        let move_=PartyMove{pokemon_id:42,from_slot:0,target_id:7,slot:2,sent:now};
        assert!(move_.matches_roster(&intel.snapshot().pokemon_roster));
        assert_eq!(move_.display_slot(&intel.pokemon[&42]),2);
        assert_eq!(move_.display_slot(&intel.pokemon[&7]),0);
        assert_eq!(intel.pokemon[&42].slot,Some(0));
        assert!(intel.request_party_move(move_).is_ok());
        assert!(intel.request_party_move(move_).is_err());
        intel.ingest_value(&serde_json::json!({"t":"estado","estado":{"pkMud":[{"id":42,"slot":2}]}}),now);
        assert!(intel.view.party_move_pending.is_some());
        intel.ingest_value(&serde_json::json!({"t":"estado","estado":{"pkMud":[{"id":7,"slot":0}]}}),now);
        assert!(intel.view.party_move_pending.is_none());
        assert!(intel.view.party_move_confirmed);
        assert_eq!(intel.view.active_pokemon.as_ref().map(|p|p.id),Some(42));
        let reverse=PartyMove{pokemon_id:42,from_slot:2,target_id:7,slot:0,sent:now+Duration::from_secs(11)};
        assert!(intel.request_party_move(reverse).is_ok());
        intel.expire_party_move(now+Duration::from_secs(20));
        assert!(intel.view.party_move_pending.is_none());
        assert!(intel.view.party_move_error.is_some());
        assert_eq!(intel.pokemon[&42].slot,Some(2));
        assert!(intel.request_party_move(PartyMove{target_id:99,sent:now+Duration::from_secs(22),..reverse}).is_err());
        intel.on_disconnect();
        assert!(intel.view.party_move_pending.is_none());
    }
    #[test]
    fn party_move_refusal_preserves_roster_and_adopts_server_wait() {
        let mut intel=HuntIntel::new();
        let now=Instant::now();
        intel.ingest_value(&serde_json::json!({"t":"welcome","estado":{"pokemons":[
            {"id":1,"slot":0},{"id":2,"slot":1}]}}),now);
        let request=PartyMove{pokemon_id:1,from_slot:0,target_id:2,slot:1,sent:now};
        assert!(intel.request_party_move(request).is_ok());
        let refused_at=now+Duration::from_secs(1);
        intel.ingest_value(&serde_json::json!({"t":"batalha","ev":[
            {"k":"aviso","msg":"ev.ordemEquipeEspera","params":{"s":4}}]}),refused_at);
        assert_eq!(intel.view.party_move_until,Some(now+Duration::from_secs(5)));
        assert!(intel.view.party_move_pending.is_none());
        assert!(!intel.view.party_move_confirmed);
        assert!(intel.view.party_move_error.is_some());
        assert_eq!(intel.pokemon[&1].slot,Some(0));
        assert!(intel.request_party_move(PartyMove{sent:now+Duration::from_secs(4),..request}).is_err());
        assert!(intel.request_party_move(PartyMove{sent:now+Duration::from_secs(5),..request}).is_ok());
    }
    #[test]
    fn representative_sprite_uses_server_species_then_hunt_name() {
        let mut hunt = HuntEntry {
            name: "Outland Scyther Level 150".into(),
            slug: "outland-scyther-150".into(),
            ..Default::default()
        };
        assert_eq!(representative_hunt_species(&hunt), Some(123));
        hunt.species = vec![
            HuntSpecies { id: 127, weight: 10.0 },
            HuntSpecies { id: 25, weight: 90.0 },
        ];
        // Even if the fixture contains multiple species, the species ID
        // supplied by the hunt is authoritative; weights do not pick artwork.
        assert_eq!(representative_hunt_species(&hunt), Some(127));
        hunt.species = vec![HuntSpecies { id: 2006, weight: 10.0 }];
        assert_eq!(representative_hunt_species(&hunt), Some(2006));
        hunt.species = vec![HuntSpecies { id: 10501, weight: 10.0 }];
        assert_eq!(representative_hunt_species(&hunt), Some(2001));
        assert_eq!(species_id_from_hunt_name("Mewtwo Cave"), Some(150));
        assert_eq!(species_id_from_hunt_name("Scyther's Nest"), Some(123));
        assert_eq!(species_id_from_hunt_name("empty clearing"), None);
    }

    #[test]
    fn documented_aliases_normalize_without_touching_other_species_families() {
        for (old, new) in [(13_252, 252), (13_280, 280), (13_999, 999),
            (12_999, 12_999), (14_000, 14_000), (14_009, 14_009),
            (2006, 2006), (60025, 60025)] {
            assert_eq!(canonical_species_id(old), new);
            assert_eq!(canonical_species_id(new), new);
        }
        assert_eq!(game_species_id_by_name("Treecko"), Some(252));
        assert_eq!(game_species_looktype(13_252), game_species_looktype(252));
        let mut intel = HuntIntel::new();
        intel.ingest(r#"{"t":"welcome","hunts":[{"slug":"hoenn","e":[[13252,1]]}],
            "estado":{"huntSlug":"hoenn","pokemons":[{"id":13252,"pokeId":13252,"nome":"Treecko"}],
            "selvagem":{"slot":1,"speciesId":13280,"nome":"Ralts","hp":10}}}"#, Instant::now());
        let view = intel.snapshot();
        assert_eq!(view.hunts[0].species[0].id, 252);
        assert_eq!(view.hunt_art_species, Some(252));
        assert_eq!(view.wild.as_ref().and_then(|w| w.species_id), Some(280));
        assert!(view.pokemon_roster.iter().any(|p| p.id==13252 && p.species_id==Some(252)));
        intel.ingest(r#"{"t":"welcome","hunts":[{"slug":"legacy-outland","e":[[10506,1]]}],
            "estado":{"huntSlug":"legacy-outland","pokemons":[{"id":10506,"pokeId":10506,"looktype":10506,"nome":"Furious Scyther"}],
            "selvagem":{"slot":1,"speciesId":10506,"nome":"Furious Scyther","hp":10}}}"#, Instant::now());
        let view=intel.snapshot();
        assert_eq!(view.hunts[0].species[0].id,2006);
        assert_eq!(view.hunt_art_species,Some(2006));
        assert_eq!(view.wild.as_ref().and_then(|w|w.species_id),Some(2006));
        assert!(view.pokemon_roster.iter().any(|p|p.id==10506 && p.species_id==Some(2006) && p.looktype==Some(10506)));
    }

    #[test]
    fn upstream_game_species_ids_resolve_to_real_sprite_looktypes() {
        // These are PokéIdle IDs, not National Pokédex IDs. Previously every
        // species above #1025 was silently rejected.
        assert_eq!(game_species_looktype(123), Some(60123));
        assert_eq!(game_species_looktype(2006), Some(60123));
        assert_eq!(game_species_dex_sprite(2006), Some(123));
        assert_eq!(game_species_looktype(14009), Some(60009));
        assert_eq!(game_species_dex_sprite(14009), Some(9));
        assert_eq!(game_species_looktype(14448), Some(60448));
        assert_eq!(game_species_dex_sprite(14448), Some(448));
        // New upstream visual IDs may be added without invalidating older mappings.
        assert_eq!(game_species_looktype(0), None);
        assert_eq!(species_id_from_hunt_name("Furious Scyther hunt"), Some(2006));
    }

    #[test]
    fn hunt_sprite_uses_single_server_species_without_an_encounter() {
        let mut intel = HuntIntel::new();
        let now = Instant::now();
        intel.ingest(r#"{"t":"welcome","hunts":[
            {"slug":"forest","nome":"Forest Hunt","especies":[{"pokeId":2006}]},
            {"slug":"beach","nome":"Beach Hunt","pokeId":14009}
        ],"estado":{"huntSlug":"forest","selvagem":null}}"#, now);
        // No wild spawn is required to identify the hunt's Pokémon.
        assert_eq!(intel.snapshot().hunt_art_species, Some(2006));
        intel.ingest(r#"{"t":"estado","estado":{"selvagem":{
            "speciesId":123,"nome":"Scyther","hp":30}}}"#, now);
        assert_eq!(intel.snapshot().hunt_art_species, Some(2006));
        intel.ingest(r#"{"t":"estado","estado":{"selvagem":null}}"#, now);
        assert_eq!(intel.snapshot().hunt_art_species, Some(2006));
        intel.ingest(r#"{"t":"batalha","ev":[{"k":"hunt","slug":"beach"}]}"#, now);
        assert_eq!(intel.snapshot().hunt_art_species, Some(14009));
        assert!(intel.snapshot().wild.is_none());
    }

    #[test]
    fn compact_species_catalog_supplies_sprite_id() {
        let mut intel = HuntIntel::new();
        intel.ingest(r#"{"t":"welcome","hunts":[
            {"s":"forest","n":"Forest","nv":150,"e":[[2006,1]]}
        ],"estado":{"huntSlug":"forest"}}"#, Instant::now());
        assert_eq!(intel.snapshot().hunt_art_species, Some(2006));
        assert_eq!(intel.snapshot().hunts[0].species.len(), 1);
        assert_eq!(intel.snapshot().hunts[0].level, 150);
    }

    #[test]
    fn location_init_recovers_a_confirmed_hunt_without_wild_encounters() {
        let now = Instant::now();
        let mut intel = HuntIntel::new();
        intel.ingest(r#"{"t":"welcome","hunts":[
            {"slug":"forest","nome":"Forest Hunt"},
            {"slug":"beach","nome":"Beach Hunt"}
        ],"estado":{"noCentro":true}}"#, now);
        intel.ingest(r#"{"t":"campo.init","slug":"forest","mapa":"forest-map"}"#, now);
        assert_eq!(intel.snapshot().hunt_slug.as_deref(), Some("forest"));
        assert_eq!(intel.snapshot().learned_hunt_maps.get("forest").map(String::as_str),
            Some("forest-map"));
        assert_eq!(intel.snapshot().pacing_revision,1);
        // Repeating the same authoritative mapping must not churn forecast keys.
        intel.ingest(r#"{"t":"campo.init","slug":"forest","mapa":"forest-map"}"#, now);
        assert_eq!(intel.snapshot().pacing_revision,1);
        intel.ingest(r#"{"t":"campo.init","slug":"forest","mapa":"forest-map-2"}"#, now);
        assert_eq!(intel.snapshot().pacing_revision,2);
        assert_eq!(intel.snapshot().learned_hunt_maps.get("forest").map(String::as_str),
            Some("forest-map-2"));
        assert!(!intel.snapshot().in_center);
        intel.ingest(r#"{"t":"estado","estado":{"selvagem":null}}"#, now);
        assert_eq!(intel.snapshot().hunt_slug.as_deref(), Some("forest"));
        intel.ingest(r#"{"t":"campo.init","slug":"unknown-map"}"#, now);
        assert_eq!(intel.snapshot().hunt_slug.as_deref(), Some("forest"));
    }

    #[test]
    fn pokemon_instance_id_and_pokedex_id_are_distinct() {
        let mut intel = HuntIntel::new();
        intel.ingest(r#"{"t":"welcome","estado":{"activeId":42,
            "pokemons":[{"id":42,"pokeId":25,"nome":"Pikachu","looktype":60025}]}}"#,
            Instant::now());
        let active = intel.snapshot().active_pokemon.unwrap();
        assert_eq!(active.id, 42);
        assert_eq!(active.species_id, Some(25));
        assert_eq!(active.looktype, Some(60025));
    }

    #[test]
    fn opponent_health_and_battle_events_update_combat_activity_without_a_kill() {
        let mut intel = HuntIntel::new();
        let now = Instant::now();
        intel.ingest(r#"{"t":"estado","estado":{"selvagem":{"slot":1,"nome":"Scyther","level":100,"speciesId":123,"hp":90,"maxHp":100}}}"#,now);
        assert!(intel.snapshot().measurements.combat_event_age_secs.is_some());
        intel.ingest(r#"{"t":"estado","estado":{"selvagem":{"slot":1,"nome":"Scyther","level":100,"speciesId":123,"hp":60,"maxHp":100}}}"#,now+Duration::from_secs(2));
        let snap = intel.snapshot();
        assert!(snap.measurements.combat_event_age_secs.is_some());
        assert_eq!(snap.measurements.last_battle_age_secs,None);
        assert_eq!(snap.wild.as_ref().unwrap().name,"Scyther");
        intel.ingest(r#"{"t":"batalha","ev":[{"k":"ataque"}]}"#,now+Duration::from_secs(4));
        assert!(intel.snapshot().measurements.combat_event_age_secs.is_some());
        intel.on_disconnect();
        let disconnected = intel.snapshot();
        assert_eq!(disconnected.measurements.combat_event_age_secs,None);
        assert!(disconnected.wild.is_none());
    }

    #[test]
    fn wild_partial_updates_keep_enemy_visible_until_explicitly_cleared() {
        let mut intel = HuntIntel::new();
        let now = Instant::now();
        intel.ingest(r#"{"t":"welcome","estado":{"selvagem":{
            "nome":"Scyther","speciesId":123,"level":150,"hp":90,"maxHp":100}}}"#, now);
        let first = intel.snapshot().wild.unwrap();
        assert_eq!(first.name,"Scyther");
        assert_eq!(first.slot,0);
        assert_eq!(first.species_id,Some(123));
        assert!(intel.snapshot().measurements.combat_event_age_secs.is_some());
        intel.ingest(r#"{"t":"estado","estado":{"selvagem":{"hp":60}}}"#,
            now + Duration::from_secs(1));
        let patched = intel.snapshot().wild.unwrap();
        assert_eq!(patched.name,"Scyther");
        assert_eq!(patched.species_id,Some(123));
        assert_eq!(patched.level,150);
        assert_eq!(patched.hp,60);
        intel.ingest(r#"{"t":"estado","estado":{"selvagem":null}}"#,
            now + Duration::from_secs(2));
        assert!(intel.snapshot().wild.is_none());
    }

    #[test]
    fn a_new_unidentified_slot_must_not_be_called_the_old_enemy() {
        let mut intel=HuntIntel::new();
        let now=Instant::now();
        intel.ingest(r#"{"t":"estado","estado":{"selvagem":{
            "slot":1,"nome":"Scyther","speciesId":123,"hp":100}}}"#,now);
        intel.ingest(r#"{"t":"estado","estado":{"selvagem":{
            "slot":2,"hp":100}}}"#,now + Duration::from_secs(1));
        assert!(intel.snapshot().wild.is_none());
        intel.ingest(r#"{"t":"estado","estado":{"selvagem":{
            "slot":2,"nome":"Pinsir","speciesId":127,"hp":50}}}"#,
            now + Duration::from_secs(2));
        assert_eq!(intel.snapshot().wild.unwrap().name,"Pinsir");
    }

    #[test]
    fn enemy_remains_until_authoritative_replacement_or_center() {
        let mut intel=HuntIntel::new();
        let now=Instant::now();
        let spawn=r#"{"t":"estado","estado":{"selvagem":{
            "slot":1,"nome":"Scyther","hp":100}}}"#;
        intel.ingest(spawn,now);
        intel.ingest(r#"{"t":"batalha","ev":[{"k":"morte","quem":"selvagem"}]}"#,now);
        // Death receipts do not necessarily carry the next encounter. Hold
        // the last confirmed target until an estado replacement or null arrives.
        assert_eq!(intel.snapshot().wild.unwrap().name,"Scyther");
        intel.ingest(r#"{"t":"estado","estado":{"noCentro":true}}"#,now);
        assert!(intel.snapshot().wild.is_none());
    }

    #[test]
    fn nullable_pokemon_patches_remove_held_items_and_clear_active_id() {
        let now=Instant::now();let mut m=HuntIntel::new();
        m.ingest(r#"{"t":"welcome","estado":{"activeId":7,
            "pokemons":[{"id":7,"nome":"Pidgeot","heldItemId":212,
                "ivs":{"hp":31,"atk":20}}]}}"#,now);
        m.ingest(r#"{"t":"estado","estado":{"activeId":null,
            "pkMud":[{"id":7,"heldItemId":null,"ivs":{"hp":null}}]}}"#,now);
        let roster=m.snapshot();
        assert!(roster.active_pokemon.is_none());
        assert_eq!(roster.pokemon_roster[0].held_item_id,None);
        assert_eq!(roster.pokemon_roster[0].ivs[0],None);
        assert_eq!(roster.pokemon_roster[0].ivs[1],Some(20));
    }
    #[test]
    fn partial_roster_is_not_credited_as_a_complete_collection(){
        let now=Instant::now();let mut m=HuntIntel::new();
        m.ingest(r#"{"t":"estado","estado":{"pkMud":[{"id":7,"speciesId":25}]}}"#,now);
        assert!(!m.view.roster_ready);
        m.ingest(r#"{"t":"welcome","estado":{"pokemons":[]}}"#,now);
        assert!(m.view.roster_ready);
        m.on_disconnect();
        assert!(!m.view.roster_ready);
    }
    #[test]
    fn full_empty_roster_replaces_previous_nonempty_snapshot() {
        let now=Instant::now();let mut m=HuntIntel::new();
        m.ingest(r#"{"t":"welcome","estado":{"pokemons":[{"id":7,"nome":"Pidgey"}]}}"#,now);
        assert_eq!(m.snapshot().pokemon_roster.len(),1);
        m.ingest(r#"{"t":"estado","estado":{"pokemons":[]}}"#,now);
        assert!(m.snapshot().pokemon_roster.is_empty());
    }
    #[test]
    fn partial_roster_patches_and_removals_update_depot_membership() {
        let now = Instant::now();
        let mut intel = HuntIntel::new();
        intel.ingest(r#"{"t":"welcome","estado":{"pokemons":[
            {"id":1,"nome":"Abra","slot":0},{"id":2,"nome":"Pidgey","slot":null},
            {"id":3,"nome":"Rattata","slot":null}]}}"#, now);
        intel.ingest(r#"{"t":"estado","estado":{
            "pkParcial":[{"id":1,"slot":null},{"id":2,"slot":1},{"id":99,"slot":null}],
            "pkFora":[3]}}"#, now);
        let view = intel.snapshot();
        assert!(view.roster_ready);
        assert_eq!(view.pokemon_count, 2);
        assert_eq!(view.pokemon_roster.len(), 2);
        assert_eq!(view.pokemon_roster.iter().filter(|p| p.slot.is_none()).count(), 1);
        assert!(view.pokemon_roster.iter().any(|p| p.id == 2 && p.slot == Some(1)));
        assert!(!view.pokemon_roster.iter().any(|p| p.id == 3 || p.id == 99));
    }

    #[test]
    fn sale_receipt_updates_native_roster_without_guessing_other_ids() {
        let now=Instant::now();let mut m=HuntIntel::new();
        m.ingest(r#"{"t":"welcome","estado":{
            "pokemons":[{"id":4,"nome":"Abra"},{"id":5,"nome":"Kadabra"}],
            "activeId":5}}"#,now);
        assert_eq!(m.snapshot().pokemon_roster.len(),2);
        m.confirm_pokemon_sale(4);
        assert_eq!(m.snapshot().pokemon_roster.len(),1);
        assert_eq!(m.view.active_pokemon.as_ref().unwrap().id,5);
    }
    #[test]
    fn nick_and_field_initialization_are_retained_without_guessing_hunt() {
        let now=Instant::now();let mut m=HuntIntel::new();
        m.ingest(r#"{"t":"welcome","estado":{"nick":"Example","gold":5}}"#,now);
        m.ingest(r#"{"t":"campo.init","slug":"route-map",
            "mapa":"Grasslands","ts":12345}"#,now);
        assert_eq!(m.view.account_nick.as_deref(),Some("Example"));
        assert_eq!(m.view.field_map.as_deref(),Some("Grasslands"));
        assert_eq!(m.view.field_slug.as_deref(),Some("route-map"));
        assert!(m.view.learned_hunt_maps.is_empty(),
            "non-catalog campo.init locations must not become hunt pacing mappings");
        assert_eq!(m.view.field_init_timestamp,Some(12345));
        assert!(m.view.hunt_slug.is_none());
    }

    #[test]
    fn seasonal_day_tracks_authoritative_state_and_survives_partial_deltas() {
        let now=Instant::now();let mut m=HuntIntel::new();
        m.ingest(r#"{"t":"welcome","estado":{"diaSazonal":{"tipo":"FIRE"}}}"#,now);
        assert_eq!(m.view.seasonal_type.as_deref(),Some("FIRE"));
        m.ingest(r#"{"t":"estado","estado":{"gold":10}}"#,now+Duration::from_secs(1));
        assert_eq!(m.view.seasonal_type.as_deref(),Some("FIRE"),
            "unrelated estado deltas must not erase the server-selected day");
        m.ingest(r#"{"t":"estado","estado":{"diaSazonal":{"tipo":"water"}}}"#,
            now+Duration::from_secs(2));
        assert_eq!(m.view.seasonal_type.as_deref(),Some("WATER"));
        m.ingest(r#"{"t":"estado","estado":{"diaSazonal":null}}"#,
            now+Duration::from_secs(3));
        assert!(m.view.seasonal_type.is_none());
        m.ingest(r#"{"t":"estado","estado":{"diaSazonal":{"tipo":"FIRE"}}}"#,
            now+Duration::from_secs(4));
        m.on_disconnect();
        assert!(m.view.seasonal_type.is_none(),
            "offline UI must not keep yesterday's seasonal type");
    }

    #[test]
    fn catalog_pokemon_and_partial_patch_follow_manager_server_fields() {
        let mut m = HuntIntel::new();
        let at = Instant::now();
        m.ingest(&json!({"t":"welcome","hunts":[{"slug":"route-1","nome":"Route One",
            "area":"Forest","regiao":"Kanto","nivel":120,
            "especies":[{"pokeId":123,"pontos":90},{"pokeId":16,"pontos":10}]}],
            "estado":{"huntSlug":"route-1","activeId":99,"level":850,"xp":1000,
                "pokemons":[{"id":99,"nome":"Scizor","slot":0,"starter":true,
                    "level":851,"xp":2000,"quality":1.3,
                    "nota":9.4,"looktype":131,"lookShiny":132,
                    "ivs":{"atk":31,"speed":28}}]}}).to_string(),at);
        assert_eq!(m.view.hunts.len(),1);
        assert_eq!(m.view.hunts[0].species[0].weight,90.0);
        assert_eq!(m.view.active_pokemon.as_ref().unwrap().ivs[1],Some(31));
        assert_eq!(m.view.active_pokemon.as_ref().unwrap().grade,Some(9.4));
        assert_eq!(m.view.active_pokemon.as_ref().unwrap().looktype,Some(131));
        assert_eq!(m.view.active_pokemon.as_ref().unwrap().shiny_looktype,Some(132));
        assert_eq!(m.view.active_pokemon.as_ref().unwrap().slot,Some(0));
        assert!(m.view.active_pokemon.as_ref().unwrap().starter);
        m.ingest(&json!({"t":"estado","estado":{"pkMud":[{"id":99,"xp":2400}],
            "evento":{"xpTreinadorPct":30.0},"guildBonusPct":5.0}}).to_string(),
            at+Duration::from_secs(2));
        assert_eq!(m.view.active_pokemon.as_ref().unwrap().xp,Some(2400));
        assert_eq!(m.view.active_pokemon.as_ref().unwrap().slot,Some(0),
            "partial patches must preserve team membership");
        m.ingest(&json!({"t":"estado","estado":{"pkMud":[
            {"id":99,"slot":null,"starter":false}
        ]}}).to_string(), at+Duration::from_secs(3));
        assert_eq!(m.view.active_pokemon.as_ref().unwrap().slot,None,
            "explicit slot null must remove the Pokémon from the team");
        assert!(!m.view.active_pokemon.as_ref().unwrap().starter);
        assert_eq!(m.view.bonuses.trainer_event_pct,30.0);
    }
    #[test]
    fn pokemon_refino_and_iv_total_parse_object_string_and_null() {
        let mut m = HuntIntel::new();
        let at = Instant::now();
        m.ingest(&json!({"t":"welcome","estado":{"activeId":7,"pokemons":[{
            "id":7,"nome":"Tyranitar","speciesId":248,"ivTotal":157,
            "refino":{"hp":10,"atk":20,"def":5,"spAtk":0,"spDef":5}
        }]}}).to_string(), at);
        let mon = m.view.active_pokemon.as_ref().unwrap();
        assert_eq!(mon.iv_total, Some(157));
        assert_eq!(mon.refino, [10, 20, 5, 0, 5]);

        m.ingest(&json!({"t":"estado","estado":{"pkMud":[{
            "id":7,"refino":"{\"hp\":1,\"atk\":2,\"spDef\":3}"
        }]}}).to_string(), at + Duration::from_secs(1));
        assert_eq!(m.view.active_pokemon.as_ref().unwrap().refino, [1, 2, 0, 0, 3]);

        m.ingest(&json!({"t":"estado","estado":{"pkMud":[{
            "id":7,"refino":null
        }]}}).to_string(), at + Duration::from_secs(2));
        assert_eq!(m.view.active_pokemon.as_ref().unwrap().refino, [0, 0, 0, 0, 0]);
    }
    #[test]
    fn switching_requires_catalog_membership_and_resets_observation() {
        let mut m=HuntIntel::new();
        let at=Instant::now();
        m.ingest(r#"{"t":"welcome","hunts":[{"slug":"a","nome":"A"},{"slug":"b","nome":"B"}],"estado":{"huntSlug":"a","xp":100}}"#,at);
        assert!(m.request_hunt("bogus",at).is_err());
        m.request_hunt("b",at).unwrap();
        assert_eq!(m.view.hunt_slug.as_deref(),Some("a"));
        m.ingest(r#"{"t":"batalha","ev":[{"k":"hunt","slug":"b","nome":"B"}]}"#,at+Duration::from_secs(1));
        assert_eq!(m.view.hunt_slug.as_deref(),Some("b"));
        assert_eq!(m.view.pending_hunt_slug,None);
    }
    #[test]
    fn xp_channels_are_distinct_and_rates_are_observed() {
        let mut m=HuntIntel::new();
        let at=Instant::now();
        m.ingest(r#"{"t":"welcome","hunts":[{"slug":"a","nome":"A"}],"estado":{"huntSlug":"a",
            "xp":1000,"gold":100,"activeId":2,"pokemons":[{"id":2,"nome":"X","xp":2000}]}}"#,at);
        for _ in 0..10 {m.ingest(r#"{"t":"batalha","ev":[{"k":"morte","quem":"selvagem"}]}"#,at);}
        m.ingest(r#"{"t":"estado","estado":{"xp":2100,"gold":150,"pkMud":[{"id":2,"xp":2600}]}}"#,
            at+Duration::from_secs(60));
        assert_eq!(m.view.measurements.kills,10);
        assert_eq!(m.view.measurements.trainer_xp_h,66000.0);
        assert_eq!(m.view.measurements.pokemon_xp_h,36000.0);
        assert_eq!(m.view.measurements.gold_net_h,3000.0);
    }
    #[test]
    fn account_domains_merge_partial_state_without_erasing_missing_inventory() {
        let mut intel = HuntIntel::new();
        let now = Instant::now();
        intel.ingest(r#"{"t":"welcome","hunts":[],"estado":{"balls":{"1":15},
            "items":{"200":2},"diamonds":90,"orbs":12,
            "automation":{"autoPotion":true,"hpLimiar":50},
            "selvagem":{"slot":5,"nome":"Scyther","level":150,"hp":100,"maxHp":900}}}"#,now);
        intel.ingest(r#"{"t":"estado","estado":{"automation":{"autoRevive":true},
            "pkMud":[{"id":99,"nome":"X","level":20,"hp":99}]}}"#,
            now+Duration::from_secs(1));
        assert_eq!(intel.view.balls.get(&1),Some(&15));
        assert_eq!(intel.view.items.get(&200),Some(&2));
        assert_eq!(intel.view.automation.as_ref().unwrap()["autoPotion"],true);
        assert_eq!(intel.view.automation.as_ref().unwrap()["autoRevive"],true);
        assert_eq!(intel.view.wild.as_ref().unwrap().slot,5);
        assert_eq!(intel.snapshot().pokemon_roster.len(),1);
        intel.on_disconnect();
        assert!(intel.view.automation.is_none(),
            "Reconnect must not carry old automation settings into auto.set");
        intel.ingest(r#"{"t":"welcome","estado":{"automation":{
            "autoPotion":false,"potionIds":[201]
        }}}"#,now+Duration::from_secs(2));
        assert_eq!(intel.view.automation.as_ref().unwrap()["autoPotion"],false);
        assert_eq!(intel.view.automation.as_ref().unwrap()["potionIds"],json!([201]));
    }
    #[test]
    fn gold_payout_matches_upstream_loot_conversion_and_high_level_cap() {
        assert_eq!(base_gold(1),36.0);
        assert_eq!(base_gold(5_000),6_000.0);
        assert_eq!(base_gold(25_000),base_gold(160_300));
        assert_eq!(gross_gold_per_kill(1,0.0),41.0);
        assert_eq!(gross_gold_per_kill(100,0.0),658.0);
        assert_eq!(gross_gold_per_kill(100,40.0),692.0);
        assert_eq!(gross_gold_per_kill(25_000,0.0),18_142.0);
        assert_eq!(gross_gold_per_kill(160_300,0.0),31_681.0);
        assert_eq!(gross_gold_per_kill(160_300,40.0),38_043.0);
        assert_eq!(gross_gold_per_kill(0,0.0),0.0);
    }
    #[test]
    fn receipts_measure_combat_gold_separately_from_wallet_spend_and_sales() {
        let mut model=HuntIntel::new();
        let now=Instant::now();
        model.ingest(r#"{"t":"welcome","hunts":[{"slug":"a","nome":"A"}],
            "estado":{"huntSlug":"a","gold":1000}}"#,now);
        for elapsed in [20,40] {
            model.ingest(r#"{"t":"batalha","ev":[{"k":"morte","quem":"selvagem",
                "ouro":658,"ouroVendaAuto":1000000,"xpTreinador":100,"xpPokemon":100}]}"#,
                now+Duration::from_secs(elapsed));
        }
        model.ingest(r#"{"t":"estado","estado":{"gold":400}}"#,
            now+Duration::from_secs(60));
        assert!(model.view.measurements.valid_gross_gold);
        assert_eq!(model.view.measurements.gold_gross_h,118_440.0);
        assert_eq!(model.view.measurements.gold_net_h,-36_000.0);
        assert_eq!(model.view.session.combat_gold,1316);
        assert_eq!(model.view.session.auto_sale_gold,2_000_000);
    }
    #[test]
    fn missing_gold_receipt_does_not_fabricate_gross_income() {
        let mut model=HuntIntel::new();
        let now=Instant::now();
        model.ingest(r#"{"t":"welcome","hunts":[{"slug":"a"}],
            "estado":{"huntSlug":"a","gold":500}}"#,now);
        model.ingest(r#"{"t":"batalha","ev":[{"k":"morte","quem":"selvagem",
            "ouro":500}]}"#,now+Duration::from_secs(20));
        model.ingest(r#"{"t":"batalha","ev":[{"k":"morte","quem":"selvagem"}]}"#,
            now+Duration::from_secs(40));
        assert!(!model.view.measurements.valid_gross_gold);
    }
    #[test]
    fn measured_net_gold_includes_negative_spend() {
        let mut model=HuntIntel::new();
        let now=Instant::now();
        model.ingest(r#"{"t":"welcome","hunts":[{"slug":"a","nome":"A"}],
            "estado":{"huntSlug":"a","gold":1000}}"#,now);
        model.ingest(r#"{"t":"estado","estado":{"gold":500}}"#,now+Duration::from_secs(60));
        assert_eq!(model.view.measurements.gold_net_h,-30_000.0);
        assert!(model.view.measurements.valid_gold);
    }
    #[test]
    fn acquired_drops_are_counted_from_death_receipts_not_inventory_purchases() {
        let mut intel=HuntIntel::new();let now=Instant::now();
        intel.ingest(r#"{"t":"welcome","hunts":[{"slug":"a","nome":"A"}],
            "estado":{"huntSlug":"a","items":{"55":900}}}"#,now);
        intel.ingest(r#"{"t":"batalha","ev":[{"k":"morte","quem":"selvagem",
            "xpTreinador":100,"xpPokemon":50,"ouro":33,"ouroVendaAuto":5,
            "drops":[{"nome":"Moon Stone","qtd":3,"ganho":2},{"itemId":70018,"qtd":2}]}]}"#,now);
        intel.ingest(r#"{"t":"batalha","ev":[{"k":"compra","nome":"Moon Stone",
            "qtd":5,"gasto":400}]}"#,now);
        intel.ingest(r#"{"t":"estado","estado":{"items":{"55":910}}}"#,now);
        assert_eq!(intel.view.session.acquired["Moon Stone"],2);
        assert_eq!(intel.view.session.acquired["Sacrifice Bone"],2);
        assert_eq!(intel.view.session.trainer_xp,100);
        assert_eq!(intel.view.session.pokemon_xp,50);
        assert_eq!(intel.view.session.combat_gold,33);
        assert_eq!(intel.view.session.auto_sale_gold,5);
        intel.reset_session(now+Duration::from_secs(1));
        assert!(intel.view.session.acquired.is_empty());
        assert_eq!(intel.view.items.get(&55),Some(&910));
    }

    #[test]
    fn battle_receipts_feed_live_rates_without_periodic_estado() {
        let now=Instant::now();
        let mut intel=HuntIntel::new();
        intel.ingest(r#"{"t":"welcome","hunts":[{"slug":"a","nome":"A"}],
            "estado":{"huntSlug":"a","activeId":7,"pokemons":[{"id":7,"nome":"X","xp":10}]}}"#,now);
        for i in 0..6 {
            intel.ingest(r#"{"t":"batalha","ev":[{"k":"morte","quem":"selvagem",
                "xpTreinador":100,"xpPokemon":50,"ouro":10}]}"#,
                now+Duration::from_secs(5*(i+1)));
        }
        assert!(intel.view.measurements.valid_trainer);
        assert!(intel.view.measurements.valid_pokemon);
        assert_eq!(intel.view.measurements.kills,6);
        assert_eq!(intel.view.measurements.trainer_xp_h,72_000.0);
        assert_eq!(intel.view.measurements.pokemon_xp_h,36_000.0);
        assert!(!intel.view.measurements.valid_gold); // No fabricated net-gold delta
    }

    #[test]
    fn new_hunt_cannot_inherit_previous_battle_reward_rates() {
        let now=Instant::now();
        let mut intel=HuntIntel::new();
        intel.ingest(r#"{"t":"welcome","hunts":[{"slug":"a","nome":"A"},{"slug":"b","nome":"B"}],
            "estado":{"huntSlug":"a"}}"#,now);
        for i in 0..5 {
            intel.ingest(r#"{"t":"batalha","ev":[{"k":"morte","quem":"selvagem",
                "xpTreinador":100,"xpPokemon":50}]}"#,
                now+Duration::from_secs(5*(i+1)));
        }
        assert!(intel.view.measurements.valid_trainer);
        intel.ingest(r#"{"t":"batalha","ev":[{"k":"hunt","slug":"b","nome":"B"}]}"#,
            now+Duration::from_secs(26));
        assert!(!intel.view.measurements.valid_trainer);
        assert_eq!(intel.view.measurements.kills,0);
    }
    #[test]
    fn missing_reward_channel_is_unknown_not_measured_zero() {
        let now=Instant::now();
        let mut intel=HuntIntel::new();
        intel.ingest(r#"{"t":"welcome","hunts":[{"slug":"a"}],
            "estado":{"huntSlug":"a"}}"#,now);
        for i in 0..6 {
            intel.ingest(r#"{"t":"batalha","ev":[{"k":"morte",
                "quem":"selvagem","xpTreinador":100}]}"#,
                now+Duration::from_secs(5*(i+1)));
        }
        assert!(intel.view.measurements.valid_trainer);
        assert!(!intel.view.measurements.valid_pokemon);
    }
    #[test]
    fn reconnect_reanchors_rate_without_erasing_session_rewards() {
        let now=Instant::now();
        let mut intel=HuntIntel::new();
        intel.ingest(r#"{"t":"welcome","hunts":[{"slug":"a"}],
            "estado":{"huntSlug":"a"}}"#,now);
        for i in 0..6 {
            intel.ingest(r#"{"t":"batalha","ev":[{"k":"morte",
                "quem":"selvagem","xpTreinador":100,"xpPokemon":40}]}"#,
                now+Duration::from_secs(5*(i+1)));
        }
        assert!(intel.view.measurements.valid_trainer);
        let before=intel.view.session.kills;
        intel.on_disconnect();
        for i in 0..6 {
            intel.ingest(r#"{"t":"batalha","ev":[{"k":"morte",
                "quem":"selvagem","xpTreinador":100,"xpPokemon":40}]}"#,
                now+Duration::from_secs(60+5*(i+1)));
        }
        assert_eq!(intel.view.measurements.kills,6);
        assert_eq!(intel.view.session.kills,before+6);
    }
    #[test]
    fn unobserved_hunts_never_claim_actual_xp_per_hour() {
        let h=HuntEntry { level: 100, ..Default::default() };
        assert_eq!(base_xp(100),6008.0);
        assert_eq!(atlas_pace_scenario(&h,0.0),None);
        assert_eq!(atlas_pace_scenario(&h,100.0).unwrap().0,600800.0);
    }
    #[test]
    fn active_pokemon_switch_reanchors_battle_receipts_without_counting_old_kills(){
        let now=Instant::now();
        let mut intel=HuntIntel::new();
        intel.ingest(r#"{"t":"welcome","hunts":[{"slug":"a","nome":"A"}],
            "estado":{"huntSlug":"a","activeId":7,"pokemons":[{"id":7,"nome":"A"},{"id":8,"nome":"B"}]}}"#,now);
        for i in 0..6 {
            intel.ingest(r#"{"t":"batalha","ev":[{"k":"morte","quem":"selvagem",
                "xpTreinador":100,"xpPokemon":50}]}"#,now+Duration::from_secs(5*(i+1)));
        }
        intel.ingest(r#"{"t":"estado","estado":{"activeId":8}}"#,now+Duration::from_secs(31));
        assert!(!intel.view.measurements.valid_pokemon);
        assert_eq!(intel.view.measurements.kills,0);
        for i in 0..6 {
            intel.ingest(r#"{"t":"batalha","ev":[{"k":"morte","quem":"selvagem",
                "xpTreinador":100,"xpPokemon":20}]}"#,now+Duration::from_secs(35+5*i));
        }
        assert_eq!(intel.view.measurements.kills,6);
        assert_eq!(intel.view.measurements.pokemon_xp_h,120.0*3600.0/29.0);
    }
    #[test]
    fn shop_vip_flag_is_authoritative_even_without_vip_expiry(){
        let now=Instant::now();

        // This is the important non-VIP case for Auto PvP: upstream can
        // report loja.vip=false without vipAte. It must still count as a
        // known VIP state so the matchmaking worker is allowed to proceed.
        let mut regular=HuntIntel::new();
        regular.ingest_value(&json!({"t":"welcome","estado":{
            "loja":{"vip":false},"level":50
        }}),now);
        assert!(regular.view.bonuses.vip_known);
        assert!(!regular.view.bonuses.vip_active);

        // VIP is the same capability bit the official client checks. When an
        // expiry is absent, keep the explicit true value rather than
        // misclassifying the account as non-VIP.
        let mut vip=HuntIntel::new();
        vip.ingest_value(&json!({"t":"welcome","estado":{
            "loja":{"vip":true},"level":50
        }}),now);
        assert!(vip.view.bonuses.vip_known);
        assert!(vip.view.bonuses.vip_active);
        vip.ingest_value(&json!({"t":"estado","estado":{"xp":123}}),now);
        assert!(vip.snapshot().bonuses.vip_active);

        // Reconnects require fresh account capability state.
        vip.on_disconnect();
        assert!(!vip.view.bonuses.vip_known);
        assert!(!vip.view.bonuses.vip_active);
    }

    #[test]
    fn vip_and_guild_boost_are_detected_without_servidor_agora(){
        let now=Instant::now();
        let current_ms=SystemTime::now().duration_since(UNIX_EPOCH)
            .unwrap().as_millis() as u64;
        let mut intel=HuntIntel::new();
        intel.ingest_value(&json!({"t":"welcome",
            "tiposBoost":[{"chave":"xp","mult":2.0}],
            "estado":{
                "loja":{"vipAte":current_ms+60_000,
                    "boosts":{"xp":current_ms+60_000}},
                "guild":{"boostAte":current_ms+60_000}
            }}),now);
        assert!(intel.view.server_now.is_none());
        assert!(intel.view.bonuses.vip_known);
        assert!(intel.view.bonuses.guild_boost_known);
        assert!(intel.view.bonuses.vip_active);
        assert!(intel.view.bonuses.guild_boost_active);
        assert_eq!(intel.view.bonuses.shop_trainer_xp_multiplier,2.0);
        intel.ingest_value(&json!({"t":"estado","estado":{"xp":42}}),now);
        assert!(intel.snapshot().bonuses.vip_active);
        assert!(intel.view.bonuses.guild_boost_active);
        intel.ingest_value(&json!({"t":"estado","estado":{
            "loja":{"vipAte":null},"guild":{"boostAte":null}
        }}),now);
        assert!(!intel.view.bonuses.vip_active);
        assert!(!intel.view.bonuses.guild_boost_active);
    }
    #[test]
    fn timed_bonuses_expire_without_new_estado_packets(){
        let now=Instant::now();
        let mut intel=HuntIntel::new();
        intel.ingest_value(&json!({"t":"welcome",
            "tiposBoost":[{"chave":"xp","mult":2.0}],
            "estado":{"servidorAgora":100,"loja":{
                "vipAte":120,"boosts":{"xp":120}},
                "guild":{"boostAte":130}
            }}),now);
        assert!(intel.view.bonuses.vip_active);
        assert!(intel.view.bonuses.guild_boost_active);
        intel.refresh_timed_xp_bonuses(now+Duration::from_secs(40));
        assert!(!intel.view.bonuses.vip_active);
        assert!(!intel.view.bonuses.guild_boost_active);
        assert_eq!(intel.view.bonuses.shop_trainer_xp_multiplier,1.0);
    }
    #[test]
    fn server_clock_in_epoch_seconds_is_normalized_for_vip_expiry(){
        let now=Instant::now();
        let mut intel=HuntIntel::new();
        intel.ingest_value(&json!({"t":"welcome","estado":{
            "servidorAgora":1_800_000_000,
            "loja":{"vipAte":1_800_000_060_000_i64},
            "guild":{"boostAte":1_800_000_090_000_i64}
        }}),now);
        assert!(intel.view.bonuses.vip_active);
        assert!(intel.view.bonuses.guild_boost_active);
        intel.refresh_timed_xp_bonuses(now+Duration::from_secs(100));
        assert!(!intel.view.bonuses.vip_active);
        assert!(!intel.view.bonuses.guild_boost_active);
    }
    #[test]
    fn bonus_expiration_is_recomputed_when_server_clock_moves(){
        let mut intel=HuntIntel::new();
        let now=Instant::now();
        intel.ingest(r#"{"t":"welcome","estado":{
            "servidorAgora":100,"vipAte":120,"guild":{"boostAte":130}}}"#,now);
        assert!(intel.view.bonuses.vip_active);
        assert!(intel.view.bonuses.guild_boost_active);
        intel.ingest(r#"{"t":"estado","estado":{"servidorAgora":140}}"#,now);
        assert!(!intel.view.bonuses.vip_active);
        assert!(!intel.view.bonuses.guild_boost_active);
    }
    #[test]
    fn idle_battle_measurements_expire_without_discarding_session_totals(){
        let mut intel=HuntIntel::new();
        let now=Instant::now();
        intel.ingest(r#"{"t":"welcome","hunts":[{"slug":"a"}],"estado":{"huntSlug":"a"}}"#,now);
        for i in 0..6 {
            intel.ingest(r#"{"t":"batalha","ev":[{"k":"morte","quem":"selvagem",
                "xpTreinador":100,"xpPokemon":50}]}"#,now+Duration::from_secs(5*(i+1)));
        }
        assert!(intel.view.measurements.valid_trainer);
        // Explicitly simulate a snapshot after time has passed without new
        // receipts, independent of periodic server-state traffic.
        intel.last_battle_at=Some(Instant::now()-Duration::from_secs(181));
        let stats=intel.snapshot();
        assert!(!stats.measurements.valid_trainer);
        assert_eq!(stats.session.kills,6);
    }

    #[test]
    fn missing_bonus_fields_are_unknown_rather_than_reported_zero(){
        let mut intel=HuntIntel::new();
        let now=Instant::now();
        intel.ingest(r#"{"t":"welcome","estado":{"level":10}}"#,now);
        assert!(!intel.view.bonuses.twitch_known);
        assert!(!intel.view.bonuses.vip_known);
        intel.ingest(r#"{"t":"estado","estado":{"twitch":{"pct":15,"bonus":{"xp":90}},
            "servidorAgora":100,"vipAte":null}}"#,now);
        assert!(intel.view.bonuses.twitch_known);
        assert_eq!(intel.view.bonuses.twitch_pct,0.0);
        assert!(intel.view.bonuses.vip_known);
        assert!(!intel.view.bonuses.vip_active);
    }

    #[test]
    fn twitch_pct_is_configuration_not_an_active_bonus(){
        let mut intel=HuntIntel::new();
        let now=Instant::now();
        intel.ingest(r#"{"t":"welcome","estado":{
            "servidorAgora":100,"twitch":{"vinculado":true,"pct":15,"bonus":{"xp":0,"captura":0,"shiny":0}}
        }}"#,now);
        assert!(intel.view.bonuses.twitch_known);
        assert_eq!(intel.view.bonuses.twitch_pct,0.0);
    }
    #[test]
    fn twitch_xp_uses_redeemed_expiry_and_expires_on_server_clock(){
        let mut intel=HuntIntel::new();
        let now=Instant::now();
        intel.ingest(r#"{"t":"welcome","estado":{
            "servidorAgora":100,"twitch":{"vinculado":true,"pct":15,"bonus":{"xp":200}}
        }}"#,now);
        assert_eq!(intel.view.bonuses.twitch_pct,15.0);
        intel.ingest(r#"{"t":"estado","estado":{"servidorAgora":201}}"#,now);
        assert_eq!(intel.view.bonuses.twitch_pct,0.0);
    }

    #[test]
    fn outland_catalog_gate_from_server_overrides_baked_thresholds(){
        let now=Instant::now();
        let mut intel=HuntIntel::new();
        intel.ingest(r#"{"t":"welcome","catalogoOutlandTiers":[
            {"tier":1,"nivel":150,"mult":1},{"tier":2,"nivel":1100,"mult":1.25},
            {"tier":3,"nivel":2100,"mult":1.5},{"tier":4,"nivel":4100,"mult":2},
            {"tier":5,"nivel":8100,"mult":3},{"tier":6,"nivel":16100,"mult":4},
            {"tier":7,"nivel":24100,"mult":6},{"tier":8,"nivel":36100,"mult":8}
        ],"estado":{"level":1000,"tierOutland":1}}"#,now);
        assert_eq!(intel.view.outland_requirement(2),Some((1100,1.25)));
        assert_eq!(intel.view.unlocked_outland_tier(2),None);
        assert!(intel.request_outland_tier(2,now).is_err());
        intel.ingest(r#"{"t":"estado","estado":{"level":1100}}"#,now);
        assert_eq!(intel.view.unlocked_outland_tier(2),Some(1.25));
        assert!(intel.request_outland_tier(2,now).is_ok());
        intel.on_disconnect();
        assert_eq!(intel.view.outland_requirement(2),Some((1000,1.25)));
    }
    #[test]
    fn current_upstream_outland_catalog_accepts_all_forty_tiers(){
        let catalog=serde_json::Value::Array(
            crate::native_atlas_models::default_outland_tiers().into_iter()
                .map(|tier|serde_json::json!({
                    "tier":tier.id,"numero":tier.number,
                    "nivel":tier.required_level,"mult":tier.multiplier
                })).collect()
        );
        let parsed=parse_outland_catalog(&catalog).unwrap();
        assert_eq!(parsed.len(),40);
        assert_eq!((parsed[0].id,parsed[0].number,
            parsed[0].required_level,parsed[0].multiplier),(101,1,150,1.0));
        assert_eq!((parsed[39].id,parsed[39].number,
            parsed[39].required_level,parsed[39].multiplier),(140,40,65000,20.0));
        assert_eq!(crate::native_atlas_models::canonical_outland_tier(2),Some(104));
        assert_eq!(crate::native_atlas_models::canonical_outland_tier(8),Some(130));
    }
    #[test]
    fn malformed_outland_catalog_cannot_unlock_a_higher_tier(){
        let mut catalog=serde_json::json!([
            {"tier":1,"nivel":150,"mult":1},{"tier":2,"nivel":1000,"mult":1.25},
            {"tier":3,"nivel":2000,"mult":1.5},{"tier":4,"nivel":4000,"mult":2},
            {"tier":5,"nivel":8000,"mult":3},{"tier":6,"nivel":16000,"mult":4},
            {"tier":7,"nivel":24000,"mult":6},{"tier":8,"nivel":36000,"mult":8}
        ]);
        assert!(parse_outland_catalog(&catalog).is_some());
        catalog[1]["nivel"]=serde_json::json!(100);
        assert!(parse_outland_catalog(&catalog).is_none());
        catalog[1]["nivel"]=serde_json::json!(1000);
        catalog[2]["mult"]=serde_json::json!(null);
        assert!(parse_outland_catalog(&catalog).is_none());
    }
    #[test]
    fn outland_tier_changes_only_on_server_confirmation(){
        let now=Instant::now();
        let mut intel=HuntIntel::new();
        intel.ingest(r#"{"t":"welcome","estado":{"level":1000,
            "tierOutland":1}}"#,now);
        assert!(intel.request_outland_tier(3,now).is_err());
        assert!(intel.request_outland_tier(2,now).is_ok());
        let pending=intel.snapshot();
        assert_eq!(pending.outland_tier,Some(1));
        // Legacy tier 2 resolves to current upstream tier 104 (Lv 1,000).
        assert_eq!(pending.pending_outland_tier,Some(104));
        assert!(intel.request_outland_tier(1,now).is_err());
        // A state patch carrying an unrelated old tier is not an ack.
        intel.ingest(r#"{"t":"estado","estado":{"tierOutland":1}}"#,now);
        assert_eq!(intel.snapshot().pending_outland_tier,Some(104));
        // The old tier value is normalized before matching the acknowledgement.
        intel.ingest(r#"{"t":"estado","estado":{"tierOutland":2}}"#,now);
        assert_eq!(intel.snapshot().outland_tier,Some(2));
        assert_eq!(intel.snapshot().pending_outland_tier,None);
        assert_eq!(intel.snapshot().outland_tier_error,None);
    }
    #[test]
    fn outland_tier_timeout_and_disconnect_discard_pending_request(){
        let now=Instant::now();
        let mut intel=HuntIntel::new();
        intel.ingest(r#"{"t":"welcome","estado":{"level":8000,
            "tierOutland":2}}"#,now);
        assert!(intel.request_outland_tier(5,now).is_ok());
        intel.expire_outland_request(now+Duration::from_secs(7));
        assert_eq!(intel.view.outland_tier,Some(2));
        assert_eq!(intel.view.pending_outland_tier,None);
        assert!(intel.view.outland_tier_error.is_some());
        assert!(intel.request_outland_tier(5,now).is_ok());
        intel.on_disconnect();
        assert_eq!(intel.view.pending_outland_tier,None);
        assert_eq!(intel.view.outland_tier,None);
    }
    #[test]
    fn capture_catalog_preserves_currency_alternatives_and_outland_tier(){
        let now=Instant::now();
        let mut intel=HuntIntel::new();
        intel.ingest(r#"{"t":"welcome","catalogoBolas":[{"id":4,
            "nome":"Ultra","catchRate":4,"priceGold":130},
            {"id":5,"nome":"Beast","catchRate":8,"priceDiamond":4}],
            "estado":{"tierOutland":5}}"#,now);
        let view=intel.snapshot();
        assert_eq!(view.outland_tier,Some(5));
        assert_eq!(view.ball_quotes[&4].efficiency,Some(4.0));
        assert_eq!(view.ball_quotes[&5].diamond_price,Some(4.0));
        assert_eq!(view.ball_quotes[&5].gold_price,None);
    }
    #[test]
    fn ball_success_ratio_uses_only_identified_ball_receipts(){
        let now=Instant::now();
        let mut intel=HuntIntel::new();
        intel.ingest(r#"{"t":"batalha","ev":[
            {"k":"bola","ballId":3,"sucesso":true},
            {"k":"bola","ballId":3,"sucesso":false},
            {"k":"bola","sucesso":true}]}"#,now);
        assert_eq!(intel.view.session.captures,2);
        assert_eq!(intel.view.session.balls_used.get(&3),Some(&2));
        assert_eq!(intel.view.session.ball_captures,1);
    }
    #[test]
    fn hoenn_pokedex_snapshots_and_deltas_use_one_key() {
        let now=Instant::now();
        let mut intel=HuntIntel::new();
        intel.ingest(r#"{"t":"welcome","estado":{"cheio":true,"pokedex":{
            "252":{"k":25000},"13252":{"k":100},"14009":{"k":500}}}}"#,now);
        assert_eq!(intel.view.pokedex_kills.get(&252),Some(&25_000));
        assert_eq!(intel.view.pokedex_kills.get(&13252),None);
        assert_eq!(intel.view.pokedex_kills.get(&14009),Some(&500));
        intel.ingest(r#"{"t":"estado","estado":{"dexMud":{"13252":{"k":150000}}}}"#,now);
        assert_eq!(intel.view.pokedex_kills.get(&252),Some(&150_000));
        intel.ingest(r#"{"t":"estado","estado":{"dexFora":["13252"]}}"#,now);
        assert_eq!(intel.view.pokedex_kills.get(&252),None);
        assert_eq!(intel.view.pokedex_kills.get(&14009),Some(&500));
    }

    #[test]
    fn pokedex_kills_track_full_snapshots_deltas_and_disconnect(){
        let now=Instant::now();
        let mut intel=HuntIntel::new();
        intel.ingest(r#"{"t":"welcome","estado":{"cheio":true,"pokedex":{"4":{"k":25000,"c":3},"25":{"k":500,"c":1}}}}"#,now);
        assert_eq!(intel.view.pokedex_kills.get(&4),Some(&25_000));
        assert_eq!(intel.view.pokedex_kills.get(&25),Some(&500));
        intel.ingest(r#"{"t":"estado","estado":{"dexMud":{"4":{"k":150000,"c":3},"6":{"k":500000,"c":1}},"dexFora":["25"]}}"#,now);
        assert_eq!(intel.view.pokedex_kills.get(&4),Some(&150_000));
        assert_eq!(intel.view.pokedex_kills.get(&6),Some(&500_000));
        assert_eq!(intel.view.pokedex_kills.get(&25),None);
        intel.on_disconnect();
        assert!(intel.view.pokedex_kills.is_empty());
    }

}
