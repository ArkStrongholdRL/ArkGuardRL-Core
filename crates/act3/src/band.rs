//! Generic 规程 strategy commands (bandCommands.js / bandCommandEffects.js).
//! Resolve a command before spending, then commit the prepared effect once.
use crate::data::{BId, CId, IId};
use crate::ev::{Ev, Hook};
use crate::game::{in_field, Command, CommandRecord, Game, Kind, Phase, R};
use crate::jsv;
use std::collections::BTreeMap;
use serde_json::{json, Map, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandTarget {
    None,
    Chess(u32),
    Shop(usize),
    Tile(i64, i64),
}

impl CommandTarget {
    pub fn json(&self) -> Value {
        match self {
            CommandTarget::None => json!({}),
            CommandTarget::Chess(uid) => json!({"uid": uid}),
            CommandTarget::Shop(slot) => json!({"slot": slot}),
            CommandTarget::Tile(row, col) => json!({"row": row, "col": col}),
        }
    }
}

pub fn params_of(buff: &Value) -> Map<String, Value> {
    let mut p = buff.get("bb").and_then(|x| x.as_object()).cloned().unwrap_or_default();
    if let Some(s) = buff.get("bbStr").and_then(|x| x.as_object()) {
        for (k, v) in s { p.insert(k.clone(), v.clone()); }
    }
    p
}


const ERR_BAD_TARGET: &str = "BAD_TARGET";
const ERR_NO_FUNDS: &str = "NO_FUNDS";
pub const ERR_NOT_PORTED: &str = "COMMAND_NOT_PORTED";
const DISCOUNTS: &str = "c1:command_discounts"; // preserve existing snapshots

fn st<'a>(v: &'a Value, key: &str) -> Option<&'a str> { v.get(key)?.as_str() }
fn rows<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}
fn buffs(row: &Value) -> &[Value] { rows(row, "buffs") }

/// Read the merged blackboard without allocating a map for every price hook.
#[derive(Clone, Copy)]
struct Params<'a>(&'a Value);
impl<'a> Params<'a> {
    fn get(self, key: &str) -> Option<&'a Value> {
        self.0.get("bbStr").and_then(|m| m.get(key)).or_else(|| self.0.get("bb")?.get(key))
    }
    fn text(self, key: &str) -> Option<&'a str> { self.get(key)?.as_str().filter(|s| !s.is_empty()) }
    fn num(self, key: &str, default: f64) -> f64 { crate::effects::bnum(self.get(key), default) }
    fn int(self, key: &str, default: i64) -> i64 { self.num(key, default as f64).trunc() as i64 }
    fn count(self, default: i64) -> i64 { self.int("count", default).clamp(0, 10_000) }
    fn bond(self, g: &Game) -> Option<BId> { g.d.bid(self.text("bond")?) }
}

fn mark_active(mark: &Value, round: i64) -> bool {
    jsv::truthy(mark.get("persistent")) || mark.get("round").and_then(Value::as_i64) == Some(round)
}

pub(crate) fn active_marks(g: &Game) -> Vec<Value> {
    g.command_marks.iter().filter(|m| mark_active(m, g.round)).cloned().collect()
}

// bandCommands.js — owned skill chain and drafts.
impl<'d> Game<'d> {
    fn opening_band(&self) -> Option<&'d Value> { self.d.rec("bands", self.band_id.as_deref()?) }

    pub fn skill_row(&self, effect: &str) -> Option<&'d Value> {
        let find = |band: &'d Value| rows(band, "skills").iter().find(|r| st(r, "effectId") == Some(effect));
        self.opening_band().and_then(find).or_else(|| self.d.file("bands")?.as_object()?.values().find_map(find))
    }

    pub fn command_skill(&self) -> Option<&'d Value> {
        self.skill_row(self.command.as_ref()?.current_effect_id.as_deref()?)
    }

    // Owned-row compatibility accessors. The engine uses borrowed rows throughout.
    pub fn skill_row_by_effect(&self, effect: &str) -> Option<Value> { self.skill_row(effect).cloned() }
    pub fn command_skill_row(&self) -> Option<Value> { self.command_skill().cloned() }

    pub fn command_band(&self) -> Option<&str> {
        let own = self.band_id.as_deref();
        let Some(cmd) = self.command.as_ref().filter(|c| c.swapped) else { return own };
        let effect = cmd.current_effect_id.as_deref()?;
        self.d.file("bands")?.as_object()?.iter().find_map(|(id, band)| {
            rows(band, "skills").iter().any(|s| st(s, "effectId") == Some(effect)).then_some(id.as_str())
        }).or(own)
    }

    /// The first Income can precede activation. Once a command exists its live
    /// row supplies the passives even after an upgrade or a draft.
    pub(crate) fn band_meta_row(&self) -> Option<&'d Value> {
        self.command_skill().or_else(|| self.opening_band())
    }

    pub fn band_meta_params(&self, key: &str) -> Vec<Map<String, Value>> {
        self.band_meta_row().into_iter().flat_map(buffs).filter(|b| st(b, "key") == Some(key)).map(params_of).collect()
    }

    pub fn keeps_funds(&self) -> bool {
        self.band_meta_row().is_some_and(|s| buffs(s).iter().any(|b| st(b, "key") == Some("coin_carry_over")))
    }

    fn command_record(&self, effect: &str) -> Option<&CommandRecord> {
        self.command.as_ref()?.records.iter().find(|r| r.effect_id == effect)
    }

    fn command_record_mut(&mut self, effect: &str) -> Option<&mut CommandRecord> {
        self.command.as_mut()?.records.iter_mut().find(|r| r.effect_id == effect)
    }

    pub(crate) fn activate_command_effect(&mut self, skill: &Value) {
        self.activate_skill(skill, false);
    }

    fn activate_skill(&mut self, skill: &Value, fresh: bool) {
        let Some(effect) = st(skill, "effectId") else { return };
        let Some(cmd) = self.command.as_mut() else { return };
        cmd.current_effect_id = Some(effect.to_owned());
        let new_record = || CommandRecord {
            effect_id: effect.to_owned(),
            current_cost: skill.get("cost").and_then(Value::as_f64).unwrap_or_default(),
            used: 0, round: self.round, ready_round: 0, total_used: 0,
        };
        if let Some(record) = cmd.records.iter_mut().find(|r| r.effect_id == effect) {
            if fresh {
                *record = new_record();
            } else if record.round != self.round {
                record.round = self.round;
                record.used = 0;
            }
        } else {
            cmd.records.push(new_record());
        }
    }

    fn unlocked_next(&self, skill: &Value) -> Option<&'d Value> {
        let id = st(skill, "next").filter(|id| !id.is_empty())?;
        let args = rows(skill, "unlockParam");
        let a = args.first();
        let unlocked = match st(skill, "unlockType") {
            Some("band_skill_load_by_round") => self.round as f64 >= jsv::to_number(a),
            Some("band_skill_load_by_shop_lv") => self.shop.level as f64 >= jsv::to_number(a),
            Some("band_skill_load_by_coin_cost") => self.stats.gold >= jsv::to_number(a),
            Some("band_skill_load_by_bond_act_count") => {
                let count = a.and_then(Value::as_str).and_then(|id| self.d.bid(id))
                    .and_then(|bi| self.bonds[bi as usize]).map_or(0.0, |state| state.count);
                count >= jsv::to_number(args.get(1))
            }
            _ => false,
        };
        if unlocked { self.skill_row(id) } else { None }
    }

    pub fn sync_command(&mut self) {
        let Some(first) = self.opening_band().and_then(|b| rows(b, "skills").first()) else {
            self.command = None;
            return;
        };
        if self.command.as_ref().map(|c| c.band_id.as_str()) != self.band_id.as_deref() {
            self.command = Some(Command {
                band_id: self.band_id.clone().unwrap(), current_effect_id: None, records: vec![], swapped: false,
            });
            self.activate_command_effect(first);
        }
        // Activation records every intermediate upgrade, carrying over only
        // uses this round. Only a draft pick resets an existing record.
        for _ in 0..74 {
            let Some(cur) = self.command_skill() else { break };
            let Some(next) = self.unlocked_next(cur) else { break };
            let used = st(cur, "effectId").and_then(|id| self.command_record(id))
                .filter(|r| r.round == self.round).map(|r| r.used);
            self.activate_command_effect(next);
            if let Some(used) = used {
                if let Some(record) = st(next, "effectId").and_then(|id| self.command_record_mut(id)) {
                    record.used = used;
                }
            }
        }
    }

    pub fn sync_command_full(&mut self) { self.sync_command(); }

    pub fn begin_command_prep(&mut self) {
        self.sync_command();
        if let Some(cmd) = &mut self.command {
            for record in &mut cmd.records {
                if record.round != self.round { record.round = self.round; record.used = 0; }
            }
        }
        self.command_marks.retain(|m| mark_active(m, self.round));
    }

    // bandCommands.js draftStart (#1023). Only 昆图斯's empty round gate
    // is skipped for drafts. The opening command still has to unlock it.
    fn draft_start(chain: &[Value]) -> Option<&Value> {
        let first = chain.first()?;
        if st(first, "type") == Some("NONE")
            && st(first, "unlockType") == Some("band_skill_load_by_round")
            && buffs(first).is_empty()
        {
            if let Some(next) = chain.iter().find(|r| st(r, "effectId") == st(first, "next")) {
                if st(next, "type") == Some("ACTIVE")
                    && buffs(next).iter().any(|b| st(b, "key") == Some("skill_transform_char_up_tier"))
                {
                    return Some(next);
                }
            }
        }
        Some(first)
    }

    fn round_grant_missed(&self, buff: &Value) -> bool {
        let due = jsv::to_number(Params(buff).get("round"));
        if !due.is_finite() { return false; }
        // Both Followers and dice open after this round's prep grants.
        let prep_started = matches!(self.phase, Phase::Prep | Phase::Combat | Phase::Settle
            | Phase::FinalAssault | Phase::HiddenCore | Phase::Result);
        let now = self.round as f64;
        now > due || (now == due && prep_started)
    }

    fn draftable(&self, row: &Value) -> bool {
        let effects = buffs(row);
        if st(row, "type") == Some("PASSIVE") && effects.is_empty() { return false; }
        let replace = |b: &Value| st(b, "key") == Some("auto_chess_effect_replace");
        if effects.iter().any(|b| st(b, "key") == Some("gain_band_skill_from_pool_in_prep")) {
            return false;
        }
        // A replacement may only accompany grants from playable bonds (歌蕾蒂娅).
        if effects.iter().any(replace) {
            let mut grants = effects.iter().filter(|b| !replace(b)).peekable();
            return grants.peek().is_some() && grants.all(|b| {
                st(b, "key") == Some("skill_gain_bond_char")
                    && Params(b).bond(self).is_some_and(|id| self.bond_playable(id))
            });
        }
        // Keep a timed grant as long as at least one payout remains.
        effects.is_empty() || effects.iter().any(|b| {
            st(b, "key") != Some("preparation_start_gain_chess_from_round") || !self.round_grant_missed(b)
        })
    }

    fn draft_row(&self, band: &'d Value, held: &str) -> Option<&'d str> {
        let chain = rows(band, "skills");
        if chain.iter().any(|r| st(r, "effectId") == Some(held)) { return None; }
        let mut cur = Self::draft_start(chain)?;
        let mut seen = vec![];
        for _ in 0..74 {
            let Some(next) = self.unlocked_next(cur) else { break };
            seen.push(st(cur, "effectId")?);
            if seen.contains(&st(next, "effectId")?) { break; }
            cur = next;
        }
        if !matches!(st(cur, "type"), Some("ACTIVE" | "PASSIVE")) { return None; }
        if !self.draftable(cur) { return None; }
        st(cur, "effectId")
    }

    pub(crate) fn open_skill_change_draft(&mut self, choice_id: &str) -> bool {
        let count = match choice_id { "skill_change_1" => 3, "skill_change_2" => 2, _ => return false };
        self.sync_command();
        let Some(held) = self.command.as_ref().and_then(|c| c.current_effect_id.as_deref()) else { return false };
        let Some(bands) = self.d.file("bands").and_then(Value::as_object) else { return false };
        let mut pool: Vec<_> = jsv::js_entries(bands).into_iter().filter_map(|(_, b)| self.draft_row(b, held)).collect();
        if pool.is_empty() { return false; }
        self.rng_meta.shuffle(&mut pool);
        pool.truncate(count);
        let id = format!("command.{}", self.next_uid());
        self.command_drafts.push(json!({"id": id, "choiceId": choice_id, "cards": pool}));
        true
    }

    pub fn command_draft_cards(&self) -> Vec<Value> {
        self.command_drafts.first().into_iter().flat_map(|d| rows(d, "cards"))
            .map(|id| json!({"kind": "command", "id": id})).collect()
    }

    pub fn pick_command_draft(&mut self, idx: usize) -> bool {
        if self.gate().is_err() || self.command.is_none() { return false; }
        let skill = self.command_drafts.first().and_then(|d| rows(d, "cards").get(idx))
            .and_then(Value::as_str).and_then(|id| self.skill_row(id));
        let Some(skill) = skill else { return false };
        self.activate_skill(skill, true);
        self.command.as_mut().unwrap().swapped = true;
        self.command_drafts.remove(0);
        self.sync_command();
        true
    }
}

fn stage_tile<'a>(g: &'a Game, row: i32, col: i32) -> Option<&'a Value> {
    let stage = g.stage_id.as_deref().and_then(|id| g.d.rec("stages", id))?;
    let (sr, sc) = crate::board::field_tile(g.deploy_field_of(), row, col);
    let line = stage.get("rows")?.as_array()?.get(usize::try_from(sr).ok()?)?.as_str()?;
    let glyph = line.encode_utf16().nth(usize::try_from(sc).ok()?).map(|u| String::from_utf16_lossy(&[u]))?;
    stage.get("tiles")?.as_object()?.get(glyph.as_str())
}

fn passable(tile: &Value) -> bool {
    match tile.get("passable") {
        Some(Value::Bool(v)) => *v,
        Some(v) => v.as_str().map(|s| s.eq_ignore_ascii_case("ALL")).unwrap_or(false),
        None => false,
    }
}


// bandCommands.js — views and validated use.
impl<'d> Game<'d> {
    pub fn command_reason(&self, skill: &Value) -> Option<&'static str> {
        let Some(state) = st(skill, "effectId").and_then(|id| self.command_record(id)) else { return Some("locked") };
        match st(skill, "type") {
            Some("ACTIVE") => {}
            Some("NONE") => return Some("locked"),
            _ => return Some("passive"),
        }
        if state.ready_round > self.round { return Some("cooldown"); }
        let used = match st(skill, "availType") {
            Some("ALL_LIMIT") => Some(state.total_used),
            Some("ROUND_RESET") => Some(if state.round == self.round { state.used } else { 0 }),
            _ => None,
        };
        if used.is_some_and(|n| n as f64 >= jsv::to_number(skill.get("availCount"))) { return Some("exhausted"); }
        if jsv::truthy(skill.get("unusableAtSpecialRecruit")) && !self.offers.is_empty() { return Some("specialRecruit"); }
        (self.funds < state.current_cost).then_some("funds")
    }

    fn usable_skill(&self) -> Option<&'d Value> {
        self.gate().ok()?;
        self.command_skill().filter(|s| self.command_reason(s).is_none())
    }

    pub fn command_usable(&self) -> bool { self.usable_skill().is_some() }

    pub fn command_usable_no_target(&self) -> Option<&'d str> {
        let skill = self.usable_skill().filter(|s| st(s, "targetType") == Some("NO_TARGET"))?;
        st(skill, "effectId")
    }

    pub fn command_cost(&self) -> f64 {
        self.command.as_ref().and_then(|c| c.current_effect_id.as_deref())
            .and_then(|id| self.command_record(id)).map_or(0.0, |r| r.current_cost)
    }

    pub fn command_targets(&self) -> Vec<CommandTarget> {
        self.usable_skill().map(|skill| self.targets_for(skill)).unwrap_or_default()
    }

    fn targets_for(&self, skill: &Value) -> Vec<CommandTarget> {
        let filter = st(skill, "targetFilterType");
        let effects = buffs(skill);
        match st(skill, "targetType") {
            Some("NO_TARGET") => vec![CommandTarget::None],
            Some("COMMON_CHESS") => {
                let gold = effects.iter().any(|b| match st(b, "key") {
                    Some("skill_upgrade_char") => true,
                    Some("skill_mark_char_inst_tag") => Params(b).text("cond") == Some("gold"),
                    _ => false,
                });
                let garr = effects.iter().find(|b| matches!(st(b, "key"), Some("skill_trigger_garr_event" | "skill_garr_event_extra_exec")));
                self.board.v.iter().map(|(_, p)| p).chain(self.hand.iter().flatten()).filter_map(|p| {
                    if p.kind != Kind::Chess { return None; }
                    let rec = self.d.ch(p.id);
                    if gold && (rec.is_golden || self.d.golden_chess(p.id).is_none()) { return None; }
                    if let Some(b) = garr {
                        let event = Params(b).text("event")?;
                        if !self.has_event(p.id, event) { return None; }
                    }
                    Some(CommandTarget::Chess(p.uid))
                }).collect()
            }
            Some("SHOP_SLOT") => {
                let kind = if filter == Some("EQUIP") { Kind::Item } else { Kind::Chess };
                let mark = effects.iter().any(|b| st(b, "key") == Some("skill_mark_shop_equip_tag"));
                self.shop.slots.iter().enumerate().filter_map(|(i, s)| {
                    let slot = s.as_ref()?;
                    if slot.sold || slot.kind != kind { return None; }
                    if mark {
                        let item = &self.d.it(slot.id).raw;
                        if st(item, "itemType") != Some("EQUIP") || st(item, "desc").is_some_and(|d| d.contains("装备时销毁")) { return None; }
                    }
                    Some(CommandTarget::Shop(i))
                }).collect()
            }
            Some("MAP_TILE") => {
                let deploy = (filter == Some("PASSABLE_AND_BUILDABLE"))
                    .then(|| crate::board::build_deploy_map(self.d, self.stage_id.as_deref(), self.deploy_field_of()));
                let mut out = vec![];
                for row in 9..=12 {
                    for col in 2..=10 {
                        let Some(tile) = stage_tile(self, row, col) else { continue };
                        if !in_field(row, col) || !passable(tile) { continue; }
                        if filter == Some("PASSABLE") && matches!(st(tile, "tileKey"), Some("tile_start" | "tile_end")) { continue; }
                        if let Some(map) = &deploy {
                            if self.board.has((row, col)) || !map.iter().any(|&(k, _)| k == (row, col)) { continue; }
                        }
                        let target = CommandTarget::Tile(row as i64, col as i64);
                        let occupied = self.command_marks.iter().any(|m| mark_active(m, self.round)
                            && m.get("row").and_then(Value::as_i64) == Some(row as i64)
                            && m.get("col").and_then(Value::as_i64) == Some(col as i64));
                        if !occupied { out.push(target); }
                    }
                }
                out
            }
            _ => vec![],
        }
    }

    pub fn use_command(&mut self, target: CommandTarget) -> bool {
        self.try_command(None, target).is_ok()
    }

    pub fn use_command_effect(&mut self, effect_id: &str) -> R {
        self.try_command(Some(effect_id), CommandTarget::None)
    }

    fn try_command(&mut self, expected: Option<&str>, target: CommandTarget) -> R {
        self.gate()?;
        self.sync_command();
        let skill = self.command_skill().ok_or(ERR_BAD_TARGET)?;
        let effect = st(skill, "effectId").ok_or(ERR_BAD_TARGET)?;
        if expected.is_some_and(|id| id != effect) { return Err(ERR_BAD_TARGET); }
        if let Some(reason) = self.command_reason(skill) {
            return Err(if reason == "funds" { ERR_NO_FUNDS } else { ERR_BAD_TARGET });
        }
        if !self.targets_for(skill).contains(&target) { return Err(ERR_BAD_TARGET); }
        let plan = command_plan(self, skill, target).ok_or(ERR_BAD_TARGET)?;
        let cost = self.command_record(effect).ok_or(ERR_BAD_TARGET)?.current_cost;
        if !self.spend(cost) { return Err(ERR_NO_FUNDS); }
        let round = self.round;
        let state = self.command_record_mut(effect).unwrap();
        state.used += 1;
        state.total_used += 1;
        if st(skill, "availType") == Some("COOLDOWN") {
            state.ready_round = round + plan.cooldown().unwrap_or_else(|| jsv::to_number(skill.get("availCount")) as i64);
        }
        for b in buffs(skill) {
            match st(b, "key") {
                Some("skill_cost_round_grow_reset_on_use" | "skill_cost_reduce_on_buy_bond") =>
                    state.current_cost = jsv::to_number(skill.get("cost")),
                Some("skill_cost_grow_per_use") => state.current_cost += Params(b).num("count", 0.0),
                _ => {}
            }
        }
        plan.apply(self);
        self.after_spend(cost, "command");
        self.recompute();
        Ok(())
    }
}

// bandCommandEffects.js — prepare the first actionable buff, then apply it once.
fn chess_slots(g: &Game) -> Vec<usize> {
    g.shop.slots.iter().enumerate().filter_map(|(i, s)| match s {
        Some(s) if s.kind == Kind::Chess && !s.sold => Some(i), _ => None
    }).collect()
}
/// PlayerState.transformChess: return the carrier and its equipment, then gain
/// the replacement through the ordinary acquisition path (including merges).
fn transform_chess(g: &mut Game, uid: u32, id: u16) -> Option<u32> {
    let loc = g.find(uid)?;
    if g.at(loc).kind != Kind::Chess || g.chess_excluded(id) { return None; }
    let mut carrier = g.detach(loc);
    g.remove_tokens_of(carrier.uid);
    let items = std::mem::take(&mut carrier.items);
    g.return_copies(&mut carrier);
    for item in items { g.stow(item, true, None); }
    g.check_item_merges(false);
    let gained = g.acquire_chess(id, "transform", true, false);
    g.recompute();
    gained
}

/// Only the results of the draws and the pre-payment snapshots are retained.
/// A missing plan is a rejected action, even if a cost modifier was present.
enum CommandPlan {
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

fn command_plan(g: &mut Game, skill: &Value, target: CommandTarget) -> Option<CommandPlan> {
    use CommandPlan::*;
    let d = g.d;
    let level = g.shop.level;
    for b in buffs(skill) {
        let key = b.get("key").and_then(Value::as_str).unwrap_or("");
        let p = Params(b);
        return Some(match key {
            "skill_next_equip_buy_discount" => {
                let times = p.num("times", 0.0).trunc();
                if times <= 0.0 { return None; }
                Discount(times, p.num("count", 0.0))
            }
            "skill_transform_char_same_tier" => {
                let CommandTarget::Shop(i) = target else { return None };
                let tier = d.chess_tier(g.shop.slots.get(i)?.as_ref()?.id);
                Replace(i, Kind::Chess, g.roll_chess(6, Some(tier), None, None, false, &[])?)
            }
            "skill_copy_char_with_equip" => {
                let CommandTarget::Chess(uid) = target else { return None };
                let piece = g.piece(uid)?;
                Copy(piece.id, piece.items.iter().map(|item| item.id).collect())
            }
            "skill_act_bond_grow_garr_cnt" => {
                let CommandTarget::Chess(uid) = target else { return None };
                let active: Vec<_> = crate::bonds::piece_bonds(d, g.piece(uid)?).into_iter().filter(|b| g.bond_active(*b)).collect();
                if active.is_empty() { return None; }
                AddLayers(active, p.num("initial_count", 0.0))
            }
            "skill_upgrade_char" => {
                let CommandTarget::Chess(uid) = target else { return None };
                Promote(uid)
            }
            "skill_gain_gold_cd_by_gold" => {
                let lo = p.num("mingold", 0.0);
                let hi = p.num("maxgold", lo).max(lo);
                Gold(lo + g.rng_meta.int(hi - lo + 1.0))
            }
            "skill_trigger_garr_event" => {
                let CommandTarget::Chess(uid) = target else { return None };
                Trigger(uid, p.get("event")?.as_str()?.to_owned())
            }
            "skill_transform_char_up_tier" => {
                let CommandTarget::Chess(uid) = target else { return None };
                let tier = (d.chess_tier(g.piece(uid)?.id) + 1).min(6);
                Transform(uid, g.roll_chess(6, Some(tier), None, None, false, &[])?)
            }
            "skill_take_shop_char" | "skill_gain_all_shop_char" => {
                let mut slots = chess_slots(g);
                g.rng_meta.shuffle(&mut slots);
                if key == "skill_take_shop_char" { slots.truncate(p.count(0) as usize); }
                if slots.is_empty() { return None; }
                Take(slots)
            }
            "skill_sell_char_bond_layer" => {
                let CommandTarget::Chess(uid) = target else { return None };
                let tier = d.chess_tier(g.piece(uid)?.id) as f64;
                let active = g.bonds.iter().enumerate().filter_map(|(i, s)| s.filter(|s| s.active).map(|_| i as BId)).collect();
                Sell(uid, active, tier)
            }
            "skill_refresh_shop_high_tier" | "skill_refresh_shop_board_char" | "skill_refresh_shop_bond_char" => {
                let count = p.count(d.shop_slots(level).0) as usize;
                let tier = (key == "skill_refresh_shop_high_tier").then(|| (level + p.int("lv_up", 0)).min(6));
                let bi = if key == "skill_refresh_shop_bond_char" { Some(p.bond(g)?) } else { None };
                let board_ids: Vec<_> = if key == "skill_refresh_shop_board_char" {
                    g.board.v.iter().filter(|(_, p)| p.kind == Kind::Chess).map(|(_, p)| d.base_chess(p.id)).collect()
                } else { vec![] };
                let on_board = |c: CId| board_ids.contains(&d.base_chess(c));
                let filter: Option<&dyn Fn(CId) -> bool> = if key == "skill_refresh_shop_board_char" { Some(&on_board) } else { None };
                let mut ids = Vec::with_capacity(count);
                for _ in 0..count {
                    if let Some(id) = g.roll_chess(level, tier, bi, filter, false, &[]) { ids.push(id); }
                }
                if tier.is_some() && ids.len() < count { return None; }
                Refresh(ids)
            }
            "skill_change_shop_equip" => {
                let i = g.shop.layout.map(|l| l.0).unwrap_or_else(|| d.shop_slots(level).0 as usize);
                let old = g.shop.slots.get(i)?.as_ref().filter(|s| s.kind == Kind::Item).map(|s| s.id);
                Replace(i, Kind::Item, g.roll_item_id(None, None, level, level, old.as_slice())?)
            }
            "skill_remove_gain_bond_char" => {
                let bi = p.bond(g)?;
                let in_shop = crate::jsv::truthy(p.get("in_shop"));
                match target {
                    CommandTarget::Shop(i) if in_shop => {
                        let tier = d.chess_tier(g.shop.slots.get(i)?.as_ref()?.id);
                        Replace(i, Kind::Chess, g.roll_chess(tier, None, Some(bi), None, false, &[])?)
                    }
                    CommandTarget::Chess(uid) if !in_shop => {
                        let tier = d.chess_tier(g.piece(uid)?.id);
                        Transform(uid, g.roll_chess(tier, None, Some(bi), None, false, &[])?)
                    }
                    _ => return None,
                }
            }
            "skill_gain_bond_char" => {
                let bi = p.bond(g)?;
                let mut ids = Vec::new();
                for _ in 0..p.count(0) {
                    if let Some(id) = g.roll_chess(level, None, Some(bi), None, false, &[]) { ids.push(id); }
                }
                if ids.is_empty() { return None; }
                Gain(ids)
            }
            "skill_mark_char_inst_tag" => {
                let CommandTarget::Chess(uid) = target else { return None };
                Mark(json!({"uid":uid, "tag":p.text("tag")?}), None)
            }
            "skill_mark_pos_grow_use_cnt" => {
                let CommandTarget::Tile(row, col) = target else { return None };
                Mark(json!({"row":row, "col":col, "tag":p.text("tag")?}), None)
            }
            "skill_add_pos_effect_enemy" => {
                let CommandTarget::Tile(row, col) = target else { return None };
                Mark(json!({"row":row, "col":col, "enemyId":p.text("enemy_id")?, "coin":p.get("coin"), "persistent":true}), None)
            }
            "skill_mark_shop_equip_tag" => {
                let CommandTarget::Shop(i) = target else { return None };
                let item = g.shop.slots.get(i)?.as_ref()?;
                Mark(json!({"tag":p.text("tag")?, "itemId":d.it(item.id).id}), Some(i))
            }
            "skill_garr_event_extra_exec" => {
                let CommandTarget::Chess(uid) = target else { return None };
                Mark(json!({"uid":uid, "event":p.text("event")?, "count":p.count(0)}), None)
            }
            "skill_layer_limit_grow_round" => {
                let CommandTarget::Chess(uid) = target else { return None };
                Mark(json!({"uid":uid, "layerCapBonus":g.round}), None)
            }
            "skill_drop_hp_to_low_gain_coin" => return None, // no opponent in solo
            _ => continue, // cost modifiers and paired passives
        });
    }
    None
}

impl CommandPlan {
    fn cooldown(&self) -> Option<i64> {
        match self { Self::Gold(gold) => Some(*gold as i64), _ => None }
    }

    fn apply(self, g: &mut Game) {
        use CommandPlan::*;
        match self {
            Discount(times, amount) => {
                let ds = g.counters.entry(DISCOUNTS.to_owned()).or_insert_with(|| json!([]));
                if let Some(list) = ds.as_array_mut() { list.push(json!({"remaining": times, "amount": amount})); }
            }
            Replace(i, kind, id) => { g.set_shop_slot(i, Some((kind, id, None, None))); }
            Copy(id, items) => {
                let copy = g.acquire_chess(id, "command", true, false);
                for item in items {
                    let Some(iuid) = g.acquire_item(item, "command", false, true, true, true) else { continue };
                    if let (Some(uid), Some(loc)) = (copy, g.find(iuid)) {
                        let item = g.detach(loc);
                        g.attach(uid, item);
                    }
                }
            }
            AddLayers(active, n) => { for b in active { g.add_layers(b, n, true, "command"); } }
            Promote(uid) => { g.promote(uid); }
            Gold(gold) => { g.add_funds(gold); }
            Trigger(uid, event) => { g.trigger_garrisons(uid, &event, None); }
            Transform(uid, id) => { transform_chess(g, uid, id); }
            Take(slots) => {
                for i in slots {
                    let Some(slot) = g.shop.slots[i].take() else { continue };
                    g.acquire_chess(slot.id, "command", true, false);
                }
            }
            Sell(uid, active, tier) => {
                if g.sell(uid).is_ok() {
                    for b in active { g.add_layers(b, tier, false, "command"); }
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
            Gain(ids) => { for id in ids { g.acquire_chess(id, "command", true, false); } }
            Mark(payload, remove) => {
                if let Some(i) = remove { g.shop.slots[i] = None; }
                let mut mark = payload;
                mark["id"] = json!(g.next_uid());
                mark["round"] = json!(g.round);
                g.command_marks.push(mark);
            }
        }
    }
}

fn roll_bond(g: &mut Game, bi: u8, any_tier: bool) -> Option<u16> {
    g.roll_chess(g.shop.level.max(1), None, Some(bi), None, false, &[])
        .or_else(|| if any_tier { g.roll_chess(6, None, Some(bi), None, false, &[]) } else { None })
}

// bands/meta.js and bandCommandEffects.js — one dispatch over the row held
// on entry. Effects that survive a swap belong to the player, not a buff.
const CHIAVE: &str = "band:chiave";

fn round_count(g: &Game, key: &str) -> f64 {
    g.rc.extra.iter().find(|v| v.0 == key).map_or(0.0, |v| v.1)
}

fn set_round_count(g: &mut Game, key: &str, count: f64) {
    if let Some(v) = g.rc.extra.iter_mut().find(|v| v.0 == key) { v.1 = count; }
    else { g.rc.extra.push((key.to_owned(), count)); }
}

fn bump(g: &mut Game, key: &str) -> f64 {
    let n = round_count(g, key) + 1.0;
    set_round_count(g, key, n);
    n
}

/// A live snapshot may omit the grant counter. Only infer it for the currently
/// equipped refresh skill, since a draft can change which skill owns the hook.
pub(crate) fn restore_refresh_count(g: &mut Game, refreshes: i64, granted: Option<i64>) {
    g.rc.refreshes = refreshes.max(0);
    let Some(row) = g.band_meta_row() else { return };
    let Some(buff) = buffs(row).iter().find(|b| st(b, "key") == Some("refresh_shop_count_gain_coin_bond_char_chess")) else { return };
    let p = Params(buff);
    let every = p.int("refresh_count", 0);
    let inferred = if every > 0 { g.rc.refreshes / every } else { 0 };
    let count = granted.unwrap_or(inferred).clamp(0, p.int("max_count", i64::MAX).max(0));
    set_round_count(g, CHIAVE, count as f64);
}

impl<'d> Game<'d> {
    pub(crate) fn band_handler(&mut self, hook: Hook, ev: &mut Ev) {
        if let Some(row) = self.band_meta_row() {
            for buff in buffs(row) {
                self.apply_band_buff(row, buff, hook, ev);
            }
        }
        match hook {
            Hook::PrepStart => {
                // The opening band retains its recurring draft after a swap.
                for b in self.opening_band().into_iter().flat_map(buffs) {
                    if st(b, "key") == Some("gain_band_skill_from_pool_in_prep") {
                        if let Some(choice) = Params(b).text("choice_event") { self.open_skill_change_draft(choice); }
                    }
                }
            }
            Hook::PrepEnd => {
                for i in 0..self.command_marks.len() {
                    let mark = &mut self.command_marks[i];
                    if mark.get("round").and_then(Value::as_i64) != Some(self.round) || jsv::truthy(mark.get("prepApplied")) { continue; }
                    mark["prepApplied"] = json!(true);
                    if let (Some(uid), Some(event)) = (mark.get("uid").and_then(Value::as_u64), st(mark, "event")) {
                        let event = event.to_owned();
                        let count = jsv::to_number(mark.get("count")) as i64;
                        for _ in 0..count { self.trigger_garrisons(uid as u32, &event, None); }
                    }
                }
            }
            Hook::Price if ev.kind == Some("item") => {
                let amount = self.counters.get(DISCOUNTS).and_then(Value::as_array).into_iter().flatten()
                    .filter(|d| jsv::to_number(d.get("remaining")) > 0.0)
                    .map(|d| jsv::to_number(d.get("amount"))).sum::<f64>();
                crate::effects::modify_price(ev, -amount);
            }
            Hook::Buy if ev.kind == Some("item") => {
                if let Some(ds) = self.counters.get_mut(DISCOUNTS).and_then(Value::as_array_mut) {
                    for discount in ds.iter_mut() {
                        let left = jsv::to_number(discount.get("remaining"));
                        if left > 0.0 { discount["remaining"] = json!(left - 1.0); }
                    }
                    ds.retain(|d| jsv::to_number(d.get("remaining")) > 0.0);
                }
            }
            _ => {}
        }
    }

    /// Unspent 萨尔贡 progress survives level-ups. Clear a completed discount
    /// only after leaving its level, including when the skill was swapped out.
    fn shop_discount_progress(&mut self, gain: Option<Params<'_>>) {
        const COUNT: &str = "command:discount";
        const DONE_LEVEL: &str = "command:discount:doneLevel";
        let level = self.shop.level as f64;
        let done = self.counter(DONE_LEVEL);
        if done > 0.0 && done < level {
            self.set_counter(COUNT, 0.0);
            self.set_counter(DONE_LEVEL, 0.0);
        }
        let Some(p) = gain else { return };
        if done == level { return; }
        let threshold = p.num("count", f64::INFINITY);
        let next = self.counter(COUNT) + 1.0;
        if next >= threshold {
            self.set_counter(COUNT, threshold);
            self.set_counter(DONE_LEVEL, level);
            self.shop.upgrade_price = (self.shop.upgrade_price - p.num("value", 0.0)).max(0.0);
        } else {
            self.set_counter(COUNT, next);
        }
    }

    fn apply_band_buff(&mut self, row: &Value, buff: &Value, hook: Hook, ev: &mut Ev) {
        let p = Params(buff);
        let key = st(buff, "key").unwrap_or_default();
        let level = self.shop.level;
        let effect = st(row, "effectId").unwrap_or_default();
        let matches_slot = |g: &Game| ev.kind == Some("chess") && ev.slot.as_ref()
            .is_some_and(|s| p.bond(g).is_some_and(|b| g.d.ch(s.id).bonds.contains(&b)));
        match (hook, key) {
            (Hook::Income, "give_coin_in_round") if self.round == p.int("round", -1) => {
                ev.income = p.int("coin", 0).max(0) as f64;
            }
            (Hook::Income, "coin_carry_over") => {
                let capital = p.num("capital", 0.0);
                if capital > 0.0 && self.funds >= capital {
                    let bonus = ((self.funds / capital).floor() * p.num("interest", 0.0)).min(p.num("max", f64::INFINITY));
                    if bonus > 0.0 { ev.income += bonus; }
                }
            }
            (Hook::RoundStart, "gain_bond_char_per_round") => {
                let start = p.int("round", 1);
                if self.round < start || (self.round - start) % p.int("preround", 1).max(1) != 0 { return; }
                let Some(bi) = p.bond(self) else { return };
                let any_tier = !self.d.regulation_layers();
                for _ in 0..p.count(1) {
                    if let Some(id) = roll_bond(self, bi, any_tier) { self.grant_chess(id, false, true, "band"); }
                }
            }
            (Hook::PrepStart, "preparation_start_gain_chess_from_round") if self.round == p.int("round", -1) => {
                let Some(id) = p.text("chess").or_else(|| p.text("chess_id")) else { return };
                for _ in 0..p.count(1) {
                    if let Some(item) = self.d.iid(id) { self.grant_item(item, false, "band"); }
                    else if let Some(chess) = self.d.cid(id) { self.grant_chess(chess, false, false, "band"); }
                }
            }
            (Hook::PrepStart, "prep_start_gain_chess_from_pool_in_round") if self.round == p.int("round", -1) => {
                let Some(pool) = p.text("pool") else { return };
                for _ in 0..p.count(1) {
                    match self.roll_pool(pool) {
                        Some((Kind::Item, id, _)) => { self.grant_item(id, true, "band"); }
                        Some((Kind::Chess, id, golden)) => { self.grant_chess(id, golden, true, "band"); }
                        _ => {}
                    }
                }
            }
            (Hook::PrepStart, "prep_start_random_equip_in_round") if self.round == p.int("round", -1) => {
                if let Some(id) = self.roll_item_id(None, Some(level), level, level, &[]) { self.grant_item(id, true, "command"); }
            }
            (Hook::PrepEnd, "prep_finish_char_bond_add_layer") => {
                // 华法琳 picks within each tier in board order, then visits tiers in ascending order.
                let n = p.int("layer", 0);
                if n <= 0 { return; }
                let mut tiers: BTreeMap<i64, Vec<u32>> = BTreeMap::new();
                for v in self.board_views().into_iter().filter(|v| v.kind == Kind::Chess) {
                    tiers.entry(self.d.chess_tier(v.id)).or_default().push(v.uid);
                }
                for ids in tiers.values() {
                    let uid = ids[self.rng_meta.pick_idx(ids.len()).unwrap()];
                    for bond in self.meta_bonds_uid(uid, None) {
                        self.add_layers(bond, n as f64, self.d.regulation_layers(), "band");
                    }
                }
            }
            (Hook::PrepEnd, "skill_cost_round_grow_reset_on_use") => {
                if let Some(r) = self.command_record_mut(effect) {
                    r.current_cost = (r.current_cost - p.num("delta", 0.0)).max(0.0);
                }
            }
            (Hook::LevelUp, "gain_bond_cnt_shop_up_discount") => self.shop_discount_progress(None),
            (Hook::Gain, "gain_bond_cnt_shop_up_discount") if ev.kind == Some("chess") => {
                let (Some(piece), Some(bond)) = (ev.piece.as_ref(), p.bond(self)) else { return };
                if level < self.d.max_shop_level() && self.d.ch(piece.id).bonds.contains(&bond) {
                    self.shop_discount_progress(Some(p));
                }
            }
            (Hook::Price, "round_buy_bond_char_price" | "first_buy_in_round_char_price_change") if matches_slot(self) => {
                if round_count(self, "band:sciurus") == 0.0 { ev.price = ev.price.min(p.num("price", 1.0)); }
            }
            (Hook::Buy, "round_buy_bond_char_price" | "first_buy_in_round_char_price_change") if matches_slot(self) => {
                set_round_count(self, "band:sciurus", 1.0);
            }
            (Hook::Buy, "buy_bond_char_gain_coin" | "round_start_gain_coin_by_bond_char_chess_buy") if matches_slot(self) => {
                let used = round_count(self, "band:mlynar");
                let n = p.num("count", 1.0).min(p.num("max_count", f64::INFINITY) - used).trunc();
                if n > 0.0 {
                    self.pending_funds += n;
                    set_round_count(self, "band:mlynar", used + n);
                }
            }
            (Hook::Buy, "skill_cost_reduce_on_buy_bond") if matches_slot(self) => {
                if let Some(r) = self.command_record_mut(effect) {
                    r.current_cost = (r.current_cost - p.num("count", 0.0)).max(0.0);
                }
            }
            (Hook::Buy, "buy_bond_char_cnt_gain_equip") if matches_slot(self) => {
                // A purchase may have merged. The original slot decides the bond match.
                let bought = self.inc_counter(&format!("command:buy:{effect}"), 1.0);
                let every = p.num("count", 0.0);
                if every > 0.0 && bought % every == 0.0 {
                    for _ in 0..p.int("count2", 0) {
                        if let Some(id) = self.roll_item_id(None, None, level, level, &[]) { self.grant_item(id, true, "command"); }
                    }
                }
            }
            (Hook::LevelUp, "shop_up_bond_refresh_once" | "up_shop_next_refresh_must_present_bond_char") => {
                if p.text("lvlist").unwrap_or_default().split(',').any(|s| s.trim().parse::<i64>().ok() == Some(ev.level)) {
                    self.inc_counter("band:pepe:special", 1.0);
                }
            }
            (Hook::Refresh, "shop_up_bond_refresh_once" | "up_shop_next_refresh_must_present_bond_char") => {
                if self.counter("band:pepe:special") <= 0.0 { return; }
                self.inc_counter("band:pepe:special", -1.0);
                let Some(bi) = p.bond(self) else { return };
                for i in chess_slots(self) {
                    if self.d.ch(self.shop.slots[i].as_ref().unwrap().id).bonds.contains(&bi) { continue; }
                    let Some(id) = roll_bond(self, bi, false) else { break };
                    self.set_shop_slot(i, Some((Kind::Chess, id, None, None)));
                }
            }
            (Hook::Refresh, "refresh_shop_count_gain_coin_bond_char_chess") => {
                let every = p.int("refresh_count", 0);
                if every <= 0 { return; }
                let refreshes = if self.d.regulation_layers() { self.rc.refreshes as f64 }
                    else { self.inc_counter("band:chiave:refreshes", 1.0) };
                if refreshes % every as f64 != 0.0 || round_count(self, CHIAVE) >= p.num("max_count", f64::INFINITY) { return; }
                let Some(bi) = p.bond(self) else { return };
                if let Some(id) = roll_bond(self, bi, false) {
                    if self.grant_chess(id, false, true, "band").is_some() { bump(self, CHIAVE); }
                }
            }
            (Hook::Refresh, "n_round_refresh_cnt_gain_coin") => {
                let every = p.int("round", 0);
                if every > 0 && self.round % every == 0 && self.rc.refreshes <= p.int("refresh_count", 0) {
                    self.add_funds(p.num("coin", 0.0));
                }
            }
            (Hook::Merge, "promote_char_extra_award") if ev.kind == Some("chess") => {
                if bump(self, "command:promote") <= p.num("n", 0.0) {
                    for _ in 0..p.count(0) { self.push_reward_offer("command", None, None, None, None); }
                }
            }
            (Hook::Merge, "promote_equip_extra_award") if ev.kind == Some("item") => {
                if bump(self, "command:equip") > p.num("n", 0.0) { return; }
                let mut ids = vec![];
                for _ in 0..p.count(0) {
                    if let Some(id) = self.roll_item_id(None, None, (level + 1).min(6), level, &ids) { ids.push(id); }
                }
                if !ids.is_empty() {
                    // ctx.offerItems attributes a drafted skill to the opening band.
                    let Some(band_id) = self.band_id.as_deref() else { return };
                    let source = format!("band:{band_id}");
                    let label = self.opening_band().and_then(|b| {
                        st(b, "effectName").filter(|s| !s.is_empty()).or_else(|| st(b, "name"))
                    }).map(str::to_owned);
                    for _ in 0..p.int("select_count", 0) {
                        self.push_item_offer(&ids, &source, None, label.clone(), None);
                    }
                }
            }
            (Hook::Sold, "sell_char_swap_shop_char") => {
                let Some(piece) = ev.piece.as_ref() else { return };
                if piece.kind != Kind::Chess || self.d.ch(piece.id).is_golden || round_count(self, "command:swap") > 0.0 { return; }
                let mut slots = chess_slots(self);
                self.rng_meta.shuffle(&mut slots);
                slots.truncate(p.count(0) as usize);
                if slots.is_empty() { return; }
                bump(self, "command:swap");
                for i in slots {
                    let Some(old) = self.shop.slots[i].as_ref().map(|s| s.id) else { continue };
                    self.set_shop_slot(i, Some((Kind::Chess, piece.id, None, None)));
                    self.acquire_chess(old, "command", true, false);
                }
                ev.gain = 0.0;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c3_params_merge_bbstr_last() {
        let b = json!({ "bb": { "tag": "old", "count": 1 }, "bbStr": { "tag": "new" } });
        let p = params_of(&b);
        assert_eq!(p["tag"], "new");
        assert_eq!(p["count"], 1);
    }

    #[test]
    fn c3_tile_passable_accepts_all() {
        assert!(passable(&json!({ "passable": "ALL" })));
        assert!(passable(&json!({ "passable": true })));
        assert!(!passable(&json!({ "passable": "FLY" })));
    }
}


/// Battle input and wave preparation. Combat hooks live in sim/content.
pub(crate) mod battle {
    use super::params_of;
    use crate::game::{Game, Kind};
    use crate::teach::SeatTables;
    use crate::rng::{derive_seed, Rng};
    use crate::sim::ai::RouteSpec;
    use crate::sim::content::bonds::buff_params;
    use crate::sim::{Battle,MAX_ALIVE_ENEMIES};
    use serde_json::{json,Map,Value};
    use std::collections::HashMap;
    const DUCK_KEY: &str = "round_start_all_player_change_enemy_2";
    const REPLACE_KEY: &str = "auto_chess_effect_replace";
    fn value_number(value: Option<&Value>, default: f64) -> f64 {
        match value {
            Some(Value::Number(n)) => n.as_f64().filter(|v| v.is_finite()).unwrap_or(default),
            Some(Value::String(s)) => { let v = crate::jsv::str_to_number(s); if v.is_finite() { v } else { default } },
            _ => default,
        }
    }

    fn num(p: &Map<String, Value>, key: &str, default: f64) -> f64 {
        value_number(p.get(key), default)
    }

    fn int(p: &Map<String, Value>, key: &str, default: i64) -> i64 {
        num(p, key, default as f64).trunc() as i64
    }

    fn text<'a>(p: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
        p.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
    }

    fn game_rec<'a>(b: &'a Battle, file: &str, id: &str) -> Option<&'a Value> {
        b.data.raw.get("game").and_then(|g| g.get(file)).and_then(|rows| rows.get(id)).filter(|v| !v.is_null())
    }

    fn effect_rec<'a>(b: &'a Battle, id: &str) -> Option<&'a Value> {
        game_rec(b, "effects", id)
    }

    fn band_rec<'a>(b: &'a Battle, id: &str) -> Option<&'a Value> {
        game_rec(b, "bands", id)
    }

    fn merge_override_row(out: &mut Map<String, Value>, row: &Value) -> bool {
        let Some(buffs) = row.get("buffs").and_then(Value::as_array) else { return false };
        let mut found = false;
        for buff in buffs {
            if buff.get("key").and_then(Value::as_str) != Some(REPLACE_KEY) { continue; }
            found = true;
            for (key, value) in params_of(buff) {
                out.insert(key, value);
            }
        }
        found
    }

    /// commandBondOverrides: the opening band's table, then the live command row's
    /// table. A command swap therefore replaces shared keys but does not cancel the
    /// opening band's unrelated replacements. This resolves the table only; the
    /// selected bond effects are installed by the bond battle dispatcher.
    fn bond_effect_overrides(g: &Game) -> Map<String, Value> {
        let mut out = Map::new();
        if let Some(id) = g.band_id.as_deref() {
            if let Some(band) = g.d.rec("bands", id) { merge_override_row(&mut out, band); }
        }
        if let Some(skill) = g.command_skill() { merge_override_row(&mut out, skill); }
        out
    }

    /// Apply commandBattleInput to the detached lineup, including layout previews.
    /// A battle-only promotion or borrowed item must never enter the owned board.
    pub(crate) fn apply_input(g: &Game, seat: &SeatTables, units: &mut [Value], input: &mut Map<String,Value>) {
        let Some(skill) = g.command_skill() else { return };
        let marks = super::active_marks(g);
        let mut reserves = Vec::new();
        for mark in &marks {
            let target = mark["uid"].as_u64().and_then(|id| units.iter().position(|u| u["uid"].as_u64() == Some(id)));
            if let (Some(i), Some(n)) = (target, mark["layerCapBonus"].as_i64()) {
                units[i]["commandLayerCapBonus"] = json!(units[i]["commandLayerCapBonus"].as_i64().unwrap_or(0) + n);
            }
            let Some(effect) = mark["tag"].as_str().and_then(|tag| g.d.rec("effects", tag)) else { continue };
            for buff in effect["buffs"].as_array().into_iter().flatten() {
                match buff["key"].as_str() {
                    Some("auto_chess_battle_chess_upgrade") => {
                        let Some(i) = target else { continue };
                        let u = &mut units[i];
                        let Some(id) = u["chessId"].as_str().and_then(|id| g.d.cid(id)) else { continue };
                        let elite = g.d.golden_chess(id).unwrap_or(id);
                        u["chessId"] = json!(g.d.ch(elite).id);
                        let mut gear = Map::new();
                        seat.loadout_fields(g, elite, &mut gear);
                        for k in ["skillIndex", "moduleId"] {
                            if let Some(v) = gear.remove(k) { u[k] = v; }
                        }
                    }
                    Some("auto_chess_battle_give_all_equip") => {
                        let Some(item) = mark["itemId"].as_str() else { continue };
                        for u in units.iter_mut() {
                            let Some(id) = u["chessId"].as_str().and_then(|id| g.d.cid(id)) else { continue };
                            if let Some(items) = u["items"].as_array_mut() {
                                if items.len() < g.d.equip_slots(id) as usize { items.push(json!(item)); }
                            }
                        }
                    }
                    _ => {}
                }
                if super::Params(buff).text("key") == Some("act3autochess_band22_buff") {
                    let Some(i) = target else { continue };
                    let u = &units[i];
                    let (Some(r),Some(c)) = (u["row"].as_i64(), u["col"].as_i64()) else { continue };
                    let tile = (r as i32, c as i32);
                    let map = crate::board::build_deploy_map(g.d, g.stage_id.as_deref(), g.deploy_field_of());
                    let Some(piece) = g.hand.iter().rev().flatten().find(|p| p.kind == Kind::Chess && g.legal_on_map(&map, p, tile.0, tile.1, None)) else { continue };
                    let mut reserve = crate::teach::chess_unit(g, seat, piece, tile);
                    reserve["dir"] = u["dir"].clone();
                    reserve["commandReserveFor"] = u["uid"].clone();
                    reserve.as_object_mut().unwrap().remove("itemProgress");
                    reserves.push(reserve);
                }
            }
        }
        input.insert("commandEffectId".into(), skill["effectId"].clone());
        input.insert("commandMarks".into(), Value::Array(marks));
        input.insert("commandReserves".into(), Value::Array(reserves));
        input.insert("bondEffectOverrides".into(), Value::Object(bond_effect_overrides(g)));
    }

    #[derive(Clone, Debug)]
    struct SpawnMeta {
        spec: usize,
        count: usize,
        seq_start: u64,
        time: f64,
    }

    fn not_own_spawn(s: &Value) -> bool {
        !matches!(s.get("tag").and_then(Value::as_str), Some("bounty" | "duck"))
    }

    fn queued_count(s: &Value) -> usize {
        let raw = value_number(s.get("count"), 1.0);
        let count = if raw == 0.0 || raw.is_nan() { 1.0 } else { raw };
        (MAX_ALIVE_ENEMIES as f64).min(count.max(1.0).floor()) as usize
    }

    /// Recover the copy identity that Pending intentionally does not carry.
    /// queue_spawn assigns one increasing seq per expanded copy, so the original
    /// spawn specs provide an exact seq -> (spec, copy) map.
    fn spawn_meta(spawns: &[Value]) -> Vec<SpawnMeta> {
        let mut out = Vec::new();
        let mut next_seq = 1u64;
        for (spec_index, spec) in spawns.iter().enumerate() {
            if !spec.is_object() { continue; }
            if spec.get("time").and_then(Value::as_f64) == Some(f64::INFINITY) { continue; }
            let count = queued_count(spec);
            let time = value_number(spec.get("time"), 0.0).max(0.0);
            if not_own_spawn(spec) {
                out.push(SpawnMeta { spec: spec_index, count, seq_start: next_seq, time });
            }
            next_seq = next_seq.saturating_add(count as u64);
        }
        out
    }

    fn spawn_route(b: &Battle, spec: &Value) -> Option<RouteSpec> {
        if let Some(route) = spec.get("route").filter(|v| !v.is_null()) {
            return Some(crate::sim::ai::normalize_route(route));
        }
        let index = spec.get("routeIndex").and_then(Value::as_i64).unwrap_or(0);
        if index < 0 { return None; }
        b.routes.get(index as usize).cloned()
    }

    /// shared/constants.js gateOf: normal starts at row 12 are upper; leader starts
    /// at row 5 are upper. Missing starts are lower, as in the reference.
    fn lower_gate(start: Option<(f64, f64)>, leader: bool) -> bool {
        let Some(row) = start.map(|p| p.0).filter(|v| v.is_finite()) else { return true };
        row + if leader { 13.0 } else { 6.0 } < 18.0
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Side { L, R }

    impl Side {
        fn of(p: &crate::sim::Player) -> Option<Self> {
            match p.half { 'L' => Some(Self::L), 'R' => Some(Self::R), _ => None }
        }
    }

    fn on_half(route: Option<&RouteSpec>, side: Side, mid_col: f64) -> bool {
        let Some(end) = route.and_then(|r| r.end).map(|p| p.1).filter(|v| v.is_finite()) else { return false };
        match side { Side::L => end < mid_col, Side::R => end > mid_col }
    }

    #[derive(Clone)]
    struct DuckPick { seq: u64, enemy: String }

    fn duck_params(b: &Battle) -> Option<Map<String, Value>> {
        for player in &b.players {
            if let Some(id) = player.input.get("commandEffectId").and_then(Value::as_str) {
                if let Some(p) = buff_params(effect_rec(b, id), DUCK_KEY) { return Some(p); }
                continue;
            }
            if let Some(id) = player.band_id.as_deref() {
                if let Some(p) = buff_params(band_rec(b, id), DUCK_KEY) { return Some(p); }
            }
        }
        None
    }

    fn duck_picks(b: &Battle, spawns: &[Value], p: &Map<String, Value>, side: Option<Side>, player_id: &str, match_seed: u32) -> Vec<DuckPick> {
        let ducks: Vec<&str> = text(p, "enemylist").unwrap_or("").split(',').map(str::trim)
            .filter(|key| !key.is_empty() && b.data.get_enemy(key).is_some()).collect();
        if ducks.is_empty() { return vec![]; }
        let lo = int(p, "min", 0).max(0) as f64;
        let hi = int(p, "max", lo as i64).max(lo as i64) as f64;
        let mut rng = Rng::new(derive_seed(match_seed, &format!("duck:{}", b.round)));
        let want = (lo + rng.int(hi - lo + 1.0)) as usize;
        if want == 0 { return vec![]; }

        let metas = spawn_meta(spawns);
        let leader = b.kind != "normal";
        let mid_col = (b.rect.c0 + b.rect.c1) as f64 / 2.0;
        let mut flat: Vec<(usize, usize, f64, u64)> = Vec::new();
        for (meta_index, meta) in metas.iter().enumerate() {
            let spec = &spawns[meta.spec];
            if matches!(spec.get("tag").and_then(Value::as_str), Some("boss" | "part")) { continue; }
            let route = spawn_route(b, spec);
            if side.map(|s| !on_half(route.as_ref(), s, mid_col)).unwrap_or(false) { continue; }
            let interval = value_number(spec.get("interval"), 0.0).max(0.0);
            for copy in 0..meta.count {
                flat.push((meta_index, copy, meta.time + copy as f64 * interval, meta.seq_start + copy as u64));
            }
        }
        flat.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.cmp(&b.0)).then(a.1.cmp(&b.1)));
        let min_weight = num(p, "minweight", 0.0);
        let max_weight = num(p, "maxweight", 1.0);
        let total = flat.len();
        let mut eligible: Vec<u64> = flat.into_iter().enumerate().filter_map(|(rank, (meta, _, _, seq))| {
            let frac = if total > 1 { rank as f64 / (total - 1) as f64 } else { 0.0 };
            if frac + 1e-9 < min_weight || frac - 1e-9 > max_weight { return None; }
            let spec = &spawns[metas[meta].spec];
            if !lower_gate(spawn_route(b, spec).and_then(|r| r.start), leader) { return None; }
            let Some(enemy) = spec.get("enemyKey").and_then(Value::as_str).and_then(|key| b.data.get_enemy(key)) else { return None };
            if enemy.rank.eq_ignore_ascii_case("BOSS") || enemy.not_count_in_total || enemy.motion.eq_ignore_ascii_case("FLY") { return None; }
            if spec.get("countInTotal").and_then(Value::as_bool) == Some(false) { return None; }
            if spec.get("tag").map(|v| crate::jsv::truthy(Some(v))).unwrap_or(false) { return None; }
            Some(seq)
        }).collect();
        rng.shuffle(&mut eligible);
        eligible.truncate(want);
        if eligible.is_empty() { return vec![]; }
        let mut type_rng = Rng::new(derive_seed(match_seed, &format!("duck:{}:{}", b.round, player_id)));
        let Some(index) = type_rng.pick_idx(ducks.len()) else { return vec![] };
        let enemy = ducks[index].to_string();
        eligible.into_iter().map(|seq| DuckPick { seq, enemy: enemy.clone() }).collect()
    }

    fn rewritten_duck_spawns(spawns: &[Value], replacements: &HashMap<u64, (String, String)>) -> Vec<Value> {
        if replacements.is_empty() { return spawns.to_vec(); }
        let metas = spawn_meta(spawns);
        let mut next = Vec::new();
        let mut replaced = Vec::new();
        for (spec_index, spec) in spawns.iter().enumerate() {
            let Some(meta) = metas.iter().find(|m| m.spec == spec_index) else { next.push(spec.clone()); continue; };
            let has_pick = (0..meta.count).any(|copy| replacements.contains_key(&(meta.seq_start + copy as u64)));
            if !has_pick { next.push(spec.clone()); continue; }
            let interval = value_number(spec.get("interval"), 0.0).max(0.0);
            for copy in 0..meta.count {
                let mut one = spec.clone();
                if let Some(row) = one.as_object_mut() {
                    row.insert("count".into(), json!(1));
                    row.insert("interval".into(), json!(0.0));
                    row.insert("time".into(), crate::teach::jn(meta.time + copy as f64 * interval));
                }
                if let Some((enemy, owner)) = replacements.get(&(meta.seq_start + copy as u64)) {
                    if let Some(row) = one.as_object_mut() {
                        row.insert("enemyKey".into(), json!(enemy));
                        row.insert("tag".into(), json!("duck"));
                        row.insert("bounty".into(), json!({ "coins": 1, "ownerPlayerId": owner }));
                        if let Some(mods) = row.get_mut("mods").and_then(Value::as_object_mut) { mods.remove("slot"); }
                    }
                    replaced.push(one);
                } else {
                    next.push(one);
                }
            }
        }
        next.extend(replaced);
        next
    }

    fn rewrite_duck_opts(b: &mut Battle, spawns: &[Value], replacements: &HashMap<u64, (String, String)>) {
        if replacements.is_empty() { return; }
        let rewritten = rewritten_duck_spawns(spawns, replacements);
        if let Some(opts) = b.opts.as_object_mut() { opts.insert("spawns".into(), Value::Array(rewritten)); }
    }

    pub(crate) fn prepare_wave(b: &mut Battle) {
        // Only engine-built waves carry the original match seed. Replay inputs are already prepared.
        let Some(match_seed) = b.opts.get("matchSeed").and_then(Value::as_u64).map(|v| v as u32) else { return };
        if !matches!(b.kind.as_str(), "normal" | "boss" | "hidden") { return; }
        let Some(params) = duck_params(b) else { return; };
        if b.round < int(&params, "round", 1) { return; }
        let Some(spawns) = b.opts.get("spawns").and_then(Value::as_array).cloned() else { return; };
        if spawns.iter().any(|s| s["tag"] == "duck") { return; }
        let players: Vec<(String, Option<Side>)> = b.players.iter().map(|p| (p.player_id.clone(), Side::of(p))).collect();
        let paired_field = b.players.len() > 1 || b.rect.c1 - b.rect.c0 > 10;
        let mut replacements: HashMap<u64, (String, String)> = HashMap::new();
        for (player_id, half) in players {
            if paired_field && half.is_none() { continue; }
            let effective_side = if paired_field { half } else { None };
            for pick in duck_picks(b, &spawns, &params, effective_side, &player_id, match_seed) {
                replacements.insert(pick.seq, (pick.enemy, player_id.clone()));
            }
        }
        rewrite_duck_opts(b, &spawns, &replacements);
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        use serde_json::json;

        #[test]
        fn override_rows_merge_in_order() {
            let opening = json!({"buffs": [{"key": REPLACE_KEY, "bb": {"a": "old", "keep": "x"}, "bbStr": {"a": "opening"}}]});
            let live = json!({"buffs": [{"key": REPLACE_KEY, "bb": {}, "bbStr": {"a": "live", "b": "y"}}]});
            let mut out = Map::new();
            assert!(merge_override_row(&mut out, &opening));
            assert!(merge_override_row(&mut out, &live));
            assert_eq!(out.get("a").and_then(Value::as_str), Some("live"));
            assert_eq!(out.get("keep").and_then(Value::as_str), Some("x"));
            assert_eq!(out.get("b").and_then(Value::as_str), Some("y"));
        }

        #[test]
        fn lower_gate_matches_preview_offsets() {
            assert!(lower_gate(Some((9.0, 10.0)), false));
            assert!(!lower_gate(Some((12.0, 10.0)), false));
            assert!(lower_gate(Some((4.0, 10.0)), true));
            assert!(!lower_gate(Some((5.0, 10.0)), true));
            assert!(lower_gate(None, false));
        }

        #[test]
        fn duck_rewrite_splits_counts_and_appends_swaps() {
            let spawns = vec![
                json!({"time":0,"enemyKey":"a","count":2,"interval":2,"actionIndex":3,"mods":{"slot":"N","hpMul":2}}),
                json!({"time":5,"enemyKey":"b","count":1,"tag":"bounty"}),
                json!({"time":6,"enemyKey":"c","count":1,"actionIndex":3}),
            ];
            let mut replacements = HashMap::new();
            replacements.insert(2u64, ("duck".to_string(), "p_1".to_string()));
            let out = rewritten_duck_spawns(&spawns, &replacements);
            assert_eq!(out.len(), 4);
            assert_eq!(out[0]["time"], 0);
            assert_eq!(out[0]["count"], 1);
            assert_eq!(out[1]["tag"], "bounty");
            assert_eq!(out[2]["time"], 6);
            assert_eq!(out[3]["time"], 2);
            assert_eq!(out[3]["enemyKey"], "duck");
            assert_eq!(out[3]["tag"], "duck");
            assert_eq!(out[3]["bounty"]["ownerPlayerId"], "p_1");
            assert!(out[3]["mods"].get("slot").is_none());
            assert_eq!(out[3]["mods"]["hpMul"], 2);
            assert_eq!(spawns[0]["count"], 2);
        }

        #[test]
        fn spawn_meta_preserves_copy_identity() {
            let spawns = vec![
                json!({"time":0,"enemyKey":"a","count":2,"interval":1,"actionIndex":4}),
                json!({"time":0,"enemyKey":"b","count":1,"tag":"bounty"}),
                json!({"time":2,"enemyKey":"c","count":1,"actionIndex":4}),
            ];
            let meta = spawn_meta(&spawns);
            assert_eq!(meta.len(), 2);
            assert_eq!((meta[0].spec, meta[0].count, meta[0].seq_start), (0, 2, 1));
            assert_eq!((meta[1].spec, meta[1].count, meta[1].seq_start), (2, 1, 4));
        }
    }
}
