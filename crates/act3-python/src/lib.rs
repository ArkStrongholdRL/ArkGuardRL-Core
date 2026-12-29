// SPDX-License-Identifier: GPL-3.0-or-later
//! Many 规程20 matches driven from Python. Each environment is one thread running the engine's own game loop; it blocks at a
//! decision until `act`, and serves save / describe requests while it waits.
mod placement;
use placement::Policy;
#[cfg(feature = "native-placement")]
use placement::Models;
use stronghold_rs::placement::{parse_plan, PlacementProvider};
use stronghold_rs::teach::Plan;
use numpy::{ndarray::{Array2, ArrayD}, IntoPyArray};
use pyo3::{exceptions::{PyRuntimeError, PyValueError}, prelude::*, types::PyDict};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use stronghold_rs::econ::{cands::{dyn_w, Cand, BONDS}, tokens::{Toks, TF, TI}};
use stronghold_rs::env::{act_detail, round_detail, run_game_seat, Cfg, RoundState, Shared, PORTED_BANDS};
use stronghold_rs::game::Game;
use stronghold_rs::gen::{Inputs, Placement};
use stronghold_rs::live::Place;
use stronghold_rs::seat::{From as Origin, Seat, SendState};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;
extern "C" { fn mi_collect(force: bool); }
/// the game data and tables per mode, loaded on first use and kept
static SHARED: Mutex<BTreeMap<String, &'static Shared>> = Mutex::new(BTreeMap::new());
const SOLO: &str = "mode_single_20";
const PHASES: [&str; 4] = ["econ", "offer", "card", "diy"];

fn text(e: Box<dyn std::any::Any + Send>) -> String {
    e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_else(|| "panic".into())
}
fn shared(mode: &str) -> Result<&'static Shared, String> {
    let mut loaded = SHARED.lock().unwrap();
    if let Some(s) = loaded.get(mode) { return Ok(s); }
    let s = catch_unwind(|| Shared::load_mode(None, mode)).map_err(text)?;
    if s.d.mode.as_object().map_or(true, |m| m.is_empty()) { return Err(format!("unknown mode {mode}")); }
    Ok(loaded.entry(mode.to_string()).or_insert(Box::leak(Box::new(s))))
}

type Kept = Arc<Mutex<SendState>>;
#[derive(Clone)]
struct Job { seed: u32, band: String, core: Option<String>, start: Option<String>, from: Option<Kept>, acts: Vec<usize>, policy: Policy, layouts: Vec<Value> }

/// A match at a decision: the state at its round's start plus the choices made since.
#[pyclass(frozen)]
struct Act3State { job: Job, #[pyo3(get)] round: i64 }

#[pymethods]
impl Act3State {
    /// Accepted placement actions for completed rounds, including fallback reasons.
    #[getter]
    fn layouts(&self) -> Option<String> {
        self.job.policy.replayable().then(|| Value::Array(self.job.layouts.clone()).to_string())
    }
}

/// raised through the game loop to leave a match early
struct Leave;
enum Cmd { Layout(Plan), New(u64, Job), Act(usize), Save(mpsc::Sender<Act3State>), Describe(mpsc::Sender<String>) }
struct Decision { tok: Toks, cands: Vec<Cand>, phase: u8, round: i16, core: i16, bond: [f32; 4] }
enum Event { Layout(u64, String), Decision(Box<Decision>), Done(String), Error(String) }
type Sent = (usize, u64, Event);

struct Driver<'a> { env: usize, ep: u64, rx: &'a mpsc::Receiver<Cmd>, tx: &'a mpsc::Sender<Sent>, next: &'a mut Option<(u64, Job)>,
    job: Job, kept: Option<Kept>, round: i64, replay: VecDeque<usize>, log: Vec<usize>, decisions: usize }
impl Driver<'_> {
    fn save_to(&self, reply: mpsc::Sender<Act3State>) {
        let start = if self.kept.is_none() { self.job.start.clone() } else { None };
        let job = Job { from: self.kept.clone(), acts: self.log.clone(), start, ..self.job.clone() };
        let _ = reply.send(Act3State { job, round: self.round });
    }
}

impl Seat<'static> for Driver<'_> {
    fn placement(&mut self, _boss: bool) -> Option<&mut dyn PlacementProvider> {
        if self.job.policy.replayable() { Some(self) } else { None }
    }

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
                Ok(Cmd::Layout(_)) => unreachable!(),
                Ok(Cmd::Describe(r)) => {
                    let mut v = round_detail(g, g.round, vec![]);
                    let o = v.as_object_mut().unwrap();
                    o.remove("acts");
                    o.insert("phase".into(), json!(phase));
                    o.insert("stage".into(), json!(g.stage_id));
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
        let mut d = Driver { env, ep, rx: &rx, tx: &tx, next: &mut next, kept: None, round: 0, replay: job.acts.iter().copied().collect(), log: vec![], decisions: 0, job };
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
struct Act3Pool {
    data: &'static stronghold_rs::data::Data,
    #[cfg(feature = "native-placement")]
    models: BTreeMap<String, Arc<Models>>,
    legacy: Option<Arc<Cfg>>,
    envs: Vec<Env>,
    rx: Mutex<mpsc::Receiver<Sent>>,
}

fn bad(e: impl std::fmt::Display) -> PyErr { PyValueError::new_err(e.to_string()) }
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
    #[pyo3(signature = (env, seed, band="band_bonus", core=None, start=None, placement=None, layouts=None))]
    fn reset(&mut self, env: usize, seed: u32, band: &str, core: Option<String>, start: Option<String>, placement: Option<&str>, layouts: Option<&str>) -> PyResult<()> {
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
        self.begin(env, Job { seed, band: band.into(), core, start, from: None, acts: vec![], policy, layouts: vec![] })
    }
    /// Continue from a saved decision; with `start`, from the start of that round with the edits applied (its choices dropped).
    #[pyo3(signature = (env, state, start=None))]
    fn load(&mut self, env: usize, state: &Act3State, start: Option<String>) -> PyResult<()> {
        let mut job = state.job.clone();
        if let Some(s) = start { serde_json::from_str::<Value>(&s).map_err(bad)?; job.start = Some(s); job.acts.clear(); }
        self.begin(env, job)
    }
    fn save(&mut self, py: Python<'_>, env: usize) -> PyResult<Act3State> { self.ask(py, env, Cmd::Save) }
    fn describe(&mut self, py: Python<'_>, env: usize) -> PyResult<String> { self.ask(py, env, Cmd::Describe) }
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
    fn place(&mut self, envs: Vec<usize>, plans: Vec<String>, request_ids: Vec<u64>) -> PyResult<()> {
        if envs.len() != plans.len() || envs.len() != request_ids.len() {
            return Err(bad("envs, plans and request_ids differ in length"));
        }
        let mut seen = std::collections::HashSet::new();
        let mut parsed = vec![];
        for ((i, raw), id) in envs.into_iter().zip(plans).zip(request_ids) {
            if !seen.insert(i) || self.env(i)?.st != St::Layout(id) {
                return Err(bad(format!("stale or unexpected layout {id} for env {i}")));
            }
            let plan = parse_plan(&serde_json::from_str(&raw).map_err(bad)?).map_err(bad)?;
            parsed.push((i, plan));
        }
        for (i, plan) in parsed {
            let e = &mut self.envs[i];
            e.st = St::Running;
            e.tx.send(Cmd::Layout(plan)).map_err(|_| PyRuntimeError::new_err("the environment's thread has ended"))?;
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

/// The inputs and rules of a placement network (stronghold_rs::gen::Placement). The network is the caller's: `decode` takes the
/// inputs as a dict of arrays and gives every slot's deploy-tile index and facing.
#[pyclass(frozen)]
struct Act3Placement { tables: Placement, decode: Py<PyAny> }

#[pymethods]
impl Act3Placement {
    #[new]
    fn new(py: Python<'_>, vocabulary: &str, decode: Py<PyAny>) -> PyResult<Self> {
        let tables = py.detach(|| {
            let v: Value = serde_json::from_str(vocabulary).map_err(|e| e.to_string())?;
            catch_unwind(|| Placement::read(&v)).map_err(text).and_then(|r| r)
        }).map_err(|e| bad(format!("placement vocabulary: {e}")))?;
        Ok(Self { tables, decode })
    }
}
impl Act3Placement {
    fn ask(&self, x: Inputs) -> PyResult<(Vec<i32>, Vec<i32>)> {
        Python::attach(|py| {
            let d = PyDict::new(py);
            for (k, shape, v) in x.ints { d.set_item(k, ArrayD::from_shape_vec(shape, v).map_err(bad)?.into_pyarray(py))?; }
            for (k, shape, v) in x.floats { d.set_item(k, ArrayD::from_shape_vec(shape, v).map_err(bad)?.into_pyarray(py))?; }
            self.decode.bind(py).call1((d,))?.extract()
        })
    }
}

/// A match played elsewhere (stronghold_rs::live): requests and answers are JSON, the inputs of a network arrays. Calls share
/// nothing but the data, so they may come from any thread.
#[pyclass(frozen)]
struct Act3Live { sh: &'static Shared }

impl Act3Live {
    fn compute<T: Send>(&self, py: Python<'_>, req: &str, f: impl Fn(&Shared, &Value) -> Result<T, String> + Send + Sync) -> PyResult<T> {
        let req: Value = serde_json::from_str(req).map_err(bad)?;
        py.detach(|| catch_unwind(AssertUnwindSafe(|| f(self.sh, &req))).map_err(text).and_then(|r| r)).map_err(PyRuntimeError::new_err)
    }
    fn run(&self, py: Python<'_>, req: &str, f: impl Fn(&Shared, &Value) -> Result<Value, String> + Send + Sync) -> PyResult<String> {
        self.compute(py, req, f).map(|v| v.to_string())
    }
    /// `run` with a native bundle or a placement; what a placement's `decode` raises reaches the caller as it is
    fn place(&self, py: Python<'_>, req: &str, p: &Bound<'_, PyAny>, f: impl Fn(&Shared, Place, &Value) -> Result<Value, String> + Send + Sync) -> PyResult<String> {
        #[cfg(feature = "native-placement")]
        if let Ok(model) = p.extract::<PyRef<placement::Act3Formation>>() {
            let model: &placement::Act3Formation = &model;
            return self.run(py, req, |sh, q| f(sh, &|s| model.respond(s), q));
        }
        let p = p.extract::<PyRef<Act3Placement>>()?;
        let p: &Act3Placement = &p;
        let raised = Mutex::new(None);
        let r = self.run(py, req, |sh, q| f(sh, &|s| p.tables.respond(s, &|x| p.ask(x).map_err(|e| { let why = e.to_string(); *raised.lock().unwrap() = Some(e); why })), q));
        match raised.into_inner().unwrap() { Some(e) => Err(e), None => r }
    }
}

// Game owns an Rc field cache. Keep each session on its creating thread.
#[pyclass(unsendable)]
struct Act3Session {
    sh: &'static Shared,
    session: stronghold_rs::live::Session<'static>,
}

#[pymethods]
impl Act3Session {
    fn request(&mut self, request: &str) -> PyResult<String> {
        let req = serde_json::from_str(request).map_err(bad)?;
        self.session.request(self.sh, &req).map(|v| v.to_string()).map_err(PyRuntimeError::new_err)
    }
}

#[pymethods]
impl Act3Live {
    fn session(&self, request: &str) -> PyResult<Act3Session> {
        let req = serde_json::from_str(request).map_err(bad)?;
        let session = stronghold_rs::live::Session::open(self.sh, &req).map_err(PyRuntimeError::new_err)?;
        Ok(Act3Session { sh: self.sh, session })
    }
    /// `mode`: the game mode, mode_single_* or mode_multi_*
    #[new]
    #[pyo3(signature = (mode=SOLO))]
    fn new(py: Python<'_>, mode: &str) -> PyResult<Self> {
        py.detach(|| {
            let sh = shared(mode)?;
            // reading the data leaves some 40 MB of freed pages with the allocator, and a live match never needs them again
            unsafe { mi_collect(true) };
            Ok::<_, String>(Act3Live { sh })
        }).map_err(PyRuntimeError::new_err)
    }
    /// (what the economy net reads, the action of each candidate as JSON). The arrays are named as in `recv`, and all integers are int64.
    fn inputs<'py>(&self, py: Python<'py>, request: &str) -> PyResult<(Bound<'py, PyDict>, String)> {
        let x = self.compute(py, request, stronghold_rs::live::decision)?;
        let (n, k, dw) = (x.tok.n(), x.cands.len(), dyn_w());
        let b = PyDict::new(py);
        macro_rules! mat { ($n:expr, $v:expr, $r:expr, $w:expr) => { b.set_item($n, Array2::from_shape_vec(($r, $w), $v).map_err(bad)?.into_pyarray(py))?; } }
        macro_rules! cand { ($n:expr, $f:expr) => { b.set_item($n, x.cands.iter().map($f).collect::<Vec<i64>>().into_pyarray(py))?; } }
        mat!("ti", x.tok.i.iter().map(|&v| v as i64).collect(), n, TI);
        mat!("tf", x.tok.f.clone(), n, TF);
        mat!("ptr", x.tok.ptr.iter().flatten().map(|&v| v as i64).collect(), k, 2);
        mat!("cd", x.cands.iter().flat_map(|c| c.dyv().iter().copied()).collect::<Vec<f32>>(), k, dw);
        cand!("ct", |c| c.t as i64); cand!("cy", |c| c.y as i64); cand!("ca", |c| c.a as i64); cand!("cb", |c| c.b as i64); cand!("ci", |c| c.i as i64);
        Ok((b, Value::Array(x.acts).to_string()))
    }
    fn transaction(&self, py: Python<'_>, request: &str) -> PyResult<String> { self.run(py, request, stronghold_rs::live::transaction) }
    fn placement(&self, py: Python<'_>, request: &str) -> PyResult<String> { self.run(py, request, stronghold_rs::live::placement) }
    fn layout(&self, py: Python<'_>, request: &str, placement: &Bound<'_, PyAny>) -> PyResult<String> { self.place(py, request, placement, stronghold_rs::live::layout) }
    fn evaluate(&self, py: Python<'_>, request: &str, placement: &Bound<'_, PyAny>) -> PyResult<String> { self.place(py, request, placement, stronghold_rs::live::evaluate) }
    fn preview(&self, py: Python<'_>, request: &str) -> PyResult<String> { self.run(py, request, stronghold_rs::live::preview) }
    fn kill_chance(&self, py: Python<'_>, request: &str) -> PyResult<String> { self.run(py, request, stronghold_rs::live::kill_chance) }
    fn weakest(&self, py: Python<'_>, request: &str) -> PyResult<String> { self.run(py, request, stronghold_rs::live::weakest) }
    fn squad(&self, py: Python<'_>, request: &str) -> PyResult<String> { self.run(py, request, stronghold_rs::live::squad) }
}

#[pymodule]
fn _act3(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Act3Pool>()?;
    m.add_class::<Act3State>()?;
    m.add_class::<Act3Live>()?;
    m.add_class::<Act3Placement>()?;
    #[cfg(feature = "native-placement")]
    m.add_class::<placement::Act3Formation>()?;
    m.add("HAS_NATIVE_PLACEMENT", cfg!(feature = "native-placement"))?;
    m.add("BONDS", BONDS.to_vec())?;
    m.add("BANDS", PORTED_BANDS.to_vec())?;
    m.add("PHASES", PHASES.to_vec())?;
    Ok(())
}
