//! bandCommandEffects.js prepares the first actionable buff before payment,
//! then applies the saved draws and targets once.

use super::registry::{self, Action, Rule};
use super::{buffs, CommandTarget, Params, DISCOUNTS};
use crate::data::{BId, CId, IId};
use crate::game::{Draw, Game, Kind};
use serde_json::{json, Value};

pub(super) fn chess_slots(g: &Game) -> Vec<usize> {
    g.shop
        .slots
        .iter()
        .enumerate()
        .filter_map(|(i, s)| match s {
            Some(s) if s.kind == Kind::Chess && !s.sold => Some(i),
            _ => None,
        })
        .collect()
}

/// PlayerState.transformChess: return the carrier and its equipment, then gain
/// the replacement through the ordinary acquisition path (including merges).
fn transform_chess(g: &mut Game, uid: u32, id: u16) -> Option<u32> {
    let loc = g.find(uid)?;
    if g.at(loc).kind != Kind::Chess || g.chess_excluded(id) {
        return None;
    }
    let mut carrier = g.detach(loc);
    g.remove_tokens_of(carrier.uid);
    let items = std::mem::take(&mut carrier.items);
    g.return_copies(&mut carrier);
    for item in items {
        g.stow(item, true, None);
    }
    g.check_item_merges(false);
    let gained = g.acquire_chess(id, "transform", true, false);
    g.recompute();
    gained
}

/// Only the results of the draws and the pre-payment snapshots are retained.
/// A missing plan is a rejected action, even if a cost modifier was present.
pub(super) enum CommandPlan {
    Unobserved,
    Remove(u32),
    Discount(f64, f64),
    Replace(usize, Kind, u16),
    Copy(CId, Vec<IId>),
    AddLayers(Vec<BId>, f64),
    Promote(u32),
    Gold(f64),
    Trigger(u32, String),
    Transform(u32, CId),
    Take(Vec<usize>),
    Sell(u32, Vec<BId>, f64),
    Refresh(Vec<CId>),
    Gain(Vec<CId>),
    Mark(Value, Option<usize>),
}

fn take_shop(g: &mut Game, count: Option<usize>) -> Option<CommandPlan> {
    let mut slots = chess_slots(g);
    // Even TakeAll shuffles. The acquisition order can change subsequent merges.
    let n = count.unwrap_or(slots.len()).min(slots.len());
    if n > 0 && g.defer_draw(Draw::Take(n)) { return Some(CommandPlan::Unobserved); }
    g.rng_meta.shuffle(&mut slots);
    if let Some(n) = count {
        slots.truncate(n);
    }
    if slots.is_empty() {
        return None;
    }
    Some(CommandPlan::Take(slots))
}

fn refresh(
    g: &mut Game,
    count: usize,
    tier: Option<i64>,
    bond: Option<BId>,
    filter: Option<&dyn Fn(CId) -> bool>,
) -> Option<CommandPlan> {
    if g.defer_draw(Draw::Shop) { return Some(CommandPlan::Unobserved); }
    let level = g.shop.level;
    let mut ids = Vec::with_capacity(count);
    for _ in 0..count {
        if let Some(id) = g.roll_chess(level, tier, bond, filter, false, &[]) {
            ids.push(id);
        }
    }
    // Only the higher-tier command needs every draw to succeed.
    if tier.is_some() && ids.len() < count {
        return None;
    }
    Some(CommandPlan::Refresh(ids))
}

pub(super) fn command_plan(
    g: &mut Game,
    skill: &Value,
    target: CommandTarget,
) -> Option<CommandPlan> {
    use CommandPlan::*;
    let d = g.d;
    let level = g.shop.level;
    let (p, action) = buffs(skill).iter().find_map(|b| match registry::rule(b) {
        Some(Rule::Action(action)) => Some((Params(b), action)),
        _ => None,
    })?;
    Some(match action {
        Action::Discount => {
            let times = p.num("times", 0.0).trunc();
            if times <= 0.0 {
                return None;
            }
            Discount(times, p.num("count", 0.0))
        }
        Action::RerollSlot => {
            let CommandTarget::Shop(i) = target else {
                return None;
            };
            let tier = d.chess_tier(g.shop.slots.get(i)?.as_ref()?.id);
            if g.defer_draw(Draw::Slot(i)) { return Some(Unobserved); }
            Replace(
                i,
                Kind::Chess,
                g.roll_chess(6, Some(tier), None, None, false, &[])?,
            )
        }
        Action::Copy => {
            let CommandTarget::Chess(uid) = target else {
                return None;
            };
            let piece = g.piece(uid)?;
            Copy(piece.id, piece.items.iter().map(|item| item.id).collect())
        }
        Action::GrowLayers => {
            let CommandTarget::Chess(uid) = target else {
                return None;
            };
            let active: Vec<_> = crate::bonds::piece_bonds(d, g.piece(uid)?)
                .into_iter()
                .filter(|b| g.bond_active(*b))
                .collect();
            if active.is_empty() {
                return None;
            }
            AddLayers(active, p.num("initial_count", 0.0))
        }
        Action::Promote => {
            let CommandTarget::Chess(uid) = target else {
                return None;
            };
            Promote(uid)
        }
        Action::Gold => {
            let lo = p.num("mingold", 0.0);
            let hi = p.num("maxgold", lo).max(lo);
            g.draw_amount(lo, hi, Draw::FundsAndCooldown).map_or(Unobserved, Gold)
        }
        Action::Trigger => {
            let CommandTarget::Chess(uid) = target else {
                return None;
            };
            Trigger(uid, p.get("event")?.as_str()?.to_owned())
        }
        Action::UpgradeTier => {
            let CommandTarget::Chess(uid) = target else {
                return None;
            };
            let tier = (d.chess_tier(g.piece(uid)?.id) + 1).min(6);
            if g.defer_draw(Draw::Chess(1)) { return Some(Remove(uid)); }
            Transform(uid, g.roll_chess(6, Some(tier), None, None, false, &[])?)
        }
        Action::TakeSome => take_shop(g, Some(p.count(0) as usize))?,
        Action::TakeAll => take_shop(g, None)?,
        Action::Sell => {
            let CommandTarget::Chess(uid) = target else {
                return None;
            };
            let tier = d.chess_tier(g.piece(uid)?.id) as f64;
            let active = g
                .bonds
                .iter()
                .enumerate()
                .filter_map(|(i, s)| s.filter(|s| s.active).map(|_| i as BId))
                .collect();
            Sell(uid, active, tier)
        }
        Action::RefreshHigher => {
            let count = p.count(d.shop_slots(level).0) as usize;
            let tier = (level + p.int("lv_up", 0)).min(6);
            refresh(g, count, Some(tier), None, None)?
        }
        Action::RefreshBoard => {
            let count = p.count(d.shop_slots(level).0) as usize;
            let board_ids: Vec<_> = g
                .board
                .v
                .iter()
                .filter(|(_, p)| p.kind == Kind::Chess)
                .map(|(_, p)| d.base_chess(p.id))
                .collect();
            let on_board = |c: CId| board_ids.contains(&d.base_chess(c));
            refresh(g, count, None, None, Some(&on_board))?
        }
        Action::RefreshBond => {
            let count = p.count(d.shop_slots(level).0) as usize;
            let bond = p.bond(g)?;
            refresh(g, count, None, Some(bond), None)?
        }
        Action::RerollItem => {
            let i = g
                .shop
                .layout
                .map(|l| l.0)
                .unwrap_or_else(|| d.shop_slots(level).0 as usize);
            let old = g
                .shop
                .slots
                .get(i)?
                .as_ref()
                .filter(|s| s.kind == Kind::Item)
                .map(|s| s.id);
            if g.defer_draw(Draw::Slot(i)) { return Some(Unobserved); }
            Replace(
                i,
                Kind::Item,
                g.roll_item_id(None, None, level, level, old.as_slice())?,
            )
        }
        Action::ReplaceByBond => {
            let bi = p.bond(g)?;
            let in_shop = crate::jsv::truthy(p.get("in_shop"));
            match target {
                CommandTarget::Shop(i) if in_shop => {
                    let tier = d.chess_tier(g.shop.slots.get(i)?.as_ref()?.id);
                    if g.defer_draw(Draw::Slot(i)) { return Some(Unobserved); }
                    Replace(
                        i,
                        Kind::Chess,
                        g.roll_chess(tier, None, Some(bi), None, false, &[])?,
                    )
                }
                CommandTarget::Chess(uid) if !in_shop => {
                    let tier = d.chess_tier(g.piece(uid)?.id);
                    if g.defer_draw(Draw::Chess(1)) { return Some(Remove(uid)); }
                    Transform(uid, g.roll_chess(tier, None, Some(bi), None, false, &[])?)
                }
                _ => return None,
            }
        }
        Action::GrantByBond => {
            let bi = p.bond(g)?;
            if g.defer_draw(Draw::Chess(p.count(0) as usize)) { return Some(Unobserved); }
            let mut ids = Vec::new();
            for _ in 0..p.count(0) {
                if let Some(id) = g.roll_chess(level, None, Some(bi), None, false, &[]) {
                    ids.push(id);
                }
            }
            if ids.is_empty() {
                return None;
            }
            Gain(ids)
        }
        Action::MarkChess => {
            let CommandTarget::Chess(uid) = target else {
                return None;
            };
            Mark(json!({"uid":uid, "tag":p.text("tag")?}), None)
        }
        Action::MarkTile => {
            let CommandTarget::Tile(row, col) = target else {
                return None;
            };
            Mark(json!({"row":row, "col":col, "tag":p.text("tag")?}), None)
        }
        Action::Chest => {
            let CommandTarget::Tile(row, col) = target else {
                return None;
            };
            Mark(
                json!({"row":row, "col":col, "enemyId":p.text("enemy_id")?, "coin":p.get("coin"), "persistent":true}),
                None,
            )
        }
        Action::MarkItem => {
            let CommandTarget::Shop(i) = target else {
                return None;
            };
            let item = g.shop.slots.get(i)?.as_ref()?;
            Mark(
                json!({"tag":p.text("tag")?, "itemId":d.it(item.id).id}),
                Some(i),
            )
        }
        Action::ExtraTrigger => {
            let CommandTarget::Chess(uid) = target else {
                return None;
            };
            Mark(
                json!({"uid":uid, "event":p.text("event")?, "count":p.count(0)}),
                None,
            )
        }
        Action::RaiseLayerCap => {
            let CommandTarget::Chess(uid) = target else {
                return None;
            };
            Mark(json!({"uid":uid, "layerCapBonus":g.round}), None)
        }
    })
}

impl CommandPlan {
    pub(super) fn cooldown(&self) -> Option<i64> {
        match self {
            Self::Gold(gold) => Some(*gold as i64),
            _ => None,
        }
    }

    pub(super) fn apply(self, g: &mut Game) {
        use CommandPlan::*;
        match self {
            Unobserved => {}
            Remove(uid) => { g.destroy_piece(uid); }
            Discount(times, amount) => {
                let ds = g
                    .counters
                    .entry(DISCOUNTS.to_owned())
                    .or_insert_with(|| json!([]));
                if let Some(list) = ds.as_array_mut() {
                    list.push(json!({"remaining": times, "amount": amount}));
                }
            }
            Replace(i, kind, id) => {
                g.set_shop_slot(i, Some((kind, id, None, None)));
            }
            Copy(id, items) => {
                let copy = g.acquire_chess(id, "command", true, false);
                for item in items {
                    let Some(iuid) = g.acquire_item(item, "command", false, true, true, true)
                    else {
                        continue;
                    };
                    if let (Some(uid), Some(loc)) = (copy, g.find(iuid)) {
                        let item = g.detach(loc);
                        g.attach(uid, item);
                    }
                }
            }
            AddLayers(active, n) => {
                for b in active {
                    g.add_layers(b, n, true, "command");
                }
            }
            Promote(uid) => {
                g.promote(uid);
            }
            Gold(gold) => {
                g.add_funds(gold);
            }
            Trigger(uid, event) => {
                g.trigger_garrisons(uid, &event, None);
            }
            Transform(uid, id) => {
                transform_chess(g, uid, id);
            }
            Take(slots) => {
                for i in slots {
                    let Some(slot) = g.shop.slots[i].take() else {
                        continue;
                    };
                    g.acquire_chess(slot.id, "command", true, false);
                }
            }
            Sell(uid, active, tier) => {
                if g.sell(uid).is_ok() {
                    for b in active {
                        g.add_layers(b, tier, false, "command");
                    }
                }
            }
            Refresh(ids) => {
                // Command refresh replaces frozen slots, skips bond refresh and
                // does not fire the manual refresh hook.
                let pending = std::mem::take(&mut g.shop.bond_refresh);
                g.roll_shop(false);
                g.shop.bond_refresh = pending;
                for (i, id) in chess_slots(g).into_iter().zip(ids) {
                    g.set_shop_slot(i, Some((Kind::Chess, id, None, None)));
                }
            }
            Gain(ids) => {
                for id in ids {
                    g.acquire_chess(id, "command", true, false);
                }
            }
            Mark(payload, remove) => {
                if let Some(i) = remove {
                    g.shop.slots[i] = None;
                }
                let mut mark = payload;
                mark["id"] = json!(g.next_uid());
                mark["round"] = json!(g.round);
                g.command_marks.push(mark);
            }
        }
    }
}
