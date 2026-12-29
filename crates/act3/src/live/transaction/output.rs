//! Project a Game into the screen schema used by Session.
use super::{int, list, text, Data, Game, Kind, Piece, TACTICS};
use serde_json::{json, Value};

fn record(d: &Data, p: &Piece) -> Value {
    let id = match p.kind {
        Kind::Chess => &d.ch(p.id).id,
        Kind::Item => &d.it(p.id).id,
        Kind::Token => &d.token_ids[p.id as usize],
    };
    json!({"meta":p.meta,"id":id,"kind":p.kind.as_str(),"uid":p.uid,"boughtRound":p.bought_round,
        "items":p.items.iter().map(|i| &d.it(i.id).id).collect::<Vec<_>>(),
        "itemUids":p.items.iter().map(|i| i.uid).collect::<Vec<_>>(),
        "dir":p.dir.map(|v|v.as_str()),"ownerUid":p.owner_uid,"count":p.count})
}

pub(super) fn holdings(g: &Game) -> Value {
    let row = |pieces: &[Option<Piece>]| {
        pieces
            .iter()
            .map(|p| p.as_ref().map(|p| record(g.d, p)))
            .collect::<Vec<_>>()
    };
    // The board map retains insertion order. ScreenState enumerates tiles
    // in board order, including after a merge replaces an earlier piece.
    let board: Vec<_> = g
        .board
        .order()
        .into_iter()
        .map(|(r, c)| {
            let mut v = record(g.d, g.board.get((r, c)).unwrap());
            v["row"] = json!(r);
            v["col"] = json!(c);
            v
        })
        .collect();
    json!({"hand":row(&g.hand),"temp":row(&g.temp),"board":board})
}

pub(super) fn tactics(g: &Game) -> Value {
    let mut result = json!({});
    for (kind, key) in TACTICS {
        if let Some(n) = g
            .effects
            .iter()
            .find(|e| e.get("id").and_then(Value::as_str) == Some(key))
            .and_then(|e| e.get("counter")?.as_f64())
        {
            result[kind] = json!(n as i64);
        }
    }
    result
}

pub(super) fn bonds(g: &Game) -> Value {
    let bonds: Vec<_> = g
        .bonds
        .iter()
        .enumerate()
        .filter_map(|(i, b)| {
            let v = b.as_ref()?;
            Some(
                json!({"bondId":g.d.bond(i as u8).id,"count":v.count,"layers":v.layers,
                    "tier":v.tier,"active":v.active}),
            )
        })
        .collect();
    json!(bonds)
}

pub(super) fn shelf(g: &Game) -> Vec<Value> {
    g.shop
        .slots
        .iter()
        .map(|s| {
            let Some(x) = s.as_ref() else {
                return Value::Null;
            };
            let id = if x.kind == Kind::Chess {
                &g.d.ch(x.id).id
            } else {
                &g.d.it(x.id).id
            };
            json!({"kind":x.kind.as_str(),"id":id,"price":x.base_price as i64,
                        "sold":x.sold,"frozen":x.frozen})
        })
        .collect()
}

pub(in crate::live) fn command(g: &Game) -> Option<Value> {
    let skill = g.command_skill()?;
    let effect = text(skill, "effectId")?;
    let rec = g
        .command
        .as_ref()?
        .records
        .iter()
        .find(|r| r.effect_id == effect)?;
    let mut value = json!({"effectId":effect, "currentCost":rec.current_cost,
        "cooldown":(rec.ready_round-g.round).max(0)});
    let used = match text(skill, "availType") {
        Some("ROUND_RESET") => Some(if rec.round == g.round { rec.used } else { 0 }),
        Some("ALL_LIMIT") => Some(rec.total_used),
        _ => None,
    };
    if let Some(n) = used {
        value["usesLeft"] = json!((int(skill, "availCount").unwrap_or(0) - n).max(0));
    }
    Some(value)
}

/// Render the engine into the device schema. Unread fields stay absent.
/// Do not export synthetic attachment IDs or results of hidden draws.
pub(in crate::live) fn export(g: &Game, state: &mut Value, stats: &mut Value, op: &str) {
    let own = &mut state["self"];
    if own["funds"].is_number() {
        own["funds"] = json!(g.funds as i64);
    }
    if own["uidBase"].is_u64() {
        own["uidBase"] = json!(g.uid_seq);
    }
    let rows = holdings(g);
    for key in ["hand", "board", "temp"] {
        if own[key].is_array()
            && list(own, key).iter().all(|p| {
                (p.is_null() || p["uid"].is_u64())
                    && list(p, "items").len() == list(p, "itemUids").len()
            })
        {
            own[key] = rows[key].clone();
        }
    }
    own["bonds"] = bonds(g);
    if own["tacticUpgrades"].is_object() {
        own["tacticUpgrades"] = tactics(g);
    }
    if let Some(c) = command(g) {
        own["command"] = c;
    }
    if !g.command_marks.is_empty() || own["commandMarks"].is_array() {
        own["commandMarks"] = json!(g.command_marks);
    }
    let shop = &mut own["shop"];
    if shop["level"].is_number() {
        shop["level"] = json!(g.shop.level);
    }
    if shop["frozen"].is_boolean() || op == "refresh" {
        shop["frozen"] = json!(g.shop.frozen);
    }
    if shop["upgradePrice"].is_number() || op == "upgrade" {
        shop["upgradePrice"] = json!(g.shop.upgrade_price as i64);
    }
    if shop["freeRefreshes"].is_number() {
        shop["freeRefreshes"] = json!(g.shop.free_refreshes);
        shop["refreshPrice"] = json!(if g.shop.free_refreshes > 0 {
            0
        } else {
            g.d.refresh_price() as i64
        });
    }
    if shop["slots"].is_array() {
        shop["slots"] = Value::Array(shelf(g));
    }
    let mut offers = g.offers.iter().peekable();
    if op == "reward" {
        if let Some(live) = offers.next_if(|o| o.source == "live") {
            let offer = &mut shop["rewardOffer"];
            offer["taken"] = json!(live.taken);
            for (i, slot) in live.slots.iter().enumerate() {
                if slot.sold && offer["slots"][i].is_object() {
                    offer["slots"][i]["sold"] = json!(true);
                }
            }
        } else {
            shop["rewardOffer"] = Value::Null;
            if let Some(q) = shop["rewardQueue"].as_array_mut().filter(|v| !v.is_empty()) {
                q.remove(0);
            }
        }
    }
    for offer in offers {
        if !shop["rewardQueue"].is_array() {
            shop["rewardQueue"] = json!([]);
        }
        shop["rewardQueue"]
            .as_array_mut()
            .unwrap()
            .push(json!({"source":offer.source,"tier":offer.tier,"picks":offer.picks}));
    }
    let mut values = counters(g);
    values["gold"] = json!(g.stats.gold as i64);
    for (key, value) in stats.as_object_mut().unwrap() {
        if !value.is_null() && values.get(key).is_some() {
            *value = values[key].clone();
        }
    }
    if !matches!(op, "gain" | "prep") {
        if let Some(step) = int(stats, "steps") {
            stats["steps"] = json!(step + 1);
        }
    }
}

pub(super) fn counters(g: &Game) -> Value {
    let extra: std::collections::BTreeMap<_, _> = g.rc.extra.iter().cloned().collect();
    json!({"buys":g.rc.buys,"sells":g.rc.sells,"spent":g.rc.spent as i64,
        "gainedChess":g.rc.gained_chess,"refreshes":g.rc.refreshes,"arts":g.rc.arts,"extra":extra,"counters":g.counters})
}
