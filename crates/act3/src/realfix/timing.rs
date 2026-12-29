//! The leader countdown, simulation frame duration and movement under a
//! recorded enemy effect schedule are calibrated independently.

use super::{on, BOSSCLOCK, BOSSSTEP, BOSS_CLOCK_SCALE, FIXEDSTEP, SOLOMOVE};
use crate::sim::{BOSS_TICK, LEADER_DT, NORMAL_DT, TICK};
use serde_json::Value;

/// Simulation seconds per real second for a leader countdown and its LP drain.
pub fn boss_time_scale(br: &Value, solo: bool) -> f64 {
    boss_time_scale_for(br["timeScale"].as_f64(), solo && on(BOSSCLOCK))
}

fn boss_time_scale_for(configured: Option<f64>, calibrated: bool) -> f64 {
    if calibrated {
        BOSS_CLOCK_SCALE
    } else {
        configured.filter(|scale| *scale > 0.0).unwrap_or(2.0)
    }
}

/// Duration of one simulation frame. Bosses and Hidden Core share the leader step.
pub(crate) fn battle_tick(kind: &str) -> f64 {
    battle_tick_for(kind, on(BOSSSTEP), on(FIXEDSTEP))
}

pub(crate) fn normal_tick() -> f64 {
    battle_tick_for("normal", false, on(FIXEDSTEP))
}

fn battle_tick_for(kind: &str, boss_step: bool, fixed: bool) -> f64 {
    let leader = boss_step && matches!(kind, "boss" | "hidden");
    match (leader, fixed) {
        (true, true) => LEADER_DT,
        (true, false) => BOSS_TICK,
        (false, true) => NORMAL_DT,
        (false, false) => TICK,
    }
}

/// The training import used 1.3 where the pinned V3_1_1 and V3_1_2 data use 1.
/// Replace only neutral speed. Custom multipliers and already adjusted tables
/// must be left intact, including when boss rules come from a separate bundle.
pub(crate) fn training_speed(d: &crate::data::Data, round: i64, table: f64) -> f64 {
    if super::solo_move() != super::SoloMove::Training {
        return table;
    }
    training_speed_for(d.config["version"]["id"].as_str(), &d.mode_id, round, table)
}

fn training_speed_for(version: Option<&str>, mode: &str, round: i64, table: f64) -> f64 {
    if matches!(version, Some("act3autochess@V3_1_1" | "act3autochess@V3_1_2"))
        && mode == "mode_single_20"
        && (3..=15).contains(&round)
        && table == 1.0
    {
        1.3
    } else {
        table
    }
}

/// In solo 20 the table's 1.3 bonus represents 急行军. Keep it when the
/// recorded list includes that effect, or when calibration is disabled.
pub(crate) fn recorded_speed(mode: &str, march: bool, table: f64) -> f64 {
    recorded_speed_for(mode, march, table, on(SOLOMOVE))
}

fn recorded_speed_for(mode: &str, march: bool, table: f64, calibrated: bool) -> f64 {
    if calibrated && mode == "mode_single_20" && !march && table == 1.3 {
        1.0
    } else {
        table
    }
}

/// A schedule that supplies motion can replace table speed. In solo 20 the
/// opt-out retains table speed while attack-speed effects still apply.
pub(crate) fn use_effect_speed(mode: &str) -> bool {
    mode != "mode_single_20" || on(SOLOMOVE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countdown_uses_configured_scale_or_solo_calibration() {
        assert_eq!(boss_time_scale_for(Some(1.75), false), 1.75);
        assert_eq!(boss_time_scale_for(None, false), 2.0);
        assert_eq!(boss_time_scale_for(Some(0.0), false), 2.0);
        assert_eq!(boss_time_scale_for(Some(2.0), true), 1.5);
    }

    #[test]
    fn multiplayer_countdown_keeps_the_configured_scale() {
        let configured = serde_json::json!({"timeScale": 1.75});
        assert_eq!(boss_time_scale(&configured, false), 1.75);
        if on(BOSSCLOCK) {
            assert_eq!(boss_time_scale(&configured, true), BOSS_CLOCK_SCALE);
        }
    }

    #[test]
    fn countdown_and_frame_duration_are_independent() {
        let simulated = 120.0 * boss_time_scale_for(Some(2.0), true);
        assert_eq!(simulated, 180.0);
        for fixed in [false, true] {
            let normal = battle_tick_for("boss", false, fixed);
            let leader = battle_tick_for("boss", true, fixed);
            assert_eq!((simulated / normal).round(), 5400.0);
            assert_eq!((simulated / leader).round(), 3600.0);
        }
    }

    #[test]
    fn only_leader_fields_use_the_optional_boss_step() {
        for kind in ["boss", "hidden"] {
            assert_eq!(battle_tick_for(kind, true, true), LEADER_DT);
            assert_eq!(battle_tick_for(kind, true, false), BOSS_TICK);
            assert_eq!(battle_tick_for(kind, false, true), NORMAL_DT);
            assert_eq!(battle_tick_for(kind, false, false), TICK);
        }
        for kind in ["normal", "unite"] {
            assert_eq!(battle_tick_for(kind, true, true), NORMAL_DT);
            assert_eq!(battle_tick_for(kind, true, false), TICK);
        }
    }

    #[test]
    fn training_speed_is_versioned_and_never_stacks() {
        let v = Some("act3autochess@V3_1_1");
        let solo = "mode_single_20";
        for round in [3, 14, 15] {
            assert_eq!(training_speed_for(v, solo, round, 1.0), 1.3);
            assert_eq!(training_speed_for(v, solo, round, 1.3), 1.3);
            assert_eq!(training_speed_for(v, solo, round, 1.15), 1.15);
        }
        for round in [1, 2, 16] {
            assert_eq!(training_speed_for(v, solo, round, 1.0), 1.0);
        }
        assert_eq!(training_speed_for(v, "mode_multi_abyss", 3, 1.0), 1.0);
        assert_eq!(
            training_speed_for(Some("act3autochess@V3_1_2"), solo, 3, 1.0),
            1.3
        );
        assert_eq!(training_speed_for(None, solo, 3, 1.0), 1.0);
    }

    #[test]
    fn recorded_speed_only_removes_solo_bonus_without_march() {
        assert_eq!(recorded_speed_for("mode_single_20", false, 1.3, true), 1.0);
        assert_eq!(recorded_speed_for("mode_single_20", true, 1.3, true), 1.3);
        assert_eq!(
            recorded_speed_for("mode_multi_abyss", false, 1.3, true),
            1.3
        );
        assert_eq!(recorded_speed_for("mode_single_20", false, 1.3, false), 1.3);
        assert_eq!(recorded_speed_for("mode_single_20", false, 1.0, true), 1.0);
        assert_eq!(
            recorded_speed_for("mode_single_20", false, 1.15, true),
            1.15
        );
    }
}
