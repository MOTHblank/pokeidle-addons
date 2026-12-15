//! Weekly Gigantamax Raid: authoritative info, explicit registration and team selection.
//! Rewards are temporary XP/farm bonuses, not direct gem drops.
use crate::native_hunts::HuntView;
use serde_json::{json,Value};
use std::{collections::BTreeSet,time::{Duration,Instant}};
const DAY:u64=86_400_000;
const HOUR:u64=3_600_000;
const FIRST_MONDAY:u64=20752;
pub const TOKEN_ID:u64=70000;
pub const MAX_TEAM:usize=5;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Phase { Before, Registration, Preparation, Portal, Battle, Result, End }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Schedule {
    pub opens:u64, pub closes:u64, pub battle:u64, pub broadcast:u64, pub ends:u64,
}
impl Schedule {
    pub fn from_id(id:&str)->Option<Self> {
        let date=id.strip_prefix("gx-")?;
        if date.len()!=10 || !date.is_ascii() || &date[4..5]!="-" || &date[7..8]!="-" {return None;}
        let year:u64=date[..4].parse().ok()?;
        let month:u64=date[5..7].parse().ok()?;
        let day:u64=date[8..].parse().ok()?;
        if !(2026..=2099).contains(&year) || !(1..=12).contains(&month) || day==0 {return None;}
        let leap=|y:u64| y%4==0 && (y%100!=0 || y%400==0);
        let lengths=[31,if leap(year){29}else{28},31,30,31,30,31,31,30,31,30,31];
        if day>lengths[month as usize-1] {return None;}
        let days=(1970..year).map(|y|if leap(y){366}else{365}).sum::<u64>()
            +lengths[..month as usize-1].iter().sum::<u64>()+day-1;
        if days<FIRST_MONDAY || (days-FIRST_MONDAY)%7!=0 {return None;}
        let monday=days*DAY;
        Some(Self {
            opens:monday-6*DAY+15*HOUR, closes:monday+19*HOUR,
            battle:monday+23*HOUR, broadcast:monday+23*HOUR+60_000,
            ends:monday+DAY+15*HOUR,
        })
    }
    pub fn phase(&self,now:u64,battle_end:Option<u64>,result_known:bool)->Phase {
        if now<self.opens {Phase::Before}
        else if now<self.closes {Phase::Registration}
        else if now<self.battle {Phase::Preparation}
        else if now<self.broadcast {Phase::Portal}
        else if now>=self.ends {Phase::End}
        else if battle_end.map_or(result_known, |end|now>=end) {Phase::Result}
        else {Phase::Battle}
    }
}

pub fn bonus(remaining:f64)->(u8,u8) {
    if !remaining.is_finite() {return (0,0);}
    let r=remaining.clamp(0.0,1.0);
    let total=if r<=0.0 {25} else {(25.0*(1.0-r.powf(1.3))).round().clamp(0.0,24.0) as u8};
    split_bonus(total)
}
pub fn split_bonus(total:u8)->(u8,u8) {
    let total=total.min(25);
    let farm=(f64::from(total)*5.0/25.0).round() as u8;
    (total-farm,farm)
}
pub fn valid_team(ids:&[u64])->bool {
    ids.len()<=MAX_TEAM && ids.iter().all(|&id|id>0) && ids.iter().collect::<BTreeSet<_>>().len()==ids.len()
}
#[derive(Clone,Debug,Default)]
pub struct RaidResult {
    pub defeated:bool,pub bonus_pct:u8,pub bonus_until:Option<u64>,pub damage:Option<u64>,pub rank:Option<u64>,
    pub leaders:Vec<(String,u64)>,
}
#[derive(Clone,Debug)]
enum Pending { Registration(Instant), Team(Vec<u64>,Instant) }
#[derive(Clone,Debug,Default)]
pub struct RaidView {
    pub edition:Option<String>,pub schedule:Option<Schedule>,pub name:Option<String>,
    pub number:Option<u64>,pub types:Vec<String>,pub hp:Option<u64>,pub participants:Option<u64>,
    pub registered:Option<bool>,pub team:Vec<u64>,pub result:Option<RaidResult>,
    pub warning:Option<String>,
    battle_end:Option<u64>,clock:Option<(u64,Instant)>,pending:Option<Pending>,
    requested:Option<Instant>,received:Option<Instant>,
}
impl RaidView {
    pub fn busy(&self)->bool {self.pending.is_some()}
    pub fn now_ms(&self,fallback:u64)->u64 {
        self.clock.map(|(ms,at)|ms.saturating_add(at.elapsed().as_millis() as u64)).unwrap_or(fallback)
    }
    pub fn phase(&self,now:u64)->Option<Phase>{
        self.schedule.as_ref().map(|s|s.phase(now,self.battle_end,self.result.is_some()))
    }
    pub fn next_info(&mut self,now:Instant,allow:bool)->Option<Value>{
        if !allow {return None;}
        let interval=if self.busy(){5}else{60};
        if self.received.is_some_and(|at|now.saturating_duration_since(at)<Duration::from_secs(interval))
            ||self.requested.is_some_and(|at|now.saturating_duration_since(at)<Duration::from_secs(5)){return None;}
        self.requested=Some(now);
        Some(json!({"t":"raid.info"}))
    }
    pub fn fresh(&self)->bool{self.received.is_some_and(|at|at.elapsed()<Duration::from_secs(90))}
    pub fn can_register(&self,edition:&str,hunt:&HuntView,now:u64)->bool{
        self.edition.as_deref()==Some(edition)&&self.fresh()&&!self.busy()
            &&self.registered==Some(false)&&self.phase(now)==Some(Phase::Registration)
            &&hunt.items.get(&TOKEN_ID).copied().unwrap_or(0)>=1
    }
    pub fn register(&mut self,edition:&str,hunt:&HuntView,now:u64)->Result<Value,String>{
        if !self.can_register(edition,hunt,now){return Err("Raid registration is closed, stale, pending or unaffordable".into());}
        self.pending=Some(Pending::Registration(Instant::now()));self.warning=None;
        Ok(json!({"t":"raid.inscrever"}))
    }
    pub fn can_edit_team(&self,edition:&str,now:u64)->bool{
        self.edition.as_deref()==Some(edition)&&self.fresh()&&!self.busy()
            &&self.registered==Some(true)&&matches!(self.phase(now),Some(Phase::Registration|Phase::Preparation))
    }
    pub fn set_team(&mut self,edition:&str,ids:Vec<u64>,hunt:&HuntView,now:u64)->Result<Value,String>{
        if !self.can_edit_team(edition,now)||!valid_team(&ids)||!hunt.roster_ready
            ||!ids.iter().all(|id|hunt.pokemon_roster.iter().any(|p|p.id==*id)){
            return Err("Raid team is stale, invalid or no longer editable".into());
        }
        self.pending=Some(Pending::Team(ids.clone(),Instant::now()));self.warning=None;
        Ok(json!({"t":"raid.equipe","pokemonIds":ids}))
    }
    pub fn ingest(&mut self,frame:&Value){
        if frame.get("t").and_then(Value::as_str)!=Some("raid"){return;}
        if let Some(error)=frame.get("recusa").and_then(Value::as_str){
            self.pending=None;self.warning=Some(error.into());self.received=None;return;
        }
        let Some(id)=frame.get("edicao").and_then(|v|v.get("id")).and_then(Value::as_str) else{return;};
        let Some(schedule)=Schedule::from_id(id) else{return;};
        if self.edition.as_deref()!=Some(id){self.pending=None;self.warning=None;}
        self.edition=Some(id.into());self.schedule=Some(schedule);
        self.number=frame.get("edicao").and_then(|v|v.get("numero")).and_then(Value::as_u64);
        if let Some(ms)=frame.get("agora").and_then(Value::as_u64){self.clock=Some((ms,Instant::now()));}
        let g=frame.get("gigantamax");
        self.name=g.and_then(|v|v.get("nome")).and_then(Value::as_str).map(str::to_owned);
        self.hp=g.and_then(|v|v.get("hpMax")).and_then(Value::as_u64);
        self.types=g.and_then(|v|v.get("tipos")).and_then(Value::as_array).into_iter().flatten()
            .filter_map(Value::as_str).map(str::to_ascii_uppercase).collect();
        self.participants=frame.get("inscritos").and_then(Value::as_u64);
        let eu=frame.get("eu");
        self.registered=eu.and_then(|v|v.get("inscrito")).and_then(Value::as_bool);
        self.team=eu.and_then(|v|v.get("equipeIds")).and_then(Value::as_array).into_iter().flatten()
            .filter_map(Value::as_u64).collect();
        let battle=frame.get("batalha");
        self.battle_end=battle.and_then(|v|Some(v.get("transmissaoEm")?.as_u64()?.saturating_add(v.get("duracaoMs")?.as_u64()?)));
        self.result=frame.get("resultado").filter(|v|v.is_object()).map(|v|RaidResult{
            defeated:v.get("caiu").and_then(Value::as_bool).unwrap_or(false),
            bonus_pct:v.get("bonusPct").and_then(Value::as_u64).unwrap_or(0).min(25) as u8,
            bonus_until:v.get("bonusAte").and_then(Value::as_u64),
            damage:eu.and_then(|v|v.get("dano")).and_then(Value::as_u64),
            rank:eu.and_then(|v|v.get("posicao")).and_then(Value::as_u64),
            leaders:v.get("placar").and_then(Value::as_array).into_iter().flatten().take(10)
                .filter_map(|p|Some((p.get("nick")?.as_str()?.to_owned(),p.get("dano")?.as_u64()?))).collect(),
        });
        self.received=Some(Instant::now());
        if let Some(pending)=self.pending.as_ref(){
            let (confirmed,since)=match pending {
                Pending::Registration(at)=>(self.registered==Some(true),*at),
                Pending::Team(ids,at)=>(self.team==*ids,*at),
            };
            if confirmed{self.pending=None;self.warning=None;}
            else if since.elapsed()>=Duration::from_secs(20){
                self.pending=None;self.warning=Some("Raid action not confirmed; check server state before retrying".into());
            }
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn schedule_matches_brasilia_weekly_reset(){
        let s=Schedule::from_id("gx-2026-12-14").unwrap();
        assert_eq!(s.opens,1796742000000);
        assert_eq!(s.closes,1797274800000);
        assert_eq!(s.phase(s.closes-1,None,false),Phase::Registration);
        assert_eq!(s.phase(s.closes,None,false),Phase::Preparation);
        assert_eq!(s.phase(s.battle,None,false),Phase::Portal);
        assert_eq!(s.phase(s.ends,None,false),Phase::End);
        assert_eq!(s.phase(s.broadcast,Some(s.broadcast+1000),true),Phase::Battle);
        assert_eq!(s.phase(s.broadcast+1000,Some(s.broadcast+1000),true),Phase::Result);
        assert!(Schedule::from_id("gx-2026-12-15").is_none());
        assert!(Schedule::from_id("gx-2026-02-30").is_none());
    }
    #[test]fn bonus_and_team_rules(){
        assert_eq!(bonus(0.0),(20,5));assert_eq!(bonus(1.0),(0,0));
        assert!(valid_team(&[]));assert!(valid_team(&[1,2,3,4,5]));assert!(!valid_team(&[1,1]));assert!(!valid_team(&[0]));
    }
    #[test]fn registration_requires_authoritative_state_and_is_not_replayed(){
        let mut r=RaidView::default();
        let h=HuntView{items:std::sync::Arc::new([(TOKEN_ID,1)].into()),..Default::default()};
        let s=Schedule::from_id("gx-2026-12-14").unwrap();
        assert!(r.register("gx-2026-12-14",&h,s.opens).is_err());
        r.ingest(&json!({"t":"raid","edicao":{"id":"gx-2026-12-14"},"eu":{"inscrito":false}}));
        assert_eq!(r.register("gx-2026-12-14",&h,s.opens).unwrap(),json!({"t":"raid.inscrever"}));
        assert!(r.register("gx-2026-12-14",&h,s.opens).is_err());
        r.ingest(&json!({"t":"raid","edicao":{"id":"gx-2026-12-14"},"eu":{"inscrito":true}}));
        assert!(!r.busy());assert!(r.register("gx-2026-12-14",&h,s.opens).is_err());
    }
}
