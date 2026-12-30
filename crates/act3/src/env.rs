//! Solo match driver. The runner owns the live callbacks and the current
//! RoundState doubles as the replay checkpoint.
use crate::data::Data;
use crate::econ::cands::{Act, Cand, Ctx};
use crate::econ::encode::St;
use crate::econ::gains::Gains;
use crate::econ::score::{Score, ScoreOut};
use crate::econ::tabs::Tabs;
use crate::game::{Dir, Game, Key};
use crate::rng::ImulLcg;
use crate::teach::TeachRng;
use serde_json::{json, Value};

#[cfg(feature = "legacy-tools")]
use crate::{econ::policy::Policy, rng::DoubleLcg};
#[cfg(feature = "legacy-tools")]
mod branches;
#[cfg(feature = "legacy-tools")]
mod legacy;
#[cfg(feature = "legacy-tools")]
pub(crate) use legacy::decide;
#[cfg(feature = "legacy-tools")]
pub use legacy::{net_override, rand_eps, set_net_override, set_rand_eps};

mod combat;
mod detail;
mod layout;
pub(crate) mod prep;
mod report;
mod round;
mod setup;
pub use detail::{act_detail, detail_on, round_detail};
use report::Report;

pub struct Shared {
    pub d: Data,
    pub tabs: Tabs,
    pub score: Score,
    pub gains: Gains,
    #[cfg(feature = "legacy-tools")]
    pub policy: Option<Policy>,
    #[cfg(feature = "legacy-tools")]
    /// the attention net (stronghold-rl econ/full/attn; a net whose spec says "kind": "attn") in place of `policy`
    pub attn: Option<crate::econ::attn::AttnNet>,
    /// ECON_DIY=1: the 选择自编 candidate table and the composed 自选 records of this data version (crate::diy)
    pub diy: Option<&'static crate::diy::DiyTable>,
}
impl Shared {
    pub fn load(net: Option<&str>) -> Shared {
        Shared::load_mode(net, "mode_single_20")
    }
    /// the shared tables for a mode (联合模拟: ECON_MODE=mode_multi_abyss, crate::coop)
    pub fn load_mode(net: Option<&str>, mode: &str) -> Shared {
        let mut d = Data::load(&crate::data::version_dir(), mode);
        // ECON_DIY=1: the table lives for the process (the seat's data view hands out 'static records)
        let diy = if std::env::var("ECON_DIY").map(|v| v == "1").unwrap_or(false) {
            Some(&*Box::leak(Box::new(crate::diy::DiyTable::load(&mut d))))
        } else {
            None
        };
        let tabs = Tabs::load(&d);
        let score = Score::load(&tabs);
        let gains = Gains::load(&d);
        #[cfg(not(feature = "legacy-tools"))]
        {
            assert!(
                net.is_none(),
                "loading an economy net requires legacy-tools"
            );
            Shared {
                d,
                tabs,
                score,
                gains,
                diy,
            }
        }
        #[cfg(feature = "legacy-tools")]
        {
            let is_attn = net
                .map(crate::econ::attn::AttnNet::is_attn)
                .unwrap_or(false);
            let attn = if is_attn {
                net.map(crate::econ::attn::AttnNet::load)
            } else {
                None
            };
            if let Some(a) = &attn {
                if a.dyn_w != crate::econ::cands::dyn_w() {
                    panic!("{}: the attention net reads {} dyn features, the candidates carry {} (ECON_MORPHFEAT)", net.unwrap(), a.dyn_w, crate::econ::cands::dyn_w());
                }
            }
            // ECON_INFER_SOCK: the forward goes to the GPU server (crate::econ::remote); the CPU copy stays for the core-group values
            if let Some(a) = &attn {
                crate::econ::remote::init(net.unwrap(), a.dyn_w);
            }
            let policy = if is_attn {
                None
            } else {
                net.map(|p| Policy::load(p, &tabs.vocab))
            };
            Shared {
                d,
                tabs,
                score,
                gains,
                policy,
                attn,
                diy,
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Cfg {
    pub greedy: bool,
    pub phi: f64,
    pub no_hunt: bool,
    pub hard_ban: f64,
    pub salt: f64,
    pub trace: bool,
    /// ECON_TEACH=1: teacher2's placement labels (crate::teach); `teach_battles` keeps every teacher battle for diffing
    pub teach: Option<crate::teach::TeachCfg>,
    pub teach_battles: bool,
    /// ECON_REAL=1: real battles (no battle-skip rules), the match played out; R = real_scale × (FA + HC)
    pub real: bool,
    pub real_scale: f64,
    /// ECON_REAL=1 + ECON_REAL_TB_MODE linear | inverse (stronghold-rl 4ff7abd): `real` also carries the leader fights'
    /// kill time on the in-game countdown (faSec / faRem / hcSec / hcRem); off: `real` as before
    pub real_tb: bool,
    /// ECON_REAL + ECON_PICK: the scorer picker after the layout (boss rounds, or every round with ECON_REAL_PICK=all)
    pub pick: Option<crate::teach::PickCfg>,
    /// ECON_GEN (with ECON_REAL=1): the generator servers pick the layout; ECON_PICK is then ignored
    pub gen: Option<crate::placement::generator::GenCfg>,
    /// ECON_LINEUP14=1 (with ECON_REAL=1; stronghold-rl c6cd510): `real.l14`, the compact lineup at the end of the round-14 prep,
    /// and real.lp [round, LP, shop level, fielded, cap, active layers at the fight]
    pub l14: bool,
    /// ECON_DIY=1: the policy decides the 选择自编 bring (crate::diy); needs a widened net (13 types, the 62-column block)
    pub diy: bool,
    /// ECON_BAND at BAND_DRAFT (default band_bonus 复奏), validated against the loaded mode.
    pub band: String,
    /// the core bond whose briefing group is kept (None: SH_CORE_GROUP, else group 0)
    pub core: Option<String>,
}

impl Cfg {
    /// the switches of env.sh / train_env.sh
    pub fn from_env(greedy: bool) -> Cfg {
        Self::configured(greedy, true)
    }

    /// A seat supplying its own policy must never initialize the process's generator.
    pub fn for_seat() -> Cfg {
        Self::configured(false, false)
    }

    fn configured(greedy: bool, legacy_placement: bool) -> Cfg {
        let on = |k: &str| std::env::var(k).map(|v| v == "1").unwrap_or(false);
        let num = |k: &str, d: f64| {
            std::env::var(k)
                .ok()
                .filter(|s| !s.is_empty())
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(d)
        };
        let real = on("ECON_REAL");
        let gen = if real && legacy_placement {
            crate::placement::generator::GenCfg::from_env()
        } else {
            None
        };
        Cfg {
            greedy,
            phi: num("ECON_PHI", 0.5),
            no_hunt: std::env::var("ECON_NOHUNT")
                .map(|v| v != "0")
                .unwrap_or(true),
            hard_ban: num("ECON_HARDBAN", 0.0),
            salt: num("ECON_SALT", 0.0),
            trace: false,
            teach: if !real && on("ECON_TEACH") {
                Some(crate::teach::TeachCfg::from_env())
            } else {
                None
            },
            teach_battles: on("SH_TEACH_BATTLES"),
            real,
            real_scale: num("ECON_REAL_SCALE", 10.0),
            real_tb: real
                && ["linear", "inverse"].contains(
                    &std::env::var("ECON_REAL_TB_MODE")
                        .unwrap_or_default()
                        .trim()
                        .to_lowercase()
                        .as_str(),
                ),
            pick: if real && legacy_placement && gen.is_none() {
                crate::teach::PickCfg::from_env()
            } else {
                None
            },
            gen,
            l14: real && on("ECON_LINEUP14"),
            diy: on("ECON_DIY"),
            band: std::env::var("ECON_BAND")
                .ok()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| DEFAULT_BAND.to_string()),
            core: None,
        }
    }
}

/// V3_1_1 compatibility snapshot for clients that import the extension before
/// loading data. Never gate the simulator on this list. Use Data::playable_bands
/// for the active version and mode, and strategy_ids.json for policy tokens.
pub const PORTED_BANDS: [&str; 60] = [
    "band_amedic",
    "band_amiya",
    "band_bond",
    "band_bonus",
    "band_breakaway",
    "band_cannot",
    "band_clementia",
    "band_closeout",
    "band_copy",
    "band_damaztic",
    "band_dance",
    "band_ducklord",
    "band_egir",
    "band_emperor",
    "band_equipment",
    "band_evolve",
    "band_fang",
    "band_fund",
    "band_gain",
    "band_harold",
    "band_high",
    "band_iberia",
    "band_ioleta",
    "band_jenga",
    "band_jesica",
    "band_kazimier",
    "band_kjerag",
    "band_kjerag2",
    "band_lethania",
    "band_limit",
    "band_lmlee",
    "band_mech",
    "band_mess",
    "band_mlynar",
    "band_pepe",
    "band_pith",
    "band_prepfin",
    "band_price",
    "band_pudd",
    "band_qalaisa",
    "band_random",
    "band_rich",
    "band_sargon",
    "band_sarkazb",
    "band_sell",
    "band_shield",
    "band_siracusa",
    "band_smith",
    "band_substitute",
    "band_support",
    "band_survive",
    "band_takecare",
    "band_transfer",
    "band_treasure",
    "band_upgrade",
    "band_ursus",
    "band_victoria",
    "band_weakness",
    "band_yan",
    "band_yan2",
];
/// env_full.mjs ECON_BAND default
pub const DEFAULT_BAND: &str = "band_bonus";

pub struct Step {
    pub obs: Vec<f32>,
    pub cands: Vec<Cand>,
    pub a: i16,
    pub logp: f32,
    pub value: f32,
    pub round: i16,
    pub phi: f32,
    /// SH_TOK=1: the decision's tokens (crate::econ::tokens) and the policy's candidate logits (0 for a single candidate)
    pub tok: Option<Box<crate::econ::tokens::Toks>>,
    pub lg: Vec<f32>,
}
pub struct GameOut {
    pub seed: u32,
    pub hard_ban: bool,
    pub rounds: i64,
    pub scores: Vec<(i64, f64, f64, f64, f64)>,
    pub err: Option<String>,
    pub bounty: f64,
    pub steps: Vec<Step>,
    pub trace: Vec<String>,
    pub obs_dim: usize,
    /// ECON_TEACH: the labelled states (without `match`), the lpTrack, the teacher battles (JSON lines)
    pub pdata: Vec<Value>,
    pub lp_track: Vec<(i64, f64, f64)>,
    pub teach: Vec<String>,
    /// ECON_TEACH: the games[] entry's `fin` (JSON) and the last scored round of R / final (the leader round)
    pub fin: Option<String>,
    pub score_cut: Option<i64>,
    /// ECON_REAL: the games[] entry's `real` (JSON) and R
    pub real: Option<String>,
    pub r_real: Option<f64>,
    /// the seat's strategy (games[].band)
    pub band: String,
    /// ECON_DIY: the games[] entry's `diy` { picks, steps, draws?, stock }
    pub diy: Option<Value>,
    /// SH_HC_BRANCH: the Hidden Core branches (None: the game did not reach that round's start, or no branching)
    pub branches: Option<Branches>,
    /// SH_DETAIL=1: the per-round records (round_detail + the fight's outcome) of the game's own path
    pub detail: Vec<Value>,
}
/// SH_HC_BRANCH: the match copied at the Hidden Core round's start and played on against other hidden cores. `steps` holds the
/// trunk (`trunk_n` steps), the game's own hidden core to the end (through `prim_n`), then each extra branch's steps.
pub struct Branches {
    pub trunk_n: usize,
    pub prim_n: usize,
    pub hc0: String,
    pub w0: f64,
    pub extra: Vec<BranchOut>,
}
/// one extra branch: its hidden core, weight, first step (index into GameOut.steps), steps and `real` record (the whole
/// match's, as if this had been the game's hidden core)
pub struct BranchOut {
    pub hc: String,
    pub w: f64,
    pub start: usize,
    pub n: usize,
    pub real: String,
    pub detail: Vec<Value>,
}
/// The replay origin is normally before round-start hooks. Imported preps have already run them.
#[derive(Clone, Copy, Default)]
enum RoundEntry {
    #[default]
    Start,
    ImportedPrep {
        keep_layout: bool,
    },
}

pub use crate::battle::sim_ctx;

/// replay hooks for differential testing: forced actions / layouts from a JS trace
pub struct Replay {
    pub actions: Vec<usize>,
    pub layouts: Vec<Vec<(u32, Key, Dir)>>,
    pub use_actions: bool,
    pub use_layouts: bool,
}

/// the layout-evaluation server's state capture (crate::serve): called at the teacher's points of an ECON_TEACH game —
/// every sampled normal round (trnd < pn, board not empty) and every leader round with a board (the Final Assault's LP
/// possibly set low first, as the teacher does) — with the prep-end Game, the round's wave, the kind (None = normal,
/// Some(hidden)) and the LP set; the teacher's hill-climb is skipped and the leader fights use the vanilla layout
pub type CaptureFn<'a, 'd> =
    &'a mut dyn FnMut(&Game<'d>, &crate::waves::field::WaveJs, Option<bool>, Option<f64>);
/// SH_NO_AUTOSELL=1 (2026-12-13): no automatic sale of the weakest 整备区 piece at the prep end when the 整备区 is full (the
/// real game keeps it full); off = env_full's rule
pub(crate) fn no_autosell() -> bool {
    static C: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *C.get_or_init(|| {
        std::env::var("SH_NO_AUTOSELL")
            .map(|v| v == "1")
            .unwrap_or(false)
    })
}
#[cfg(feature = "legacy-tools")]
pub fn run_game(sh: &Shared, cfg: &Cfg, seed: u32, replay: Option<&Replay>) -> GameOut {
    run_game_cap(sh, cfg, seed, replay, None)
}
#[cfg(feature = "legacy-tools")]
/// run_game with a state capture (the teacher must be on: cfg.teach; its pn / boss_low_lp drive the sampling)
pub fn run_game_cap<'d>(
    sh: &'d Shared,
    cfg: &Cfg,
    seed: u32,
    replay: Option<&Replay>,
    capture: Option<CaptureFn<'_, 'd>>,
) -> GameOut {
    run_game_seat(sh, cfg, seed, replay, capture, None, None)
}
/// Everything required to replay a round. The game and the auxiliary RNG streams travel
/// together on save/load and when an alternate Hidden Core is played from the same position.
#[derive(Clone)]
pub struct RoundState<'d> {
    entry: RoundEntry,
    pub(crate) r: i64,
    pub(crate) g: Game<'d>,
    hard_ban: bool,
    wrs: ImulLcg,
    #[cfg(feature = "legacy-tools")]
    rs: DoubleLcg,
    trnd: TeachRng,
    st: St,
    last_score: Option<ScoreOut>,
    dec_n: usize,
    layout_n: usize,
    scores: Vec<(i64, f64, f64, f64, f64)>,
    phi: f64,
    team_lp: f64,
    outcome: Option<Outcome>,
    report: Report,
}

#[derive(Clone, Copy)]
struct Outcome {
    win: bool,
    hidden: bool,
    cleared: bool,
}

/// Resources owned by the worker for one invocation. These are never stored in a seat snapshot.
/// In particular, an inference backend, the simulation context and callbacks stay on this thread.
struct Session<'d, 'a, 'capture, 'seat> {
    sh: &'d Shared,
    cfg: &'a Cfg,
    seed: u32,
    replay: Option<&'a Replay>,
    capture: Option<CaptureFn<'capture, 'd>>,
    seat: Option<&'seat mut dyn crate::seat::Seat<'d>>,
    sim: Option<std::rc::Rc<crate::battle::SimCtx>>,
    teacher: Option<crate::teach::Teacher>,
    #[cfg(feature = "legacy-tools")]
    policy: legacy::Inputs,
    #[cfg(feature = "legacy-tools")]
    stake: Option<Stake>,
    obs_dim: usize,
    steps: Vec<Step>,
    tr: Vec<String>,
    err: Option<String>,
    pdata: Vec<Value>,
    lp_track: Vec<(i64, f64, f64)>,
}

#[cfg(feature = "legacy-tools")]
#[derive(Default)]
struct Stake {
    tally: crate::stake::Tally,
    out: Option<crate::stake::StakeOut>,
    gain: crate::stake::Gains,
}

impl<'d> RoundState<'d> {
    fn new(sh: &'d Shared, cfg: &Cfg, seed: u32, start: Option<&Value>) -> Self {
        let mut g = Game::new(&sh.d, seed);
        g.loadout = sh
            .tabs
            .loadout
            .iter()
            .map(|(&c, &(s, ref m))| (c, s, m.clone()))
            .collect();
        g.loadout.sort_by_key(|x| x.0);
        g.wrs_s = (seed ^ 0x27d4_eb2f).wrapping_mul(2_246_822_519) ^ 0x9e37_79b9;
        g.real_battles = cfg.real;
        let (hard_ban, core_rec) = setup::setup(&mut g, sh, cfg, seed, start);
        Self {
            entry: RoundEntry::Start,
            r: 1,
            hard_ban,
            wrs: ImulLcg { s: g.wrs_s },
            #[cfg(feature = "legacy-tools")]
            rs: DoubleLcg {
                s: crate::jsmath::to_u32(seed as f64 * 2_654_435_761.0)
                    ^ (cfg.salt as i64 as i32 as u32).wrapping_mul(0x9e37_79b1),
            },
            trnd: TeachRng::new(seed),
            g,
            st: St::default(),
            last_score: None,
            dec_n: 0,
            layout_n: 0,
            scores: Vec::new(),
            phi: 0.0,
            team_lp: 0.0,
            outcome: None,
            report: Report {
                core_rec,
                ..Report::default()
            },
        }
    }

    fn configure_start(
        &mut self,
        run: &mut Session<'d, '_, '_, '_>,
        fresh: bool,
        start: Option<&Value>,
    ) {
        if fresh && run.cfg.diy && start.and_then(|v| v.get("screen")).is_none() {
            self.select_operators(run, start.and_then(|v| v.get("diy")));
        }
        if let Some(edit) = start {
            // A screen replaces the seat as a whole, never mixed with piece edits.
            let setup;
            let edit = if let Some(screen) = edit.get("screen") {
                assert!(fresh && crate::seat::mid(edit) && edit["round"].is_i64()
                    && edit["round"] == screen["match"]["round"]
                    && edit.as_object().unwrap().keys().all(|k| matches!(k.as_str(), "screen" | "round" | "mid" | "st" | "keep")),
                    "start.screen: expected a fresh mid-prep screen with matching round");
                setup = serde_json::json!({"mid": true, "round": edit["round"]});
                &setup
            } else { edit };
            self.r = crate::seat::apply_start(&mut self.g, &run.sh.d, self.r, fresh, edit)
                .unwrap_or_else(|e| panic!("{e}"));
            self.g.wrs_s = self.wrs.s;
        }
    }

    fn select_operators(&mut self, run: &mut Session<'d, '_, '_, '_>, given: Option<&Value>) {
        let tab = run.sh.diy.expect("ECON_DIY=1 without the 自选 table");
        let mut bring = crate::diy::BringSt {
            tier: 5,
            picks: vec![],
            used_owned: vec![],
            off: self.g.diy_off(),
            tab,
        };
        let mut counts = Vec::new();
        if let Some(given) = given {
            self.g
                .diy_given(&run.sh.tabs, &mut bring, given)
                .unwrap_or_else(|e| panic!("{e}"));
        } else {
            for tier in crate::diy::DIY_TIERS {
                if !crate::diy::tier_on(tier) {
                    continue;
                }
                bring.tier = tier;
                loop {
                    let cands = self.g.diy_candidates(&run.sh.tabs, &bring);
                    if cands.len() == 1 {
                        break;
                    }
                    let ctx = self.g.cctx(&run.sh.tabs);
                    let k = self.choose(run, &ctx, "diy", &cands, Some(&bring));
                    counts.push(cands.len());
                    let Act::Diy(ti, ci) = cands[k].act else {
                        break;
                    };
                    bring.push(&run.sh.d, ti, ci);
                }
            }
        }
        self.report.diy_out = Some((self.g.diy_apply(&bring), counts));
    }

    fn choose(
        &mut self,
        run: &mut Session<'d, '_, '_, '_>,
        ctx: &Ctx,
        phase: &str,
        cands: &[Cand],
        _bring: Option<&crate::diy::BringSt>,
    ) -> usize {
        if let Some(seat) = run.seat.as_deref_mut() {
            self.dec_n += 1;
            if cands.len() == 1 {
                return 0;
            }
            let score = self
                .last_score
                .as_ref()
                .map(|s| (s.total, s.dmg, s.surv, s.pen));
            let tokens = self
                .g
                .tokens(&run.sh.tabs, ctx, &self.st, phase, score, cands);
            return seat.choose(&self.g, phase, tokens, cands);
        }
        #[cfg(feature = "legacy-tools")]
        return legacy::decide(
            &mut self.g,
            run.sh,
            run.cfg,
            ctx,
            phase,
            cands,
            &mut run.policy.ec,
            &self.st,
            self.last_score.as_ref(),
            run.policy.bans,
            run.policy.diy,
            _bring,
            run.obs_dim,
            &mut run.policy.fwd,
            &mut self.rs,
            &mut run.steps,
            self.phi,
            &mut run.tr,
            &mut self.dec_n,
            run.replay,
        );
        #[cfg(not(feature = "legacy-tools"))]
        panic!("economy decisions require a seat or the legacy-tools feature");
    }
}

impl<'d, 'a, 'capture, 'seat> Session<'d, 'a, 'capture, 'seat> {
    fn new(
        sh: &'d Shared,
        cfg: &'a Cfg,
        seed: u32,
        replay: Option<&'a Replay>,
        capture: Option<CaptureFn<'capture, 'd>>,
        seat: Option<&'seat mut dyn crate::seat::Seat<'d>>,
        state: &RoundState<'d>,
    ) -> Self {
        let g = &state.g;
        let base = g.obs_base_size() + Game::extra_size(&sh.tabs);
        #[cfg(feature = "legacy-tools")]
        let (policy, obs_dim) = legacy::Inputs::new(sh, cfg, g, base);
        #[cfg(not(feature = "legacy-tools"))]
        let obs_dim = base;
        #[cfg(feature = "legacy-tools")]
        let stake = (cfg.real
            && crate::stake::on()
            && cfg.teach.is_none()
            && replay.is_none()
            && seat.is_none())
        .then(Stake::default);
        let disabled: Vec<_> = g.disabled_bonds.iter().map(|b| &sh.d.bond(*b).id).collect();
        Self {
            sh,
            cfg,
            seed,
            replay,
            capture,
            seat,
            obs_dim,
            sim: (cfg.teach.is_some() || cfg.real).then(sim_ctx),
            teacher: cfg
                .teach
                .clone()
                .map(|c| crate::teach::Teacher::new(c, cfg.teach_battles)),
            #[cfg(feature = "legacy-tools")]
            policy,
            #[cfg(feature = "legacy-tools")]
            stake,
            tr: vec![json!({"ev":"setup", "disabled":disabled}).to_string()],
            steps: Vec::new(),
            pdata: Vec::new(),
            lp_track: Vec::new(),
            err: None,
        }
    }

    fn skip_battle(&self, _round: i64) -> bool {
        #[cfg(feature = "legacy-tools")]
        return self.stake.is_some() && Some(_round) != self.sh.d.hidden_round();
        #[cfg(not(feature = "legacy-tools"))]
        false
    }
}

/// Run one solo episode, optionally resuming a snapshot or importing a prep.
/// A snapshot owns all replayable state. The worker supplies callbacks on every invocation.
pub fn run_game_seat<'d>(
    sh: &'d Shared,
    cfg: &Cfg,
    seed: u32,
    replay: Option<&Replay>,
    capture: Option<CaptureFn<'_, 'd>>,
    seat: Option<&mut dyn crate::seat::Seat<'d>>,
    from: Option<crate::seat::From<'d>>,
) -> GameOut {
    let _view = crate::diy::ViewGuard::new();
    let _blend = crate::sim::enemy_schedule::BlendGuard::new(seed);
    let crate::seat::From { state, start } = from.unwrap_or(crate::seat::From {
        state: None,
        start: None,
    });
    let fresh = state.is_none();
    let mut state = match state {
        Some(state) => {
            if let Some(diy) = &state.g.diy {
                crate::diy::restore_view(diy);
            }
            state
        }
        None => RoundState::new(sh, cfg, seed, start.as_ref()),
    };
    let mut run = Session::new(sh, cfg, seed, replay, capture, seat, &state);
    state.configure_start(&mut run, fresh, start.as_ref());
    let mut import = start.as_ref().filter(|v| crate::seat::mid(v));
    let mut last = sh.d.boss_round();
    if run.sim.is_some() {
        last = last.max(sh.d.hidden_round().unwrap_or(last));
    }

    #[cfg(feature = "legacy-tools")]
    let mut alternate = None;
    for round in state.r..=last {
        state.r = round;
        #[cfg(feature = "legacy-tools")]
        if Some(round) == sh.d.hidden_round() {
            alternate = branches::Plan::capture(&run, &state);
        }
        if !state.play_round(&mut run, import.take()) {
            break;
        }
    }
    // A capped rollout carries round details, never a fabricated terminal outcome.
    let real = if state.outcome.is_none() && run.seat.as_deref().is_some_and(|seat| seat.max_rounds().is_some()) {
        (None, None)
    } else { state.real_output(&run) };
    #[cfg(feature = "legacy-tools")]
    let branches = alternate.map(|plan| plan.play(&mut run));
    #[cfg(not(feature = "legacy-tools"))]
    let branches = None;
    state.finish(run, real, branches)
}

pub(crate) fn enemies_now(g: &Game) -> f64 {
    match (&g.wave, &g.boss_wave) {
        (Some(w), _) => w.enemies(),
        (None, Some(b)) => b.enemies(),
        _ => 0.0,
    }
}
