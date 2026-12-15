//! Shared PokéIdle species identity. Species IDs, instance IDs, looktypes
//! and national Pokédex IDs are different namespaces. Only documented
//! retired species aliases may be normalized.
use std::{collections::{BTreeMap,BTreeSet},sync::OnceLock};

pub(crate) const OUTLAND_MIN:u64=2001;
pub(crate) const OUTLAND_MAX:u64=2059; // exclusive
/// Upstream shared/hoenn-numero-antigo.mjs and shared/outland.mjs.
/// Do not remap unrelated custom IDs (including 14xxx mirrors), Pokémon
/// instance IDs, looktypes or National Dex numbers.
pub(crate) const fn canonical_species_id(id:u64)->u64 {
    if id>=13_000 && id<14_000 {id-13_000}
    else if id>=10_501 && id<10_548 {id-8_500}
    else {id}
}
pub(crate) const fn is_outland_species(id:u64)->bool {
    let id=canonical_species_id(id);
    id>=OUTLAND_MIN && id<OUTLAND_MAX
}

/// Resolve an Outland variant's inherited base, without replacing its ID.
pub(crate) fn outland_base_species(id:u64,name:&str)->Option<u64> {
    if !is_outland_species(id){return None}
    const PREFIXES:&[&str]=&["Brave ","Tribal ","Ancient ","War ","Furious ","Charged ","Magnetic ","Evil ","Freezing ","Psy ","Heavy ","Milch-","Roll ","Hard ","Brute ","Enraged ","Dark ","Trickmaster ","Banshee ","Taekwondo ","Enigmatic ","Magma ","Toxic "];
    static NAMES:OnceLock<BTreeMap<&'static str,u64>>=OnceLock::new();
    let names=NAMES.get_or_init(||include_str!("../assets/visual/upstream-outland-base.tsv")
        .lines().filter_map(|line|{
            let (name,id)=line.split_once('\t')?;
            Some((name,id.parse().ok()?))
        }).collect());
    let name=name.trim();
    let base=PREFIXES.iter().find_map(|p|name.strip_prefix(*p)).unwrap_or(name);
    names.get(base.to_ascii_lowercase().as_str()).copied()
}

// PokéIdle has its own species identifiers (including alternate forms), and
// they are not restricted to the National Pokédex range. This compact table
// is copied from the game's upstream sprite patch catalog.
#[derive(Default)]
struct GameSpeciesArt {
    looktypes: BTreeMap<u64, u64>,
    names: Vec<(String, u64)>,
}

fn species_art_catalog() -> &'static GameSpeciesArt {
    static CATALOG: OnceLock<GameSpeciesArt> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut catalog = GameSpeciesArt::default();
        let mut outland_bases=Vec::new();
        for line in include_str!("../assets/visual/pokedex-names.tsv").lines() {
            if line.starts_with('#') { continue; }
            let mut fields = line.splitn(3, '\t');
            let (Some(id), Some(looktype), Some(name)) =
                (fields.next(), fields.next(), fields.next()) else { continue };
            let (Ok(id), Ok(looktype)) = (id.parse::<u64>(), looktype.parse::<u64>())
                else { continue };
            if id == 0 || looktype == 0 { continue; }
            let normalized = normalized_species_name(name);
            if normalized.is_empty() { continue; }
            let canonical=canonical_species_id(id);
            if canonical==0 {continue}
            if canonical==id {catalog.looktypes.insert(canonical,looktype);}
            else {catalog.looktypes.entry(canonical).or_insert(looktype);}
            catalog.names.push((format!(" {normalized} "), canonical));
            if let Some(base)=outland_base_species(canonical,name) {
                outland_bases.push((canonical,base));
            }
        }
        // The game inherits Outland looktypes from the base species after
        // the sprite patch catalog is loaded. Do the same for bundled art.
        for (variant,base) in outland_bases {
            if let Some(looktype)=catalog.looktypes.get(&base).copied().filter(|n|*n>1) {
                catalog.looktypes.insert(variant,looktype);
            }
        }
        catalog
    })
}

pub(crate) fn game_species_looktype(id: u64) -> Option<u64> {
    let catalog = species_art_catalog();
    catalog.looktypes.get(&canonical_species_id(id)).copied()
}

/// Normal and alternate PokéIdle species IDs can share the same sprite
/// looktype. Only *after* this explicit mapping do we use a Pokédex CDN.
pub(crate) fn game_species_dex_sprite(id: u64) -> Option<u64> {
    let looktype = game_species_looktype(id)?;
    (60001..=61025).contains(&looktype).then(||looktype - 60000)
}

fn normalized_species_name(name: &str) -> String {
    name.chars().map(|ch| {
        if ch.is_ascii_alphanumeric() { ch.to_ascii_lowercase() } else { ' ' }
    }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

// Name lookup is only a fallback if the game's confirmed hunt catalog did
// not include its species ID. Resolve full form names before base names.
pub(crate) fn species_id_from_hunt_name(name: &str) -> Option<u64> {
    let normalized = format!(" {} ", normalized_species_name(name));
    species_art_catalog().names.iter()
        .filter(|(needle, _)| normalized.contains(needle))
        .max_by_key(|(needle, _)| needle.len())
        .map(|(_, id)| canonical_species_id(*id))
}

/// Resolve a named boss to the same bundled game species-art catalog
/// already used for Hunt Atlas. No network or UI reference load required.
pub(crate) fn game_species_id_by_name(name: &str) -> Option<u64> {
    species_id_from_hunt_name(name)
}

pub(crate) fn special_species_tables()->&'static (BTreeSet<u64>,BTreeMap<u64,u64>,BTreeMap<u64,u64>){
    static IDS:OnceLock<(BTreeSet<u64>,BTreeMap<u64,u64>,BTreeMap<u64,u64>)>=OnceLock::new();
    IDS.get_or_init(||{
        let special=include_str!("../assets/visual/upstream-special-dex.tsv")
            .lines().filter_map(|line|line.parse::<u64>().ok())
            .collect::<BTreeSet<_>>();
        let forms=include_str!("../assets/visual/upstream-form-base.tsv")
            .lines().filter_map(|line|{
                let (id,dex)=line.split_once('\t')?;
                Some((id.parse::<u64>().ok()?,dex.parse::<u64>().ok()?))
            }).collect::<BTreeMap<_,_>>();
        let megas=include_str!("../assets/visual/upstream-megas.tsv")
            .lines().filter_map(|line|{
                let mut cols=line.split('\t');
                let id=cols.next()?.parse::<u64>().ok()?;
                let base=cols.next()?.parse::<u64>().ok()?;
                Some((id,base))
            }).collect::<BTreeMap<_,_>>();
        (special,forms,megas)
    })
}
/// Lendários, míticos e Megas seguem contratos próprios: não devem
/// receber chances de captura normais, mesmo que apareçam em um catálogo
/// antigo de hunts ou em uma previsão de spawn.
pub(crate) fn special_capture_species(id:u64)->bool{
    let id=canonical_species_id(id);
    let (special,forms,megas)=special_species_tables();
    if megas.contains_key(&id){return true}
    let dex=forms.get(&id).copied().unwrap_or(id);
    special.contains(&dex)
}
/// Upstream `ehLendarioOuMitico` (shared/mistico.mjs): Megas of ordinary
/// species still have normal `nota`, while Legendaries/Mythicals (including
/// their forms and Megas) display `GLITCH`.
pub(crate) fn is_legendary_or_mythical(id:u64)->bool{
    if id==0{return false}
    let (special,forms,megas)=special_species_tables();
    let id=canonical_species_id(id);
    let dex=if let Some(&base)=megas.get(&id){
        base
    }else{
        forms.get(&id).copied().unwrap_or(id)
    };
    special.contains(&dex)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alias_bounds_and_art_namespaces() {
        for (raw,expected) in [(10_500,10_500),(10_501,2001),(10_547,2047),
            (10_548,10_548),(13_000,0),(13_252,252),(13_999,999),
            (14_000,14_000),(14_009,14_009),(60_025,60_025),(2006,2006)] {
            assert_eq!(canonical_species_id(raw),expected);
            assert_eq!(canonical_species_id(expected),expected);
        }
        assert!(is_outland_species(10_501));
        assert!(!is_outland_species(10_548));
        assert!(is_outland_species(2058));
        assert!(!is_outland_species(2059));
        assert_eq!(game_species_looktype(10_506),game_species_looktype(2006));
        assert_eq!(game_species_looktype(2048),game_species_looktype(248));
        assert_eq!(game_species_dex_sprite(2048),Some(248));
        assert_eq!(outland_base_species(10_506,"Furious Scyther"),Some(123));
        assert_eq!(outland_base_species(123,"Scyther"),None);
        assert!(species_art_catalog().looktypes.len()>=944);
        // Custom looktypes are not National Dex IDs and cannot underflow.
        assert_eq!(game_species_dex_sprite(0),None);
    }
}
