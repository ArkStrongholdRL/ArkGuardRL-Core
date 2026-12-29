//! 假想敌：管 (boss_3 / boss_10), 假想敌：弦 and “余音”.
use super::{Tpl, to_goal, spawn, branch_spawn, summon_mods, token_hits, aspd_floor, sk, skill_ab};
use crate::sim::content::enemies::{ab_of_opt, attack_turn_skill, Ability, EnemyAb};
use crate::sim::content::enemies::helpers::{
    ab_fn, area_allies, can_cast, elem, hit_count, hurt, set_hits, skb, sknum, spawn_fn, tick_fn,
};
use crate::sim::hooks::Owner;
use crate::sim::unit::{BuffSpec, Flags, Side, UId};
use crate::sim::Battle;
use serde_json::json;
use std::cell::RefCell;
use std::rc::Rc;

/// “余音” (the 管 / 弦 summon)
const ECHO_KEY: &str = "enemy_9023_acdums";
/// 弦 (leaves with 管)
const STRING_KEY: &str = "enemy_9022_acdumm";
/// 余音 on-hit pulse radius and 合奏 radii per form; block weight; 裂管之奏 strike spacing (s)
const ECHO_PULSE_RADIUS: f64 = 1.6;
const ECHO_ENSEMBLE_GOLD: f64 = 0.8;
const ECHO_ENSEMBLE_DARK: f64 = 1.6;
const ECHO_BLOCK_WEIGHT: f64 = 2.0;
const PIPE_STRIKE_GAP: f64 = 0.4;

fn ab_str(b: &Battle, e: UId, k: &str) -> Option<String> { ab_of_opt(b, e).and_then(|a| a.borrow().mem.get(k).and_then(|x| x.as_str()).map(|s| s.to_string())) }
fn echoes_of(b: &Battle, form: &str) -> Vec<UId> {
    b.enemies.iter().copied().filter(|&o| b.units[o].alive && b.units[o].def_id == ECHO_KEY && ab_str(b, o, "form").as_deref() == Some(form)).collect()
}

/// setEchoForm(b, echo, form)
pub fn set_echo_form(b: &mut Battle, echo: UId, form: &str) {
    let ab = match ab_of_opt(b, echo) { Some(a) => a, None => return };
    let mods = {
        let mut a = ab.borrow_mut();
        a.mem.insert("form".into(), json!(form)); a.mem.insert("strikes".into(), json!(0));
        if form == "gold" { vec![("aspd".to_string(), a.t(&["1.attack_speed"]).unwrap_or(0.0))] }
        else { vec![("atkPct".to_string(), a.t(&["2.atk"]).unwrap_or(0.0)), ("moveMul".to_string(), 1.0 - a.t(&["2.move_speed"]).unwrap_or(0.0))] }
    };
    let mut bs = BuffSpec::new("boss:echoForm"); bs.persist = true; bs.visible = true; bs.mods = Some(mods);
    b.add_buff(echo, bs);
}

/// echoHit(b, echo): a pulse around the echo (FIFO for pulses earned while pulsing) + the strike count
pub fn echo_hit(b: &mut Battle, echo: UId) {
    let ab = match ab_of_opt(b, echo) { Some(a) => a, None => return };
    if !b.units[echo].alive { return; }
    let atk = b.units[echo].s().atk;
    {
        let mut a = ab.borrow_mut();
        let p = a.mem.entry("pulses").or_insert(json!([]));
        p.as_array_mut().unwrap().push(json!(atk));
        if a.mem.get("pulsing").and_then(|x| x.as_bool()).unwrap_or(false) { return; }
        a.mem.insert("pulsing".into(), json!(true));
    }
    let mut i = 0;
    loop {
        let atk = match ab.borrow().mem.get("pulses").and_then(|x| x.get(i)).and_then(|x| x.as_f64()) { Some(v) => v, None => break };
        i += 1;
        let (ex, ey) = (b.units[echo].x, b.units[echo].y);
        let (sc, ep) = { let a = ab.borrow(); (a.t(&["3.atk_scale"]).unwrap_or(0.0), a.t(&["3.ep_damage_ratio"]).unwrap_or(0.0)) };
        for u in area_allies(b, echo, ex, ey, ECHO_PULSE_RADIUS) {
            hurt(b, echo, u, atk * sc, "arts");
            elem(b, echo, u, "apoptosis", atk * ep);
        }
        let (need, form) = { let a = ab.borrow(); let form = a.mem.get("form").and_then(|x| x.as_str()).unwrap_or("").to_string(); (if form == "gold" { a.t(&["1.hit_times_to_switch"]) } else { a.t(&["2.hit_times_to_switch"]) }, form) };
        let strikes = { let mut a = ab.borrow_mut(); let s = a.mem.get("strikes").and_then(|x| x.as_f64()).unwrap_or(0.0) + 1.0; a.mem.insert("strikes".into(), json!(s)); s };
        if b.units[echo].alive { if let Some(n) = need { if n > 0.0 && strikes >= n { set_echo_form(b, echo, if form == "gold" { "dark" } else { "gold" }); } } }
    }
    let mut a = ab.borrow_mut();
    a.mem.insert("pulses".into(), json!([])); a.mem.insert("pulsing".into(), json!(false));
}

pub(super) fn kit_echo(ab: &Rc<RefCell<EnemyAb>>) -> Vec<Ability> {
    let a0 = ab.borrow();
    let mut out = vec![Ability {
        spawn: spawn_fn(|bt, e, _a| {
            let h = token_hits(bt, e); set_hits(bt, e, h); hit_count(bt, e, true, false);
            bt.units[e].block_weight = ECHO_BLOCK_WEIGHT;
            set_echo_form(bt, e, "dark");
        }),
        // 受到伤害时以自身为中心造成一次范围伤害
        taken: ab_fn(|c, bt, e, _a| { if let Some(s) = c.source.or(c.credit) { if bt.units[s].side == Side::Ally { echo_hit(bt, e); } } false }),
        ..Default::default()
    }];
    if let Some(s) = sk(&a0, "Skill") {
        let (pg, pd) = (a0.t(&["4.ep_damage_ratio_passion"]).unwrap_or(0.0), a0.t(&["4.ep_damage_ratio_depassion"]).unwrap_or(0.0));
        out.push(Ability { cd: Some(sknum(Some(&s), "cd")), icd: sknum(Some(&s), "icd"), pr: sknum(Some(&s), "pr"),
            fire: Some(Rc::new(move |bt: &mut Battle, e: UId, _a: &Rc<Ability>| { // 合奏
                let gold = ab_str(bt, e, "form").as_deref() == Some("gold");
                let (r, ratio) = if gold { (ECHO_ENSEMBLE_GOLD, pg) } else { (ECHO_ENSEMBLE_DARK, pd) };
                let (x, y) = (bt.units[e].x, bt.units[e].y);
                for u in area_allies(bt, e, x, y, r) { let atk = bt.units[e].s().atk; hurt(bt, e, u, atk, "arts"); let atk = bt.units[e].s().atk; elem(bt, e, u, "apoptosis", atk * ratio); }
            })), ..Default::default() });
    }
    out
}

/// pipeCore(ab, e, b, tpl, { form, prefix }): the summon loop and the strikes on its own form of 余音
fn pipe_core(ab: &EnemyAb, tpl: &Tpl, form: &'static str, prefix: &str) -> Ability {
    let hi = ab.t(&[&format!("1.{}_t_1[high_hp].interval", prefix)]).unwrap_or(40.0);
    let lo = ab.t(&[&format!("1.{}_t_1[low_hp].interval", prefix)]).unwrap_or(hi);
    let thr = ab.t(&["1.hp_ratio"]).unwrap_or(0.0);
    let key = ab.t_s.get("1.enemy_key").and_then(|x| x.as_str()).map(|s| s.to_string()).unwrap_or(ECHO_KEY.to_string());
    let p = Rc::new(RefCell::new((0.0f64, f64::INFINITY, 0.0f64))); // acc, atk, heldUntil
    let tpl = tpl.clone();
    let summon = move |bt: &mut Battle, e: UId| {
        let mods = summon_mods(bt, None, &key);
        let (x, y) = (bt.units[e].x, bt.units[e].y);
        let k2 = key.clone(); let m2 = mods.clone();
        let fb = move |b3: &mut Battle| -> Vec<UId> { let r = to_goal(b3, x, y); spawn(b3, &k2, r, Some((y, x)), None, None, m2.clone()).into_iter().collect() };
        let got = branch_spawn(bt, &tpl, "summon_enemy", 0, &mods, Some((x, y)), Some(&fb));
        for u in got { if bt.units[u].def_id == ECHO_KEY && form == "gold" { set_echo_form(bt, u, "gold"); } }
    };
    Ability {
        spawn: spawn_fn(|bt, e, _a| { bt.units[e].eprofile.no_attack = true; aspd_floor(bt, e, 0.0); }),
        tick: tick_fn(move |bt, e, _a, dt| {
            p.borrow_mut().0 += dt;
            let lim = if bt.units[e].hp_ratio() < thr { lo } else { hi };
            if p.borrow().0 >= lim { p.borrow_mut().0 = 0.0; summon(bt, e); }
            if !can_cast(bt, e, false) { return; }
            p.borrow_mut().1 += dt;
            let iv = bt.units[e].s().interval;
            if p.borrow().1 < iv || bt.time < p.borrow().2 { return; }
            let l = echoes_of(bt, form);
            let t = match bt.rng.pick_idx(l.len()) { Some(i) => l[i], None => return };
            p.borrow_mut().1 = 0.0;
            if let Some(cast) = attack_turn_skill(bt, e, false) { p.borrow_mut().2 = bt.time + if cast.clip > 0.0 { cast.clip } else { 0.0 }; return; }
            bt.units[e].last_attack_at = bt.time;
            bt.units[e].ustats.attacks += 1.0;
            echo_hit(bt, t);
        }),
        ..Default::default()
    }
}

pub(super) fn kit_pipe(b: &Battle, e: UId, ab: &Rc<RefCell<EnemyAb>>, tpl: &Tpl) -> Vec<Ability> {
    let a0 = ab.borrow();
    // acduml_t_1 ON_TAKE_DAMAGE: HP ratio < 0.5, then Evade PHYSICAL_AND_MAGICAL with the blackboard's `prob` (talent 1.prob)
    const EVADE_BELOW: f64 = 0.5;
    let evade_prob = a0.t(&["1.prob"]).unwrap_or(0.0);
    let mut out = vec![pipe_core(&a0, tpl, "dark", "acduml")];
    if evade_prob > 0.0 {
        out.push(Ability { tick: tick_fn(move |bt, e2, _a, _dt| {
            if bt.units[e2].hp_ratio() < EVADE_BELOW {
                if bt.units[e2].find_buff("boss:pipeEvade").is_none() {
                    let mut bs = BuffSpec::new("boss:pipeEvade"); bs.persist = true; bs.mods = Some(vec![("dodgePhys".into(), evade_prob), ("dodgeArts".into(), evade_prob)]);
                    bt.add_buff(e2, bs);
                }
            } else { bt.remove_buff_key(e2, "boss:pipeEvade"); }
        }), ..Default::default() });
    }
    // 弦 leaves with 管
    out.push(Ability { death: ab_fn(|_c, bt, _e, _a| { for o in bt.enemies.clone() { if bt.units[o].alive && bt.units[o].def_id == STRING_KEY { bt.kill(o, None); } } false }), ..Default::default() });
    if let Some(s) = sk(&a0, "1") {
        let (r, ep) = (skb(Some(&s), "range_radius", 0.0), skb(Some(&s), "ep_damage_ratio", 0.0));
        out.push(skill_ab(b, e, &s, Some("1"), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| { // 【裂管之奏】 three strikes on every dark echo
            for echo in echoes_of(bt, "dark") { for k in 0..3 {
                bt.after(k as f64 * PIPE_STRIKE_GAP, Rc::new(move |b3: &mut Battle, _s| {
                    if !b3.units[e2].alive || !b3.units[echo].alive { return; }
                    let (x, y) = (b3.units[echo].x, b3.units[echo].y);
                    for u in area_allies(b3, e2, x, y, r) { let atk = b3.units[e2].s().atk; hurt(b3, e2, u, atk, "arts"); let atk = b3.units[e2].s().atk; elem(b3, e2, u, "apoptosis", atk * ep); }
                    echo_hit(b3, echo);
                }), Owner::Unit(e2), false);
            } }
        }), Some(Rc::new(|bt: &mut Battle, _e: UId, _a: &Rc<Ability>| !echoes_of(bt, "dark").is_empty()))));
    }
    out
}

pub(super) fn kit_string(b: &Battle, e: UId, ab: &Rc<RefCell<EnemyAb>>, tpl: &Tpl) -> Vec<Ability> {
    let a0 = ab.borrow();
    let mut out = vec![
        pipe_core(&a0, tpl, "gold", "acdumm"),
        Ability { spawn: spawn_fn(|bt, e2, _a| { let mut bs = BuffSpec::new("boss:eternal"); bs.persist = true; bs.flags = Some(Flags::of(&["invulnerable", "untargetable"])); bt.add_buff(e2, bs); }), ..Default::default() },
    ];
    if let Some(s) = sk(&a0, "1") {
        let (r, ep) = (skb(Some(&s), "range_radius", 0.0), skb(Some(&s), "ep_damage_ratio", 0.0));
        out.push(skill_ab(b, e, &s, Some("1"), Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| { // 【断弦之奏】
            for echo in echoes_of(bt, "gold") {
                let (x, y) = (bt.units[echo].x, bt.units[echo].y);
                for u in area_allies(bt, e2, x, y, r) { let atk = bt.units[e2].s().atk; hurt(bt, e2, u, atk, "arts"); let atk = bt.units[e2].s().atk; elem(bt, e2, u, "apoptosis", atk * ep); }
                set_echo_form(bt, echo, "dark");
            }
        }), Some(Rc::new(|bt: &mut Battle, _e: UId, _a: &Rc<Ability>| !echoes_of(bt, "gold").is_empty()))));
    }
    out
}
