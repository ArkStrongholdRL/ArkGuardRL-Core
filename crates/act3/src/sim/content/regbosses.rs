//! server/sim/content/regulation-bosses.js REGULATION_BOSS_KITS.
//! bosses::on_spawn passes the resolved kit name here for regulation leaders and parts.
mod beast;
mod eel;
mod mech;
mod spider;

use super::enemies::{Ability, EnemyAb};
use crate::sim::unit::UId;
use crate::sim::{Battle, Pending};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::rc::Rc;

pub fn kit(b: &mut Battle, e: UId, name: &str, ab: &Rc<RefCell<EnemyAb>>) -> Option<Vec<Ability>> {
    let a = ab.borrow();
    Some(match name {
        "kitMech" => mech::kit_mech(&a),
        "kitGear" => mech::kit_gear(&a),
        "kitArmor" => mech::kit_armor(&a),
        "kitSpider" => spider::kit_spider(&a),
        "kitWeb" => spider::kit_web(&a),
        "kitEel" => eel::kit_eel(&a),
        "kitBeast" => beast::kit_beast(&a),
        "kitTail" => beast::kit_tail(&a),
        _ => { let _ = (b, e); return None; }
    }.into_iter().flatten().collect())
}

type Cond = Option<Rc<dyn Fn(&mut Battle, UId, &Rc<Ability>) -> bool>>;
fn fire(f: impl Fn(&mut Battle, UId) + 'static) -> super::enemies::AbUnitFn { Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| f(bt, e)) }
fn cond(f: impl Fn(&mut Battle, UId) -> bool + 'static) -> Cond { Some(Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| f(bt, e))) }
fn sk(ab: &EnemyAb, k: &str) -> Option<Value> { ab.sk.get(k).cloned() }
/// Math.sign
fn sign(v: f64) -> f64 { if v > 0.0 { 1.0 } else if v < 0.0 { -1.0 } else { v } }

fn mem_b(b: &Battle, u: UId, k: &str) -> bool { crate::jsv::truthy(b.units[u].mem.get(k)) }
fn alive_enemies(b: &Battle) -> Vec<UId> { b.enemies.iter().copied().filter(|&o| b.units[o].alive).collect() }

/// waitAt(y, x, motion)
fn wait_at(y: f64, x: f64, motion: &str) -> Value { json!({ "motion": motion, "start": [y, x], "end": [y, x], "steps": [{ "t": "wait", "s": 99999 }] }) }

/// b.spawnEnemy(key, { pos, route, tag, countInTotal: false, mods: parent.mods, ownerPlayerId, sourcePlayerId }) (partOpts and the 茧's net)
fn spawn_from(b: &mut Battle, parent: UId, key: &str, pos: (f64, f64), route: Value, tag: Option<&str>) -> Option<UId> {
    let p = &b.units[parent];
    let pd = Pending { time: 0.0, enemy_key: key.to_string(), route_index: 0, route, mods: p.mods.clone(), source_player_id: p.source_player_id.clone(), bounty: Value::Null,
        tag: tag.map(|t| t.to_string()), owner_player_id: p.owner_id.clone(), pos: Some(pos), seq: 0, count_in_total: Some(false), counted: false, in_total: false, precounted: false };
    b.spawn_enemy(key, &pd, false)
}
