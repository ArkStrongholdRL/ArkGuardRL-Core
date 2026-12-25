//! JSON descriptions shared by the episode log and the live Python seat.
use crate::econ::cands::Act;
use crate::game::{Game, Kind, Piece};
use serde_json::{json, Value};

pub fn detail_on() -> bool {
    static C: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *C.get_or_init(|| {
        std::env::var("SH_DETAIL")
            .map(|v| v == "1")
            .unwrap_or(false)
    })
}
fn piece_name(d: &crate::data::Data, kind: Kind, id: u16) -> String {
    match kind {
        Kind::Chess => d.ch(id).id.clone(),
        Kind::Item => d.it(id).id.clone(),
        Kind::Token => d.token_ids.get(id as usize).cloned().unwrap_or_default(),
    }
}
/// one action of the prep as [kind, the piece / slot it names …] (the names read before the action is applied)
pub fn act_detail(g: &Game, act: &Act) -> Option<Value> {
    let d = g.d;
    let pn = |u: u32| g.piece(u).map(|p| piece_name(d, p.kind, p.id));
    Some(match act {
        Act::End => return None,
        Act::Buy(i) => json!([
            "buy",
            g.shop
                .slots
                .get(*i)
                .and_then(|s| s.as_ref())
                .map(|s| piece_name(d, s.kind, s.id))
        ]),
        Act::Offer(i) => json!([
            "offer",
            g.offers
                .first()
                .and_then(|o| o.slots.get(*i))
                .map(|s| piece_name(d, s.kind, s.id))
        ]),
        Act::Sell(u) => json!(["sell", pn(*u)]),
        Act::Destroy(u) => json!(["destroy", pn(*u)]),
        Act::Field(u) => json!(["field", pn(*u)]),
        Act::Bench(u) => json!(["bench", pn(*u)]),
        // 4th: 1 when the item sits past the 5-slot equipment row (the overflow queue the real game does not let you equip from)
        Act::Equip(a, b) => json!([
            "equip",
            pn(*a),
            pn(*b),
            g.temp
                .iter()
                .position(|p| p.as_ref().map(|q| q.uid) == Some(*a))
                .map(|i| if i >= crate::game::TEMP_SIZE { 1 } else { 0 })
                .unwrap_or(0)
        ]),
        Act::Link(a, b) => json!(["link", pn(*a), pn(*b)]),
        a => json!([a.kind()]),
    })
}
/// a round as its fight starts (after the prep end): LP, funds, shop level, the board (operator, golden, row, column, facing,
/// items), the 整备区, the bonds (count, tier, layers; active or with layers) and the prep's actions
pub fn round_detail(g: &Game, r: i64, acts: Vec<Value>) -> Value {
    let d = g.d;
    let items = |p: &Piece| {
        p.items
            .iter()
            .map(|i| json!(d.it(i.id).id))
            .collect::<Vec<_>>()
    };
    let board: Vec<Value> = g
        .board
        .v
        .iter()
        .filter(|x| x.1.kind != Kind::Item)
        .map(|(k, p)| {
            let golden = p.kind == Kind::Chess && d.ch(p.id).is_golden;
            json!([
                piece_name(d, p.kind, p.id),
                if golden { 1 } else { 0 },
                k.0,
                k.1,
                p.dir.map(|x| x.as_str()),
                items(p)
            ])
        })
        .collect();
    let hand: Vec<Value> = g
        .hand
        .iter()
        .flatten()
        .map(|p| {
            let golden = p.kind == Kind::Chess && d.ch(p.id).is_golden;
            json!([
                piece_name(d, p.kind, p.id),
                if golden { 1 } else { 0 },
                items(p)
            ])
        })
        .collect();
    let mut bonds = serde_json::Map::new();
    for (i, b) in g.bonds.iter().enumerate() {
        if let Some(s) = b {
            if s.active || (s.layers != 0.0 && !s.layers.is_nan()) {
                bonds.insert(
                    d.bond(i as crate::data::BId).id.clone(),
                    json!([
                        crate::teach::jn(s.count),
                        s.tier,
                        crate::teach::jn(s.layers)
                    ]),
                );
            }
        }
    }
    // the item row as the prep ends: [item, slot] (slot ≥ 5 = the overflow queue)
    let items: Vec<Value> = g
        .temp
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            p.as_ref()
                .filter(|p| p.kind == Kind::Item)
                .map(|p| json!([piece_name(d, p.kind, p.id), i]))
        })
        .collect();
    let mut v = json!({ "r": r, "lp": crate::teach::jn(g.lp), "funds": crate::teach::jn(g.funds), "lvl": g.shop.level, "deploy": [g.deploy_count(), g.deploy_cap()],
            "board": board, "hand": hand, "items": items, "bonds": bonds, "acts": acts });
    // 2026-12-14 (for win rates per map and per enemy type): the map (round 1's record) and the round's enemy pick —
    // [type (factions.types: SPECIAL, FLY …), entry key (factions.entries), normal enemy, elite enemy, fly] — read only
    if let Some(o) = v.as_object_mut() {
        if r == 1 {
            o.insert("stage".into(), json!(g.stage_id));
        }
        if let Some(Some(pk)) = g.setup.picks.get(r as usize) {
            o.insert(
                "pick".into(),
                json!([pk.ty, pk.key, pk.normal, pk.elite, pk.fly]),
            );
        }
    }
    v
}
/// the offers still pending as the prep ends, read before endPrep lapses them: their open slots, blocked (no room for any),
/// lapse (dropped at this prep's end)
pub(super) fn offers_detail(g: &Game) -> Value {
    let d = g.d;
    Value::Array(g.offers.iter().map(|o| {
        let open: Vec<&crate::game::OfferSlot> = o.slots.iter().filter(|s| !s.sold).collect();
        json!({ "src": o.source, "tier": o.tier, "slots": open.iter().map(|s| piece_name(d, s.kind, s.id)).collect::<Vec<_>>(),
                "blocked": !open.is_empty() && open.iter().all(|s| g.hand_slot(s.kind).is_none()), "lapse": o.due <= g.preps_ended })
    }).collect())
}
