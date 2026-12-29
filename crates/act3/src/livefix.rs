//! Prep-end bond layer rules calibrated from recorded game positions.
//! Standard builds enable all rules. Only the audit-switches feature reads
//! SH_LIVE_LAYERS, where an empty mask selects the old behavior.

crate::fixes::declare! { u32, PrepLayers, "SH_LIVE_LAYERS";
    /// `difflv`: 维娜·维多利亚's 「场上每有一名不同阶的【维多利亚】干员，使已激活的【维多利亚】【奇迹】层数+2」 counts the distinct tiers of
    /// the board's 维多利亚 operators only (the first bond of bbStr.bond) and gives that count × multi to each listed bond; off,
    /// each listed bond counts its own members' tiers (奇迹 then counts 复奏 / 云迹 too) — effects/layers.rs SERVER_ADD_BOND_METHOD
    DIFFLV = 0 => "difflv";
    /// `toplayer`: the 休整期结束时 traits run in the real game's piece order — the 整备区 first (slot 0 → 9), then the board row by row
    /// from the lowest row, left to right (the server's position code ascending) — and 夏栎 / 星源's 「使当前已激活且层数最多的盟约层数
    /// +N」 breaks a tie by the board in that order (the first bond met); off, the board first (top row first) then the 整备区, a tie
    /// to the earlier bond id — effects/garrisons.rs run_garrisons (onPrepEnd), SERVER_ADD_BOND_ACTIVATED_MOST_LAYER
    TOPLAYER = 1 => "toplayer";
}

#[cfg(feature = "audit-switches")]
fn mask() -> u32 {
    static MASK: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MASK.get_or_init(|| GROUP.parse(&std::env::var(GROUP.variable).unwrap_or_default()) as u32)
}

// Only these documented rule differences can be disabled during a diagnostic
// replay. Never include client timing or any other patch family here.
#[cfg(test)]
const REFERENCE_LAYERS_MASK: u32 = DIFFLV | TOPLAYER;

#[cfg(test)]
pub(crate) fn active_layer_deviations() -> Vec<&'static str> {
    GROUP
        .patches
        .iter()
        .filter(|p| p.bit as u32 & REFERENCE_LAYERS_MASK != 0 && on(p.bit as u32))
        .map(|p| p.name)
        .collect()
}

// A parity replay may temporarily reproduce the JS rules. Only these two
// evidence-backed deviations can be disabled, and only on this test thread.
#[cfg(test)]
thread_local! {
    static REFERENCE_LAYERS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn with_reference_layers<T>(replay: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            REFERENCE_LAYERS.set(self.0);
        }
    }
    let _restore = Restore(REFERENCE_LAYERS.replace(true));
    replay()
}

/// is the fix `bit` (DIFFLV, …) on
#[inline]
pub fn on(bit: u32) -> bool {
    #[cfg(test)]
    let bit = if REFERENCE_LAYERS.get() {
        bit & !REFERENCE_LAYERS_MASK
    } else {
        bit
    };
    #[cfg(feature = "audit-switches")]
    {
        mask() & bit != 0
    }
    #[cfg(not(feature = "audit-switches"))]
    {
        bit & ALL != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::realfix::{self, timing::boss_time_scale};

    #[test]
    fn layer_override_leaves_device_clock_alone() {
        let rules = serde_json::json!({"timeScale": 2.0});
        let layers = active_layer_deviations();
        let scale = if realfix::on(realfix::BOSSCLOCK) {
            1.5
        } else {
            2.0
        };
        #[cfg(not(feature = "audit-switches"))]
        assert_eq!(scale, 1.5);
        with_reference_layers(|| {
            assert!(!on(DIFFLV | TOPLAYER));
            assert!(active_layer_deviations().is_empty());
            assert_eq!(boss_time_scale(&rules, true), scale);
            assert_eq!(boss_time_scale(&rules, false), 2.0);
        });
        assert_eq!(active_layer_deviations(), layers);
    }
}
