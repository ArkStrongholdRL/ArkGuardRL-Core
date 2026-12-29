//! Project a Game into the screen schema used by Session.
use super::{int, list, text, Data, Game, Kind, Piece, TACTICS};
use serde_json::{json, Value};

fn record(d: &Data, p: &Piece) -> Value {
    let id = match p.kind {
        Kind::Chess => &d.ch(p.id).id,
        Kind::Item => &d.it(p.id).id,
        Kind::Token => &d.token_ids[p.id as usize],
    };
    let mut value = json!({"meta":p.meta,"id":id,"kind":p.kind.as_str(),"uid":p.uid,"boughtRound":p.bought_round,
        "items":p.items.iter().map(|i| &d.it(i.id).id).collect::<Vec<_>>(),
        "dir":p.dir.map(|v|v.as_str()),"ownerUid":p.owner_uid,"count":p.count});
    if !p.items.is_empty() && p.items.iter().all(|it| it.uid != 0) {
        value["itemUids"] = json!(p.items.iter().map(|i| i.uid).collect::<Vec<_>>());
    }
    value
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
        let remaining: f64 = g.effects.iter()
            .filter(|e| e.get("key").and_then(Value::as_str) == Some(key))
            .filter_map(|e| e.get("counter")?.as_f64()).sum();
        if remaining > 0. { result[kind] = json!(remaining as i64); }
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
    let mut value = json!({"effectId":effect, "currentCost":g.command_cost(),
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

/// Fill the visible fields from the seat. With no action, this is a pure read.
pub(in crate::live) fn export(
    g: &Game,
    state: &mut Value,
    stats: &mut Value,
    action: Option<&str>,
) {
    if let Some(diy) = g.diy.as_deref() {
        crate::diy::restore_view(diy);
    }
    let own = &mut state["self"];
    if own.get("funds").is_some() {
        own["funds"] = json!(g.funds as i64);
    }
    if own.get("lp").is_some() {
        own["lp"] = json!(g.lp as i64);
    }
    if own.get("uidBase").is_some() {
        own["uidBase"] = json!(g.uid_seq);
    }
    let mut rows = holdings(g);
    for key in ["hand", "board", "temp"] {
        if !own[key].is_array() {
            continue;
        }
        let row = rows[key].as_array_mut().unwrap();
        for (i, p) in list(own, key)
            .iter()
            .enumerate()
            .filter(|(_, p)| super::flag(p, "occupied"))
        {
            if key == "board" {
                row.push(p.clone());
            } else if let Some(cell) = row.get_mut(i) {
                *cell = p.clone();
            }
        }
        own[key] = rows[key].take();
    }
    own["bonds"] = bonds(g);
    own["tacticUpgrades"] = tactics(g);
    if let Some(c) = command(g) {
        own["command"] = c;
    }
    if !g.command_marks.is_empty() || own.get("commandMarks").is_some() {
        own["commandMarks"] = json!(g.command_marks);
    }
    let shop = &mut own["shop"];
    if shop.get("level").is_some() {
        shop["level"] = json!(g.shop.level);
    }
    if shop.get("frozen").is_some() || action == Some("refresh") {
        shop["frozen"] = json!(g.shop.frozen);
    }
    if shop.get("upgradePrice").is_some() || action == Some("upgrade") {
        shop["upgradePrice"] = json!(g.shop.upgrade_price as i64);
    }
    if shop.get("freeRefreshes").is_some() {
        shop["freeRefreshes"] = json!(g.shop.free_refreshes);
        shop["refreshPrice"] = json!(if g.shop.free_refreshes > 0 {
            0
        } else {
            g.d.refresh_price() as i64
        });
    }
    if shop.get("slots").is_some() {
        shop["slots"] = Value::Array(shelf(g));
    }
    let mut values = counters(g);
    values["gold"] = json!(g.stats.gold as i64);
    for (key, value) in stats.as_object_mut().unwrap() {
        if values.get(key).is_some() {
            *value = values[key].clone();
        }
    }
    let Some(op) = action else { return };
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
    for offer in offers.skip(list(shop, "rewardQueue").len().saturating_sub(usize::from(shop["rewardOffer"].is_object()))) {
        if !shop["rewardQueue"].is_array() {
            shop["rewardQueue"] = json!([]);
        }
        shop["rewardQueue"]
            .as_array_mut()
            .unwrap()
            .push(json!({"source":offer.source,"tier":offer.tier,"picks":offer.picks}));
    }
    if !matches!(op, "gain" | "prep" | "choice") {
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
