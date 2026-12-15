//! Native Hunt Atlas reference: public game creature catalogs plus the bundled
//! upstream type chart; loaded only when Hunt Atlas opens.
//! No third-party guide request. Authenticated hunts remain server-authoritative.
use crate::native_hunts::{HuntEntry,HuntView,PokemonInfo,base_xp,gross_gold_per_kill};
use crate::native_species::{canonical_species_id,is_outland_species,outland_base_species,
    special_species_tables,OUTLAND_MIN,OUTLAND_MAX};
pub(crate) use crate::native_species::{special_capture_species,is_legendary_or_mythical};
#[cfg(test)]
use crate::native_hunts::HuntSpecies;
#[path = "native_atlas_combat.rs"]
mod combat;
use serde_json::Value;
// Shared with the pacing trace so a catalog refresh cannot leave a stale include.
pub(crate) const UPSTREAM_MOVESETS:&str=include_str!("../assets/visual/upstream-movesets-v1542.tsv");
use std::{collections::{BTreeMap,BTreeSet}, io::Read, sync::OnceLock, time::Duration};

#[derive(Clone, Debug)]
pub struct ReferenceSpecies {
    pub name: String,
    pub types: Vec<String>,
    pub base: Vec<f64>,
    pub moves: Vec<ReferenceMove>,
}
#[derive(Clone, Debug)]
pub struct ReferenceMove {
    pub move_type: String,
    pub special: bool,
    pub power: f64,
    pub cooldown: f64,
    pub min_level: u32,
}
#[derive(Clone, Debug, Default)]
pub struct Reference {
    pub species: BTreeMap<u64, ReferenceSpecies>,
    pub chart: BTreeMap<String, BTreeMap<String, f64>>,
    /// Public game-catalog derived capture rarity (not market listing prices).
    pub capture_rarities: BTreeMap<u64,f64>,
    /// Upstream evolutionary-stage capture cap (20/40/100), inferred from
    /// current public creature evolution chains after all catalogs merge.
    pub capture_stages: BTreeMap<u64,u32>,
    capture_catalog_ids: BTreeSet<u64>,
    capture_evolutions: BTreeMap<u64,u64>,
    pub npc_sell_prices: BTreeMap<u64,f64>,
    /// Static catalog sellValue; not an observed player-to-player market average.
    pub catalog_sell_values: BTreeMap<u64,f64>,
    /// Untouched catalog hunt level, independent of the wild hunt level.
    pub catalog_hunt_levels: BTreeMap<u64,u32>,
    /// Upstream evolution/mega ancestor base stats and step counts for `nota`.
    pub nota_ancestors: BTreeMap<u64,Vec<([f64;6],u32)>>,
}
/// Ordinary hunts use stages exclusively. An incomplete stage catalog
/// must produce an unknown chance, NEVER a price-based chance from old rules.
/// Non-hunt special encounters have separate models outside Hunt Atlas.
pub fn capture_inputs(reference:&Reference,id:u64)->(Option<u32>,Option<f64>){
    if special_capture_species(id){return (None,None)}
    (reference.capture_stages.get(&canonical_species_id(id)).copied(),None)
}
// Source-pinned overrides: the raw creature catalog still contains old
// Hoenn prices. The live game applies these values after regional scaling.
fn hoenn_economy(id:u64)->Option<(u64,u32)> {
    static TABLE:OnceLock<BTreeMap<u64,(u64,u32)>>=OnceLock::new();
    TABLE.get_or_init(|| {
        include_str!("../assets/visual/upstream-hoenn-economy.tsv")
            .lines().filter_map(|line| {
                let mut fields=line.split('\t');
                Some((fields.next()?.parse().ok()?,
                    (fields.next()?.parse().ok()?,fields.next()?.parse().ok()?)))
            }).collect()
    }).get(&canonical_species_id(id)).copied()
}

/// Unmodified per-stone chance in percent, not the chance of any loot.
/// No estimate for species outside the upstream Hoenn override table.
pub fn hoenn_stone_chance_pct(id:u64)->Option<f64> {
    hoenn_economy(id).map(|(_,chance)|f64::from(chance)/1000.0)
}

/// NPC MKT buyback, not a player-to-player RMT listing.
///
/// v1.357.3 caps the species base at ouroDoNivel(2500) = 64,907,
/// and the captured Pokémon level multiplier at level 100.
/// The reference is quality 1.0, non-shiny, without an individual IV price.
pub fn mkt_sale_estimate(
    reference:&Reference,id:u64,wild_level:u32,lowest_hunt_level:u32,
)->Option<f64>{
    if wild_level==0{return None}
    let id=canonical_species_id(id);
    let raw_sell=reference.catalog_sell_values.get(&id).copied();
    let raw_npc=reference.npc_sell_prices.get(&id).copied();
    let catalog_level=reference.catalog_hunt_levels.get(&id).copied();
    let hoenn_base=hoenn_economy(id).map(|(gold,_)|gold as f64);
    if raw_sell.is_none()&&raw_npc.is_none()&&catalog_level.is_none()&&hoenn_base.is_none(){return None}
    let level=catalog_level.unwrap_or(wild_level).max(1);
    let ouro_do_nivel=|n:u32|(12_000.0*(n.max(1) as f64/150.0).powf(0.6)).round();
    let cap=ouro_do_nivel(2500);
    // aplicarEconomiaRegiaoAlta replaces the old mirror value above 150.
    let mut base=if level>150{ouro_do_nivel(level)}else{
        raw_sell.filter(|v|*v<=500_000.0)
            .or(raw_npc.filter(|v|*v<=500_000.0))
            .unwrap_or_else(||ouro_do_nivel(level))
    };
    // elevarAoNivelDaHunt only promotes a Kanto-scale catalog species
    // when ALL its authentic hunts are above the level-150 boundary.
    if level<=150&&lowest_hunt_level>150{
        base=base.max(ouro_do_nivel(lowest_hunt_level));
    }
    base=match id{
        2027|2050=>60_000.0,
        2006=>32_000.0,
        212|3212=>88_000.0,
        _=>hoenn_base.unwrap_or(base),
    }.min(cap);
    // nivelDeCaptura preserves wild levels <=100; higher ones use
    // 20/40/100 evolutionary-stage caps. Unknown stages stay unknown.
    let captured_level=if wild_level<=100{wild_level}
        else{reference.capture_stages.get(&id).copied()?.min(100)};
    let value=(base*(1.0+captured_level as f64/50.0)).floor().max(1.0);
    value.is_finite().then_some(value)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForecastPacingSource {
    ExactVendoredMap,
    LearnedMapId,
    GlobalFallback,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ForecastPacing {
    pub source:ForecastPacingSource,
    pub map_id:Option<String>,
    /// Effective single/AoE map baseline used by this prediction.
    pub baseline_seconds_per_kill:f64,
    /// Pacing-only confidence bounds. Exact maps use the dataset's existing
    /// per-map error allowance; fallback uses global p10/p90 plus that allowance.
    pub p10_seconds_per_kill:f64,
    pub p90_seconds_per_kill:f64,
}

fn forecast_pacing_source(source:crate::native_atlas_pacing::PacingSource)
    ->ForecastPacingSource
{
    match source {
        crate::native_atlas_pacing::PacingSource::HuntSlugMapping=>
            ForecastPacingSource::ExactVendoredMap,
        crate::native_atlas_pacing::PacingSource::LearnedCampoInit=>
            ForecastPacingSource::LearnedMapId,
        crate::native_atlas_pacing::PacingSource::GlobalFallback=>
            ForecastPacingSource::GlobalFallback,
    }
}

#[derive(Clone, Debug)]
pub struct Forecast {
    pub kills_h: f64,
    pub trainer_xp_h: f64,
    pub pokemon_xp_h: f64,
    pub gold_h: f64,
    /// Historical NPC field retained for compatibility; no NPC drops are modeled.
    pub combat_gold_h: f64,
    pub trainer_xp_per_kill: f64,
    pub pokemon_xp_per_kill: f64,
    /// Total cycle time used by KPH: dead time + effective combat.
    pub seconds_per_kill: f64,
    pub combat_seconds_per_kill: f64,
    pub dead_time_seconds_per_kill: f64,
    #[allow(dead_code)]
    pub pacing:ForecastPacing,
    pub coverage: f64,
    pub calibrated: bool,
    pub deaths_h: f64,
    pub one_hit: bool,
    pub aoe: bool,
    pub engaged: f64,
    pub worst_hit_fraction:f64,
    pub incoming_damage_per_kill:f64,
}

/// The type chart is bundled from upstream; no download or guide is required.
fn built_in_type_chart()->BTreeMap<String,BTreeMap<String,f64>>{
    const TYPES:[&str;18]=[
        "NORMAL","FIRE","WATER","ELECTRIC","GRASS","ICE","FIGHTING",
        "POISON","GROUND","FLYING","PSYCHIC","BUG","ROCK","GHOST",
        "DRAGON","DARK","STEEL","FAIRY"
    ];
    let mut chart=TYPES.iter().map(|kind|
        ((*kind).to_owned(),BTreeMap::new()))
        .collect::<BTreeMap<_,_>>();
    for line in include_str!("../assets/visual/upstream-type-chart.tsv").lines(){
        if line.starts_with('#'){continue}
        let mut fields=line.split('\t');
        let (Some(attack),Some(defend),Some(raw))=
            (fields.next(),fields.next(),fields.next())else{continue};
        let Ok(value)=raw.parse::<f64>()else{continue};
        if !value.is_finite()||value<0.0 || !chart.contains_key(defend){continue}
        if let Some(row)=chart.get_mut(attack){row.insert(defend.to_owned(),value);}
    }
    chart
}
pub fn load() -> Result<Reference, String> {
    crate::native_tls::ensure()?;
    let mut reference=Reference::default();
    reference.chart=built_in_type_chart();
    // Public game-hosted static assets only. No credentials or game cookies.
    // Missing individual asset files do not prevent loading the remaining ones.
    let assets=reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(7))
        .redirect(reqwest::redirect::Policy::custom(|attempt|{
            if attempt.previous().len()>1 ||
                attempt.url().host_str()!=Some("pokeidle.io"){
                attempt.stop()
            }else{attempt.follow()}
        }))
        .build().map_err(|_|"Could not initialize static asset downloader")?;
    for name in ["creatures.json","creatures-novos.json",
        "creatures-outland-novos.json","creatures-formas.json",
        "creatures-audit-overrides.json"]{
        let uri=format!("https://pokeidle.io/assets/{name}");
        let Ok(response)=assets.get(&uri).send()
            .and_then(reqwest::blocking::Response::error_for_status)
            else{continue};
        if response.content_length().is_some_and(|length|length>5_242_880){
            continue;
        }
        let mut body=Vec::new();
        if response.take(5_242_881).read_to_end(&mut body).is_err()
            ||body.len()>5_242_880 {continue}
        if let Ok(catalog)=serde_json::from_slice::<Value>(&body){
            merge_creature_catalog(&mut reference,&catalog);
        }
    }
    if reference.species.is_empty(){
        return Err("Game creature catalogs are unavailable".into())
    }
    finalize_capture_stages(&mut reference);
    merge_upstream_megas(&mut reference);
    finalize_nota_lineages(&mut reference);
    apply_upstream_movesets(&mut reference);
    Ok(reference)
}
/// A creature's player-market listing must never become NPC/capture rarity.
/// The identical merge order is used by the userscript (base, new, Outland,
/// overrides); absent override fields preserve earlier valid values.
pub fn merge_creature_catalog(reference:&mut Reference,data:&Value){
    let rows=data.get("creatures").or_else(||data.get("overrides"))
        .and_then(Value::as_array);
    let Some(rows)=rows else{return};
    // Process legacy aliases first so current IDs win within a catalog.
    let mut rows:Vec<_>=rows.iter().take(30_000).collect();
    rows.sort_by_key(|raw| raw.get("pokeId").and_then(Value::as_u64)
        .is_none_or(|id| canonical_species_id(id)==id));
    for raw in rows{
        let Some(raw_id)=raw.get("pokeId").and_then(Value::as_u64)
            else{continue};
        let id=canonical_species_id(raw_id);
        if id==0 {continue}
        let level=raw.get("huntLevel").and_then(Value::as_u64)
            .filter(|v|*v<=u32::MAX as u64).map(|v|v as u32);
        let positive=|key:&str|raw.get(key).and_then(Value::as_f64)
            .filter(|n|n.is_finite()&&*n>0.0);
        let sell=positive("sellValue");
        let npc=positive("priceNpc");
        if let Some(level)=level.filter(|n|*n>0){
            reference.catalog_hunt_levels.insert(id,level);
        }
        if let Some(price)=sell {reference.catalog_sell_values.insert(id,price);}
        if let Some(price)=npc {reference.npc_sell_prices.insert(id,price);}
        if let Some(rarity)=crate::native_atlas_models::catalog_rarity(level,sell,npc){
            reference.capture_rarities.insert(id,rarity);
        }
        // Partial patches update existing metadata; an incomplete new
        // species may contribute economy or evolution data but not combat.
        let name=raw.get("name").and_then(Value::as_str).filter(|s|!s.trim().is_empty());
        if name.is_some() || reference.species.contains_key(&id) {
            reference.capture_catalog_ids.insert(id);
        }
        if reference.capture_catalog_ids.contains(&id) {
            if let Some(next)=raw.get("evolvesToId").and_then(Value::as_u64) {
                let next=canonical_species_id(next);
                if next>0 && next!=id {reference.capture_evolutions.insert(id,next);}
                else {reference.capture_evolutions.remove(&id);}
            }
        }

        let existing=reference.species.get(&id);
        let name=name.map(str::to_owned).or_else(||existing.map(|s|s.name.clone()));
        let Some(name)=name else{continue};
        let mut base=existing.map(|s|s.base.clone()).unwrap_or_else(||vec![0.0;6]);
        if base.len()!=6 {base=vec![0.0;6];}
        for (i,key) in ["baseHp","baseAtk","baseDef","baseSpAtk","baseSpDef","baseSpeed"].iter().enumerate() {
            if let Some(value)=positive(key){base[i]=value;}
        }
        let old_types=existing.map(|s|s.types.as_slice()).unwrap_or_default();
        let primary=raw.get("type1").and_then(Value::as_str).filter(|s|is_standard_type(s))
            .or_else(||old_types.first().map(String::as_str));
        let secondary=match raw.get("type2") {
            Some(v) if v.is_null() || v.as_str()==Some("")=>None,
            Some(v)=>v.as_str().filter(|s|is_standard_type(s))
                .or_else(||old_types.get(1).map(String::as_str)),
            None=>old_types.get(1).map(String::as_str),
        };
        let Some(primary)=primary else{continue};
        let mut types=vec![primary.to_owned()];
        if let Some(second)=secondary.filter(|s|*s!=primary){types.push(second.to_owned());}
        if !base.iter().all(|n|n.is_finite()&&*n>0.0){continue}
        let moves=raw.get("attacks").and_then(Value::as_array).and_then(|arr|{
            // The server replaces whole attack arrays, not individual moves.
            // Reject a malformed nonempty array rather than silently dropping
            // some attacks and publishing a misleading forecast.
            arr.iter().map(|attack|{
                let move_type=attack.get("type")?.as_str()?;
                let power=attack.get("power")?.as_f64()?;
                let cooldown=attack.get("cooldownMs")?.as_f64()?;
                if !is_standard_type(move_type)||!power.is_finite()||power<0.0
                    ||!cooldown.is_finite()||cooldown<=0.0{return None}
                Some(ReferenceMove{
                    move_type:move_type.to_owned(),
                    special:attack.get("category").and_then(Value::as_str)==Some("SPECIAL"),
                    power,cooldown,
                    min_level:attack.get("learnLevel").and_then(Value::as_u64)
                        .unwrap_or(1).min(u32::MAX as u64) as u32,
                })
            }).collect::<Option<Vec<_>>>()
        }).unwrap_or_else(||existing.map(|s|s.moves.clone()).unwrap_or_default());
        reference.species.insert(id,ReferenceSpecies{name,types,base,moves});
    }
}

/// Apply the upstream teto-captura evolution-chain ladder after merging.
/// 3 links: 20/40/100; 2 links: 40/100; singleton/Outland: 100.
/// We require a public catalog identity; unknown stages remain unavailable
/// in ordinary-hunt capture previews rather than using retired price odds.
pub fn finalize_capture_stages(reference:&mut Reference){
    let mut before:BTreeMap<u64,u32>=reference.capture_catalog_ids.iter()
        .map(|id|(*id,0)).collect();
    let mut after=before.clone();
    let mut links=reference.capture_evolutions.iter()
        .map(|(&from,&to)|(from,to)).collect::<Vec<_>>();
    // Include upstream branched evolutions (Eevee, Tyrogue, regional forms,
    // clone lines). evolvesToId alone does not describe these families.
    for line in include_str!("../assets/visual/upstream-evolution-branches.tsv").lines(){
        if line.starts_with('#'){continue}
        let mut values=line.split('\t');
        if let (Some(from),Some(to))=(values.next(),values.next()){
            if let (Ok(from),Ok(to))=(from.parse::<u64>(),to.parse::<u64>()){
                links.push((canonical_species_id(from),canonical_species_id(to)));
            }
        }
    }
    // Cross-generation and repaired/truncated links are conditional upstream:
    // a real evolvesToId always wins over the fallback.
    for line in include_str!("../assets/visual/upstream-evolution-cross.tsv").lines(){
        if line.starts_with('#'){continue}
        let mut values=line.split('\t');
        if let (Some(from),Some(to))=(values.next(),values.next()){
            if let (Ok(from),Ok(to))=(from.parse::<u64>(),to.parse::<u64>()){
                if !reference.capture_evolutions.contains_key(&canonical_species_id(from)){
                    links.push((canonical_species_id(from),canonical_species_id(to)));
                }
            }
        }
    }
    for _ in 0..8 {
        let mut changed=false;
        for &(from,to) in &links {
            if !reference.capture_catalog_ids.contains(&from)
                ||!reference.capture_catalog_ids.contains(&to)||from==to{continue}
            let previous=before.get(&from).copied().unwrap_or(0);
            if previous+1>before.get(&to).copied().unwrap_or(0) {
                before.insert(to,previous+1);changed=true;
            }
            let next=after.get(&to).copied().unwrap_or(0);
            if next+1>after.get(&from).copied().unwrap_or(0) {
                after.insert(from,next+1);changed=true;
            }
        }
        if !changed {break}
    }
    reference.capture_stages.clear();
    for &id in &reference.capture_catalog_ids{
        let depth=before.get(&id).copied().unwrap_or(0).min(3);
        let forward=after.get(&id).copied().unwrap_or(0).min(3);
        let length=(depth+forward+1).min(4);
        let cap=match (length,depth) {
            (1,_)=>100, (2,0)=>40, (2,_)=>100,
            (3,0)=>20, (3,1)=>40, (3,_)=>100,
            (4,0)=>20, (4,1)=>40, (4,2)=>70, _=>100,
        };
        // Outland variants are intentionally unevolving, irrespective of
        // the national Pokémon whose art or types they may reuse.
        if !special_capture_species(id){
            reference.capture_stages.insert(id,
                if is_outland_species(id){100}else{cap});
        }
    }
}
/// Supplement public creature JSON with the latest Mega types and base stats.
/// The full 1.408.7 spreadsheet movesets are applied afterward, not synthesized
/// from the base species or a retired 30-second Mega signature.
fn merge_upstream_megas(reference:&mut Reference){
    for row in include_str!("../assets/visual/upstream-megas.tsv").lines(){
        if row.starts_with('#')||row.is_empty(){continue}
        let columns=row.split('\t').collect::<Vec<_>>();
        if columns.len()!=11{continue}
        let (Ok(id),Ok(base_id))=(columns[0].parse::<u64>(),
            columns[1].parse::<u64>())else{continue};
        let Some(base)=reference.species.get(&base_id).cloned()else{continue};
        let mut stats=Vec::with_capacity(6);
        for text in &columns[5..]{
            let Ok(n)=text.parse::<f64>()else{break};
            if !n.is_finite()||n<=0.0{break}
            stats.push(n);
        }
        if stats.len()!=6||columns[3].is_empty(){continue}
        let types=[columns[3],columns[4]].iter().filter(|s|!s.is_empty())
            .map(|s|(*s).to_owned()).collect::<Vec<_>>();
        let moves=reference.species.get(&id).map(|s|s.moves.clone())
            .filter(|moves|!moves.is_empty()).unwrap_or(base.moves);
        reference.species.insert(id,ReferenceSpecies{
            name:columns[2].to_owned(),types,base:stats,moves,
        });
    }
}
/// Upstream `anotarLinhagemDaNota` (shared/linhagem-nota.mjs): collect ancestor
/// base stats and evolution step counts (including branched, cross-gen and Mega
/// links) so evolved Pokémon never lose `nota` relative to their pre-evolutions.
pub fn finalize_nota_lineages(reference:&mut Reference){
    let mut parents:BTreeMap<u64,BTreeSet<u64>>=BTreeMap::new();
    let mut link=|from:u64,to:u64|{
        let (from,to)=(canonical_species_id(from),canonical_species_id(to));
        if from==0||to==0||from==to{return}
        parents.entry(to).or_default().insert(from);
    };
    for (&from,&to) in &reference.capture_evolutions { link(from,to); }
    for line in include_str!("../assets/visual/upstream-evolution-branches.tsv").lines(){
        if line.starts_with('#'){continue}
        let mut values=line.split('\t');
        if let (Some(from),Some(to))=(values.next(),values.next()){
            if let (Ok(from),Ok(to))=(from.parse::<u64>(),to.parse::<u64>()){
                link(from,to);
            }
        }
    }
    for line in include_str!("../assets/visual/upstream-evolution-cross.tsv").lines(){
        if line.starts_with('#'){continue}
        let mut values=line.split('\t');
        if let (Some(from),Some(to))=(values.next(),values.next()){
            if let (Ok(from),Ok(to))=(from.parse::<u64>(),to.parse::<u64>()){
                if !reference.capture_evolutions.contains_key(&canonical_species_id(from)){
                    link(from,to);
                }
            }
        }
    }
    for (&mega_id,&base_id) in &special_species_tables().2 {
        link(base_id,mega_id);
    }

    reference.nota_ancestors.clear();
    let species_ids:Vec<u64>=reference.species.keys().copied().collect();
    for id in species_ids {
        let mut visited=BTreeSet::from([id]);
        let mut ancestors=Vec::new();
        let mut layer:Vec<u64>=parents.get(&id)
            .map(|set|set.iter().copied().collect()).unwrap_or_default();
        for steps in 1u32..=12 {
            if layer.is_empty(){break}
            let mut next=Vec::new();
            for anc_id in layer {
                if !visited.insert(anc_id){continue}
                if let Some(meta)=reference.species.get(&anc_id) {
                    if meta.base.len()==6 && meta.base.iter().all(|v|v.is_finite()&&*v>0.0) {
                        ancestors.push(([
                            meta.base[0],meta.base[1],meta.base[2],
                            meta.base[3],meta.base[4],meta.base[5],
                        ], steps));
                    }
                }
                if let Some(anc_parents)=parents.get(&anc_id) {
                    next.extend(anc_parents.iter().copied());
                }
            }
            layer=next;
        }
        if !ancestors.is_empty() {
            reference.nota_ancestors.insert(id,ancestors);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PokemonGrade {
    Score(f64),
    Glitch,
}

fn js_round_positive(v: f64) -> f64 { (v + 0.5).floor() }

fn ivs_from_sum(sum: u64) -> [u64; 6] {
    let s = sum.clamp(6, 192);
    let med = s / 6;
    let rest = (s - med * 6) as usize;
    let mut ivs = [med; 6];
    for slot in ivs.iter_mut().take(rest) { *slot += 1; }
    ivs
}

fn birth_stat_sum(ivs: [u64; 6], quality: f64, potency: u64, shiny: bool, bases: [f64; 6]) -> f64 {
    const EXPO: [f64; 6] = [0.95, 0.8, 0.8, 0.8, 0.8, 0.95];
    const BONUS_POTENCY: [f64; 5] = [0.0, 0.05, 0.1, 0.25, 1.0];
    let q = quality.clamp(0.8, 1.8);
    let p = potency.clamp(1, 5) as usize;
    let mult = (1.0 + BONUS_POTENCY[p - 1]) * if shiny { 3.0 } else { 1.0 };
    let mut sum = 0.0;
    for i in 0..6 {
        let iv = if ivs[i] > 0 { ivs[i] as f64 } else { 1.0 };
        sum += js_round_positive((bases[i] + 2.0 * iv) * q.powf(EXPO[i]) * mult);
    }
    sum
}

fn strength_bounds(bases: [f64; 6]) -> (f64, f64) {
    let min = birth_stat_sum([1; 6], 0.8, 1, false, bases).max(1.0);
    let max = birth_stat_sum([32; 6], 1.8, 5, true, bases).max(min + 1.0);
    (min, max)
}

fn grade_from_strength(sum: f64, (min, max): (f64, f64)) -> f64 {
    if max <= min { return 0.0; }
    let s = sum.clamp(min, max);
    let lo = min.ln();
    let hi = max.ln();
    let raw = (10.0 * (s.max(1.0).ln() - lo) / (hi - lo)).clamp(0.0, 10.0);
    js_round_positive(raw * 1000.0) / 1000.0
}

fn ref_strength_score(ivs: [u64; 6], quality: f64, potency: u64, shiny: bool, bases: [f64; 6]) -> f64 {
    const REF_BASE: [f64; 6] = [80.0; 6];
    let bounds = strength_bounds(REF_BASE);
    (grade_from_strength(birth_stat_sum(ivs, quality, potency, shiny, bases), bounds) / 10.0)
        .clamp(0.0, 1.0)
}

fn species_score_bounds(bases: [f64; 6]) -> (f64, f64) {
    let min = ref_strength_score([1; 6], 0.8, 1, false, bases);
    let max = ref_strength_score([32; 6], 1.8, 5, true, bases);
    (min, max.max(min))
}

fn grade_from_score(score: f64, (min, max): (f64, f64)) -> f64 {
    if max <= min { return 0.0; }
    let s = score.clamp(min, max);
    js_round_positive(10.0 * (s - min) / (max - min) * 1000.0) / 1000.0
}

/// Upstream `notaDePokemon` (shared/nota-pokemon.mjs): returns the active
/// Pokémon's score (0.000–10.000) or `Glitch` for Legendary/Mythical species.
/// Uses server-supplied `grade` when present; otherwise computes it from the
/// Pokémon's IVs, quality, potency, shiny flag, stat refinement (`refino`),
/// species base stats and evolution lineage (`nota_ancestors`).
pub fn pokemon_grade(mon: &PokemonInfo, reference: Option<&Reference>) -> Option<PokemonGrade> {
    if mon.species_id.is_some_and(is_legendary_or_mythical) {
        return Some(PokemonGrade::Glitch);
    }
    if let Some(grade) = mon.grade.filter(|v| v.is_finite()) {
        return Some(PokemonGrade::Score(grade.clamp(0.0, 10.0)));
    }
    let species_id = canonical_species_id(mon.species_id?);
    let reference = reference?;
    let meta = reference.species.get(&species_id)?;
    if meta.base.len() != 6 || !meta.base.iter().all(|v| v.is_finite() && *v > 0.0) {
        return None;
    }
    let ivs = if mon.ivs.iter().all(Option::is_some) {
        [
            mon.ivs[0].unwrap_or(1), mon.ivs[1].unwrap_or(1), mon.ivs[2].unwrap_or(1),
            mon.ivs[3].unwrap_or(1), mon.ivs[4].unwrap_or(1), mon.ivs[5].unwrap_or(1),
        ]
    } else if let Some(total) = mon.iv_total {
        ivs_from_sum(total)
    } else if mon.ivs.iter().any(Option::is_some) {
        ivs_from_sum(mon.ivs.iter().flatten().sum())
    } else {
        return None;
    };
    let quality = mon.quality.filter(|q| q.is_finite() && *q > 0.0).unwrap_or(1.0);
    let potency = mon.potency.unwrap_or(1).clamp(1, 5);
    let base_limits = [
        meta.base[0], meta.base[1], meta.base[2],
        meta.base[3], meta.base[4], meta.base[5],
    ];
    let refined_bases = [
        base_limits[0] + mon.refino[0] as f64,
        base_limits[1] + mon.refino[1] as f64,
        base_limits[2] + mon.refino[2] as f64,
        base_limits[3] + mon.refino[3] as f64,
        base_limits[4] + mon.refino[4] as f64,
        base_limits[5],
    ];
    let score_bounds = species_score_bounds(base_limits);
    let score = ref_strength_score(ivs, quality, potency, mon.shiny, refined_bases);
    let mut grade = grade_from_score(score, score_bounds);
    if let Some(ancestors) = reference.nota_ancestors.get(&species_id) {
        for &(anc_bases, steps) in ancestors {
            let anc_score = ref_strength_score(ivs, quality, potency, mon.shiny, anc_bases);
            let anc_grade = grade_from_score(anc_score, species_score_bounds(anc_bases));
            let floor = (anc_grade + steps.max(1) as f64 * 0.1).min(10.0);
            if floor > grade { grade = floor; }
        }
    }
    Some(PokemonGrade::Score(js_round_positive(grade * 1000.0) / 1000.0))
}
/// Upstream v1.542.6 app.js applies audit overrides BEFORE spreadsheet
/// balancing and Outland inheritance. Explicit spreadsheet entries therefore
/// take precedence over live catalog attacks, while species not in the sheet
/// keep their merged live moves. Every spreadsheet move unlocks at level 1.
fn apply_upstream_movesets(reference:&mut Reference) {
    let mut by_id:BTreeMap<u64,Vec<ReferenceMove>>=BTreeMap::new();
    for line in UPSTREAM_MOVESETS.lines() {
        if line.starts_with('#')||line.is_empty(){continue}
        let fields=line.split('\t').collect::<Vec<_>>();
        if fields.len()!=5 {continue}
        let (Ok(id),Ok(power),Ok(cooldown))=(
            fields[0].parse::<u64>(),
            fields[3].parse::<f64>(),
            fields[4].parse::<f64>()
        )else{continue};
        if !matches!(fields[2],"P"|"S") || fields[1].is_empty()
            ||!power.is_finite()||power<15.0
            ||!cooldown.is_finite()||cooldown<=0.0 {continue}
        by_id.entry(id).or_default().push(ReferenceMove{
            move_type:fields[1].to_owned(),
            special:fields[2]=="S",
            power,cooldown,min_level:1,
        });
    }
    // The bundled pre-migration sheet may still have alias-only entries.
    let legacy:Vec<_>=by_id.keys().copied().filter(|id| canonical_species_id(*id)!=*id).collect();
    for id in legacy {
        if let Some(moves)=by_id.remove(&id) {
            by_id.entry(canonical_species_id(id)).or_insert(moves);
        }
    }
    let explicit_outland:BTreeSet<u64>=by_id.keys().copied()
        .filter(|id|is_outland_species(*id)).collect();
    for (id,moves) in by_id {
        if let Some(species)=reference.species.get_mut(&id) {
            species.moves=moves;
        }
    }
    inherit_outland_bases(reference,&explicit_outland);
}

/// Mirror herdar-base-outland.mjs: inherit six base stats and, unless an
/// explicit Outland sheet exists, the base species' final moveset. Preserve
/// the variant's own types and leave unavailable base data untouched.
fn inherit_outland_bases(reference:&mut Reference,explicit:&BTreeSet<u64>) {
    for id in OUTLAND_MIN..OUTLAND_MAX {
        let Some(variant)=reference.species.get(&id) else{continue};
        let Some(base_id)=outland_base_species(id,&variant.name) else{continue};
        let Some(base)=reference.species.get(&base_id) else{continue};
        let stats=base.base.clone();
        let moves=(!explicit.contains(&id)).then(||base.moves.clone());
        if let Some(variant)=reference.species.get_mut(&id) {
            variant.base=stats;
            if let Some(moves)=moves { variant.moves=moves; }
        }
    }
}
fn effect(chart:&Reference, attack:&str, target:&ReferenceSpecies) -> f64 {
    target.types.iter().map(|defend|chart.chart.get(attack)
        .and_then(|row|row.get(defend)).copied().unwrap_or(1.0))
        .product()
}
fn damage(level:u32,power:f64,atk:f64,def:f64,stab:bool,multiplier:f64) -> f64 {
    let adjusted=if multiplier>1.0 {1.0+(multiplier-1.0)*1.5}
        else if multiplier<1.0 {multiplier/1.5} else {1.0};
    (((2.0*level as f64/5.0+2.0)*power*atk.max(1.0)/def.max(1.0))/50.0+2.0)
        *if stab{1.5}else{1.0}*adjusted*0.925
}
fn pokemon_stats(mon:&PokemonInfo, meta:&ReferenceSpecies)->Option<[f64;6]> {
    if mon.level==0||meta.base.len()<6 {return None}
    if let Some(stats)=mon.battle_stats.filter(|stats|
        stats.iter().all(|value|value.is_finite()&&*value>0.0)) {
        return Some(stats);
    }
    let quality=mon.quality.filter(|q|*q>0.0)?;
    let potency=mon.potency.filter(|n|(1..=5).contains(n))? as usize;
    let bonus=[0.0,0.05,0.1,0.25,1.0][potency-1];
    let exponent=[0.95,0.8,0.8,0.8,0.8,0.95];
    let mut stats=[0.0;6];
    for i in 0..6 {
        let iv=mon.ivs[i]? as f64;
        stats[i]=((meta.base[i]+2.0*iv)*mon.level as f64/100.0
            *quality.powf(exponent[i])*(1.0+bonus)
            *if mon.shiny{3.0}else{1.0}).round();
    }
    Some(stats)
}
fn bonus(view:&HuntView, trainer:bool)->f64 {
    let b=&view.bonuses;
    if let Some(authoritative)=(if trainer {
        b.authoritative_trainer_xp_multiplier
    }else{
        b.authoritative_pokemon_xp_multiplier
    }).filter(|m|m.is_finite()&&*m>0.0) {
        return authoritative;
    }
    // Compatibility fallback for older shards that do not publish bonusXp.
    (if b.vip_active{1.5}else{1.0})
        *(1.0+b.guild_pct/100.0)
        *(if b.guild_boost_active{1.1}else{1.0})
        *(1.0+b.twitch_pct/100.0)
        *(1.0+b.kick_xp_pct/100.0)
        *(if trainer {b.shop_trainer_xp_multiplier.max(1.0)}
          else {b.shop_pokemon_xp_multiplier.max(1.0)})
        *b.delayed_xp_multiplier.max(1.0)
        *(if b.sacrifice_xp_active {1.2} else {1.0})
        *(if b.shiny_sacrifice_active {1.2} else {1.0})
        *(1.0+(if trainer{b.trainer_event_pct}else{b.pokemon_event_pct})/100.0)
}
/// Continuous projection across catch-up thresholds; the server rounds each
/// individual reward, so multi-kill forecasts are approximate.
pub(crate) fn projected_xp(view:&HuntView,raw:f64)->(f64,f64) {
    let tr=bonus(view,true);
    let pk=bonus(view,false);
    let b=&view.bonuses;
    let m=b.delayed_xp_multiplier.max(1.0);
    let (Some(target),Some(level),Some(xp))=(b.delayed_xp_target,view.trainer_level,view.trainer_xp)
        else{return (raw*tr,raw*pk)};
    if m<=1.0 || level>=target || raw<=0.0 {return (raw*tr,raw*pk)}
    let xp_at=|n:u32| {
        let l=f64::from(n);
        if n<=1 {0.0} else {((50.0/3.0)*(l*l*l-6.0*l*l+17.0*l-12.0)).round()}
    };
    let tr_base=tr/m;
    let pk_base=pk/m;
    let mut remaining=raw;
    let mut current=xp as f64;
    let mut earned_tr=0.0;
    let mut earned_pk=0.0;
    for (factor,limit) in [(500.0,target.min(3000)),(10.0,target)] {
        if (factor==500.0 && level>=3000) || remaining<=0.0 {continue}
        let available=(xp_at(limit)-current).max(0.0);
        let used=remaining.min(available/(tr_base*factor));
        let gain=used*tr_base*factor;
        earned_tr+=gain;
        earned_pk+=used*pk_base*factor;
        current+=gain;
        remaining=(remaining-used).max(0.0);
    }
    (earned_tr+remaining*tr_base,earned_pk+remaining*pk_base)
}
fn gym_damage_multiplier(view:&HuntView,mon:&PokemonInfo,player:&ReferenceSpecies)->f64 {
    let types=if mon.types.is_empty(){&player.types}else{&mon.types};
    let best=types.iter().filter_map(|kind|view.gym_podium.get(kind)).copied().min();
    match best {Some(1)=>1.25,Some(2)=>1.10,Some(3)=>1.05,_=>1.0}
}
/// Upstream `bpDaEspecie` (`shared/bestiario.mjs`):
/// 25k → +5 bp, 150k → +15 bp, 500k → +50 bp (highest tier only, not cumulative).
pub fn bestiary_species_bp(kills: u64) -> u32 {
    if kills >= 500_000 { 50 }
    else if kills >= 150_000 { 15 }
    else if kills >= 25_000 { 5 }
    else { 0 }
}
fn is_standard_type(kind: &str) -> bool {
    matches!(
        kind,
        "NORMAL" | "FIRE" | "WATER" | "ELECTRIC" | "GRASS" | "ICE"
            | "FIGHTING" | "POISON" | "GROUND" | "FLYING" | "PSYCHIC" | "BUG"
            | "ROCK" | "GHOST" | "DRAGON" | "DARK" | "STEEL" | "FAIRY"
    )
}
/// Upstream `especiesDoBestiario` + `bonusPorTipo` (`shared/bestiario.mjs`):
/// sums per-species Bestiary basis points into each of the species' types
/// across non-Outland, non-Mega, non-Legendary/Mythical playable hunt species.
pub fn bestiary_bp_by_type(view: &HuntView, reference: &Reference) -> BTreeMap<String, u32> {
    let mut out = BTreeMap::new();
    if view.pokedex_kills.is_empty() {
        return out;
    }
    let (_, _, megas) = special_species_tables();
    let mut candidate_ids = BTreeSet::new();
    for hunt in view.hunts.iter() {
        if hunt.area.eq_ignore_ascii_case("outland") { continue; }
        for spawn in &hunt.species {
            let id = canonical_species_id(spawn.id);
            if id == 0
                || is_outland_species(id)
                || megas.contains_key(&id)
                || is_legendary_or_mythical(id)
            {
                continue;
            }
            candidate_ids.insert(id);
        }
    }
    let mut seen_keys = BTreeSet::new();
    for id in candidate_ids {
        // Documented legacy IDs share a canonical species key.
        let key = canonical_species_id(id);
        if !seen_keys.insert(key) { continue; }
        let Some(meta) = reference.species.get(&key) else { continue };
        // Prefer the current counter; an older snapshot may expose only its alias.
        let kills = view.pokedex_kills.get(&key).copied().or_else(|| {
            (key < 1000).then(|| view.pokedex_kills.get(&(key+13_000)).copied()).flatten()
        }).unwrap_or(0);
        let bp = bestiary_species_bp(kills);
        if bp == 0 { continue; }
        let mut applied = Vec::with_capacity(2);
        for raw_type in &meta.types {
            let kind = raw_type.to_ascii_uppercase();
            if is_standard_type(&kind) && !applied.contains(&kind) {
                applied.push(kind.clone());
                *out.entry(kind).or_insert(0) += bp;
            }
        }
    }
    out
}
/// Upstream `multBestiario(bpPorTipo, tipos)` (`shared/bestiario.mjs`):
/// `1 + sum(bp[t]) / 10_000` across distinct types of the target wild Pokémon.
pub fn bestiary_damage_multiplier(bp_by_type: &BTreeMap<String, u32>, target_types: &[String]) -> f64 {
    if bp_by_type.is_empty() || target_types.is_empty() {
        return 1.0;
    }
    let mut bp = 0u32;
    let mut seen = Vec::with_capacity(2);
    for raw_type in target_types {
        let kind = raw_type.to_ascii_uppercase();
        if !seen.contains(&kind) {
            seen.push(kind.clone());
            bp = bp.saturating_add(bp_by_type.get(&kind).copied().unwrap_or(0));
        }
    }
    if bp > 0 { 1.0 + bp as f64 / 10_000.0 } else { 1.0 }
}
/// The legacy entry point intentionally models a single-target Pokémon.
/// Live UI must pass the user's explicit AoE preference to estimate_with_aoe.
#[cfg(test)]
pub fn estimate(view:&HuntView,hunt:&HuntEntry,reference:&Reference)->Option<Forecast> {
    estimate_with_aoe(view,hunt,reference,false)
}
pub fn estimate_with_aoe(
    view:&HuntView,hunt:&HuntEntry,reference:&Reference,aoe_enabled:bool,
)->Option<Forecast> {
    let mon=view.active_pokemon.as_ref()?;
    let player=reference.species.get(&canonical_species_id(mon.species_id?))?;
    let stats=pokemon_stats(mon,player)?;
    let learned_map=view.learned_hunt_maps.get(&hunt.slug).map(String::as_str);
    let bestiary_bp=bestiary_bp_by_type(view,reference);
    let prey=crate::native_atlas_models::active_prey_effects(
        view.automation.as_ref(),view.server_now);
    let pace=combat::simulate(hunt,mon,player,reference,&stats,aoe_enabled,
        view.seasonal_type.as_deref(),gym_damage_multiplier(view,mon,player),
        &bestiary_bp,&prey,
        view.bicycle_factor.unwrap_or(1.0),learned_map)?;
    let kills_h=pace.kills_h;
    let loot_pct=(if view.bonuses.guild_known {view.bonuses.guild_pct} else {0.0})
        + view.bonuses.extra_loot_pct + view.bonuses.raid_farm_pct
        + if view.bonuses.shiny_sacrifice_active {10.0} else {0.0};
    let combat_gold_h=gross_gold_per_kill(hunt.level,loot_pct)*kills_h;
    let xp=base_xp(hunt.level);
    let (trainer_xp_h,pokemon_xp_h)=projected_xp(view,xp*kills_h);
    let (trainer_xp_per_kill,pokemon_xp_per_kill)=projected_xp(view,xp);
    Some(Forecast {
        kills_h,
        trainer_xp_h,
        pokemon_xp_h,
        gold_h:combat_gold_h,
        combat_gold_h,
        trainer_xp_per_kill,
        pokemon_xp_per_kill,
        seconds_per_kill:pace.seconds_per_kill,
        combat_seconds_per_kill:pace.combat_seconds_per_kill,
        dead_time_seconds_per_kill:pace.dead_time_seconds_per_kill,
        pacing:ForecastPacing {
            source:forecast_pacing_source(pace.pacing_source),
            map_id:pace.pacing_map_id,
            baseline_seconds_per_kill:pace.pacing_baseline_seconds_per_kill,
            p10_seconds_per_kill:pace.pacing_uncertainty.p10,
            p90_seconds_per_kill:pace.pacing_uncertainty.p90,
        },
        coverage:pace.coverage,
        calibrated:false, // model is independent of observed current-hunt pace
        deaths_h:pace.deaths_h,
        one_hit:pace.one_hit,
        aoe:pace.aoe,
        engaged:pace.engaged,
        worst_hit_fraction:pace.worst_hit_fraction,
        incoming_damage_per_kill:pace.incoming_damage_per_kill,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn game_type_chart_survives_missing_third_party_guide(){
        let chart=built_in_type_chart();
        assert_eq!(chart.len(),18);
        assert_eq!(chart["GHOST"]["NORMAL"],0.0);
        assert_eq!(chart["DRAGON"]["DRAGON"],2.0);
        assert_eq!(chart["FIRE"]["GRASS"],2.0);
        assert_eq!(chart["ELECTRIC"]["GROUND"],0.0);
        // Neutral entries are intentionally implicit in the compact table.
        assert!(!chart["NORMAL"].contains_key("NORMAL"));
    }
    #[test]
    fn public_creature_capture_rarity_is_separate_from_market_and_guide_loot(){
        let mut reference=Reference::default();
        merge_creature_catalog(&mut reference,&serde_json::json!({
            "creatures":[
                {"pokeId":25,"huntLevel":100,"sellValue":8000,"priceNpc":4000},
                {"pokeId":10501,"huntLevel":300,"sellValue":4000000},
                {"pokeId":1,"priceNpc":null}
            ]}));
        assert_eq!(reference.capture_rarities[&25],8000.0);
        assert_eq!(reference.npc_sell_prices[&25],4000.0);
        assert_eq!(reference.catalog_sell_values[&25],8000.0);
        assert!(reference.capture_rarities.contains_key(&2001));
        assert!(!reference.capture_rarities.contains_key(&1));
    }
    #[test]
    fn game_catalog_supplies_species_types_stats_and_learned_moves() {
        let mut reference=Reference::default();
        reference.chart=built_in_type_chart();
        merge_creature_catalog(&mut reference,&serde_json::json!({
            "creatures":[{"pokeId":25,"name":"Pikachu","type1":"ELECTRIC",
                "baseHp":35,"baseAtk":55,"baseDef":40,"baseSpAtk":50,
                "baseSpDef":50,"baseSpeed":90,
                "attacks":[{"type":"ELECTRIC","power":90.0,
                    "cooldownMs":2300,"category":"SPECIAL","learnLevel":15}]
            }]
        }));
        let mon=&reference.species[&25];
        assert_eq!(mon.name,"Pikachu");
        assert_eq!(mon.types,vec!["ELECTRIC"]);
        assert_eq!(mon.base,vec![35.0,55.0,40.0,50.0,50.0,90.0]);
        assert_eq!(mon.moves.len(),1);
        assert!(mon.moves[0].special);
        assert_eq!(mon.moves[0].min_level,15);
        assert_eq!(mon.moves[0].cooldown,2300.0);
        assert_eq!(reference.chart["ELECTRIC"]["GROUND"],0.0);
    }
    #[test]
    fn partial_catalog_overrides_preserve_missing_fields_and_follow_sheet_precedence(){
        let mut reference=Reference::default();
        merge_creature_catalog(&mut reference,&serde_json::json!({"creatures":[
            {"pokeId":25,"name":"Pikachu","type1":"ELECTRIC","baseHp":35,"baseAtk":55,
             "baseDef":40,"baseSpAtk":50,"baseSpDef":50,"baseSpeed":90,
             "attacks":[{"type":"ELECTRIC","power":30,"cooldownMs":13000}]},
            {"pokeId":10506,"name":"Furious Scyther","type1":"BUG","type2":"FLYING",
             "baseHp":70,"baseAtk":110,"baseDef":80,"baseSpAtk":55,"baseSpDef":80,"baseSpeed":105},
            {"pokeId":1999,"name":"Future species","type1":"WATER","type2":"ICE",
             "baseHp":50,"baseAtk":50,"baseDef":50,"baseSpAtk":50,"baseSpDef":50,"baseSpeed":50}
        ]}));
        merge_creature_catalog(&mut reference,&serde_json::json!({"overrides":[
            {"pokeId":25,"attacks":[{"type":"ELECTRIC","power":999,"cooldownMs":60000,"learnLevel":15,"category":"SPECIAL"}]},
            {"pokeId":2006,"baseAtk":115},
            {"pokeId":1999,"baseSpeed":60,"type2":null,"attacks":[{"type":"WATER","power":77,"cooldownMs":21000}]},
            {"pokeId":1998,"attacks":[{"type":"WATER","power":77,"cooldownMs":21000}]}
        ]}));
        assert_eq!(reference.species[&25].name,"Pikachu");
        assert_eq!(reference.species[&25].base,vec![35.0,55.0,40.0,50.0,50.0,90.0]);
        assert_eq!(reference.species[&25].moves[0].power,999.0);
        assert_eq!(reference.species[&25].moves[0].min_level,15);
        assert_eq!(reference.species[&2006].base[1],115.0);
        assert!(!reference.species.contains_key(&10506));
        assert_eq!(reference.species[&1999].types,vec!["WATER"]);
        assert_eq!(reference.species[&1999].base[5],60.0);
        assert!(!reference.species.contains_key(&1998));
        merge_creature_catalog(&mut reference,&serde_json::json!({"overrides":[
            {"pokeId":1999,"baseHp":-1,"attacks":[{"type":"WATER","power":1,"cooldownMs":0}]}
        ]}));
        assert_eq!(reference.species[&1999].base[0],50.0);
        assert_eq!(reference.species[&1999].moves[0].power,77.0);
        apply_upstream_movesets(&mut reference);
        assert!(reference.species[&25].moves.iter().all(|m|m.power!=999.0));
        assert_eq!(reference.species[&1999].moves[0].power,77.0);
        finalize_capture_stages(&mut reference);
        assert_eq!(capture_inputs(&reference,10506),(Some(100),None));
    }
    #[test]
    fn catalog_merge_adds_regional_forms_and_preserves_identity(){
        let mut reference=Reference::default();
        merge_creature_catalog(&mut reference,&serde_json::json!({
            "creatures":[
                {"pokeId":4019,"name":"Alolan Rattata",
                 "type1":"DARK","type2":"NORMAL",
                 "baseHp":30,"baseAtk":56,"baseDef":35,"baseSpAtk":25,
                 "baseSpDef":35,"baseSpeed":72,"evolvesToId":4020},
                {"pokeId":4020,"name":"Alolan Raticate",
                 "type1":"DARK","type2":"NORMAL",
                 "baseHp":75,"baseAtk":71,"baseDef":70,"baseSpAtk":40,
                 "baseSpDef":80,"baseSpeed":77},
                {"pokeId":1,"name":"Bulbasaur","evolvesToId":2},
                {"pokeId":2,"name":"Ivysaur","evolvesToId":3},
                {"pokeId":3,"name":"Venusaur"},
                {"pokeId":2001,"name":"Outland","evolvesToId":2}
            ]}));
        finalize_capture_stages(&mut reference);
        assert_eq!(reference.capture_stages[&4019],40);
        assert_eq!(reference.capture_stages[&4020],100);
        assert_eq!(reference.capture_stages[&1],20);
        assert_eq!(reference.capture_stages[&2],40);
        assert_eq!(reference.capture_stages[&3],100);
        assert_eq!(reference.capture_stages[&2001],100);
        assert_eq!(reference.species[&4019].types,vec!["DARK","NORMAL"]);
        assert_eq!(reference.species[&4019].base[0],30.0);
    }
    #[test]
    fn branched_evolutions_keep_eevee_at_the_middle_stage(){
        let mut reference=Reference::default();
        merge_creature_catalog(&mut reference,&serde_json::json!({
            "creatures":[
                {"pokeId":133,"name":"Eevee"},
                {"pokeId":134,"name":"Vaporeon"},
                {"pokeId":135,"name":"Jolteon"}
            ]}));
        finalize_capture_stages(&mut reference);
        assert_eq!(reference.capture_stages[&133],40);
        assert_eq!(reference.capture_stages[&134],100);
        assert_eq!(reference.capture_stages[&135],100);
    }
    #[test]
    fn special_capture_exclusions_include_regional_forms_and_modern_legendaries(){
        for id in [144,150,772,773,386,8386,5144,1001,13386,9006,9150]{
            assert!(special_capture_species(id),"special species {id}");
        }
        for id in [1,19,4019,2001,1479,1000]{
            assert!(!special_capture_species(id),"ordinary species {id}");
        }
        let mut reference=Reference::default();
        reference.capture_rarities.insert(5144,15000.0);
        reference.capture_stages.insert(5144,100);
        assert_eq!(capture_inputs(&reference,5144),(None,None));
        assert_eq!(capture_inputs(&reference,4019),(None,None));
        reference.capture_rarities.insert(4019,999.0);
        assert_eq!(capture_inputs(&reference,4019),(None,None));
        reference.capture_stages.insert(4019,40);
        assert_eq!(capture_inputs(&reference,4019),(Some(40),None));
    }
    #[test]
    fn mega_combat_metadata_uses_distinct_types_and_bases(){
        let mut reference=Reference::default();
        reference.species.insert(6,ReferenceSpecies{
            name:"Charizard".into(),
            types:vec!["FIRE".into(),"FLYING".into()],
            base:vec![78.0,84.0,78.0,109.0,85.0,100.0],
            moves:Vec::new(),
        });
        merge_upstream_megas(&mut reference);
        apply_upstream_movesets(&mut reference);
        let mega=reference.species.get(&9006).unwrap();
        assert_eq!(mega.types,vec!["FIRE","DRAGON"]);
        assert_eq!(mega.base[1],130.0);
        assert!(mega.moves.iter().any(|mv|mv.power==600.0&&mv.cooldown==60_000.0));
        assert!(!mega.moves.iter().any(|mv|mv.power==600.0&&mv.cooldown==30_000.0));
        assert!(!reference.capture_stages.contains_key(&9006));
    }
    #[test]
    fn upstream_v1398_1_mega_reference_uses_latest_types_stats_and_movesets() {
        // These compact rows supplement the live creature JSON for Megas.
        // Full spreadsheet moves replace the old invented signature attacks.
        let mut reference=Reference::default();
        let base=ReferenceSpecies{
            name:"Base".into(),types:vec!["NORMAL".into()],
            base:vec![100.0;6],moves:Vec::new(),
        };
        for id in [6,26,306,373,445,500,531,952,970,9718] {
            reference.species.insert(id,base.clone());
        }
        merge_upstream_megas(&mut reference);
        apply_upstream_movesets(&mut reference);
        for (id,types,stats) in [
            (3373,vec!["DRAGON","FLYING"],vec![95.0,145.0,130.0,120.0,90.0,120.0]),
            (3500,vec!["FIRE","FIGHTING"],vec![110.0,148.0,75.0,110.0,110.0,75.0]),
            (3531,vec!["NORMAL","FAIRY"],vec![103.0,60.0,126.0,80.0,126.0,50.0]),
            (3952,vec!["GRASS","FIRE"],vec![65.0,138.0,85.0,138.0,85.0,75.0]),
            (9026,vec!["ELECTRIC"],vec![60.0,135.0,95.0,90.0,95.0,110.0]),
            (9445,vec!["DRAGON"],vec![108.0,130.0,85.0,141.0,85.0,151.0]),
            (3970,vec!["ROCK","POISON"],vec![83.0,90.0,105.0,150.0,96.0,101.0]),
            (3718,vec!["DRAGON","GROUND"],vec![216.0,70.0,91.0,216.0,85.0,100.0]),
        ] {
            let mega=reference.species.get(&id)
                .unwrap_or_else(||panic!("Missing upstream Mega {id}"));
            assert_eq!(mega.types,types,"Mega {id} types");
            assert_eq!(mega.base,stats,"Mega {id} stats");
            assert!(mega.moves.len()>=12,"Mega {id} spreadsheet moves");
            assert!(mega.moves.iter().any(|mv|mv.power==600.0
                &&mv.cooldown==60_000.0),"Mega {id} has a 60s ultimate");
            assert!(!mega.moves.iter().any(|mv|mv.power==600.0
                &&mv.cooldown==30_000.0),"Mega {id} must not have a retired signature");
            assert!(special_capture_species(id),"Mega {id} must not use ordinary capture odds");
        }
        let aggron=&reference.species[&3306];
        assert_eq!(aggron.types,vec!["STEEL"]);
        assert_eq!(aggron.base[2],230.0);
        assert_eq!(include_str!("../assets/visual/upstream-megas.tsv").lines()
            .filter(|line|line.starts_with(|c:char|c.is_ascii_digit())).count(),95);
        assert!(special_capture_species(9359),"Mega Absol Z must not use ordinary capture odds");
        assert_eq!(reference.species[&3970].moves.len(),12);
        assert!(reference.species[&6].moves.len()>=10,
            "Regular species must also use the current spreadsheet");
        assert_eq!(reference.species[&3718].base[0],216.0);
    }
    #[test]
    fn hoenn_economy_overrides_high_hunt_scaling_and_raw_catalog_prices() {
        let mut reference=Reference::default();
        for (id,stage) in [(252,20),(253,40),(254,100)] {
            reference.catalog_hunt_levels.insert(id,500);
            reference.catalog_sell_values.insert(id,1_000_000.0);
            reference.npc_sell_prices.insert(id,1_000_000.0);
            reference.capture_stages.insert(id,stage);
        }
        assert_eq!(mkt_sale_estimate(&reference,252,500,500),Some(5174.0));
        assert_eq!(mkt_sale_estimate(&reference,13253,500,500),Some(14385.0));
        assert_eq!(mkt_sale_estimate(&reference,254,500,500),Some(78498.0));
        assert_eq!(hoenn_stone_chance_pct(13252),Some(0.2));
        assert_eq!(hoenn_stone_chance_pct(254),Some(0.5));
        assert_eq!(hoenn_stone_chance_pct(289),None);
        assert_eq!(hoenn_stone_chance_pct(14009),None);
        assert_eq!(mkt_sale_estimate(&Reference::default(),252,500,500),None);
    }

    #[test]
    fn hoenn_catalog_aliases_share_canonical_capture_and_market_keys() {
        let mut reference=Reference::default();
        merge_creature_catalog(&mut reference,&serde_json::json!({"creatures":[
            {"pokeId":252,"name":"Treecko","sellValue":3696,"evolvesToId":13253},
            {"pokeId":13252,"name":"Treecko old","sellValue":100},
            {"pokeId":13253,"name":"Grovyle","sellValue":7992,"evolvesToId":254},
            {"pokeId":254,"name":"Sceptile"},
            {"pokeId":14009,"name":"Other form","sellValue":123}
        ]}));
        finalize_capture_stages(&mut reference);
        assert_eq!(reference.catalog_sell_values.get(&252),Some(&3696.0));
        assert!(!reference.catalog_sell_values.contains_key(&13252));
        assert_eq!(reference.capture_evolutions.get(&252),Some(&253));
        assert_eq!(reference.capture_evolutions.get(&253),Some(&254));
        assert_eq!(capture_inputs(&reference,13252),capture_inputs(&reference,252));
        assert_eq!(mkt_sale_estimate(&reference,13252,100,100),
            mkt_sale_estimate(&reference,252,100,100));
        assert_eq!(reference.catalog_sell_values.get(&14009),Some(&123.0));
    }

    #[test]
    fn upstream_v1398_1_forms_map_to_base_dex_and_exclude_special_captures() {
        let mut form_dex=BTreeMap::<u64,u64>::new();
        for line in include_str!("../assets/visual/upstream-form-base.tsv").lines() {
            let Some((id,dex))=line.split_once('\t') else{continue};
            if let (Ok(id),Ok(dex))=(id.parse::<u64>(),dex.parse::<u64>()){
                assert!(form_dex.insert(id,dex).is_none(),"Duplicate form {id}");
            }
        }
        assert_eq!(form_dex.len(),107);
        for (id,dex) in [
            (4053,53),(4076,76),(8413,413),(9413,413),(8483,483),(8484,484),
            (8492,492),(8555,555),(9555,555),(9646,646),
            (8487,487),(8648,648),(8800,800),(9800,800),(8898,898),(9898,898),
            (9017,1017),(8017,1017),(12017,1017),
        ] {
            assert_eq!(form_dex.get(&id),Some(&dex),"Form {id} must use its national dex");
        }
        let mut reference=Reference::default();
        for id in [8483,8484,8492,9646,8487,8648,8800,9800,8898,9898,9017,8017,12017] {
            assert!(special_capture_species(id),"Legendary/mythical form {id}");
            reference.capture_stages.insert(id,100);
            assert_eq!(capture_inputs(&reference,id),(None,None));
        }
        for id in [4053,4076,8413,9413,8555,9555] {
            assert!(!special_capture_species(id),"Ordinary form {id}");
            reference.capture_stages.insert(id,100);
            assert_eq!(capture_inputs(&reference,id),(Some(100),None));
        }
    }
    #[test]
    fn upstream_v1357_3_mkt_caps_base_and_captured_level(){
        let mut reference=Reference::default();
        for (id,level) in [(1,25),(2,25),(3,25),(212,100),
            (2006,150),(555,5000),(556,160300)]{
            reference.catalog_hunt_levels.insert(id,level);
        }
        for id in [1,2,3]{reference.catalog_sell_values.insert(id,500.0);}
        for id in [555,556]{reference.catalog_sell_values.insert(id,3000.0);}
        for (id,stage) in [(1,20),(2,40),(3,100),
            (212,100),(2006,100),(555,20),(556,100)]{
            reference.capture_stages.insert(id,stage);
        }
        // Kanto low-level catches retain the wild level.
        assert_eq!(mkt_sale_estimate(&reference,1,30,30),Some(800.0));
        // The old high-region catalog raw value is not the MKT price.
        assert_eq!(mkt_sale_estimate(&reference,555,5000,5000),Some(90_869.0));
        assert_eq!(mkt_sale_estimate(&reference,556,160300,160300),Some(194_721.0));
        assert_eq!(mkt_sale_estimate(&reference,212,120,120),Some(194_721.0));
        assert_eq!(mkt_sale_estimate(&reference,2006,150,150),Some(96_000.0));
        assert_eq!(mkt_sale_estimate(&reference,2,120,120),Some(900.0));
        assert_eq!(mkt_sale_estimate(&reference,3,120,120),Some(1500.0));
        reference.capture_stages.remove(&556);
        assert_eq!(mkt_sale_estimate(&reference,556,160300,160300),None);
        assert_eq!(mkt_sale_estimate(&Reference::default(),9,500,500),None);
    }
    #[test]
    fn upstream_v1357_3_mkt_uses_lowest_hunt_for_legacy_species(){
        let mut reference=Reference::default();
        reference.catalog_hunt_levels.insert(99,100);
        reference.catalog_sell_values.insert(99,3000.0);
        reference.capture_stages.insert(99,100);
        // The species' only hunt is high-level: its base is promoted.
        let price=mkt_sale_estimate(&reference,99,2000,2000).unwrap();
        let expected=((12_000.0_f64*(2000.0_f64/150.0).powf(0.6))
            .round().min(64_907.0)*3.0).floor();
        assert_eq!(price,expected);
        // Having any low-level hunt prevents that promotion.
        assert_eq!(mkt_sale_estimate(&reference,99,2000,100),Some(9000.0));
    }
    #[test]
    fn forecast_uses_simulation_instead_of_current_hunt_pace_without_double_counting_xp() {
        let mut view=HuntView::default();
        let hunt=HuntEntry{
            slug:"route-a".into(),level:100,
            species:vec![crate::native_hunts::HuntSpecies{id:2,weight:100.0}],
            ..Default::default()
        };
        view.hunt_slug=Some("route-a".into());
        view.hunts=std::sync::Arc::new(vec![hunt.clone()]);
        view.measurements.seconds=60.0;
        view.measurements.kills=10;
        view.measurements.kills_h=600.0;
        view.active_pokemon=Some(PokemonInfo {
            id:42,species_id:Some(1),name:"Attacker".into(),level:150,
            potency:Some(3),quality:Some(1.2),ivs:[Some(25);6],
            ..Default::default()
        });
        let base = |_id,name:&str| ReferenceSpecies {
            name:name.into(),types:vec!["NORMAL".into()],
            base:vec![100.0;6],
            moves:vec![ReferenceMove{
                move_type:"NORMAL".into(),special:false,
                power:60.0,cooldown:1200.0,min_level:1
            }]
        };
        let mut data=Reference::default();
        data.chart.insert("NORMAL".into(),
            [("NORMAL".into(),1.0)].into_iter().collect());
        data.species.insert(1,base(1,"Attacker"));
        data.species.insert(2,base(2,"Target"));
        let forecast=estimate(&view,&hunt,&data).unwrap();
        assert!(!forecast.calibrated);
        assert!(forecast.kills_h>0.0 && forecast.kills_h.is_finite());
        assert_eq!(forecast.trainer_xp_h,forecast.pokemon_xp_h);
        assert_eq!(forecast.pacing.source,ForecastPacingSource::GlobalFallback);
        assert_eq!(forecast.pacing.map_id,None);
        assert!((forecast.pacing.baseline_seconds_per_kill-3.406).abs()<1e-12);
        assert!((forecast.pacing.p10_seconds_per_kill-3.27*0.91).abs()<1e-12);
        assert!((forecast.pacing.p90_seconds_per_kill-3.55*1.09).abs()<1e-12);

        let exact_hunt=HuntEntry{slug:"caterpie".into(),..hunt.clone()};
        let exact=estimate(&view,&exact_hunt,&data).unwrap();
        assert_eq!(exact.pacing.source,ForecastPacingSource::ExactVendoredMap);
        assert_eq!(exact.pacing.map_id.as_deref(),Some("heracross"));
        assert!((exact.pacing.baseline_seconds_per_kill-3.422).abs()<1e-12);
        assert!((exact.pacing.p10_seconds_per_kill-3.422*0.91).abs()<1e-12);
        assert!((exact.pacing.p90_seconds_per_kill-3.422*1.09).abs()<1e-12);

        let learned_hunt=HuntEntry{slug:"future-hunt".into(),..hunt.clone()};
        view.learned_hunt_maps=std::sync::Arc::new(
            [("future-hunt".to_owned(),"gerado_normal_01".to_owned())]
                .into_iter().collect()
        );
        let learned=estimate(&view,&learned_hunt,&data).unwrap();
        assert_eq!(learned.pacing.source,ForecastPacingSource::LearnedMapId);
        assert_eq!(learned.pacing.map_id.as_deref(),Some("gerado_normal_01"));
        // Detection is not consent to apply the AoE simulation.
        view.active_pokemon.as_mut().unwrap().tm_aoe=true;
        let unchecked=estimate_with_aoe(&view,&exact_hunt,&data,false).unwrap();
        assert!(!unchecked.aoe);
        // Checked mode is explicitly modeled even if the server omits its flag.
        view.active_pokemon.as_mut().unwrap().tm_aoe=false;
        let checked=estimate_with_aoe(&view,&exact_hunt,&data,true).unwrap();
        assert!(checked.aoe);
        assert!(checked.kills_h>=unchecked.kills_h);
        assert_eq!(checked.pacing.source,ForecastPacingSource::ExactVendoredMap);
        assert_eq!(checked.pacing.map_id.as_deref(),Some("heracross"));
        assert!(checked.pacing.baseline_seconds_per_kill<=exact.pacing.baseline_seconds_per_kill);
        assert!(checked.pacing.p10_seconds_per_kill<=checked.pacing.baseline_seconds_per_kill);
        assert!(checked.pacing.p90_seconds_per_kill>=checked.pacing.baseline_seconds_per_kill);
        view.bonuses.trainer_event_pct=100.0;
        let forecast=estimate(&view,&hunt,&data).unwrap();
        assert!(forecast.trainer_xp_h>forecast.pokemon_xp_h);
    }
    #[test]
    fn catch_up_forecast_splits_xp_at_target_and_uses_server_bonus_once() {
        let mut view=HuntView::default();
        view.trainer_level=Some(2);
        view.trainer_xp=Some(99);
        view.bonuses.delayed_xp_target=Some(3);
        view.bonuses.delayed_xp_multiplier=500.0;
        let (tr,pk)=projected_xp(&view,1.0);
        assert!((tr-101.798).abs()<1e-9);
        assert!((pk-tr).abs()<1e-9);
        view.bonuses.shiny_sacrifice_active=true;
        view.bonuses.authoritative_trainer_xp_multiplier=Some(600.0);
        assert_eq!(bonus(&view,true),600.0);
        assert_eq!(bonus(&view,false),600.0);
    }
    #[test]
    fn vip_and_timed_guild_xp_boosts_stack_for_both_xp_streams(){
        let unboosted=HuntView::default();
        let mut boosted=unboosted.clone();
        boosted.bonuses.vip_active=true;
        boosted.bonuses.guild_boost_active=true;
        for trainer in [true,false] {
            let base=bonus(&unboosted,trainer);
            assert!((bonus(&boosted,trainer)/base-1.65).abs()<1e-10);
        }
        boosted.bonuses.vip_active=false;
        assert!((bonus(&boosted,true)-1.1).abs()<1e-10);
        boosted.bonuses.sacrifice_xp_active=true;
        for trainer in [true,false] {
            assert!((bonus(&boosted,trainer)-1.32).abs()<1e-10);
        }
        boosted.bonuses.sacrifice_xp_active=false;
        assert!((bonus(&boosted,true)-1.1).abs()<1e-10);
    }
    #[test]
    fn forecast_gold_comes_only_from_combat_and_xp_stays_separate(){
        let mut view=HuntView::default();
        view.hunt_slug=Some("hunt-a".into());
        view.bonuses.trainer_event_pct=100.0;
        let hunt=HuntEntry {
            slug:"hunt-a".into(),name:"A".into(),level:100,
            species:vec![HuntSpecies{id:2,weight:100.0}],
            ..Default::default()
        };
        view.hunts=std::sync::Arc::new(vec![hunt.clone()]);
        view.active_pokemon=Some(PokemonInfo {
            id:1,species_id:Some(1),name:"Lead".into(),level:150,
            quality:Some(1.2),potency:Some(3),ivs:[Some(25);6],
            ..Default::default()
        });
        let mut guide=Reference::default();
        guide.chart.insert("NORMAL".into(),
            [("NORMAL".into(),1.0)].into_iter().collect());
        for id in [1,2]{
            guide.species.insert(id,ReferenceSpecies {
                name:format!("Pokemon {id}"),types:vec!["NORMAL".into()],
                base:vec![100.0;6],
                moves:vec![ReferenceMove {
                    move_type:"NORMAL".into(),special:false,
                    power:60.0,cooldown:1200.0,min_level:1,
                }]
            });
        }
        let result=estimate(&view,&hunt,&guide).unwrap();
        assert!((result.gold_h-result.combat_gold_h).abs()<0.001);
        assert!(result.trainer_xp_per_kill>result.pokemon_xp_per_kill);
    }
    #[test]
    fn upstream_v1542_movesets_cover_new_stages_and_megas() {
        let sheet=UPSTREAM_MOVESETS;
        let rows=sheet.lines().filter(|row|!row.starts_with('#')&&!row.is_empty())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(),13_264,"upstream v1.542.6 moves changed");
        let ids=rows.iter().filter_map(|row|row.split('\t').next())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(ids.len(),1_224,"upstream v1.542.6 species changed");
        let mut reference=Reference::default();
        for id in [1,19,765,775,4076,8800,9006,9359,9800] {
            reference.species.insert(id,ReferenceSpecies {
                name:format!("Species {id}"),types:vec!["NORMAL".into()],
                base:vec![100.0;6],moves:Vec::new(),
            });
        }
        apply_upstream_movesets(&mut reference);
        for (id,expected) in [(1,7),(19,9),(775,12),(9006,13)] {
            let moves=&reference.species[&id].moves;
            assert_eq!(moves.len(),expected,"wrong spreadsheet for {id}");
            assert!(moves.iter().all(|move_|move_.min_level==1));
        }
        for id in [765,4076,8800,9359,9800] {
            assert!(!reference.species[&id].moves.is_empty(),"missing moveset for {id}");
        }
        assert_eq!(reference.species[&1].moves[0].cooldown,13_500.0);
        assert!(reference.species[&9006].moves.iter().any(|move_|
            move_.power==600.0 && move_.cooldown==60_000.0));
    }
    #[test]
    fn v1542_reworked_moves_and_outland_inheritance() {
        let mut reference=Reference::default();
        for (id,name,types,base) in [
            (123,"Scyther",vec!["BUG","FLYING"],100.0),
            (2006,"Furious Scyther",vec!["BUG","STEEL"],1.0),
            (214,"Heracross",vec!["BUG","FIGHTING"],200.0),
            (2005,"War Heracross",vec!["BUG","FIGHTING"],2.0),
            (454,"Toxicroak",vec!["POISON","FIGHTING"],300.0),
            (2054,"Toxic Toxicroak",vec!["POISON","FIGHTING"],3.0),
            (732,"Trumbeak",vec!["NORMAL","FLYING"],4.0),
        ] {
            reference.species.insert(id,ReferenceSpecies{
                name:name.into(),types:types.into_iter().map(str::to_owned).collect(),
                base:vec![base;6],moves:Vec::new(),
            });
        }
        apply_upstream_movesets(&mut reference);
        let base=&reference.species[&123];
        let variant=&reference.species[&2006];
        assert!(!base.moves.is_empty());
        assert_eq!(variant.base,base.base);
        assert_eq!(variant.types,vec!["BUG","STEEL"]);
        assert_eq!(variant.moves.len(),base.moves.len());
        for (x,y) in variant.moves.iter().zip(&base.moves) {
            assert_eq!((&x.move_type,x.special,x.power,x.cooldown),(&y.move_type,y.special,y.power,y.cooldown));
        }
        assert_eq!(reference.species[&2054].base,vec![300.0;6]);
        assert_eq!(reference.species[&2054].moves.len(),reference.species[&454].moves.len());
        assert_eq!(reference.species[&214].moves.len(),12);
        assert_eq!(reference.species[&732].moves.len(),9);
        assert!(reference.species[&732].moves.iter().all(|m|m.min_level==1));
    }

    #[test]
    fn authoritative_bonus_xp_overrides_reconstructed_sources(){
        let mut view=HuntView::default();
        view.bonuses.vip_active=true;
        view.bonuses.guild_pct=25.0;
        view.bonuses.authoritative_trainer_xp_multiplier=Some(1.7);
        view.bonuses.authoritative_pokemon_xp_multiplier=Some(1.2);
        assert!((bonus(&view,true)-1.7).abs()<1e-10);
        assert!((bonus(&view,false)-1.2).abs()<1e-10);
    }
    #[test]
    fn gym_podium_uses_best_matching_type_without_stacking(){
        let mut view=HuntView::default();
        view.gym_podium=std::sync::Arc::new([
            ("FIRE".to_owned(),2u8),("FLYING".to_owned(),3u8)
        ].into_iter().collect());
        let mon=PokemonInfo{types:vec!["FIRE".into(),"FLYING".into()],..Default::default()};
        let meta=ReferenceSpecies{
            name:"Lead".into(),types:vec!["FIRE".into(),"FLYING".into()],
            base:vec![100.0;6],moves:Vec::new()
        };
        assert!((gym_damage_multiplier(&view,&mon,&meta)-1.10).abs()<1e-10);
    }
    #[test]
    fn xp_calculation_keeps_separate_channels(){
        let mut view=HuntView::default();
        view.bonuses.trainer_event_pct=100.0;
        view.bonuses.pokemon_event_pct=0.0;
        assert_eq!(bonus(&view,true),2.0);
        assert_eq!(bonus(&view,false),1.0);
    }
    #[test]
    fn pokemon_grade_matches_upstream_nota_formula_and_lineage(){
        let mut reference=Reference::default();
        merge_creature_catalog(&mut reference,&serde_json::json!({
            "creatures":[
                {"pokeId":246,"name":"Larvitar","type1":"ROCK","type2":"GROUND","evolvesToId":247,
                 "baseHp":50,"baseAtk":64,"baseDef":50,"baseSpAtk":45,"baseSpDef":50,"baseSpeed":41},
                {"pokeId":247,"name":"Pupitar","type1":"ROCK","type2":"GROUND","evolvesToId":248,
                 "baseHp":70,"baseAtk":84,"baseDef":70,"baseSpAtk":65,"baseSpDef":70,"baseSpeed":51},
                {"pokeId":248,"name":"Tyranitar","type1":"ROCK","type2":"DARK",
                 "baseHp":100,"baseAtk":134,"baseDef":110,"baseSpAtk":95,"baseSpDef":100,"baseSpeed":61},
                {"pokeId":25,"name":"Pikachu","type1":"ELECTRIC",
                 "baseHp":35,"baseAtk":55,"baseDef":40,"baseSpAtk":50,"baseSpDef":50,"baseSpeed":90}
            ]
        }));
        finalize_nota_lineages(&mut reference);

        let tyranitar_normal=PokemonInfo{
            species_id:Some(248),
            ivs:[Some(28),Some(31),Some(24),Some(19),Some(25),Some(30)],
            quality:Some(1.45),potency:Some(4),shiny:false,
            ..Default::default()
        };
        assert_eq!(pokemon_grade(&tyranitar_normal,Some(&reference)),Some(PokemonGrade::Score(3.985)));

        let tyranitar_shiny_refino=PokemonInfo{
            species_id:Some(248),
            ivs:[Some(28),Some(31),Some(24),Some(19),Some(25),Some(30)],
            quality:Some(1.45),potency:Some(4),shiny:true,
            refino:[10,20,5,0,5],
            ..Default::default()
        };
        assert_eq!(pokemon_grade(&tyranitar_shiny_refino,Some(&reference)),Some(PokemonGrade::Score(8.026)));

        let pikachu_min=PokemonInfo{
            species_id:Some(25),ivs:[Some(1);6],quality:Some(0.8),potency:Some(1),shiny:false,
            ..Default::default()
        };
        assert_eq!(pokemon_grade(&pikachu_min,Some(&reference)),Some(PokemonGrade::Score(0.0)));

        let pikachu_max=PokemonInfo{
            species_id:Some(25),ivs:[Some(32);6],quality:Some(1.8),potency:Some(5),shiny:true,
            ..Default::default()
        };
        assert_eq!(pokemon_grade(&pikachu_max,Some(&reference)),Some(PokemonGrade::Score(10.0)));

        let pikachu_iv_total=PokemonInfo{
            species_id:Some(25),iv_total:Some(140),quality:Some(1.25),potency:Some(3),shiny:false,
            ..Default::default()
        };
        assert_eq!(pokemon_grade(&pikachu_iv_total,Some(&reference)),Some(PokemonGrade::Score(2.362)));

        let mewtwo=PokemonInfo{species_id:Some(150),ivs:[Some(31);6],..Default::default()};
        assert_eq!(pokemon_grade(&mewtwo,Some(&reference)),Some(PokemonGrade::Glitch));

        let mega_tyranitar=PokemonInfo{species_id:Some(3248),grade:Some(9.123),..Default::default()};
        assert!(!is_legendary_or_mythical(3248));
        assert_eq!(pokemon_grade(&mega_tyranitar,None),Some(PokemonGrade::Score(9.123)));
    }
    #[test]
    fn bestiary_tiers_stack_across_species_and_dual_types_matching_upstream(){
        assert_eq!(bestiary_species_bp(24_999),0);
        assert_eq!(bestiary_species_bp(25_000),5);
        assert_eq!(bestiary_species_bp(149_999),5);
        assert_eq!(bestiary_species_bp(150_000),15);
        assert_eq!(bestiary_species_bp(499_999),15);
        assert_eq!(bestiary_species_bp(500_000),50);

        let mut reference=Reference::default();
        reference.chart=built_in_type_chart();
        merge_creature_catalog(&mut reference,&serde_json::json!({
            "creatures":[
                {"pokeId":4,"name":"Charmander","type1":"FIRE",
                 "baseHp":39,"baseAtk":52,"baseDef":43,"baseSpAtk":60,"baseSpDef":50,"baseSpeed":65},
                {"pokeId":5,"name":"Charmeleon","type1":"FIRE",
                 "baseHp":58,"baseAtk":64,"baseDef":58,"baseSpAtk":80,"baseSpDef":65,"baseSpeed":80},
                {"pokeId":6,"name":"Charizard","type1":"FIRE","type2":"FLYING",
                 "baseHp":78,"baseAtk":84,"baseDef":78,"baseSpAtk":109,"baseSpDef":85,"baseSpeed":100},
                {"pokeId":2006,"name":"Outland Charizard","type1":"FIRE","type2":"FLYING",
                 "baseHp":78,"baseAtk":84,"baseDef":78,"baseSpAtk":109,"baseSpDef":85,"baseSpeed":100}
            ]
        }));
        let mut view=HuntView::default();
        view.hunts=std::sync::Arc::new(vec![
            HuntEntry{
                slug:"fire-hunt".into(),name:"Fire".into(),area:"kanto".into(),region:"kanto".into(),
                level:50,total_spawns:10,looktype:None,
                species:vec![
                    HuntSpecies{id:4,weight:4.0},
                    HuntSpecies{id:5,weight:3.0},
                    HuntSpecies{id:6,weight:3.0},
                ],
            },
            HuntEntry{
                slug:"outland-fire".into(),name:"Outland Fire".into(),area:"outland".into(),region:"outland".into(),
                level:200,total_spawns:10,looktype:None,
                species:vec![HuntSpecies{id:2006,weight:10.0}],
            },
        ]);
        // Exact Pokepedia example: 150k Charmander (+15), 500k Charmeleon (+50), 25k Charizard (+5 FIRE, +5 FLYING).
        // Outland species (2006) must be excluded from contributing bp.
        view.pokedex_kills=std::sync::Arc::new(BTreeMap::from([
            (4, 150_000),
            (5, 500_000),
            (6, 25_000),
            (2006, 500_000),
        ]));
        let bp=bestiary_bp_by_type(&view,&reference);
        assert_eq!(bp.get("FIRE"),Some(&70));
        assert_eq!(bp.get("FLYING"),Some(&5));
        assert!((bestiary_damage_multiplier(&bp,&["FIRE".into()])-1.0070).abs()<1e-12);
        assert!((bestiary_damage_multiplier(&bp,&["FIRE".into(),"FLYING".into()])-1.0075).abs()<1e-12);
    }
    #[test]
    fn bestiary_and_prey_damage_defense_and_spawn_affect_combat_forecast(){
        let mut reference=Reference::default();
        reference.chart=built_in_type_chart();
        merge_creature_catalog(&mut reference,&serde_json::json!({
            "creatures":[
                {"pokeId":25,"name":"Pikachu","type1":"ELECTRIC",
                 "baseHp":35,"baseAtk":55,"baseDef":40,"baseSpAtk":50,"baseSpDef":50,"baseSpeed":90,
                 "attacks":[{"type":"ELECTRIC","power":40.0,"cooldownMs":2000,"category":"SPECIAL","learnLevel":1}]},
                {"pokeId":19,"name":"Rattata","type1":"NORMAL",
                 "baseHp":120,"baseAtk":80,"baseDef":90,"baseSpAtk":60,"baseSpDef":90,"baseSpeed":72,
                 "attacks":[{"type":"NORMAL","power":60.0,"cooldownMs":2000,"category":"PHYSICAL","learnLevel":1}]}
            ]
        }));
        let hunt=HuntEntry{
            slug:"rattata".into(),name:"Rattata".into(),area:"kanto".into(),region:"kanto".into(),
            level:100,total_spawns:10,looktype:None,
            species:vec![HuntSpecies{id:19,weight:10.0}],
        };
        let mon=PokemonInfo{
            species_id:Some(25),level:100,quality:Some(1.0),potency:Some(1),
            ivs:[Some(16);6],types:vec!["ELECTRIC".into()],
            ..Default::default()
        };
        let mut base_view=HuntView::default();
        base_view.active_pokemon=Some(mon.clone());
        base_view.hunts=std::sync::Arc::new(vec![hunt.clone()]);
        // 2026-11-22T12:00:00Z -> seasonal day key "2026-11-22"
        base_view.server_now=Some(1_795_348_800_000);
        let base=estimate_with_aoe(&base_view,&hunt,&reference,false).unwrap();

        // Prey Damage +50% (5*) speeds up kills/h when fights take multiple hits.
        let mut dmg_view=base_view.clone();
        dmg_view.automation=Some(serde_json::json!({
            "prey":{"dia":"2026-11-22","cartelas":[{"lista":[19],"pk":19,"bonus":"dano","est":5,"n":[0,0,0]},null]}
        }));
        let with_dmg=estimate_with_aoe(&dmg_view,&hunt,&reference,false).unwrap();
        assert!(with_dmg.kills_h>base.kills_h);

        // Prey Defense -50% (5*) halves worst incoming hit fraction.
        let mut def_view=base_view.clone();
        def_view.automation=Some(serde_json::json!({
            "prey":{"dia":"2026-11-22","cartelas":[{"lista":[19],"pk":19,"bonus":"defesa","est":5,"n":[0,0,0]},null]}
        }));
        let with_def=estimate_with_aoe(&def_view,&hunt,&reference,false).unwrap();
        assert!((with_def.worst_hit_fraction-base.worst_hit_fraction*0.5).abs()<1e-9);

        // Prey Spawn +5 (5*) amortizes walking dead time across 15 spawns instead of 10
        // when kills are fast enough that walking dead time is non-zero.
        let mut fast_base_view=base_view.clone();
        fast_base_view.active_pokemon.as_mut().unwrap().level=300;
        let fast_base=estimate_with_aoe(&fast_base_view,&hunt,&reference,false).unwrap();
        let mut spawn_view=fast_base_view.clone();
        spawn_view.automation=Some(serde_json::json!({
            "prey":{"dia":"2026-11-22","cartelas":[{"lista":[19],"pk":19,"bonus":"spawn","est":5,"n":[0,0,0]},null]}
        }));
        let with_spawn=estimate_with_aoe(&spawn_view,&hunt,&reference,false).unwrap();
        assert!(with_spawn.dead_time_seconds_per_kill<fast_base.dead_time_seconds_per_kill);
        assert!(with_spawn.kills_h>fast_base.kills_h);
    }

}
