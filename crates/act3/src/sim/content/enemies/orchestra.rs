//! SH_REAL_FIXES=orchestra supplies the client musicians absent from the training kit registry.
use super::{Ability, EnemyAb};
use super::helpers::{ab_fn, nth_of, spawn_fn};
use crate::sim::unit::*;
use crate::sim::Battle;

/// orchestra: the 3-attack cycle of the 乐团 skills — client spCost 2; PRTS (圆号手 「每次普通攻击成功攻击前回复1SP」, 鼓手 「攻击回复
/// 每次攻击回复1点技力」, max 2): the two attacks that fill the SP are normal ones, the third is the skill (it spends the SP and
/// gains none), as nthOf (spCost + 1). Both abilities are format SILENCE: a silenced one never casts; as nth_attack_status,
/// attacks during silence still charge the skill up to the trigger.
/// State on the ability: `cnt` (SP), `power` (the attack under way is the skill).
fn orch_ready(bt: &mut Battle, e: UId, a: &Ability, n: f64) -> bool { a.getn("cnt") >= n - 1.0 && !bt.units[e].s().flags.has("silence") }
fn orch_count(a: &Ability, n: f64) {
    let cnt = a.getn("cnt");
    let next = if a.getb("power") { 0.0 } else { crate::jsmath::min(cnt + 1.0, n - 1.0) };
    a.set("cnt", next.into()); a.set("power", false.into());
}

/// SH_REAL_FIXES=orchestra: 残党乐团圆号手 / 巫王乐团圆号手 (enemy_1373_ltnhor / _2) — client ability 「攻击2次后，下一次攻击额外
/// 攻击一个目标」 (attackTwoTarget spCost 2). PRTS 劈音: 「对目标及目标半径1.5范围内的1名其他我方单位造成攻击力100%的物理伤害」,
/// only when an ally is in its range (it needs the attack's target). Read: the skill attack strikes its target as a normal attack
/// and one more ally — the first, in the enemy's target order, of the targetable allies within 1.5 of that target (its own
/// shot, ATK ×1; none there: the target alone, the SP still spent).
/// [ASSUMED] the attackTwoTarget_enthu variant (激昂变奏: arts) never applies: 卫戍协议 has no act29side mode switch (no
/// enthu / depressed buff in the activity's effects, waves or levels). The client spData (INCREASE_WITH_TIME, no increment)
/// is not used: PRTS and the ability text both charge by attacks.
pub(super) fn horn(ab: &EnemyAb) -> Ability {
    let n = nth_of(ab.sk.get("attackTwoTarget"));
    Ability {
        spawn: spawn_fn(|_bt, _e, a| { a.set("cnt", 0.0.into()); a.set("power", false.into()); }),
        before: ab_fn(move |c, bt, e, a| {
            let p = orch_ready(bt, e, a, n) && !c.targets.is_empty();
            a.set("power", p.into());
            if !p { return false; }
            let t = c.targets[0];
            let (x, y) = (bt.units[t].x, bt.units[t].y);
            let mut near: Vec<UId> = bt.allies_in_radius(x, y, 1.5, None, false).into_iter().filter(|&u| u != t && !c.targets.contains(&u)).collect();
            near.retain(|&u| bt.can_target_ally(e, u, true));
            bt.sort_ally_targets(e, &mut near);
            if let Some(&u) = near.first() { c.targets.push(u); }
            false
        }),
        attack: ab_fn(move |_c, _bt, _e, a| { orch_count(a, n); false }),
        ..Default::default() }
}

/// SH_REAL_FIXES=orchestra: 残党乐团鼓手 / 巫王乐团鼓手 (enemy_1376_ltndru / _2) — client ability 「攻击2次后，下一次攻击对攻击
/// 范围内所有目标造成溅射伤害」 (aoeAttack spCost 2; spData INCREASE_WHEN_ATTACK, increment 1, max 2). The client tables leave
/// its range undefined (rangeRadius −1: the remake reads 0, a blocker-only attacker); the prefab values are PRTS's:
/// - normal attack: 「未被阻挡时可以攻击半径1.5范围内的1名我方单位」 → range radius 1.5 (as the other ranged enemies: blocked, it
///   strikes its blocker first);
/// - 重奏: 「触发技能不需要目标」, all allies within radius 2.0 (以中点判定: from its own position, no collider) take ATK ×1 arts
///   (远程 / 法术 / 普通伤害: dealt as an attack).
/// Read: the skill takes the third attack's turn — the strike on that attack's target is replaced by the 2.0 blast (the attack
/// cooldown restarts as after a strike). [ASSUMED] it fires at that attack's moment (an ally in its 1.5 range or its blocker),
/// not as soon as the SP is full with nobody in range; aoeAttack_enthu (激昂变奏: radius 3.0, range 2.2) never applies.
pub(super) fn drummer(ab: &EnemyAb) -> Ability {
    let n = nth_of(ab.sk.get("aoeAttack"));
    const RANGE: f64 = 1.5; const BLAST: f64 = 2.0;
    Ability {
        spawn: spawn_fn(|bt, e, a| {
            a.set("cnt", 0.0.into()); a.set("power", false.into());
            if !(bt.units[e].base.range_radius > 0.0) { bt.units[e].base.range_radius = RANGE; bt.units[e].mark_dirty(); }
        }),
        before: ab_fn(move |c, bt, e, a| {
            if !(orch_ready(bt, e, a, n) && !c.targets.is_empty()) { return false; }
            // the skill replaces the strike: no normal hit, the blast instead, the attack's cooldown as after a strike
            c.targets.clear();
            let iv = bt.units[e].s().interval; bt.units[e].atk_cd = iv;
            let (x, y) = (bt.units[e].x, bt.units[e].y);
            let atk = bt.units[e].s().atk;
            bt.units[e].last_attack_at = bt.time;
            bt.attack_seq += 1;
            let attack_id = bt.attack_seq;
            for u in bt.allies_in_radius(x, y, BLAST, None, false) {
                if !bt.units[e].alive { break; }
                if !bt.units[u].alive || !bt.can_target_ally(e, u, true) || !(atk > 0.0) { continue; }
                bt.deal_damage(Some(e), u, crate::sim::attack::DmgOpts { amount: atk, typ: "arts".into(), is_attack: true, attack_id, attack_type: Some("NORMAL".into()), apply_way: Some("RANGED".into()), tags: vec!["enemyAbility".into(), "aoeAttack".into()], ..Default::default() });
            }
            a.set("power", true.into());
            orch_count(a, n);
            false
        }),
        attack: ab_fn(move |_c, _bt, _e, a| { orch_count(a, n); false }),
        ..Default::default() }
}
