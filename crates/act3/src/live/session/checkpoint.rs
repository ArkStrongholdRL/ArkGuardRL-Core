//! Save mutable engine state that a screen cannot reconstruct (for example,
//! deferred item fusions and stock). Rebind static tables through seat().
//! Only trusted checkpoints from the same version and mode are accepted.
use super::*;

// One field list for both directions. No game rules run while saving or
// restoring. Never serialize per-thread caches or the global data tables.
macro_rules! economy {
    ($($field:ident),+ $(,)?) => {
        pub(super) fn save(g: &Game) -> Value {
            let mut out = json!({});
            $(out[stringify!($field)] = json!(g.$field);)+
            if let Some(diy) = &g.diy { out["stock"] = json!(diy.stock); }
            out["bond_refresh"] = json!(g.shop.bond_refresh);
            out
        }

        pub(super) fn load<'d>(sh: &'d Shared, view: &View, data: &Value) -> Res<Option<Game<'d>>> {
            if data.is_null() { return Ok(None); }
            let mut g = transaction::import(sh, &json!({"state":view.state,"stats":view.stats}))?;
            $(g.$field = read(data, stringify!($field))?;)+
            g.shop.bond_refresh = read(data, "bond_refresh")?;
            if let Some(diy) = &mut g.diy { diy.stock = read(data, "stock")?; }
            if g.pool.entries.len() != g.d.chess.len() || g.bonds.len() != g.d.bonds.len() {
                return Err("checkpoint table mismatch".into());
            }
            Ok(Some(g))
        }
    };
}

fn read<T: serde::de::DeserializeOwned>(data: &Value, key: &str) -> Res<T> {
    serde_json::from_value(data[key].clone()).map_err(|e| format!("invalid checkpoint {key}: {e}"))
}

economy!(
    hand,
    temp,
    board,
    uid_seq,
    temp_due,
    pool,
    item_debt,
    effects,
    counters,
    command,
    command_marks,
    command_drafts,
    stats,
    rc,
    bonds,
    bond_count_bonus,
    layers,
    pending_funds,
    defer_item_merge,
    merged_pieces,
    deploy_cap_bonus,
    deploy_cap_min,
    credited_kills,
);
