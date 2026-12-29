//! server/match/waves.js: the per-match setup (stage, factions, leader, the 15-round schedule and picks) and the normal
//! round composition. Economy reads the compact Wave. The field module adds previews, routes and bounty actions.
pub mod field;
mod bounty;
mod scale;
mod setup;
mod template;

pub use setup::{make_type_schedule, pick_round_entry, setup_match_waves, weighted_pick};
pub(crate) use setup::first_half_max;
pub use template::{replaced_count, round_half_even};
use template::{boss_template, normal_template, template_spawns};

use crate::data::Data;
use serde_json::Value;

const ACLOON: &str = "enemy_9012_acloon";

#[derive(Debug, Clone)]
pub struct Pick {
    pub round: i64,
    pub ty: String,
    pub key: String,
    pub normal: Option<String>,
    pub elite: Option<String>,
    pub fly: bool,
    pub first_half: bool,
}

#[derive(Debug, Clone)]
pub struct Setup {
    pub stage_id: Option<String>,
    pub factions: Vec<String>,
    pub boss_id: Option<String>,
    pub hidden_boss_id: Option<String>,
    pub type_slots: Vec<String>,
    pub picks: Vec<Option<Pick>>, // index = round (0 unused)
}

#[derive(Debug, Clone)]
pub struct Spawn {
    pub time: f64,
    pub enemy_key: String,
    pub route_index: i64,
    pub count: i64,
    pub interval: f64,
    pub action_index: usize,
    pub tag: Option<String>,
    pub count_in_total: bool,
    pub slot: String,
}

#[derive(Debug, Clone)]
pub struct Wave {
    pub template_id: Option<String>,
    pub spawns: Vec<Spawn>,
    pub time_limit: f64,
    pub pick: Option<Pick>,
}
impl Wave {
    /// rules.mjs / env_full enemiesOf: Σ (count || 1)
    pub fn enemies(&self) -> f64 { self.spawns.iter().map(|s| if s.count != 0 { s.count as f64 } else { 1.0 }).sum() }
}

fn factions(d: &Data) -> &Value { d.file("factions").unwrap() }
fn gen(d: &Data) -> Option<&Value> { factions(d).get("generation").filter(|v| v.is_object()) }

pub fn enemy<'a>(d: &'a Data, key: &str) -> Option<&'a Value> { d.rec("enemies", key) }
pub fn is_fly_key(d: &Data, key: &str) -> bool {
    match enemy(d, key) {
        None => false,
        Some(e) => match e.get("isFlyEnemy").and_then(|x| x.as_bool()) { Some(b) => b, None => e.get("stats").and_then(|s| s.get("motion")).and_then(|m| m.as_str()) == Some("FLY") },
    }
}

fn enemy_rank<'a>(d: &'a Data, key: &str) -> Option<&'a str> {
    enemy(d, key)?.get("rank")?.as_str()
}

pub fn class_of(d: &Data, key: &str) -> String {
    let elite = enemy_rank(d, key) == Some("ELITE");
    if is_fly_key(d, key) { if elite { "EF" } else { "NF" } } else if elite { "E" } else { "N" }.to_string()
}

pub fn build_normal_wave(d: &Data, setup: &Setup, round: i64) -> Wave {
    build_wave(d, setup, round, normal_template(d, round), d.combat_time_limit(round))
}

pub fn build_boss_wave(d: &Data, setup: &Setup, round: i64, boss_id: &str, solo: bool) -> Wave {
    build_wave(d, setup, round, boss_template(d, round, boss_id, solo), f64::INFINITY)
}

fn build_wave(d: &Data, setup: &Setup, round: i64, template_id: Option<String>, time_limit: f64) -> Wave {
    let Some(tpl) = template_id.as_ref().and_then(|t| d.rec("waves", t)) else {
        return Wave { template_id, spawns: vec![], time_limit, pick: None };
    };
    let pick = setup.picks.get(round as usize).cloned().flatten();
    let mut spawns = vec![];
    template_spawns(d, tpl, pick.as_ref(), |_, _, spawn| spawns.extend(spawn));
    Wave { template_id, spawns, time_limit, pick }
}
