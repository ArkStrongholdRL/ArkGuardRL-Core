//! 规程·序列Ⅰ V3_1_1 (2026-12-02) charId kits (ops/ver-*.js, shared/version.js kitSkills): ver-caledo.js 镜匠
//! (chess_char_1_20: S1 / S2, trait ep_damage_scale, HP regeneration during a burst) and ver-bdhkgt.js 截云 (chess_char_2_24:
//! S1 / S2 flywheel, talent first-deployment ATK, module DEF ignore). Every skill of both is ported.
use super::{num, pos_dur, rec_bb, selected_skill_id, select_spec, skill_rec, talent_bb, trait_bb, up};
use crate::sim::attack::DmgOpts;
use crate::sim::content::{Kit, ProfileOv};
use crate::sim::hooks::{Ctx, Owner};
use crate::sim::skills::{SkillCtx, SkillSpec};
use crate::sim::status::StatusOpts;
use crate::sim::unit::*;
use crate::sim::Battle;
use serde_json::Value;
use std::rc::Rc;

/// kitSkills(chess, def, build): the selected skill's spec (kitSkills builds every skill of the chess, each from its own
/// record; only the selected one is ever used, and building has no side effects)
fn kit_skill(b: &Battle, u: UId, build: impl Fn(&str, Option<&Value>, &Value) -> SkillSpec) -> Option<Rc<SkillSpec>> {
    let chess = b.units[u].def.op().raw.clone();
    // kitSkills: sid = chess.skill?.skillId ?? def.skill?.id
    let sid = chess.get("skill").and_then(|s| s.get("skillId")).and_then(|x| x.as_str()).map(|s| s.to_string()).or_else(|| selected_skill_id(b, u));
    let sid = sid?;
    let rec = skill_rec(&chess, &sid);
    let sbb = rec_bb(rec.as_ref());
    let spec = build(&sid, rec.as_ref(), &sbb);
    // selectSkillSpec: skills[selected] (skillSource 'skills') or the kit's `skill` — the same spec here
    let id = sid.clone();
    select_spec(b, u, Some(spec.clone()), vec![(id.as_str(), spec)])
}

// ---------------------------------------------------------------------------------------------------------------- 镜匠
const CALEDO_S1: &str = "skchr_caledo_1";
const CALEDO_S2: &str = "skchr_caledo_2";
const RAMPAGE: &str = "rampage";

// ver-caledo.js (8772b8fc, 11ccc306 + 17d291a6). The upstream element `anger` is our `rampage`.
// S2 多面镜 fills the attacker's 狂躁 gauge. The injury chain defers the conversion until the hit settles.
// 工匠的素养 tracks the active burst lock each tick and grants hpRegenRatio.
const MIRROR_KEY: &str = "caledo:mirror";
const CRAFT_KEY: &str = "caledo:craft";

/// ver-caledo.js angerOnMain(battle, unit, target, kind, ratio)
fn anger_on_main(b: &mut Battle, unit: UId, target: Option<UId>, kind: &str, ratio: f64) {
    let t = match target { Some(t) => t, None => return };
    if kind != "main" || !b.units[t].alive || !(ratio > 0.0) { return; }
    let atk = b.units[unit].s().atk;
    b.deal_damage_req(Some(unit), Some(unit), t, DmgOpts { amount: atk * ratio, typ: "element".into(), element: Some(RAMPAGE.into()),
        tags: vec!["skill".into()], ..Default::default() }, None);
}

/// ver-caledo.js burstElement(unit): the element of his burst lock with the most time left (null when that buff is no
/// `<element>Burst`)
fn burst_element(b: &Battle, unit: UId) -> Option<String> {
    let mut best: Option<String> = None;
    let mut left = -1.0;
    for bf in &b.units[unit].buffs {
        let x = bf.borrow();
        if !x.flags.map(|f| f.has("burstLock")).unwrap_or(false) || !(x.time_left > left) { continue; }
        left = x.time_left;
        best = Some(x.key.clone());
    }
    best.and_then(|k| k.strip_suffix("Burst").map(|s| s.to_string()))
}

/// ver-caledo.js setCraft(el)
fn set_craft(b: &mut Battle, unit: UId, el: Option<&str>, ratio1: f64, ratio2: f64) {
    let el = match el { Some(e) if up(b, unit) => e, _ => { if b.units[unit].find_buff(CRAFT_KEY).is_some() { b.remove_buff_key(unit, CRAFT_KEY); } return; } };
    let ratio = if el == RAMPAGE { ratio2 } else { ratio1 };
    if !(ratio > 0.0) { if b.units[unit].find_buff(CRAFT_KEY).is_some() { b.remove_buff_key(unit, CRAFT_KEY); } return; }
    let cur = b.units[unit].find_buff(CRAFT_KEY)
        .and_then(|c| c.borrow().mods.as_ref().and_then(|m| m.iter().find(|x| x.0 == "hpRegenRatio").map(|x| x.1)));
    if cur == Some(ratio) { return; }
    let mut bs = BuffSpec::new(CRAFT_KEY); bs.mods = Some(vec![("hpRegenRatio".into(), ratio)]); bs.refresh = Some(Refresh::Replace); bs.tags = vec!["talent".into()];
    b.add_buff(unit, bs);
}

pub fn caledo(b: &mut Battle, u: UId) -> Kit {
    let chess = b.units[u].def.op().raw.clone();
    let t0 = talent_bb(&chess, 0);
    let ep_scale = num(trait_bb(&chess).get("ep_damage_scale"), 1.0);
    let ratio1 = num(t0.get("hp_ratio_1"), 0.0);
    let ratio2 = num(t0.get("hp_ratio_2"), 0.0);
    let skill = kit_skill(b, u, |id, rec, sbb| {
        if id == CALEDO_S2 {
            let resist = crate::jsmath::max(0.0, crate::jsmath::min(1.0, num(sbb.get("damage_resistance"), 0.0)));
            let ep = num(sbb.get("ep_damage_ratio"), 0.0);
            let atk_ep = num(sbb.get("attack@ep_damage_ratio"), 0.0);
            return SkillSpec { id: Some(id.into()), kind: Some("duration".into()), duration: pos_dur(rec),
                mods: Some(vec![("atkPct".into(), num(sbb.get("atk"), 0.0)), ("hpPct".into(), num(sbb.get("max_hp"), 0.0))]),
                attack: Some(ProfileOv { hit_all_blocked: Some(true),
                    on_each_hit: Some(Rc::new(move |bt: &mut Battle, c: &mut SkillCtx| { let k = c.kind.clone(); anger_on_main(bt, c.unit, c.target, &k, atk_ep) })), ..Default::default() }),
                on_start: Some(Rc::new(move |bt: &mut Battle, c: &mut SkillCtx| {
                    let unit = c.unit;
                    // mirrorCut(unit, resist, ep)
                    let mut bs = BuffSpec::new(MIRROR_KEY); bs.tags = vec!["skill".into()];
                    bs.injury_fn = Some(Rc::new(move |battle: &mut Battle, ev: &mut crate::sim::attack::InjuryEvent| {
                        if ev.typ != "phys" && ev.typ != "arts" { return; }
                        let before = ev.amount;
                        ev.amount = before * (1.0 - resist);
                        // the unit that was hit takes the 狂躁, from the damage before the
                        // reduction; hits without a source count too
                        if crate::realfix::on(crate::realfix::MIRRORTARGET) {
                            if ep > 0.0 && before > 0.0 {
                                battle.deal_damage_req(Some(unit), Some(unit), ev.target, DmgOpts {
                                    amount: before * ep, typ: "element".into(), element: Some(RAMPAGE.into()),
                                    tags: vec!["skill".into()], ..Default::default()
                                }, None);
                            }
                            return;
                        }
                        let src = match ev.source { Some(s) => s, None => return };
                        if !(ep > 0.0) || !(before > 0.0) || src == unit || !battle.units[src].alive { return; }
                        ev.defer(Rc::new(move |b3: &mut Battle| {
                            if !b3.units[src].alive { return; }
                            b3.deal_damage_req(Some(unit), Some(unit), src, DmgOpts { amount: before * ep, typ: "element".into(), element: Some(RAMPAGE.into()),
                                tags: vec!["skill".into()], ..Default::default() }, None);
                        }));
                    }));
                    bt.add_buff(unit, bs);
                })),
                on_end: Some(Rc::new(|bt: &mut Battle, c: &mut SkillCtx| { bt.remove_buff_key(c.unit, MIRROR_KEY); })),
                ..Default::default() };
        }
        if id == CALEDO_S1 {
            let ep = num(sbb.get("ep_damage_ratio"), 0.0);
            return SkillSpec { id: Some(id.into()), kind: Some("instant".into()),
                attack: Some(ProfileOv { atk_scale: Some(num(sbb.get("atk_scale"), 1.0)), hit_all_blocked: Some(true),
                    on_each_hit: Some(Rc::new(move |bt: &mut Battle, c: &mut SkillCtx| { let k = c.kind.clone(); anger_on_main(bt, c.unit, c.target, &k, ep) })), ..Default::default() }),
                ..Default::default() };
        }
        SkillSpec { id: Some(id.into()), kind: Some("instant".into()), ..Default::default() }
    });
    Kit {
        skill,
        talents: vec![],
        install: Some(Rc::new(move |bt: &mut Battle, unit: UId| {
            if ep_scale > 1.0 {
                bt.on("elementHit", Rc::new(move |b2: &mut Battle, c: &mut Ctx| {
                    if c.source != Some(unit) { return; }
                    let d = match &c.info { Some(d) => d.clone(), None => return };
                    if d.borrow().typ != "element" { return; }
                    let t = match c.target { Some(t) => t, None => return };
                    if b2.units[t].side != Side::Enemy || b2.units[unit].blocking.is_empty() { return; }
                    d.borrow_mut().mul *= ep_scale;
                }), 0.0, Owner::Unit(unit), false);
            }
            if !(ratio1 > 0.0) && !(ratio2 > 0.0) { return; }
            // the burst hook runs before the lock buff exists, so the element comes from the event
            bt.on("elementBurst", Rc::new(move |b2: &mut Battle, c: &mut Ctx| {
                if c.target != Some(unit) { return; }
                let el = c.extra.get("element").and_then(|v| v.as_str()).map(|s| s.to_string());
                set_craft(b2, unit, el.as_deref(), ratio1, ratio2);
            }), 0.0, Owner::Unit(unit), false);
            bt.on("tick", Rc::new(move |b2: &mut Battle, _c: &mut Ctx| {
                let el = burst_element(b2, unit);
                set_craft(b2, unit, el.as_deref(), ratio1, ratio2);
            }), 0.0, Owner::Unit(unit), false);
        })),
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------------------------------------------- 截云
const BDHKGT_S1: &str = "skchr_bdhkgt_1";
const BDHKGT_S2: &str = "skchr_bdhkgt_2";

// ver-bdhkgt.js (11ccc306, unchanged at 8772b8fc). S2's wheel lands immediately at the farthest tile
// of her current attack range along her facing. ART-Y's defIgnoreFlat applies to the wheel too.
/// ver-bdhkgt.js wheelTile(unit)
fn wheel_tile(b: &Battle, unit: UId) -> (i32, i32) {
    let x = &b.units[unit];
    let (fr, fc) = crate::game::rotate_offset(0, 1, x.dir);
    let mut best: Option<(i32, i32)> = None;
    let mut best_along = 0;
    for &k in &x.range_keys {
        let (r, c) = (k.div_euclid(crate::sim::COLS), k.rem_euclid(crate::sim::COLS));
        let along = (r - x.tile_r) * fr + (c - x.tile_c) * fc;
        if along > best_along { best_along = along; best = Some((r, c)); }
    }
    best.unwrap_or((x.tile_r + fr, x.tile_c + fc))
}

pub fn bdhkgt(b: &mut Battle, u: UId) -> Kit {
    let chess = b.units[u].def.op().raw.clone();
    let tb = trait_bb(&chess);
    let t0 = talent_bb(&chess, 0);
    let skill = kit_skill(b, u, |id, rec, sbb| {
        if id == BDHKGT_S1 {
            return SkillSpec { id: Some(id.into()), kind: Some("duration".into()), duration: pos_dur(rec),
                mods: Some(vec![("atkPct".into(), num(sbb.get("atk"), 0.0)), ("aspd".into(), num(sbb.get("attack_speed"), 0.0))]), ..Default::default() };
        }
        if id == BDHKGT_S2 {
            let life = num(sbb.get("projectile_delay_time"), num(rec.and_then(|r| r.get("duration")), f64::NAN));
            let radius = num(sbb.get("projectile_range"), 1.3);
            let iv = crate::jsmath::max(0.05, num(sbb.get("interval"), 1.0));
            let scale = num(sbb.get("atk_scale"), 1.0);
            let slow = num(sbb.get("move_speed"), 0.0).abs();
            let slow_dur = num(sbb.get("slow_down_duration"), 1.0);
            return SkillSpec { id: Some(id.into()), kind: Some("duration".into()), duration: pos_dur(rec),
                attack: Some(ProfileOv { no_attack: Some(true), ..Default::default() }),
                on_start: Some(Rc::new(move |bt: &mut Battle, c: &mut SkillCtx| {
                    let unit = c.unit;
                    let (r, cc) = wheel_tile(bt, unit);
                    let (x, y) = (cc as f64, r as f64);
                    let born = bt.time;
                    bt.every(iv, Rc::new(move |b2: &mut Battle, sc: &crate::sim::hooks::SchedRef| {
                        let on = up(b2, unit) && b2.units[unit].skill.as_ref().map(|s| s.active && s.id == BDHKGT_S2).unwrap_or(false);
                        if !on || b2.time > born + life + 1e-9 { sc.borrow_mut().cancelled = true; return; }
                        let amount = b2.units[unit].s().atk * scale;
                        for e in b2.foes_in_radius(x, y, radius, true) {
                            if !b2.units[e].alive { continue; }
                            b2.deal_damage_req(Some(unit), Some(unit), e, DmgOpts { amount, typ: "phys".into(), is_skill: true, tags: vec!["skill".into()], ..Default::default() }, None);
                            if slow > 0.0 && b2.units[e].alive { b2.apply_status(e, "slow", StatusOpts { value: Some(slow), duration: Some(slow_dur), source: Some(unit), ..Default::default() }); }
                        }
                    }), Owner::Unit(unit), true);
                })),
                ..Default::default() };
        }
        SkillSpec { id: Some(id.into()), kind: Some("instant".into()), ..Default::default() }
    });
    let pen = tb.get("def_penetrate_fixed").filter(|v| !v.is_null()).map(|v| num(Some(v), 0.0));
    let atk = num(t0.get("atk"), 0.0);
    Kit {
        skill,
        talents: vec![],
        install: Some(Rc::new(move |bt: &mut Battle, unit: UId| {
            if let Some(p) = pen { super::stat_buff(bt, unit, "bdhkgt:pierce", vec![("defIgnoreFlat".into(), p)]); }
            if !(atk > 0.0) { return; }
            bt.on("deploy", Rc::new(move |b2: &mut Battle, c: &mut Ctx| {
                let moved = c.extra.get("move").map(|x| crate::jsv::truthy(Some(x))).unwrap_or(false);
                if c.unit != Some(unit) || moved || crate::jsv::truthy(b2.units[unit].mem.get("bdhkgtFirst")) { return; }
                b2.units[unit].mem.insert("bdhkgtFirst".into(), true.into());
                let mut bs = BuffSpec::new("bdhkgt:first"); bs.mods = Some(vec![("atkPct".into(), atk)]); bs.tags = vec!["talent".into()];
                b2.add_buff(unit, bs);
            }), 0.0, Owner::Unit(unit), false);
        })),
        ..Default::default()
    }
}
