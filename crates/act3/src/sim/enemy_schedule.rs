//! Per-round enemy effects for waves and battle spawns. Each match thread can temporarily
//! select a different schedule when evaluating a harder encounter.
use serde_json::{Map, Value};

/// SH_ENEMY_BLEND=<mode>:<lo>-<hi> controls the per-match curriculum. Each game
/// draws t in [lo, hi] from its seed (BlendGuard, set for the game's thread by env::run_game_cap) and the normal rounds' enemy
/// HP, ATK, move speed and attack-speed multipliers move t of the way (linearly) from this mode's (规程 20) toward <mode>'s (e.g.
/// mode_multi_abyss, 终极模拟). Leader rounds (bossRound and later: the Final Assault and the hidden cores) are unchanged, and so
/// are supplyHp and the other mode's excludeEffect (its five event enemies get the blended multipliers too). Unset: off.
pub(crate) fn blend_cfg() -> &'static Option<(String, f64, f64)> {
    static C: std::sync::OnceLock<Option<(String, f64, f64)>> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        let v = std::env::var("SH_ENEMY_BLEND")
            .ok()
            .filter(|s| !s.is_empty())?;
        let (mode, range) = v.split_once(':').expect("SH_ENEMY_BLEND=<mode>:<lo>-<hi>");
        let (lo, hi) = range
            .split_once('-')
            .map(|(a, b)| (a.parse::<f64>().unwrap(), b.parse::<f64>().unwrap()))
            .unwrap_or_else(|| {
                let x = range.parse::<f64>().unwrap();
                (x, x)
            });
        assert!(
            (0.0..=1.0).contains(&lo) && (lo..=1.0).contains(&hi),
            "SH_ENEMY_BLEND range {}",
            range
        );
        Some((mode.to_string(), lo, hi))
    })
}
thread_local! { static BLEND_T: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) }; }
/// the game's blend position t (SH_ENEMY_BLEND) for this thread while it lives
pub struct BlendGuard;
impl BlendGuard {
    pub fn new(seed: u32) -> BlendGuard {
        let t = match blend_cfg() {
            Some((_, lo, hi)) => {
                let u = (crate::rng::derive_seed(seed, "enemy-blend") as f64) / 4294967296.0;
                lo + (hi - lo) * u
            }
            None => 0.0,
        };
        BLEND_T.with(|b| b.set(t));
        BlendGuard
    }
    /// this thread's t (0 = off)
    pub fn t() -> f64 {
        BLEND_T.with(|b| b.get())
    }
}
impl Drop for BlendGuard {
    fn drop(&mut self) {
        BLEND_T.with(|b| b.set(0.0));
    }
}

/// SH_ENEMY_BUFFS=<file> (the official game's enemy buffs differ from the remake's table): the real game's enemy
/// buffs. The file maps each round to its cumulative global effect list as the official game applies it
/// (`{"rounds": {"1": ["aceffect_enemy_7"], …}}`, a later round without an entry keeps the last listed). An enemy's HP / ATK
/// multiplier includes each listed enemy_attribute_mul buff unless its own enemy_exclude names the enemy.
/// Leaders keep their bloodPoint pool. SH_ENEMY_BUFFS and SH_ENEMY_BLEND are mutually exclusive.
/// Optional `effects` definitions override the installed effects.json. With `"motion": "effects"`,
/// movement and attack speed can also come from the schedule, with the same per-effect exclusions.
#[derive(Default)]
pub(crate) struct Schedule {
    rounds: Vec<(i64, Vec<String>)>,
    effects: Map<String, Value>,
    motion: bool,
}
fn load_buffs(var: &str) -> Option<Schedule> {
    let p = std::env::var(var).ok().filter(|s| !s.is_empty())?;
    let v: Value = serde_json::from_str(
        &std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{} {}: {}", var, p, e)),
    )
    .unwrap_or_else(|_| panic!("{} json", var));
    let mut out: Vec<(i64, Vec<String>)> = v
        .get("rounds")
        .and_then(|r| r.as_object())
        .unwrap_or_else(|| panic!("{}: rounds", var))
        .iter()
        .map(|(k, l)| {
            (
                k.parse::<i64>().expect("round"),
                l.as_array()
                    .expect("list")
                    .iter()
                    .map(|x| x.as_str().expect("effect id").to_string())
                    .collect(),
            )
        })
        .collect();
    out.sort_by_key(|x| x.0);
    let motion = match v.get("motion") {
        None => false,
        Some(m) if m == "effects" => true,
        Some(m) => panic!("{}: motion {}", var, m),
    };
    Some(Schedule {
        rounds: out,
        effects: v
            .get("effects")
            .and_then(|x| x.as_object())
            .cloned()
            .unwrap_or_default(),
        motion,
    })
}
fn real_buffs() -> &'static Option<Schedule> {
    static C: std::sync::OnceLock<Option<Schedule>> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        let b = load_buffs("SH_ENEMY_BUFFS")?;
        assert!(
            blend_cfg().is_none(),
            "SH_ENEMY_BUFFS and SH_ENEMY_BLEND are exclusive"
        );
        Some(b)
    })
}
/// ECON_GEN_LABEL_HARD supplies a second table in the same format. A HardGuard selects
/// it on the current thread when evaluating candidates against stronger enemies.
pub(crate) fn hard_buffs() -> &'static Option<Schedule> {
    static C: std::sync::OnceLock<Option<Schedule>> = std::sync::OnceLock::new();
    C.get_or_init(|| load_buffs("ECON_GEN_LABEL_HARD"))
}
thread_local! { static HARD_ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
/// ECON_GEN_LABEL_HARD's table for this thread while it lives
pub(crate) struct HardGuard;
impl HardGuard {
    pub(crate) fn new() -> HardGuard {
        HARD_ON.with(|h| h.set(true));
        HardGuard
    }
}
impl Drop for HardGuard {
    fn drop(&mut self) {
        HARD_ON.with(|h| h.set(false));
    }
}
/// round r's SH_ENEMY_BUFFS effect list (the thread's ECON_GEN_LABEL_HARD table while a HardGuard lives), None when unset — for
/// the battle side, which multiplies the effects' buffs from its own data (SH_REAL_FIXES=childexcl, sim/content/enemies/helpers.rs)
pub fn real_effect_list(r: i64) -> Option<&'static [String]> {
    Some(
        sched()?
            .rounds
            .iter()
            .rev()
            .find(|(k, _)| *k <= r)
            .map(|(_, l)| l.as_slice())
            .unwrap_or_default(),
    )
}
fn sched() -> Option<&'static Schedule> {
    if HARD_ON.with(|h| h.get()) {
        hard_buffs().as_ref().or(real_buffs().as_ref())
    } else {
        real_buffs().as_ref()
    }
}
/// an effect the buff file defines itself (`"effects"`), before the installed effects.json is asked
pub fn listed_effect(id: &str) -> Option<&'static Value> {
    sched()?.effects.get(id)
}

pub(super) fn motion_enabled() -> bool {
    sched().is_some_and(|s| s.motion)
}
