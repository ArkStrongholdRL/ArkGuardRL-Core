//! Cached field geometry and combat estimates for a round. Layout selection lives in the caller.
use super::{Dir, Key, FIELD_C1, FIELD_R0, FIELD_R1};
use crate::data::CId;
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct Route {
    pub n: f64,
    pub fly: bool,
    pub tiles: Vec<Key>,
    pub tile_time: f64,
    pub hp: f64,
    pub dwell: f64,
}

pub struct Model {
    pub routes: Vec<Route>,
    pub index: Vec<(Key, Vec<(usize, usize)>)>,
    pub ground: Vec<(Key, f64)>,
    pub gdense: [Option<f64>; LN],
    pub armor: Vec<(f64, f64, f64)>,
    pub airflow: Vec<(Key, Dir, Value)>,
    pub dps: std::cell::RefCell<Vec<(CId, f64)>>,
}

// The route grid includes columns 0 and 1 outside the deployable area.
pub(crate) const LC: i32 = FIELD_C1 + 1;
pub(crate) const LN: usize = ((FIELD_R1 - FIELD_R0 + 1) * LC) as usize;
