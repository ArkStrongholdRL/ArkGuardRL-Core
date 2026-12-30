//! Project a Game into the screen schema used by Session.
use super::{int, text, Data, Game, Kind, Offer, Piece, TACTICS};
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

fn holdings(g: &Game) -> Value {
    let row = |pieces: &[Option<Piece>]| pieces.iter().map(|p| p.as_ref().map(|p| record(g.d, p))).collect::<Vec<_>>();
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

fn tactics(g: &Game) -> Value {
    let mut result = json!({});
    for (kind, key) in TACTICS {
        let remaining: f64 = g
            .effects
            .iter()
            .filter(|e| e.get("key").and_then(Value::as_str) == Some(key))
            .filter_map(|e| e.get("counter")?.as_f64())
            .sum();
        if remaining > 0. {
            result[kind] = json!(remaining as i64);
        }
    }
    result
}

fn bonds(g: &Game) -> Value {
    let bonds: Vec<_> = g
        .bonds
        .iter()
        .enumerate()
        .filter_map(|(i, b)| {
            let v = b.as_ref()?;
            Some(json!({"bondId":g.d.bond(i as u8).id,"count":v.count,"layers":v.layers,
                    "tier":v.tier,"active":v.active}))
        })
        .collect();
    json!(bonds)
}

fn card(d: &Data, kind: Kind, id: u16, price: f64, sold: bool) -> Value {
    let id = if kind == Kind::Chess { &d.ch(id).id } else { &d.it(id).id };
    json!({"kind":kind.as_str(),"id":id,"price":price as i64,"sold":sold})
}

pub(super) fn summary(o: &Offer) -> Value {
    json!({"source":o.source,"tier":o.tier,"picks":o.picks})
}

pub fn command(g: &Game) -> Option<Value> {
    let skill = g.command_skill()?;
    let effect = text(skill, "effectId")?;
    let rec = g.command.as_ref()?.records.iter().find(|r| r.effect_id == effect)?;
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

/// One projection for both the visible seat and the compatibility receipt.
pub(in crate::live) fn own(g: &Game) -> Value {
    let mut own = holdings(g);
    own["funds"] = json!(g.funds as i64);
    own["lp"] = json!(g.lp as i64);
    own["bandId"] = json!(g.band_id);
    own["deployCap"] = json!(g.deploy_cap());
    own["uidBase"] = json!(g.uid_seq);
    own["bonds"] = bonds(g);
    own["tacticUpgrades"] = tactics(g);
    own["commandMarks"] = json!(g.command_marks);
    if let Some(c) = command(g) {
        own["command"] = c;
    }
    let shop = &g.shop;
    // Price hooks take a mutable seat. Projection must leave the original untouched.
    let mut probe = None;
    let slots: Vec<_> = shop
        .slots
        .iter()
        .map(|s| {
            s.as_ref().map(|x| {
                let price = if x.quoted || x.sold { x.base_price } else {
                    probe.get_or_insert_with(|| g.clone()).price_of(x)
                };
                let mut v = card(g.d, x.kind, x.id, price, x.sold);
                v["frozen"] = json!(x.frozen);
                v
            })
        })
        .collect();
    own["shop"] = json!({"level":shop.level,"frozen":shop.frozen,"upgradePrice":shop.upgrade_price as i64,
        "freeRefreshes":shop.free_refreshes,"refreshPrice":g.refresh_cost() as i64,
        "slots":slots,"rewardQueue":g.offers.iter().map(summary).collect::<Vec<_>>()});
    if let Some(o) = g.offers.first().filter(|o| !o.slots.is_empty()) {
        let slots: Vec<_> = o.slots.iter().map(|s| {
            (!s.sold).then(|| card(g.d, s.kind, s.id, s.price, false))
        }).collect();
        own["shop"]["rewardOffer"] = json!({"slots":slots,"picks":o.picks.unwrap_or(1),"taken":o.taken});
    }
    own
}

pub(in crate::live) fn counters(g: &Game) -> Value {
    let extra: std::collections::BTreeMap<_, _> = g.rc.extra.iter().cloned().collect();
    json!({"gold":g.stats.gold as i64,"buys":g.rc.buys,"sells":g.rc.sells,"spent":g.rc.spent as i64,
        "gainedChess":g.rc.gained_chess,"refreshes":g.rc.refreshes,"arts":g.rc.arts,"extra":extra,"counters":g.counters})
}
