// SPDX-License-Identifier: GPL-3.0-or-later
//! LiveEngine requests, thread-bound sessions and the Python placement decoder.
#[cfg(feature = "native-placement")]
use super::placement;
use super::{bad, mi_collect, shared, text, SOLO};
use numpy::{ndarray::{Array2, ArrayD}, IntoPyArray};
use pyo3::{exceptions::PyRuntimeError, prelude::*, types::PyDict};
use serde_json::Value;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Mutex;
use stronghold_rs::econ::{cands::dyn_w, tokens::{TF, TI}};
use stronghold_rs::env::Shared;
use stronghold_rs::gen::{Inputs, Placement};
use stronghold_rs::live::Place;

/// The inputs and rules of a placement network (stronghold_rs::gen::Placement). The network is the caller's: `decode` takes the
/// inputs as a dict of arrays and gives every slot's deploy-tile index and facing.
#[pyclass(frozen)]
pub(super) struct Act3Placement { tables: Placement, decode: Py<PyAny> }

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
pub(super) struct Act3Live { sh: &'static Shared }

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
    fn inputs<'py>(&mut self, py: Python<'py>, request: &str) -> PyResult<(Bound<'py, PyDict>, String)> {
        let req = serde_json::from_str(request).map_err(bad)?;
        decision_arrays(py, self.session.inputs(self.sh, &req).map_err(PyRuntimeError::new_err)?)
    }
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
        decision_arrays(py, x)
    }
    fn enemy_scale(&self, round: i64) -> Option<Vec<f64>> { self.sh.d.live_enemy_scale(round).map(Vec::from) }
    fn transaction(&self, py: Python<'_>, request: &str) -> PyResult<String> { self.run(py, request, stronghold_rs::live::transaction) }
    fn placement(&self, py: Python<'_>, request: &str) -> PyResult<String> { self.run(py, request, stronghold_rs::live::placement) }
    #[pyo3(signature = (request, placement=None))]
    fn benchmark(&self, py: Python<'_>, request: &str, placement: Option<&Bound<'_, PyAny>>) -> PyResult<String> {
        #[cfg(feature = "native-placement")]
        if let Some(model) = placement.and_then(|p| p.extract::<PyRef<placement::Act3Formation>>().ok()) {
            let model: &placement::Act3Formation = &model;
            return self.run(py, request, |sh, q| stronghold_rs::live::benchmark(
                sh, Some(&|s, prep| model.respond_with_prep(s, Some(prep))), q));
        }
        match placement {
            Some(p) => self.place(py, request, p, |sh, f, q| stronghold_rs::live::benchmark(sh, Some(&|s, _| f(s)), q)),
            None => self.run(py, request, |sh, q| stronghold_rs::live::benchmark(sh, None, q)),
        }
    }
    fn layout(&self, py: Python<'_>, request: &str, placement: &Bound<'_, PyAny>) -> PyResult<String> {
        #[cfg(feature = "native-placement")]
        if let Ok(model) = placement.extract::<PyRef<placement::Act3Formation>>() {
            let model: &placement::Act3Formation = &model;
            return self.run(py, request, |sh, q| stronghold_rs::live::layout_with_prep(
                sh, &|s, prep| model.respond_with_prep(s, Some(prep)), q));
        }
        self.place(py, request, placement, stronghold_rs::live::layout)
    }
    fn evaluate(&self, py: Python<'_>, request: &str, placement: &Bound<'_, PyAny>) -> PyResult<String> { self.place(py, request, placement, stronghold_rs::live::evaluate) }
    fn preview(&self, py: Python<'_>, request: &str) -> PyResult<String> { self.run(py, request, stronghold_rs::live::preview) }
    fn kill_chance(&self, py: Python<'_>, request: &str) -> PyResult<String> { self.run(py, request, stronghold_rs::live::kill_chance) }
    fn weakest(&self, py: Python<'_>, request: &str) -> PyResult<String> { self.run(py, request, stronghold_rs::live::weakest) }
    fn squad(&self, py: Python<'_>, request: &str) -> PyResult<String> { self.run(py, request, stronghold_rs::live::squad) }
}

fn decision_arrays<'py>(py: Python<'py>, x: stronghold_rs::live::Decision) -> PyResult<(Bound<'py, PyDict>, String)> {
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
