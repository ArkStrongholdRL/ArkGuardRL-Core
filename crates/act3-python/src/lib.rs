// SPDX-License-Identifier: GPL-3.0-or-later
//! Python class registration, shared game data and error conversion.
mod live;
mod placement;
mod pool;

use live::{Act3Live, Act3Placement};
use pool::{Act3Pool, Act3State, Cmd, Driver, Event, Leave};
use pyo3::{exceptions::PyValueError, prelude::*};
use std::collections::BTreeMap;
use std::panic::catch_unwind;
use std::sync::Mutex;
use stronghold_rs::econ::cands::BONDS;
use stronghold_rs::env::{Shared, PORTED_BANDS};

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

fn bad(e: impl std::fmt::Display) -> PyErr { PyValueError::new_err(e.to_string()) }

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
