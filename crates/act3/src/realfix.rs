//! Rules derived from client data and replays. Standard builds enable all rules.
//! SH_SOLO_MOVE controls the single-player wave speed independently.
//! Only the audit-switches feature interprets the full SH_REAL_FIXES mask,
//! where an empty mask selects the old behavior.

pub mod timing;

crate::fixes::declare! { u64, Client, "SH_REAL_FIXES";
    /// `storm`: hidden 假想敌：鳍's 雷暴天气 ("周期性雷击站位密集的我方单位", Weather.interval 30) strikes the densest 3×3 of our
    /// units (Weather.atk_scale arts + Weather.ep_damage_ratio neural on each), not only a tile two units share — sim/content/regbosses.rs
    STORM = 0 => "storm";
    /// `chaindecay`: hidden 鳍's chain loses Charge.attack@chain.atk_scale (×0.75) per further jump, arts and neural ("每次跳跃伤害降低",
    /// "每次传导都会衰减伤害"), as every other enemy chain of the remake — sim/content/regbosses.rs
    CHAINDECAY = 1 => "chaindecay";
    /// `chargereset`: hidden 鳍's Charge stacks count consecutive attacks on one target only ("连续攻击同一目标时…"): a new target
    /// starts again at 1 — sim/content/regbosses.rs
    CHARGERESET = 2 => "chargereset";
    /// `beast`: 矩兽's 【非命】 adds Overload.block_volume to its block weight ("自身占用阻挡数…提升": 最终攻势 2 → 3) instead of setting
    /// it; 【明力】's damage cut applies to physical and arts damage only ("受到的物理与法术伤害大幅降低"), not true — sim/content/regbosses.rs
    BEAST = 3 => "beast";
    /// `shellzone`: 刺胄之弹's blast leaves its 3×3 zone for killed.duration s; every second (from the blast) each unit inside takes
    /// killed.value physical and a killed.stun stun (PRTS 爆炸模式), instead of one stun + DoT on the units there at the blast —
    /// sim/content/bosses/helm.rs
    SHELLZONE = 4 => "shellzone";
    /// `summonexcl`: under SH_ENEMY_BUFFS a leader's mid-fight summons (刺胄之弹, 胄's drones, 余音) take the real buffs with their own
    /// key's enemy_exclude (补给线 / 攻坚装备XXXVII / LIX's HP spare the shell and 余音), as the wave spawns do — waves/scale.rs, bosses.rs
    SUMMONEXCL = 5 => "summonexcl";
    /// `childexcl` (2026-12-18): under SH_ENEMY_BUFFS an enemy spawned by another (器物 children, splits: helpers.js
    /// spawnChildren with the parent's mods) takes the real buffs with its own key's enemy_exclude, as the wave spawns do (waves/scale.rs
    /// real_override), instead of the parent's HP / ATK multipliers. 补给线 VI and others spare the 器物 children: the replay of 18 real
    /// rounds with such parents leaked 35–40 against 14 real, 12–17 with each child's own exclusions — sim/content/enemies/helpers.rs
    CHILDEXCL = 6 => "childexcl";
    /// Initial leader pool for n living seats is floor(single × (100 n + 1) / 100).
    POOLEXTRA = 7 => "poolextra";
    /// Device-calibrated solo leader countdown and overtime LP drain. Uses
    /// BOSS_CLOCK_SCALE. With this patch off, use bossRules.timeScale.
    BOSSCLOCK = 8 => "bossclock";
    /// `orchestra`: 残党 / 巫王乐团圆号手 and 鼓手 (enemy_1373_ltnhor / enemy_1376_ltndru and their _2, 特训敌人·致命 pool) get the kits
    /// the remake leaves out (hasKit false): every third attack is the skill (spCost 2, SP from attacks) — the horn's strikes one
    /// more ally within 1.5 of its target (「攻击2次后，下一次攻击额外攻击一个目标」, PRTS 劈音), the drummer's is an ATK ×1 arts blast
    /// on every ally within 2.0 (PRTS 重奏), and the drummer attacks within 1.5 when unblocked (PRTS; its client range is
    /// undefined, read as 0); not while silenced — sim/content/enemies/orchestra.rs horn / drummer and registry.rs real_has_kit, gated in enemies.rs on_spawn
    ORCHESTRA = 9 => "orchestra";
    /// Non-tutorial leader fields in the training engine take 20 simulation steps per game second.
    BOSSSTEP = 10 => "bossstep";
    /// Convert each damage event to single precision and round up before charging the leader pool.
    HITROUND = 11 => "hitround";
    /// SH_ENEMY_BUFFS writes integer HP and attack back after each applicable multiplier.
    BUFFROUND = 12 => "buffround";
    /// Default floor for moving enemies. Explicit overrides and stationary units keep their values.
    SPEEDFLOOR = 13 => "speedfloor";
    /// Preserve explicit zero stats when the export normalized them to defaults.
    ZEROSTATS = 14 => "zerostats";
    /// Represent the field time step in whole units of 2^-32 seconds.
    FIXEDSTEP = 15 => "fixedstep";
    /// Stalker base stats already include the reduced targeting priority.
    STALKERTAUNT = 16 => "stalkertaunt";
    /// Bounty encounters with explicit skill data but no registered kit.
    ENCOUNTERS = 17 => "encounters";
    /// Honor immunity names exported with the enemy definition.
    STATUSIMMUNE = 18 => "statusimmune";
    /// Resolve enemy cooldown boundaries at Q32.32 precision.
    SKILLCLOCK = 19 => "skillclock";
    /// Group offline solo hits at each step. External confirmation uses explicit sequence numbers.
    BOSSACK = 20 => "bossack";
    /// Q32.32 damage reduction and float32 minimum damage constant.
    FPDAMAGE = 21 => "fpdamage";
    /// Q32.32 attack interval.
    FPINTERVAL = 22 => "fpinterval";
    /// Q32.32 route distance and position updates.
    FPMOVE = 23 => "fpmove";
    /// Keep the runtime token flag when a child enters the helper field.
    CHILDSLOT = 24 => "childslot";
    /// 遮天面包机 drops a periodic bomb even when it has no normal attack target.
    NSBOMB = 25 => "nsbomb";
    /// 灼热源石虫 / 炽焰源石虫 fire a projectile of speed 5 at any range, point-blank included.
    MHSLIM = 26 => "mhslim";
    /// 镜匠 S2 puts the 狂躁 converted from incoming damage on the unit that was hit, not on the attacker.
    MIRRORTARGET = 27 => "mirrortarget";
    /// Attack clip length and hit time of the two 源石虫, from the game data.
    MHSLIMCLIP = 28 => "mhslimclip";
    /// 奥术 applies an additive RES modifier only. The damage pipeline clamps RES at zero.
    ARCANERES = 29 => "arcaneres";
    /// Restrict the Arcane rider to HP damage, excluding elemental gauge gain.
    ARCANEHP = 30 => "arcanehp";
    /// Solo waves and mid-fight summons (leaders included) under SH_ENEMY_BUFFS: no ×1.3 move speed from round 3 unless the round's real effect list holds 急行军.
    /// SH_SOLO_MOVE=training instead keeps the solo-20 training speed on V3_1_1 and V3_1_2, independent of the base table.
    SOLOMOVE = 31 => "solomove";
    /// Use the normal ranged selector for 鸿雪, including her S2.
    SNOWTARGET = 32 => "snowtarget";
    /// Bind the operator’s preplaced vehicle and its deploy state in sim/content/kits/mitm.rs.
    MITMPIECE = 33 => "mitmpiece";
    /// Install the enemy_10196_ubba encounter ability from sim/content/encounters.rs.
    UBBA = 34 => "ubba";
    /// Install the enemy_1413_mmstck knight encounter ability from sim/content/encounters.rs.
    MMSTCK = 35 => "mmstck";
    /// Reuse an owned, undeployed machine token in sim/content/kits/batch_b/robrta.rs.
    ROBRTAPIECE = 36 => "robrtapiece";
    /// Account for timed skill introduction frames as complete simulation steps in sim/skills.rs.
    SKILLINTRO = 37 => "skillintro";
    /// Use the attack clip and hit frame for supported ally attacks in sim/windup.rs.
    STRIKECLIP = 38 => "strikeclip";
    /// An elite merged from several deployed copies takes the tile with the highest row, then the highest column (seen on the
    /// device), in player/acquire.rs. The reference takes the lowest column, then the highest row.
    MERGETILE = 39 => "mergetile";
}

/// the real start pool for `single` (one seat's pool) and n seats with SH_REAL_FIXES=poolextra, else None
pub fn pool_extra(single: f64, n: usize) -> Option<f64> {
    if on(POOLEXTRA) && single.is_finite() && single > 0.0 {
        Some((single * (100.0 * n as f64 + 1.0) / 100.0).floor())
    } else {
        None
    }
}

/// game seconds per real second of the leader fight under `bossclock`
pub const BOSS_CLOCK_SCALE: f64 = 1.5;

#[cfg(feature = "audit-switches")]
fn mask() -> u64 {
    static MASK: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MASK.get_or_init(|| GROUP.parse(&std::env::var(GROUP.variable).unwrap_or_default()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SoloMove { Table, Recorded, Training }

fn solo_move() -> SoloMove {
    static VALUE: std::sync::OnceLock<SoloMove> = std::sync::OnceLock::new();
    *VALUE.get_or_init(|| {
        let choice = std::env::var("SH_SOLO_MOVE").ok();
        if choice.as_deref() == Some("training") { return SoloMove::Training; }
        #[cfg(feature = "audit-switches")]
        let recorded = mask() & SOLOMOVE != 0;
        #[cfg(not(feature = "audit-switches"))]
        let recorded = match choice.as_deref() {
            Some("0") => false,
            Some("1") => true,
            Some(_) => panic!("SH_SOLO_MOVE expects 0, 1 or training"),
            None => {
                // Preserve the explicit -solomove opt-out of older launch scripts.
                let v = std::env::var("SH_REAL_FIXES").unwrap_or_default();
                v.split(',').map(str::trim).rev()
                    .find(|s| matches!(*s, "all" | "solomove" | "-solomove"))
                    != Some("-solomove")
            }
        };
        if recorded { SoloMove::Recorded } else { SoloMove::Table }
    })
}

/// is the fix `bit` (STORM, …) on
#[inline]
pub fn on(bit: u64) -> bool {
    #[cfg(feature = "audit-switches")]
    let enabled = mask();
    #[cfg(not(feature = "audit-switches"))]
    let enabled = ALL;
    bit & (enabled & !SOLOMOVE) != 0 || (bit & SOLOMOVE != 0 && solo_move() == SoloMove::Recorded)
}

/// SH_REAL_TRACE=<file> (verification only): the call sites of these fixes append one JSON line per event (both with the fix on
/// and off), tagged with the battle's seed / round / kind. Recording only reads the battle: games are the same with or without it.
fn trace_file() -> &'static Option<std::sync::Mutex<std::fs::File>> {
    static F: std::sync::OnceLock<Option<std::sync::Mutex<std::fs::File>>> =
        std::sync::OnceLock::new();
    F.get_or_init(|| {
        let p = std::env::var("SH_REAL_TRACE")
            .ok()
            .filter(|s| !s.is_empty())?;
        Some(std::sync::Mutex::new(
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&p)
                .unwrap_or_else(|e| panic!("SH_REAL_TRACE {}: {}", p, e)),
        ))
    })
}
#[inline]
pub fn trace_on() -> bool {
    trace_file().is_some()
}
/// append `v` with the battle's seed, round, kind and time
pub fn trace(b: &crate::sim::Battle, mut v: serde_json::Value) {
    use std::io::Write;
    let f = match trace_file() {
        Some(f) => f,
        None => return,
    };
    if let Some(o) = v.as_object_mut() {
        o.insert("seed".into(), b.seed.into());
        o.insert("r".into(), b.round.into());
        o.insert("kind".into(), b.kind.clone().into());
        o.insert(
            "t".into(),
            serde_json::json!((b.time * 1000.0).round() / 1000.0),
        );
    }
    if let Ok(mut f) = f.lock() {
        let _ = writeln!(f, "{}", v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_includes_training_fixes_with_individual_opt_out() {
        let parse = |value: &str| GROUP.parse(value);
        let all = parse("all");
        for patch in GROUP.patches {
            let opt_out = format!("all,-{}", patch.name);
            assert_eq!(parse(&opt_out), all & !patch.bit);
        }
        // Old training launchers opt out of motion only.
        assert_eq!(
            parse("all,-solomove") & (BOSSCLOCK | BOSSSTEP | FIXEDSTEP),
            BOSSCLOCK | BOSSSTEP | FIXEDSTEP
        );
        assert_eq!(parse("all,-bossclock"), all & !BOSSCLOCK);
        assert_eq!(parse("all,-bossclock,bossclock"), all);
        assert_eq!(parse("bossclock"), BOSSCLOCK);
        assert_eq!(parse(""), 0);
        assert_eq!(parse("all,-poolextra"), all & !POOLEXTRA);
        assert_eq!(parse("all,-childexcl"), all & !CHILDEXCL);
        assert_eq!(
            parse("nsbomb,mhslim,mirrortarget,mhslimclip"),
            NSBOMB | MHSLIM | MIRRORTARGET | MHSLIMCLIP
        );
        assert_eq!(parse("all,-snowtarget"), all & !SNOWTARGET);
        assert_eq!(parse("all,-solomove"), all & !SOLOMOVE);
        assert_eq!(parse("all,-arcanehp"), all & !ARCANEHP);
        assert_eq!(parse("all,-arcaneres"), all & !ARCANERES);
    }
}
