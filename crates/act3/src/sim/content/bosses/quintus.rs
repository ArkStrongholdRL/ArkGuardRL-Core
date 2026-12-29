//! 盐风主教昆图斯 (boss_4).
use super::{Tpl, sk, aggro_key, aggro_cmp};
use crate::sim::content::ids;
use crate::sim::content::enemies::{ab_of_opt, Ability, EnemyAb};
use crate::sim::content::enemies::helpers::{
    ab_fn, all_targets, area_allies, elem, field_allies, hurt, lp_loss, skb, sknum, spawn_fn, targets_near, tick_fn,
};
use crate::sim::hooks::Owner;
use crate::sim::unit::{BuffSpec, UId};
use crate::sim::Battle;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::rc::Rc;

/// 【断裂生殖】 stun and radius; 【崩坍】 delay and targets per form; 【物种爆发】 delay
const TENTACLE_STUN: f64 = 5.0;
const TENTACLE_RADIUS: f64 = 1.0;
const ROCKFALL_DELAY: f64 = 1.0;
const ROCKFALL_TARGETS: [usize; 3] = [2, 4, 8];
const DOOM_DELAY: f64 = 4.0;

struct QuintusP { stage: usize, t0: f64, stage_at: f64, tent: f64 }

/// list.sort((p, q) => q.s.def - p.s.def || aggroCmp(p, q))
fn by_def_desc(b: &mut Battle, l: Vec<UId>) -> Vec<UId> {
    let mut k: Vec<(UId, f64, (f64, f64))> = l.into_iter().map(|u| { let d = b.units[u].s().def; (u, d, aggro_key(b, u)) }).collect();
    k.sort_by(|p, q| crate::sim::queries::js_chain(&[q.1 - p.1, aggro_cmp(p.2, q.2)]));
    k.into_iter().map(|x| x.0).collect()
}

pub(super) fn kit_quintus(b: &Battle, ab: &Rc<RefCell<EnemyAb>>, tpl: &Tpl) -> Vec<Ability> {
    let a0 = ab.borrow();
    let p = Rc::new(RefCell::new(QuintusP { stage: 0, t0: 0.0, stage_at: 0.0, tent: 0.0 }));
    let stage_skills: [&[&str]; 3] = [&["Tidewater", "Rockfall", "SummonTentac"], &["TidewaterG1", "RockfallG1", "SummonTentacG1"], &["TidewaterG2", "RockfallG2", "SummonTentacG2", "Doom"]];
    let atk_ratio = a0.t(&["epdamage.attack@ep_damage_ratio"]).unwrap_or(0.0);
    let g1 = (a0.t(&["growup1.hp_ratio"]).unwrap_or(1.0), a0.t(&["growup1.interval"]).unwrap_or(f64::INFINITY));
    let g2 = (a0.t(&["growup2.hp_ratio"]).unwrap_or(1.0), a0.t(&["growup2.interval"]).unwrap_or(f64::INFINITY));
    let atkup = [0.0, a0.t(&["atkup1.atk"]).unwrap_or(0.0), a0.t(&["atkup2.atk"]).unwrap_or(0.0)];
    let grow = { let p = p.clone(); move |bt: &mut Battle, e2: UId, n: usize| {
        { let mut q = p.borrow_mut(); q.stage = n; q.stage_at = bt.time; }
        let mut bs = BuffSpec::new("boss:grow"); bs.persist = true; bs.visible = true; bs.mods = Some(vec![("atkPct".into(), atkup[n])]); bt.add_buff(e2, bs);
        if let Some(x) = ab_of_opt(bt, e2) { for a in x.borrow().list.iter() { if a.st.borrow().get("qstage").and_then(|v| v.as_u64()) == Some(n as u64) { a.set("left", a.icd.into()); } } }
    } };
    let (p1, p2) = (p.clone(), p.clone());
    let mut list = vec![Ability {
        spawn: spawn_fn(move |bt, e2, _a| { { let mut q = p1.borrow_mut(); q.t0 = bt.time; q.stage_at = bt.time; } bt.units[e2].eprofile.max_targets = 2.0; }),
        before: ab_fn(|c, bt, e2, _a| { // 同时攻击防御最高的两个单位
            let r = { let r = bt.units[e2].base.range_radius; if r != 0.0 && !r.is_nan() { r } else { 99.0 } };
            let l = targets_near(bt, e2, r);
            let l = by_def_desc(bt, l);
            if !l.is_empty() { c.targets = l.into_iter().take(2).collect(); }
            false
        }),
        dealt: ab_fn(move |c, bt, e2, _a| { if let Some(t) = c.target { let atk = bt.units[e2].s().atk; elem(bt, e2, t, "neural", atk * atk_ratio); } false }),
        iv: 0.25,
        tick: tick_fn(move |bt, e2, _a, _dt| {
            let lost = 1.0 - bt.units[e2].hp_ratio();
            let (st, t0, sa) = { let q = p2.borrow(); (q.stage, q.t0, q.stage_at) };
            if st == 0 && (lost >= g1.0 || bt.time - t0 >= g1.1) { grow(bt, e2, 1); }
            else if st == 1 && (lost >= 2.0 * g2.0 || bt.time - sa >= g2.1) { grow(bt, e2, 2); }
        }),
        ..Default::default()
    }];
    for (stage, names) in stage_skills.iter().enumerate() {
        for name in names.iter() {
            let s = match sk(&a0, name) { Some(s) => s, None => continue };
            let kind: String = { let n = name.to_string(); if n.len() > 2 && n.as_bytes()[n.len() - 2] == b'G' && n.as_bytes()[n.len() - 1].is_ascii_digit() { n[..n.len() - 2].to_string() } else { n } };
            let phases = if kind == "SummonTentac" {
                let bid = s.get("bs").and_then(|x| x.get("branch_id")).and_then(|x| x.as_str()).unwrap_or("dslily_dstnta");
                tpl.as_ref().and_then(|t| t.get("branches")).and_then(|x| x.get(bid)).and_then(|x| x.as_array()).filter(|a| !a.is_empty()).map(|a| a.len() as f64).unwrap_or(f64::INFINITY)
            } else { f64::INFINITY };
            let (pc, pf) = (p.clone(), p.clone());
            let tpl = tpl.clone();
            let k2 = kind.clone();
            let a = Ability { cd: Some(sknum(Some(&s), "cd")), icd: sknum(Some(&s), "icd"), pr: sknum(Some(&s), "pr"), atk: true, own: kind != "Tidewater" && kind != "Rockfall",
                clip: ids::boss_quintus_clip(b, &kind),
                cond: Some(Rc::new(move |_bt: &mut Battle, _e: UId, _a: &Rc<Ability>| { let q = pc.borrow(); q.stage == stage && q.tent < phases })),
                fire: Some(Rc::new(move |bt: &mut Battle, e2: UId, _a: &Rc<Ability>| quintus_fire(bt, e2, &k2, &s, &pf, &tpl))),
                ..Default::default() };
            a.set("qstage", json!(stage));
            list.push(a);
        }
    }
    list
}

fn quintus_fire(b: &mut Battle, e: UId, kind: &str, s: &Value, p: &Rc<RefCell<QuintusP>>, tpl: &Tpl) {
    let bbv = |k: &str| skb(Some(s), k, 0.0);
    match kind {
        "Tidewater" => { // 【大潮】
            for u in field_allies(b, e) {
                let atk = b.units[e].s().atk; hurt(b, e, u, atk * bbv("atk_scale"), "arts");
                let atk = b.units[e].s().atk; elem(b, e, u, "neural", atk * bbv("ep_damage_ratio"));
            }
        }
        "Rockfall" => { // 【崩坍】
            let n = ROCKFALL_TARGETS[p.borrow().stage.min(ROCKFALL_TARGETS.len() - 1)];
            let l = all_targets(b, e);
            let ts: Vec<UId> = by_def_desc(b, l).into_iter().take(n).collect();
            let sc = bbv("atk_scale");
            for t in ts {
                b.after(ROCKFALL_DELAY, Rc::new(move |bt: &mut Battle, _s| { if bt.units[e].alive && bt.units[t].alive { let atk = bt.units[e].s().atk; hurt(bt, e, t, atk * sc, "phys"); } }), Owner::Unit(e), false);
            }
        }
        "SummonTentac" => { // 【断裂生殖】
            let bid = s.get("bs").and_then(|x| x.get("branch_id")).and_then(|x| x.as_str()).unwrap_or("dslily_dstnta");
            let mut spots: Vec<(f64, f64)> = vec![];
            if let Some(br) = tpl.as_ref().and_then(|t| t.get("branches")).and_then(|x| x.get(bid)).and_then(|x| x.as_array()).filter(|a| !a.is_empty()) {
                let i = (p.borrow().tent as usize).min(br.len() - 1);
                let phase = br[i].as_array().cloned().unwrap_or_default();
                let devs = tpl.as_ref().and_then(|t| t.get("devices")).and_then(|x| x.as_array()).cloned().unwrap_or_default();
                for a in phase {
                    let d = devs.iter().find(|x| x.get("alias").is_some() && x.get("alias") == a.get("key"));
                    if let Some(pos) = d.and_then(|d| d.get("pos")).and_then(|x| x.as_array()).filter(|_| true) { spots.push((pos[0].as_f64().unwrap_or(f64::NAN), pos[1].as_f64().unwrap_or(f64::NAN))); }
                }
            }
            if spots.is_empty() { let l = all_targets(b, e); if let Some(i) = b.rng.pick_idx(l.len()) { spots = vec![(b.units[l[i]].tile_r as f64, b.units[l[i]].tile_c as f64)]; } }
            p.borrow_mut().tent += 1.0;
            for (r, c) in spots {
                for u in area_allies(b, e, c, r, TENTACLE_RADIUS) { b.apply_status(u, "stun", crate::sim::status::StatusOpts { duration: Some(TENTACLE_STUN), source: Some(e), ..Default::default() }); }
            }
        }
        "Doom" => { // 【物种爆发】
            let v = bbv("value").abs();
            b.after(DOOM_DELAY, Rc::new(move |bt: &mut Battle, _s| { if bt.units[e].alive { lp_loss(bt, v, "speciesBurst", Some(e)); } }), Owner::Unit(e), false);
        }
        k => todo!("昆图斯 skill {}", k),
    }
}
