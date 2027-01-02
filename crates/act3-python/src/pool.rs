// SPDX-License-Identifier: GPL-3.0-or-later
//! Each environment runs the engine on one thread, blocking at decisions to accept actions,
//! save a snapshot or describe the current state.
#[cfg(feature = "native-placement")]
use super::placement::Models;
use super::placement::Policy;
use super::{bad, shared, text, PHASES, SOLO};
use numpy::{ndarray::Array2, IntoPyArray};
use pyo3::{exceptions::PyRuntimeError, prelude::*, types::PyDict};
use serde_json::{json, Value};
#[cfg(feature = "native-placement")]
use std::collections::BTreeMap;
use std::collections::VecDeque;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use stronghold_rs::econ::{cands::{dyn_w, Cand, BONDS}, tokens::{Toks, TF, TI}};
use stronghold_rs::env::{act_detail, round_detail, run_game_seat, Cfg, RoundState};
use stronghold_rs::game::{Game, Plan};
use stronghold_rs::placement::{parse_plan, PlacementProvider};
use stronghold_rs::seat::{From as Origin, Seat, SendState};

type Kept = Arc<Mutex<SendState>>;
#[derive(Clone)]
pub(super) struct Job {
    seed: u32,
    max_rounds: Option<usize>,
    band: String,
    pub(super) core: Option<String>,
    start: Option<String>,
    from: Option<Kept>,
    acts: Vec<usize>,
    pub(super) policy: Policy,
    pub(super) layouts: Vec<Value>,
}

/// A match at a decision: the state at its round's start plus the choices made since.
#[pyclass(frozen)]
pub(super) struct Act3State { job: Job, #[pyo3(get)] round: i64 }

#[pymethods]
impl Act3State {
    /// Accepted placement actions for completed rounds, including fallback reasons.
    #[getter]
    fn layouts(&self) -> Option<String> {
        self.job.policy.replayable().then(|| Value::Array(self.job.layouts.clone()).to_string())
    }
}

/// raised through the game loop to leave a match early
pub(super) struct Leave;
pub(super) enum Cmd {
    Layout(Plan, Option<u32>), New(u64, Job), Act(usize), Save(mpsc::Sender<Act3State>), Describe(bool, mpsc::Sender<String>),
    #[cfg(feature = "native-placement")]
    Propose(Arc<Models>, mpsc::Sender<Result<String, String>>),
}
pub(super) struct Decision { tok: Toks, cands: Vec<Cand>, phase: u8, round: i16, core: i16, bond: [f32; 4] }
pub(super) enum Event { Layout(u64, String), Decision(Box<Decision>), Done(String), Error(String) }
type Sent = (usize, u64, Event);

pub(super) struct Driver<'a> {
    pub(super) env: usize,
    pub(super) ep: u64,
    pub(super) rx: &'a mpsc::Receiver<Cmd>,
    pub(super) tx: &'a mpsc::Sender<Sent>,
    pub(super) next: &'a mut Option<(u64, Job)>,
    pub(super) job: Job,
    kept: Option<Kept>,
    round: i64,
    replay: VecDeque<usize>,
    log: Vec<usize>,
    decisions: usize,
    /// Given with a layout, used by the fight that follows it.
    pub(super) battle_seed: Option<u32>,
}
impl Driver<'_> {
    pub(super) fn save_to(&self, reply: mpsc::Sender<Act3State>) {
        let start = if self.kept.is_none() { self.job.start.clone() } else { None };
        let job = Job { from: self.kept.clone(), acts: self.log.clone(), start, ..self.job.clone() };
        let _ = reply.send(Act3State { job, round: self.round });
    }
}

impl Seat<'static> for Driver<'_> {
    fn max_rounds(&self) -> Option<usize> { self.job.max_rounds }
    fn placement(&mut self, _boss: bool) -> Option<&mut dyn PlacementProvider> {
        if self.job.policy.replayable() { Some(self) } else { None }
    }

    fn battle_seed(&mut self) -> Option<u32> { self.battle_seed.take() }

    fn round_start(&mut self, s: RoundState<'static>) {
        let s = SendState::of(s);
        self.round = s.round();
        // the first call of a resumed match is its own origin: the choices to replay belong to this round
        self.kept = Some(Arc::new(Mutex::new(s)));
        self.log.clear();
    }
    fn choose(&mut self, g: &Game<'static>, phase: &str, tok: Toks, cands: &[Cand]) -> usize {
        if let Some(a) = self.replay.pop_front() {
            if a >= cands.len() { panic!("the saved choices do not fit this match"); }
            self.log.push(a);
            return a;
        }
        self.decisions += 1;
        let (core, bond) = match self.job.core.as_deref().and_then(|c| g.d.bid(c)) {
            Some(b) => (BONDS.iter().position(|x| *x == g.d.bond(b).id).map(|i| i as i16 + 1).unwrap_or(0),
                g.bonds[b as usize].as_ref().map(|s| [s.count as f32, s.tier as f32, s.active as u8 as f32, s.layers as f32]).unwrap_or([0.0; 4])),
            None => (0, [0.0; 4]),
        };
        let d = Decision { tok, cands: cands.to_vec(), phase: PHASES.iter().position(|p| *p == phase).unwrap_or(0) as u8, round: g.round as i16, core, bond };
        if self.tx.send((self.env, self.ep, Event::Decision(Box::new(d)))).is_err() { resume_unwind(Box::new(Leave)); }
        loop {
            match self.rx.recv() {
                Ok(Cmd::Act(k)) => { self.log.push(k); return k; }
                Ok(Cmd::New(ep, job)) => { *self.next = Some((ep, job)); resume_unwind(Box::new(Leave)); }
                Ok(Cmd::Save(r)) => self.save_to(r),
                Ok(Cmd::Layout(..)) => unreachable!(),
                #[cfg(feature = "native-placement")]
                Ok(Cmd::Propose(..)) => unreachable!(),
                Ok(Cmd::Describe(for_start, r)) => {
                    let mut v = round_detail(g, g.round, vec![]);
                    let o = v.as_object_mut().unwrap();
                    o.remove("acts");
                    o.insert("phase".into(), json!(phase));
                    o.insert("stage".into(), json!(g.stage_id));
                    if for_start {
                        o.insert("boss".into(), json!(g.boss_id));
                        o.insert("hidden".into(), json!(g.setup.hidden_boss_id));
                        o.insert("command".into(), json!(stronghold_rs::live::command_snapshot(g)));
                        o.insert("prepStartLayers".into(), json!(g.rc.prep_start_layers));
                        o.insert("diy".into(), json!(g.diy.iter().flat_map(|s| s.roster.iter().map(|p| {
                            let c = s.cand(p);
                            json!({"id": c.char_id, "tier":p.tier, "skill":c.skill_index})
                        })).collect::<Vec<_>>()));
                        o.insert("offers".into(), json!({"freeRefreshes":g.shop.free_refreshes,
                            "frozen":g.shop.frozen, "upgradePrice":g.shop.upgrade_price,
                            "slots":g.shop.slots.iter().map(|s| s.as_ref().map(|s| json!({
                                "id":if s.kind == stronghold_rs::game::Kind::Chess { &g.d.ch(s.id).id } else { &g.d.it(s.id).id },
                                "frozen":s.frozen, "sold":s.sold, "basePrice":s.base_price
                            }))).collect::<Vec<_>>()}));
                    }
                    o.insert("shop".into(), Value::Array(g.shop.slots.iter().map(|s| json!(s.as_ref().map(|s| match s.kind {
                        stronghold_rs::game::Kind::Chess => g.d.ch(s.id).id.clone(), _ => g.d.it(s.id).id.clone() }))).collect()));
                    o.insert("disabled".into(), json!(g.disabled_bonds.iter().map(|b| g.d.bond(*b).id.clone()).collect::<Vec<_>>()));
                    o.insert("candidates".into(), Value::Array(cands.iter().map(|c| act_detail(g, &c.act).unwrap_or_else(|| json!([c.act.kind()]))).collect()));
                    let _ = r.send(v.to_string());
                }
                Err(_) => resume_unwind(Box::new(Leave)),
            }
        }
    }
}

fn worker(env: usize, base: Cfg, rx: mpsc::Receiver<Cmd>, tx: mpsc::Sender<Sent>) {
    let sh = match shared(SOLO) { Ok(s) => s, Err(_) => return };
    let mut next: Option<(u64, Job)> = None;
    loop {
        let (ep, job) = match next.take() {
            Some(x) => x,
            None => match rx.recv() { Ok(Cmd::New(e, j)) => (e, j), Ok(_) => continue, Err(_) => return },
        };
        let base = match &job.policy { Policy::Legacy(cfg) => cfg.as_ref(), _ => &base };
        let cfg = Cfg { band: job.band.clone(), core: job.core.clone(), ..base.clone() };
        let origin = Origin { state: job.from.as_ref().map(|s| s.lock().unwrap().get()), start: job.start.as_ref().map(|s| serde_json::from_str(s).unwrap()) };
        let seed = job.seed;
        let mut d = Driver { env, ep, rx: &rx, tx: &tx, next: &mut next, kept: None, round: 0, replay: job.acts.iter().copied().collect(), log: vec![], decisions: 0, battle_seed: None, job };
        let r = catch_unwind(AssertUnwindSafe(|| run_game_seat(sh, &cfg, seed, None, None, Some(&mut d), Some(origin))));
        let n = d.decisions;
        let ev = match r {
            Ok(o) => {
                let real: Value = o.real.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::Null);
                let layouts = d.job.policy.replayable().then_some(d.job.layouts);
                let fallbacks = layouts.as_deref().map(stronghold_rs::placement::fallback_count);
                Event::Done(json!({ "seed": seed, "band": cfg.band, "core": cfg.core, "decisions": n, "result": real, "diy": o.diy, "rounds": o.detail, "placements": layouts, "placement_fallbacks": fallbacks }).to_string())
            }
            Err(e) if e.is::<Leave>() => continue,
            Err(e) => Event::Error(text(e)),
        };
        if tx.send((env, ep, ev)).is_err() { return; }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum St { Idle, Running, Waiting(usize), Layout(u64) }
struct Env { tx: mpsc::Sender<Cmd>, ep: u64, st: St }

#[pyclass]
pub(super) struct Act3Pool {
    data: &'static stronghold_rs::data::Data,
    #[cfg(feature = "native-placement")]
    models: BTreeMap<String, Arc<Models>>,
    legacy: Option<Arc<Cfg>>,
    envs: Vec<Env>,
    rx: Mutex<mpsc::Receiver<Sent>>,
}

impl Act3Pool {
    fn env(&mut self, i: usize) -> PyResult<&mut Env> { let n = self.envs.len(); self.envs.get_mut(i).ok_or_else(|| bad(format!("env {i} of {n}"))) }
    fn begin(&mut self, i: usize, job: Job) -> PyResult<()> {
        let e = self.env(i)?;
        e.ep += 1;
        e.st = St::Running;
        e.tx.send(Cmd::New(e.ep, job)).map_err(|_| PyRuntimeError::new_err("the environment's thread has ended"))
    }
    fn ask<T: Send>(&mut self, py: Python<'_>, i: usize, f: impl FnOnce(mpsc::Sender<T>) -> Cmd) -> PyResult<T> {
        let e = self.env(i)?;
        if !matches!(e.st, St::Waiting(_) | St::Layout(_)) { return Err(bad(format!("env {i} is not at a decision"))); }
        let (tx, rx) = mpsc::channel();
        let _ = e.tx.send(f(tx));
        py.detach(move || rx.recv()).map_err(|_| PyRuntimeError::new_err("the environment's thread has ended"))
    }
}

#[pymethods]
impl Act3Pool {
    #[new]
    fn new(py: Python<'_>, envs: usize) -> PyResult<Self> {
        let (data, base) = py.detach(|| shared(SOLO).and_then(|sh|
            catch_unwind(|| (&sh.d, Cfg::for_seat())).map_err(text)
        )).map_err(PyRuntimeError::new_err)?;
        let (tx, rx) = mpsc::channel();
        let envs = (0..envs).map(|i| {
            let (ctx, crx) = mpsc::channel();
            let (tx, base) = (tx.clone(), base.clone());
            std::thread::Builder::new().name(format!("act3-{i}")).stack_size(64 << 20).spawn(move || worker(i, base, crx, tx)).map(|_| Env { tx: ctx, ep: 0, st: St::Idle })
        }).collect::<Result<_, _>>().map_err(|e| PyRuntimeError::new_err(e.to_string()))?;
        Ok(Self {
            data, envs, rx: Mutex::new(rx), legacy: None,
            #[cfg(feature = "native-placement")]
            models: BTreeMap::new(),
        })
    }
    #[cfg(feature = "native-placement")]
    /// Register immutable model weights once per pool. The caller chooses the name for each episode.
    #[pyo3(signature = (name, leader, normal=None, scorer=None, rehearse=None))]
    fn register_placement(&mut self, py: Python<'_>, name: &str, leader: &str, normal: Option<&str>, scorer: Option<&str>, rehearse: Option<(usize, usize)>) -> PyResult<()> {
        if matches!(name, "" | "builtin" | "external" | "recorded") || self.models.contains_key(name) {
            return Err(bad("reserved or duplicate placement name"));
        }
        let budget = rehearse.map(|(k, n)| stronghold_rs::rehearsal::Budget::new(k, n)).transpose().map_err(bad)?;
        let registered = &self.models;
        let models = py.detach(|| catch_unwind(|| Models::load(registered, leader, normal, scorer, budget))
            .map_err(text).and_then(|m| m)).map_err(bad)?;
        self.models.insert(name.to_owned(), Arc::new(models));
        Ok(())
    }

    #[cfg(not(feature = "native-placement"))]
    #[pyo3(signature = (name, leader, normal=None, scorer=None, rehearse=None))]
    fn register_placement(&self, name: &str, leader: &str, normal: Option<&str>, scorer: Option<&str>, rehearse: Option<(usize, usize)>) -> PyResult<()> {
        let _ = (name, leader, normal, scorer, rehearse);
        Err(bad("register_placement requires a Core build with native-placement enabled"))
    }

    /// Commanders supported by this pool's loaded tables, in stable name order.
    #[getter]
    fn bands(&self) -> Vec<&str> { self.data.playable_bands() }

    /// Number of economy garrison records with no dispatch hook at load time.
    #[getter]
    fn unresolved_garrisons(&self) -> usize { self.data.unresolved_garrisons }

    /// A new match. `core`: the bond to play (its briefing group is kept); `start`: JSON, see stronghold_rs::seat::apply_start.
    #[pyo3(signature = (env, seed, band="band_bonus", core=None, start=None, placement=None, layouts=None, *, max_rounds=None))]
    fn reset(&mut self, env: usize, seed: u32, band: &str, core: Option<String>, start: Option<String>, placement: Option<&str>, layouts: Option<&str>, max_rounds: Option<usize>) -> PyResult<()> {
        if max_rounds == Some(0) || (max_rounds.is_some() && !stronghold_rs::env::detail_on()) {
            return Err(bad("max_rounds requires a positive limit and SH_DETAIL=1"));
        }
        self.data.validate_band(band).map_err(bad)?;
        if let Some(c) = &core { if !BONDS[..10].contains(&c.as_str()) { return Err(bad(format!("unknown core bond {c}"))); } }
        if let Some(s) = &start { serde_json::from_str::<Value>(s).map_err(bad)?; }
        if layouts.is_some() && placement != Some("recorded") { return Err(bad("layouts require recorded placement")); }
        let policy = match placement {
            None => {
                if self.legacy.is_none() {
                    let cfg = catch_unwind(|| Cfg::from_env(false)).map_err(|e| bad(text(e)))?;
                    self.legacy = Some(Arc::new(cfg));
                }
                Policy::Legacy(self.legacy.clone().unwrap())
            }
            Some("builtin") => Policy::Builtin,
            Some("external") => Policy::External,
            Some("recorded") => Policy::recorded(layouts.ok_or_else(|| bad("recorded placement requires layouts"))?)?,
            #[cfg(not(feature = "native-placement"))]
            Some(name) => return Err(bad(format!("no native-placement feature for {name}"))),
            #[cfg(feature = "native-placement")]
            Some(name) => Policy::Native(self.models.get(name).cloned().ok_or_else(|| bad(format!("unknown placement {name}")))?),
        };
        self.begin(env, Job { seed, max_rounds, band: band.into(), core, start, from: None, acts: vec![], policy, layouts: vec![] })
    }
    /// Continue from a saved decision; with `start`, from the start of that round with the edits applied (its choices dropped).
    #[pyo3(signature = (env, state, start=None))]
    fn load(&mut self, env: usize, state: &Act3State, start: Option<String>) -> PyResult<()> {
        let mut job = state.job.clone();
        if let Some(s) = start { serde_json::from_str::<Value>(&s).map_err(bad)?; job.start = Some(s); job.acts.clear(); }
        self.begin(env, job)
    }
    fn save(&mut self, py: Python<'_>, env: usize) -> PyResult<Act3State> { self.ask(py, env, Cmd::Save) }
    #[pyo3(signature = (env, *, for_start=false))]
    fn describe(&mut self, py: Python<'_>, env: usize, for_start: bool) -> PyResult<String> {
        self.ask(py, env, |reply| Cmd::Describe(for_start, reply))
    }

    /// Score without submitting a layout. Only the waiting worker has its V3 prep context.
    #[cfg(feature = "native-placement")]
    fn propose(&mut self, py: Python<'_>, env: usize, request_id: u64, name: &str) -> PyResult<String> {
        if self.env(env)?.st != St::Layout(request_id) { return Err(bad("stale placement request")); }
        let model = self.models.get(name).cloned().ok_or_else(|| bad(format!("unknown placement {name}")))?;
        self.ask(py, env, |reply| Cmd::Propose(model, reply))?.map_err(bad)
    }
    fn act(&mut self, envs: Vec<usize>, actions: Vec<usize>) -> PyResult<()> {
        if envs.len() != actions.len() { return Err(bad("envs and actions differ in length")); }
        for (&i, &a) in envs.iter().zip(&actions) {
            match self.env(i)?.st { St::Waiting(k) if a < k => {}, St::Waiting(k) => return Err(bad(format!("env {i}: action {a} of {k}"))), _ => return Err(bad(format!("env {i} is not at a decision"))) }
        }
        for (i, a) in envs.into_iter().zip(actions) {
            let e = &mut self.envs[i];
            if e.st == St::Running { return Err(bad(format!("env {i} twice"))); }
            e.st = St::Running;
            let _ = e.tx.send(Cmd::Act(a));
        }
        Ok(())
    }
    /// Answer outstanding placement requests. Validate the complete batch before waking any worker.
    /// `battle_seeds[i]` replaces the match seed in the random stream of the fight that follows layout i, and nothing else.
    #[pyo3(signature = (envs, plans, request_ids, battle_seeds=None))]
    fn place(&mut self, envs: Vec<usize>, plans: Vec<String>, request_ids: Vec<u64>, battle_seeds: Option<Vec<Option<u32>>>) -> PyResult<()> {
        if envs.len() != plans.len() || envs.len() != request_ids.len() {
            return Err(bad("envs, plans and request_ids differ in length"));
        }
        let battle_seeds = battle_seeds.unwrap_or_else(|| vec![None; envs.len()]);
        if envs.len() != battle_seeds.len() { return Err(bad("envs and battle_seeds differ in length")); }
        let mut seen = std::collections::HashSet::new();
        let mut parsed = vec![];
        for (((i, raw), id), seed) in envs.into_iter().zip(plans).zip(request_ids).zip(battle_seeds) {
            if !seen.insert(i) || self.env(i)?.st != St::Layout(id) {
                return Err(bad(format!("stale or unexpected layout {id} for env {i}")));
            }
            let plan = parse_plan(&serde_json::from_str(&raw).map_err(bad)?).map_err(bad)?;
            parsed.push((i, plan, seed));
        }
        for (i, plan, seed) in parsed {
            let e = &mut self.envs[i];
            e.st = St::Running;
            e.tx.send(Cmd::Layout(plan, seed)).map_err(|_| PyRuntimeError::new_err("the environment's thread has ended"))?;
        }
        Ok(())
    }

    /// Wait until `min` environments (fewer when fewer are running) have a decision or an end. → (batch or None, [(env, result
    /// JSON)], [(env, error)]). A batch holds the token and candidate rows of its environments one after another (`tn`, `kc` each).
    #[pyo3(signature = (min=1, max=4096))]
    fn recv<'py>(&mut self, py: Python<'py>, min: usize, max: usize) -> PyResult<(Option<Bound<'py, PyDict>>, Vec<(usize, String)>, Vec<(usize, String)>)> {
        let mut layouts = Vec::new();
        let (mut dec, mut done, mut errs): (Vec<(usize, Box<Decision>)>, _, _) = (vec![], vec![], vec![]);
        loop {
            let got = dec.len() + done.len() + errs.len() + layouts.len();
            let running = self.envs.iter().filter(|e| e.st == St::Running).count();
            if got >= max.max(1) { break; }
            let enough = got >= min.max(1) || running == 0;
            let rx = &self.rx;
            let ev = py.detach(|| {
                let rx = rx.lock().unwrap();
                if enough { rx.try_recv().ok() } else {
                    let end = Instant::now() + Duration::from_millis(200);
                    rx.recv_timeout(end.saturating_duration_since(Instant::now())).ok()
                }
            });
            let Some((i, ep, ev)) = ev else { if enough { break; } py.check_signals()?; continue; };
            let e = &mut self.envs[i];
            if e.ep != ep { continue; } // a match left by reset / load
            match ev {
                Event::Layout(id, req) => { e.st = St::Layout(id); layouts.push((i, req)); }
                Event::Decision(d) => { e.st = St::Waiting(d.cands.len()); dec.push((i, d)); }
                Event::Done(s) => { e.st = St::Idle; done.push((i, s)); }
                Event::Error(s) => { e.st = St::Idle; errs.push((i, s)); }
            }
        }
        if dec.is_empty() && layouts.is_empty() { return Ok((None, done, errs)); }
        let dw = dyn_w();
        let b = PyDict::new(py);
        if !layouts.is_empty() {
            b.set_item("placements", layouts)?;
            if dec.is_empty() { return Ok((Some(b), done, errs)); }
        }
        macro_rules! col { ($n:expr, $f:expr) => { b.set_item($n, dec.iter().map($f).collect::<Vec<_>>().into_pyarray(py))?; } }
        macro_rules! cand { ($n:expr, $f:expr) => { b.set_item($n, dec.iter().flat_map(|x| x.1.cands.iter().map($f)).collect::<Vec<_>>().into_pyarray(py))?; } }
        macro_rules! mat { ($n:expr, $v:expr, $w:expr) => { { let v = $v; b.set_item($n, Array2::from_shape_vec((v.len() / $w, $w), v).map_err(bad)?.into_pyarray(py))?; } } }
        col!("env", |x| x.0 as i64); col!("tn", |x| x.1.tok.n() as i64); col!("kc", |x| x.1.cands.len() as i64);
        col!("phase", |x| x.1.phase); col!("round", |x| x.1.round); col!("core", |x| x.1.core);
        mat!("bond", dec.iter().flat_map(|x| x.1.bond).collect::<Vec<f32>>(), 4);
        mat!("ti", dec.iter().flat_map(|x| x.1.tok.i.iter().copied()).collect::<Vec<i16>>(), TI);
        mat!("tf", dec.iter().flat_map(|x| x.1.tok.f.iter().copied()).collect::<Vec<f32>>(), TF);
        mat!("ptr", dec.iter().flat_map(|x| x.1.tok.ptr.iter().flatten().copied()).collect::<Vec<i16>>(), 2);
        mat!("cd", dec.iter().flat_map(|x| x.1.cands.iter().flat_map(|c| c.dyv().iter().copied())).collect::<Vec<f32>>(), dw);
        cand!("ct", |c| c.t); cand!("cy", |c| c.y); cand!("ca", |c| c.a); cand!("cb", |c| c.b); cand!("ci", |c| c.i);
        Ok((Some(b), done, errs))
    }
}
