//! One action path for the standalone API and live Game. Screen observations
//! enter at import. The compatibility patch is output only.
use super::*;

pub(super) const VERSION: &str = "act3autochess@V3_1_2";
const TACTICS: [(&str, &str); 2] = [
    ("chess", "effect:builtin_next_buy_elite"),
    ("item", "effect:builtin_next_buy_golden_item"),
];

fn uncertain(reason: &str, observe: &[&str]) -> Value {
    json!({"status":"partial","reason":reason,"observe":observe,"patch":{}})
}

fn streams(g: &Game) -> [u32; 6] {
    [
        &g.rng_setup,
        &g.rng_shop,
        &g.rng_meta,
        &g.rng_draft,
        &g.rng_waves,
        &g.rng_bots,
    ]
    .map(|r| r.state())
}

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

fn holdings(g: &Game) -> Value {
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

fn restore_ids(g: &mut Game, own: &Value, shop_action: bool) -> Res<()> {
    // seat() normally assigns synthetic ids to attachments. A real return must
    // retain the original item (including any pending promotion in the caller).
    let mut ids = BTreeSet::new();
    let mut tiles = BTreeSet::new();
    for area in ["hand", "temp", "board"] {
        for v in list(own, area).iter().filter(|v| !v.is_null()) {
            let uid = |v: &Value| {
                v.as_u64()
                    .filter(|n| (1..=1_000_000_000).contains(n))
                    .map(|n| n as u32)
                    .ok_or("invalid uid")
            };
            let id = uid(&v["uid"])?;
            if !ids.insert(id) {
                return Err("duplicate uid".into());
            }
            if area == "board" && !tiles.insert((int(v, "row"), int(v, "col"))) {
                return Err("duplicate tile".into());
            }
            let p = g.piece_mut(id).ok_or("missing piece")?;
            if let Some(meta) = v["meta"].as_object() {
                p.meta.extend(meta.clone());
            }
            let items = list(v, "itemUids");
            if p.items.len() != items.len() {
                if shop_action {
                    // No attachment moves in an ordinary shop operation. Never
                    // export seat()'s temporary identities if a hook moves one.
                    continue;
                }
                return Err("missing itemUids".into());
            }
            for (item, x) in p.items.iter_mut().zip(items) {
                item.uid = uid(x)?;
                if !ids.insert(item.uid) {
                    return Err("duplicate item uid".into());
                }
            }
        }
    }
    g.uid_seq = ids.last().copied().unwrap_or(0).max(
        int(own, "uidBase")
            .unwrap_or(0)
            .try_into()
            .map_err(|_| "uidBase")?,
    );
    if g.uid_seq > 1_000_000_000 {
        return Err("invalid uidBase".into());
    }
    Ok(())
}

fn check_counters(g: &Game, stats: &Value, op: &str, target: &Value) -> Res<Option<Value>> {
    // A zero counter must be supplied explicitly by a caller starting a
    // fresh round/game. Missing history is not evidence of a first purchase.
    let buffs = g
        .band_meta_row()
        .map(|v| list(v, "buffs"))
        .unwrap_or_default();
    for buff in buffs {
        let need = match text(buff, "key") {
            Some(
                "refresh_shop_count_gain_coin_bond_char_chess" | "n_round_refresh_cnt_gain_coin",
            ) if op == "refresh" => {
                if int(stats, "refreshes").is_none() {
                    return Ok(Some(uncertain(
                        "missing refresh history",
                        &["stats.refreshes"],
                    )));
                }
                if text(buff, "key") == Some("n_round_refresh_cnt_gain_coin") {
                    continue;
                }
                if !stats["extra"].is_object() {
                    return Ok(Some(uncertain("missing grant history", &["stats.extra"])));
                }
                "counters"
            }
            Some("shop_up_bond_refresh_once" | "up_shop_next_refresh_must_present_bond_char")
                if matches!(op, "refresh" | "upgrade") =>
            {
                "counters"
            }
            Some("buy_bond_char_cnt_gain_equip") if op == "buy" => "counters",
            Some("gain_bond_cnt_shop_up_discount")
                if matches!(op, "buy" | "reward" | "upgrade" | "gain") =>
            {
                "counters"
            }
            Some("sell_char_swap_shop_char") if op == "sell" => "extra",
            Some(
                "promote_char_extra_award"
                | "promote_equip_extra_award"
                | "buy_bond_char_gain_coin"
                | "round_start_gain_coin_by_bond_char_chess_buy",
            ) if matches!(op, "buy" | "sell" | "reward" | "gain") => "extra",
            _ => continue,
        };
        if !stats[need].is_object() {
            return Ok(Some(uncertain(
                "missing command counters",
                &["hand", "temp", "board", "shop"],
            )));
        }
    }
    if !stats["counters"].is_object() && op != "sell" && text(target, "kind") == Some("chess") {
        let cid = chess(g.d, text(target, "id").ok_or("missing id")?)?;
        if g.d
            .ch(cid)
            .garrisons
            .iter()
            .filter_map(|k| g.d.garrison(k))
            .any(|r| {
                matches!(
                    r.effect_key.as_str(),
                    "SERVER_GAIN_FREE_REFRESH_UPGRADE_COUNT" | "SERVER_ADD_BOND_UPGRADE_LAYER"
                )
            })
        {
            return Ok(Some(uncertain(
                "missing gain history",
                &["hand", "board", "temp", "freeRefreshes"],
            )));
        }
    }
    Ok(None)
}

fn describe(
    g: &Game,
    before: Value,
    funds: f64,
    stats: &Value,
    op: &str,
    slot: usize,
    shop_changed: bool,
    merges: (i64, i64),
) -> Res<Value> {
    let mut patch = holdings(g);
    patch
        .as_object_mut()
        .unwrap()
        .retain(|k, v| before[k] != *v);
    let mut observe = Vec::new();
    let mut reasons = Vec::new();
    if g.live.unwrap().unknown_payout {
        observe.push("funds");
        reasons.push("missing paid bond tiers");
    } else {
        patch["funds"] = json!(g.funds as i64);
        patch["fundsDelta"] = json!((g.funds - funds) as i64);
    }
    if shop_changed {
        observe.push("shop");
        reasons.push("shop slots or upgrade price changed");
    }
    patch["freeRefreshes"] = json!(g.shop.free_refreshes);
    // A skipped random draw may allocate an additional item identity.
    if g.live.unwrap().unknown_items == 0 {
        patch["uidBase"] = json!(g.uid_seq);
    }
    patch["merges"] = json!({"chess":g.stats.merges-merges.0,"item":g.stats.item_merges-merges.1});
    patch["stats"] = counters(g);
    for key in ["extra", "counters"] {
        if !stats[key].is_object() {
            patch["stats"].as_object_mut().unwrap().remove(key);
        }
    }
    if g.live.unwrap().unknown_refresh {
        patch.as_object_mut().unwrap().remove("freeRefreshes");
        observe.push("freeRefreshes");
        reasons.push("random free refresh");
    }
    if op == "buy" {
        patch["soldSlot"] = json!(slot);
    }
    let retained = g.offers.first().is_some_and(|o| o.source == "live");
    let added: Vec<_> = g
        .offers
        .iter()
        .skip(usize::from(retained))
        .map(|o| json!({"source":o.source,"tier":o.tier,"picks":o.picks}))
        .collect();
    patch["rewards"] = json!({"consumed":op=="reward"&&!retained,"added":added});
    if op == "reward" {
        patch["takenSlot"] = json!(slot);
        if retained {
            patch["rewards"]["taken"] = json!(g.offers[0].taken);
        }
    }
    let mut result = json!({});
    if g.stats.merges > merges.0 {
        // Different clients can keep different tiles. Never expose a guessed
        // destination, including a guessed facing or owner for a summon.
        let tiles: Vec<_> = list(&before, "board")
            .iter()
            .filter(|piece| {
                text(piece, "kind") == Some("chess")
                    && g.find(piece["uid"].as_u64().unwrap() as u32).is_none()
            })
            .map(|p| json!([p["row"], p["col"]]))
            .collect();
        if tiles.len() > 1 {
            observe.push("board");
            reasons.push("ambiguous merge tile");
            result["boardSlots"] = json!(tiles);
            patch.as_object_mut().unwrap().remove("board");
        }
    }
    let unknown = g.live.unwrap().unknown_items;
    if unknown > 0 {
        observe.push("temp");
        reasons.push("random equipment");
        // A draw may fuse with an existing item. Only narrow a single draw
        // when no equipped, visible or overflow item can participate.
        if unknown == 1
            && g.temp.iter().all(Option::is_none)
            && g.board
                .v
                .iter()
                .map(|(_, p)| p)
                .chain(g.hand.iter().flatten())
                .all(|p| p.items.is_empty())
        {
            result["rackSlots"] = json!([TEMP_SIZE - 1]);
        } else {
            // A worn copy can be consumed outside the ambiguous merge tiles.
            result.as_object_mut().unwrap().remove("boardSlots");
            // A draw can consume loose or worn copies. The resulting merges
            // can in turn allocate identities and enqueue commander rewards.
            for area in ["hand", "board"] {
                let worn = list(&before, area)
                    .iter()
                    .chain(list(&patch, area))
                    .any(|p| !list(p, "items").is_empty());
                if (worn || patch.get(area).is_some()) && !observe.contains(&area) {
                    observe.push(area);
                }
            }
            patch.as_object_mut().unwrap().retain(|k, _| {
                matches!(
                    k.as_str(),
                    "soldSlot" | "takenSlot" | "funds" | "fundsDelta"
                )
            });
            observe.extend(["rewardOffer", "freeRefreshes"]);
        }
    }
    if (!added.is_empty() || (op == "reward" && !retained)) && !observe.contains(&"rewardOffer") {
        observe.push("rewardOffer");
        reasons.push("observe next offer");
    }
    if !reasons.is_empty() {
        result["reason"] = json!(reasons.join(", "));
    }
    result["status"] = json!(if observe.is_empty() {
        "exact"
    } else {
        "partial"
    });
    result["observe"] = json!(observe);
    result["patch"] = patch;
    Ok(result)
}

fn tactics(g: &Game) -> Value {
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

fn bonds(g: &Game) -> Value {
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

fn shelf(g: &Game) -> Vec<Value> {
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

/// Render the engine into the device schema. Unread fields stay absent.
/// Do not export synthetic attachment IDs or results of hidden draws.
pub(super) fn export(g: &Game, state: &mut Value, stats: &mut Value, op: &str) {
    let own = &mut state["self"];
    own["funds"] = json!(g.funds as i64);
    if own["uidBase"].is_u64() {
        own["uidBase"] = json!(g.uid_seq);
    }
    let rows = holdings(g);
    for key in ["hand", "board", "temp"] {
        if list(own, key)
            .iter()
            .all(|p| list(p, "items").len() == list(p, "itemUids").len())
        {
            own[key] = rows[key].clone();
        }
    }
    own["bonds"] = bonds(g);
    if own["tacticUpgrades"].is_object() {
        own["tacticUpgrades"] = tactics(g);
    }
    if let Some(effect) = g
        .command
        .as_ref()
        .and_then(|c| c.current_effect_id.as_deref())
    {
        if text(&own["command"], "effectId") != Some(effect) {
            own["command"] = json!({"effectId":effect});
        }
    }
    let shop = &mut own["shop"];
    shop["level"] = json!(g.shop.level);
    if shop["frozen"].is_boolean() || op == "refresh" {
        shop["frozen"] = json!(g.shop.frozen);
    }
    if shop["upgradePrice"].is_number() || op == "upgrade" {
        shop["upgradePrice"] = json!(g.shop.upgrade_price as i64);
    }
    shop["freeRefreshes"] = json!(g.shop.free_refreshes);
    shop["refreshPrice"] = json!(if g.shop.free_refreshes > 0 {
        0
    } else {
        g.d.refresh_price() as i64
    });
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
    if op != "gain" {
        if let Some(step) = int(stats, "steps") {
            stats["steps"] = json!(step + 1);
        }
    }
}

fn counters(g: &Game) -> Value {
    let extra: std::collections::BTreeMap<_, _> = g.rc.extra.iter().cloned().collect();
    json!({"buys":g.rc.buys,"sells":g.rc.sells,"spent":g.rc.spent as i64,
        "gainedChess":g.rc.gained_chess,"refreshes":g.rc.refreshes,"arts":g.rc.arts,"extra":extra,"counters":g.counters})
}

fn restore_counters(g: &mut Game, stats: &Value) -> Res<()> {
    if let Some(extra) = stats["extra"].as_object() {
        for (key, value) in extra {
            let n = value
                .as_f64()
                .filter(|n| *n >= 0.)
                .ok_or("invalid round counter")?;
            g.rc.extra.retain(|(k, _)| k != key);
            g.rc.extra.push((key.clone(), n));
        }
    }
    if let Some(counters) = stats["counters"].as_object() {
        for (key, value) in counters {
            g.set_counter(key, value.as_f64().ok_or("invalid counter")?);
        }
    }
    Ok(())
}

pub(super) fn import<'d>(sh: &'d Shared, req: &Value) -> Res<Game<'d>> {
    let (mut game, _) = seat(sh, req)?;
    let g = &mut game;
    let own = &req["state"]["self"];
    let stats = &req["stats"];
    restore_ids(g, own, true)?;
    restore_counters(g, stats)?;
    g.stats.gold = num(stats, "gold").unwrap_or(0.);
    for (kind, key) in TACTICS {
        if let Some(n) = int(&own["tacticUpgrades"], kind).filter(|n| *n > 0) {
            let effect = json!({"id":key,"key":key,"battle":false,"counter":n});
            g.add_effect(effect.as_object().unwrap().clone());
        }
    }
    Ok(game)
}

fn project(sh: &Shared, req: &Value) -> Res<Value> {
    let _view = ViewGuard::new();
    run(sh, req, None).map(|(receipt, _)| receipt)
}

/// The caller owns the candidate and publishes it only after successful
/// validation. A rejection or an unobservable draw cannot mutate the seat.
pub(super) fn run<'d>(
    sh: &'d Shared,
    req: &Value,
    candidate: Option<&mut Game<'d>>,
) -> Res<(Value, bool)> {
    let unavailable = |receipt| Ok((receipt, false));
    let session = candidate.is_some();
    let state = &req["state"];
    let own = &state["self"];
    let shop = &own["shop"];
    let a = &req["action"];
    let op = text(a, "op").ok_or("missing op")?;
    let shop_action = session && matches!(op, "refresh" | "freeze" | "upgrade");
    let gain = session && op == "gain";
    let (id, price, slot) = if shop_action || gain {
        ("", 0, 0)
    } else {
        let id = text(a, "id").ok_or("missing target id")?;
        let price = int(a, "price").filter(|x| *x >= 0).ok_or("invalid price")?;
        let slot = a["slot"].as_u64().ok_or("missing slot")? as usize;
        (id, price, slot)
    };
    let mode = sh.d.mode_id.as_str();
    if !sh.d.config["modes"][mode].is_object()
        || text(&state["config"], "modeId").is_some_and(|s| s != mode)
        || text(req, "version") != Some(VERSION)
        || text(&sh.d.config["version"], "id") != Some(VERSION)
    {
        return Err("unsupported mode or data version".into());
    }
    if !shop_action && !gain && !matches!(op, "buy" | "sell" | "reward") {
        return Err("unsupported action".into());
    }
    if !int(&state["match"], "round").is_some_and(|r| sh.d.supports_round(r))
        || !int(shop, "level").is_some_and(|l| (1..=sh.d.max_shop_level()).contains(&l))
        || !int(own, "funds").is_some_and(|n| n >= 0)
        || !int(shop, "freeRefreshes").is_some_and(|n| n >= 0)
        || list(own, "hand").len() != HAND_SIZE
        || list(own, "temp").len() < TEMP_SIZE
        || !own["board"].is_array()
    {
        return unavailable(uncertain(
            "incomplete seat",
            &["hand", "temp", "board", "shop", "funds"],
        ));
    }
    let reward = &shop["rewardOffer"];
    if shop_action && (reward.is_object() || flag(shop, "rewardPending")) {
        return Err("outstanding reward".into());
    }
    let target = if gain {
        list(a, "grants").first().ok_or("empty observed grant")?
    } else if shop_action {
        &Value::Null
    } else {
        let row = if op == "sell" {
            let area = text(a, "area").ok_or("missing sale area")?;
            if !matches!(area, "board" | "hand") {
                return Err("invalid sale area".into());
            }
            list(own, area)
        } else if op == "reward" {
            list(reward, "slots")
        } else {
            list(shop, "slots")
        };
        let target = row.get(slot).ok_or("slot out of range")?;
        if text(target, "id") != Some(id)
            || flag(target, "sold")
            || !matches!(text(target, "kind"), Some("chess" | "item"))
        {
            return Err("stale or unavailable target".into());
        }
        if op == "buy"
            && (int(target, "price") != Some(price)
                || reward.is_object()
                || flag(shop, "rewardPending"))
        {
            return Err("stale price or outstanding reward".into());
        }
        target
    };
    if ["hand", "temp", "board"]
        .iter()
        .flat_map(|k| list(own, k))
        .any(|p| {
            !p.is_null()
                && (!p["uid"]
                    .as_u64()
                    .is_some_and(|n| (1..=1_000_000_000).contains(&n))
                    || (!shop_action && list(p, "items").len() != list(p, "itemUids").len()))
        })
    {
        return unavailable(uncertain(
            "missing piece or equipment identity",
            &["hand", "temp", "board"],
        ));
    }
    // seat validates the mode-legal identity and restores the current command.
    // Full-chain compatibility is required only for opening a simulation.
    let mut standalone;
    let g = if let Some(game) = candidate {
        if let Some(st) = game.diy.as_deref() {
            crate::diy::restore_view(st);
        }
        game
    } else {
        standalone = seat(sh, req)?.0;
        restore_ids(&mut standalone, own, false)?;
        restore_counters(&mut standalone, &req["stats"])?;
        &mut standalone
    };
    if let Err(reason) = g.validate_trade_buffs() {
        return unavailable(uncertain(
            &reason,
            &["hand", "temp", "board", "shop", "funds"],
        ));
    }
    let live = g.live.unwrap();
    g.live = Some(LiveView {
        projecting: true,
        right_half: live.right_half,
        enemy_scale: live.enemy_scale,
        enemy_attack: live.enemy_attack,
        ..Default::default()
    });
    if g.bond_choice.as_ref().is_some_and(|v| v.1.is_none()) {
        return unavailable(uncertain("bond choice unresolved", &["bonds"]));
    }
    let stats = &req["stats"];
    if session
        && text(g.command_skill().unwrap_or(&Value::Null), "unlockType")
            == Some("band_skill_load_by_coin_cost")
        && num(stats, "gold").is_none()
        && matches!(op, "buy" | "upgrade" | "refresh")
    {
        return unavailable(uncertain("missing cumulative spend", &["stats.gold"]));
    }
    if let Some(partial) = check_counters(g, stats, op, target)? {
        return unavailable(partial);
    }
    // The dialog is external. It supplies the next offer, including
    // remaining picks. Only newly generated offers belong in this receipt.
    g.offers.clear();
    let merges = (g.stats.merges, g.stats.item_merges);
    let before = holdings(g);
    let funds = g.funds;
    let rng = streams(g);
    // soldSlot already describes the ordinary purchase. Detect every other
    // change, including a forced swap that needs no random draw.
    let old_layout = g.shop.layout;
    let upgrade_price = g.shop.upgrade_price;
    let mut expected_shop = g.shop.slots.clone();
    if op == "buy" {
        if let Some(Some(card)) = expected_shop.get_mut(slot) {
            card.sold = true;
        }
    }
    match op {
        "gain" => {
            let grants = list(a, "grants");
            let source = match text(a, "source") {
                Some("prep") => "prep",
                Some("choice") => "choice",
                _ => return Err("unknown grant source".into()),
            };
            for grant in grants {
                let (kind, id) = kind_id(g.d, grant)?;
                let uid = match kind {
                    Kind::Chess if grants.len() == 1 => g.acquire_chess(id, source, false, false),
                    Kind::Item => g.acquire_item(id, source, false, false, false, true),
                    _ => return Err("expected one operator or a batch of items".into()),
                }
                .ok_or("cannot apply observed grant")?;
                if let Some(index) = grant.get("slot") {
                    let slot = index.as_u64().ok_or("invalid grant slot")? as usize;
                    let row = if kind == Kind::Item {
                        &g.temp[..]
                    } else {
                        &g.hand[..]
                    };
                    let piece = row
                        .get(slot)
                        .and_then(Option::as_ref)
                        .filter(|p| p.uid == uid)
                        .ok_or("grant position differs")?;
                    if kind == Kind::Item
                        && grant["golden"]
                            .as_bool()
                            .is_some_and(|gold| g.d.it(piece.id).is_golden != gold)
                    {
                        return Err("grant variant differs".into());
                    }
                }
            }
        }
        "refresh" => {
            let cost = if g.shop.free_refreshes > 0 {
                0.
            } else {
                g.d.refresh_price()
            };
            if num(a, "price").is_some_and(|p| p != cost) {
                return Err("stale refresh quote".into());
            }
            g.refresh()?;
        }
        "freeze" => g.freeze()?,
        "upgrade" => {
            if num(a, "price").is_some_and(|p| p != upgrade_price) {
                return Err("stale upgrade quote".into());
            }
            g.level_up()?;
        }
        "sell" => {
            if a["uid"] != target["uid"] {
                return Err("stale sale uid".into());
            }
            let uid = target["uid"].as_u64().unwrap() as u32;
            if !(session && flag(a, "estimated"))
                && g.sell_price_of(g.piece(uid).ok_or("missing sale piece")?) != price as f64
            {
                return Err("sale quote differs".into());
            }
            g.sell(uid)?;
        }
        "reward" => {
            if price != 0 || (!target["price"].is_null() && int(target, "price") != Some(0)) {
                return Err("not a free choice".into());
            }
            let slots = offer_slots(g.d, reward)?;
            let picks = int(reward, "picks").unwrap_or(1);
            let taken = int(reward, "taken").unwrap_or(0);
            if taken < 0 || taken >= picks || picks > slots.len() as i64 {
                return Err("invalid reward counters".into());
            }
            g.offers.push(Offer {
                tier: None,
                source: "live".into(),
                label: None,
                slots,
                picks: Some(picks),
                taken,
                due: i64::MAX,
            });
            // The source is consumed before the chosen recruit can merge
            // and return worn equipment to the newly freed rack slot.
            if let Some(uid) = a.get("sourceItemUid").filter(|_| session) {
                let uid = uid
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or("invalid reward source uid")?;
                if !g
                    .temp
                    .iter()
                    .take(TEMP_SIZE)
                    .flatten()
                    .any(|p| p.uid == uid && p.kind == Kind::Item)
                    || !g.destroy_piece(uid)
                {
                    return Err("unavailable reward source".into());
                }
            }
            if let Some(uid) = a.get("consumeUid").filter(|_| session) {
                let uid = uid
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or("invalid sacrifice uid")?;
                if !g.piece(uid).is_some_and(|p| p.kind == Kind::Chess) || !g.destroy_piece(uid) {
                    return Err("unavailable sacrifice target".into());
                }
            }
            g.pick_reward(slot)?;
        }
        _ => g.buy(slot)?,
    }
    // A trade can unlock a different command.
    if let Err(reason) = g.validate_trade_buffs() {
        return unavailable(uncertain(
            &reason,
            &["hand", "temp", "board", "shop", "funds"],
        ));
    }
    if gain {
        g.funds = funds;
    }
    if g.live.unwrap().unknown_chess {
        let mut result = uncertain(
            "random operator grant",
            &[
                "slots",
                "hand",
                "temp",
                "board",
                "rewardOffer",
                "freeRefreshes",
                "funds",
                "bonds",
                "upgradePrice",
                "uidBase",
                "stats",
            ],
        );
        result["patch"] = if op == "sell" {
            json!({"removedUid":a["uid"]})
        } else {
            json!({"frozen":false,"refreshCost": if int(shop,"freeRefreshes").unwrap_or(0)>0 {0} else {g.d.refresh_price() as i64}})
        };
        return unavailable(result);
    }
    if streams(g) != rng {
        if gain {
            return unavailable(uncertain(
                "unresolved grant effects",
                &["hand", "temp", "board"],
            ));
        }
        let mut result = uncertain(
            "random grant or hidden pool",
            &["hand", "temp", "board", "funds", "shop"],
        );
        if session {
            result["observe"] = json!([
                "hand",
                "temp",
                "board",
                "funds",
                "slots",
                "freeRefreshes",
                "rewardOffer",
                "upgradePrice",
                "bonds",
                "command"
            ]);
            if op == "refresh" {
                result["patch"]["frozen"] = json!(false);
            }
            if op == "upgrade" {
                result["patch"]["level"] = json!(g.shop.level);
            }
        }
        if op == "buy" {
            result["patch"]["soldSlot"] = json!(slot);
        }
        if op == "sell" {
            result["patch"]["removedUid"] = a["uid"].clone();
        }
        if op == "reward" {
            result["patch"]["takenSlot"] = json!(slot);
        }
        return unavailable(result);
    }
    if shop_action
        && before != holdings(g)
        && ["hand", "board", "temp"]
            .iter()
            .flat_map(|k| list(own, k))
            .any(|p| list(p, "items").len() != list(p, "itemUids").len())
    {
        return unavailable(uncertain(
            "equipment identity needed by shop effect",
            &["hand", "board", "temp"],
        ));
    }
    let allocated = g.uid_seq;
    let mut result = describe(
        g,
        before,
        funds,
        stats,
        op,
        slot,
        if session {
            !shop_action && g.shop.slots != expected_shop
        } else {
            g.shop.slots != expected_shop || g.shop.upgrade_price != upgrade_price
        },
        merges,
    )?;
    if session {
        // Harness numbers chess first and equipment last. Expansion keeps
        // existing cards at their screen coordinates. The new empty cell takes
        // the old equipment index in screen order (last in Harness order).
        let expanded = op == "upgrade" && g.shop.slots.len() != expected_shop.len();
        let mapped = expanded
            && old_layout == Some((expected_shop.len().saturating_sub(1), 1))
            && g.shop.layout == Some((expected_shop.len(), 1))
            && g.shop.slots.len() == expected_shop.len() + 1
            && !expected_shop.is_empty()
            && g.shop.slots[expected_shop.len() - 1].is_none();
        let observe_slots = match op {
            "refresh" => Some("refresh draw"),
            "upgrade" if expanded && !mapped => Some("unknown shop layout"),
            _ => None,
        };
        // Even if a later draw is unknown, already allocated identities
        // cannot be issued again while the reader resolves the draw.
        if own["uidBase"].is_u64() {
            result["allocatedThrough"] = json!(allocated);
        }
        let patch = &mut result["patch"];
        if !own["uidBase"].is_u64() {
            patch.as_object_mut().unwrap().remove("uidBase");
        }
        if op == "upgrade"
            || (shop["upgradePrice"].is_number() && upgrade_price != g.shop.upgrade_price)
        {
            patch["upgradePrice"] = json!(g.shop.upgrade_price as i64);
        }
        if shop_action {
            patch["level"] = json!(g.shop.level);
            patch["frozen"] = json!(g.shop.frozen);
            if observe_slots.is_none() {
                if mapped {
                    // The live seat and subsequent requests use device order.
                    g.shop.slots.rotate_right(1);
                }
                patch["slots"] = Value::Array(shelf(g));
            }
        }
        if patch.get("stats").is_some() {
            if let Some(effect) = g
                .command
                .as_ref()
                .and_then(|c| c.current_effect_id.as_deref())
            {
                if text(&own["command"], "effectId") != Some(effect) {
                    patch["command"] = json!({"effectId":effect});
                }
            }
            if own["tacticUpgrades"].is_object() {
                patch["tacticUpgrades"] = tactics(g);
            }
            patch["stats"]["gold"] = json!(g.stats.gold as i64);
            patch["stats"]
                .as_object_mut()
                .unwrap()
                .retain(|k, _| stats.get(k).is_some_and(|v| !v.is_null()));
            patch["bonds"] = bonds(g);
        }
        if let Some(reason) = observe_slots {
            result["observe"]
                .as_array_mut()
                .unwrap()
                .push(json!("slots"));
            result["status"] = json!("partial");
            result["reason"] = json!(format!(
                "{reason}{}",
                text(&result, "reason")
                    .map(|r| format!(", {r}"))
                    .unwrap_or_default()
            ));
        }
    }
    Ok((result, true))
}

pub fn transaction(sh: &Shared, req: &Value) -> Res<Value> {
    Ok(project(sh, req).unwrap_or_else(
        |reason| json!({"status":"rejected","reason":reason,"patch":{},"observe":[]}),
    ))
}

#[test]
fn sargon_discount_alone_invalidates_shop() {
    let sh = Shared::load_mode(None, "mode_single_20");
    let id = "chess_char_1_02_a";
    let mut req = json!({
        "version": VERSION,
        "state": {
            "match": {"round": 1, "stageId": "act3autochess_m09"},
            "self": {
                "bandId": "band_sargon", "funds": 10, "lp": 24,
                "hand": vec![Value::Null; HAND_SIZE], "board": [], "temp": vec![Value::Null; TEMP_SIZE],
                "shop": {"level": 3, "upgradePrice": 6, "freeRefreshes": 0,
                         "slots": [{"kind": "chess", "id": id, "price": 2}]}
            }
        },
        "action": {"op": "buy", "slot": 0, "id": id, "price": 2},
        "stats": {"counters": {"command:discount": 1}, "extra": {}}
    });
    let ordinary = project(&sh, &req).unwrap();
    assert_eq!(ordinary["status"], "exact", "{ordinary}");
    req["stats"]["counters"]["command:discount"] = json!(2);
    let discounted = project(&sh, &req).unwrap();
    assert_eq!(discounted["status"], "partial", "{discounted}");
    assert_eq!(discounted["observe"], json!(["shop"]));
    assert_eq!(discounted["patch"]["soldSlot"], 0);
}
