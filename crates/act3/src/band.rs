//! Generic 规程 strategy commands (bandCommands.js / bandCommandEffects.js).
//! Resolve a command before spending, then commit the prepared effect once.
mod action;
mod battle_support;
mod passive;
mod registry;
mod support;
pub(crate) use support::Catalog;

use crate::data::BId;
use crate::game::{in_field, Command, CommandRecord, Game, Kind, Phase, R};
use crate::jsv;
use action::command_plan;
pub(crate) use passive::restore_refresh_count;
use registry::{passive, rule, Action, BattleRule, Passive, Rule};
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
    let mut p = buff
        .get("bb")
        .and_then(|x| x.as_object())
        .cloned()
        .unwrap_or_default();
    if let Some(s) = buff.get("bbStr").and_then(|x| x.as_object()) {
        for (k, v) in s {
            p.insert(k.clone(), v.clone());
        }
    }
    p
}

const ERR_BAD_TARGET: &str = "BAD_TARGET";
const ERR_NO_FUNDS: &str = "NO_FUNDS";
pub const ERR_NOT_PORTED: &str = "COMMAND_NOT_PORTED";
pub(crate) const DISCOUNTS: &str = "c1:command_discounts"; // preserve existing snapshots

fn st<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)?.as_str()
}
fn rows<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}
fn buffs(row: &Value) -> &[Value] {
    rows(row, "buffs")
}

/// Read the merged blackboard without allocating a map for every price hook.
#[derive(Clone, Copy)]
struct Params<'a>(&'a Value);
impl<'a> Params<'a> {
    fn get(self, key: &str) -> Option<&'a Value> {
        self.0
            .get("bbStr")
            .and_then(|m| m.get(key))
            .or_else(|| self.0.get("bb")?.get(key))
    }
    fn text(self, key: &str) -> Option<&'a str> {
        self.get(key)?.as_str().filter(|s| !s.is_empty())
    }
    fn num(self, key: &str, default: f64) -> f64 {
        crate::effects::bnum(self.get(key), default)
    }
    fn int(self, key: &str, default: i64) -> i64 {
        self.num(key, default as f64).trunc() as i64
    }
    fn count(self, default: i64) -> i64 {
        self.int("count", default).clamp(0, 10_000)
    }
    fn bond(self, g: &Game) -> Option<BId> {
        g.d.bid(self.text("bond")?)
    }
}

fn mark_active(mark: &Value, round: i64) -> bool {
    jsv::truthy(mark.get("persistent")) || mark.get("round").and_then(Value::as_i64) == Some(round)
}

pub(crate) fn active_marks(g: &Game) -> Vec<Value> {
    g.command_marks
        .iter()
        .filter(|m| mark_active(m, g.round))
        .cloned()
        .collect()
}

// bandCommands.js — owned skill chain and drafts.
impl<'d> Game<'d> {
    fn opening_band(&self) -> Option<&'d Value> {
        self.d.rec("bands", self.band_id.as_deref()?)
    }

    pub fn skill_row(&self, effect: &str) -> Option<&'d Value> {
        if self.live.is_some() {
            return self.d.unique_skill_owner(effect).map(|(_, skill)| skill);
        }
        let find = |band: &'d Value| {
            rows(band, "skills")
                .iter()
                .find(|r| st(r, "effectId") == Some(effect))
        };
        self.opening_band()
            .and_then(find)
            .or_else(|| self.d.skill_owner(effect).map(|(_, skill)| skill))
    }

    pub fn command_skill(&self) -> Option<&'d Value> {
        self.skill_row(self.command.as_ref()?.current_effect_id.as_deref()?)
    }

    // Owned-row compatibility accessors. The engine uses borrowed rows throughout.
    pub fn skill_row_by_effect(&self, effect: &str) -> Option<Value> {
        self.skill_row(effect).cloned()
    }
    pub fn command_skill_row(&self) -> Option<Value> {
        self.command_skill().cloned()
    }

    pub fn command_band(&self) -> Option<&str> {
        let own = self.band_id.as_deref();
        let Some(cmd) = self.command.as_ref().filter(|c| c.swapped) else {
            return own;
        };
        let effect = cmd.current_effect_id.as_deref()?;
        self.d.unique_skill_owner(effect).map(|(id, _)| id).or(own)
    }

    /// The first Income can precede activation. Once a command exists its live
    /// row supplies the passives even after an upgrade or a draft.
    pub(crate) fn band_meta_row(&self) -> Option<&'d Value> {
        self.command_skill().or_else(|| self.opening_band())
    }

    pub fn band_meta_params(&self, key: &str) -> Vec<Map<String, Value>> {
        self.band_meta_row()
            .into_iter()
            .flat_map(buffs)
            .filter(|b| st(b, "key") == Some(key))
            .map(params_of)
            .collect()
    }

    pub fn keeps_funds(&self) -> bool {
        self.band_meta_row().is_some_and(|s| {
            buffs(s)
                .iter()
                .any(|b| passive(b) == Some(Passive::CarryFunds))
        })
    }

    fn command_record(&self, effect: &str) -> Option<&CommandRecord> {
        self.command
            .as_ref()?
            .records
            .iter()
            .find(|r| r.effect_id == effect)
    }

    fn command_record_mut(&mut self, effect: &str) -> Option<&mut CommandRecord> {
        self.command
            .as_mut()?
            .records
            .iter_mut()
            .find(|r| r.effect_id == effect)
    }

    pub(crate) fn activate_command_effect(&mut self, skill: &Value) {
        self.activate_skill(skill, false);
    }

    fn activate_skill(&mut self, skill: &Value, fresh: bool) {
        let Some(effect) = st(skill, "effectId") else {
            return;
        };
        let Some(cmd) = self.command.as_mut() else {
            return;
        };
        cmd.current_effect_id = Some(effect.to_owned());
        let new_record = || CommandRecord {
            effect_id: effect.to_owned(),
            current_cost: skill
                .get("cost")
                .and_then(Value::as_f64)
                .unwrap_or_default(),
            used: 0,
            round: self.round,
            ready_round: 0,
            total_used: 0,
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
                let count = a
                    .and_then(Value::as_str)
                    .and_then(|id| self.d.bid(id))
                    .and_then(|bi| self.bonds[bi as usize])
                    .map_or(0.0, |state| state.count);
                count >= jsv::to_number(args.get(1))
            }
            _ => false,
        };
        if unlocked {
            self.skill_row(id)
        } else {
            None
        }
    }

    pub fn sync_command(&mut self) {
        let Some(first) = self.opening_band().and_then(|b| rows(b, "skills").first()) else {
            self.command = None;
            return;
        };
        if self.command.as_ref().map(|c| c.band_id.as_str()) != self.band_id.as_deref() {
            self.command = Some(Command {
                band_id: self.band_id.clone().unwrap(),
                current_effect_id: None,
                records: vec![],
                swapped: false,
            });
            self.activate_command_effect(first);
        }
        // Activation records every intermediate upgrade, carrying over only
        // uses this round. Only a draft pick resets an existing record.
        for _ in 0..74 {
            let Some(cur) = self.command_skill() else {
                break;
            };
            let Some(next) = self.unlocked_next(cur) else {
                break;
            };
            let used = st(cur, "effectId")
                .and_then(|id| self.command_record(id))
                .filter(|r| r.round == self.round)
                .map(|r| r.used);
            self.activate_command_effect(next);
            if let Some(used) = used {
                if let Some(record) =
                    st(next, "effectId").and_then(|id| self.command_record_mut(id))
                {
                    record.used = used;
                }
            }
        }
    }

    pub fn sync_command_full(&mut self) {
        self.sync_command();
    }

    pub fn begin_command_prep(&mut self) {
        self.sync_command();
        if let Some(cmd) = &mut self.command {
            for record in &mut cmd.records {
                if record.round != self.round {
                    record.round = self.round;
                    record.used = 0;
                }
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
            if let Some(next) = chain
                .iter()
                .find(|r| st(r, "effectId") == st(first, "next"))
            {
                if st(next, "type") == Some("ACTIVE")
                    && buffs(next)
                        .iter()
                        .any(|b| rule(b) == Some(Rule::Action(Action::UpgradeTier)))
                {
                    return Some(next);
                }
            }
        }
        Some(first)
    }

    fn round_grant_missed(&self, buff: &Value) -> bool {
        let due = jsv::to_number(Params(buff).get("round"));
        if !due.is_finite() {
            return false;
        }
        // Both Followers and dice open after this round's prep grants.
        let prep_started = matches!(
            self.phase,
            Phase::Prep
                | Phase::Combat
                | Phase::Settle
                | Phase::FinalAssault
                | Phase::HiddenCore
                | Phase::Result
        );
        let now = self.round as f64;
        now > due || (now == due && prep_started)
    }

    fn draftable(&self, row: &Value) -> bool {
        let effects = buffs(row);
        if st(row, "type") == Some("PASSIVE") && effects.is_empty() {
            return false;
        }
        let replace = |b: &Value| rule(b) == Some(Rule::Battle(BattleRule::ReplaceBond));
        if effects.iter().any(|b| passive(b) == Some(Passive::Draft)) {
            return false;
        }
        // A replacement may only accompany grants from playable bonds (歌蕾蒂娅).
        if effects.iter().any(replace) {
            let mut grants = effects.iter().filter(|b| !replace(b)).peekable();
            return grants.peek().is_some()
                && grants.all(|b| {
                    rule(b) == Some(Rule::Action(Action::GrantByBond))
                        && Params(b)
                            .bond(self)
                            .is_some_and(|id| self.bond_playable(id))
                });
        }
        // Keep a timed grant as long as at least one payout remains.
        effects.is_empty()
            || effects
                .iter()
                .any(|b| passive(b) != Some(Passive::GrantChess) || !self.round_grant_missed(b))
    }

    fn draft_row(&self, band: &'d Value, held: &str) -> Option<&'d str> {
        let chain = rows(band, "skills");
        if chain.iter().any(|r| st(r, "effectId") == Some(held)) {
            return None;
        }
        let mut cur = Self::draft_start(chain)?;
        let mut seen = vec![];
        for _ in 0..74 {
            let Some(next) = self.unlocked_next(cur) else {
                break;
            };
            seen.push(st(cur, "effectId")?);
            if seen.contains(&st(next, "effectId")?) {
                break;
            }
            cur = next;
        }
        if !matches!(st(cur, "type"), Some("ACTIVE" | "PASSIVE")) {
            return None;
        }
        if !self.draftable(cur) {
            return None;
        }
        st(cur, "effectId")
    }

    pub(crate) fn open_skill_change_draft(&mut self, choice_id: &str) -> bool {
        let count = match choice_id {
            "skill_change_1" => 3,
            "skill_change_2" => 2,
            _ => return false,
        };
        self.sync_command();
        let Some(held) = self
            .command
            .as_ref()
            .and_then(|c| c.current_effect_id.as_deref())
        else {
            return false;
        };
        let Some(bands) = self.d.file("bands").and_then(Value::as_object) else {
            return false;
        };
        let mut pool: Vec<_> = jsv::js_entries(bands)
            .into_iter()
            .filter(|(id, _)| self.d.draft_supported(id))
            .filter_map(|(_, b)| self.draft_row(b, held))
            .collect();
        if pool.is_empty() {
            return false;
        }
        self.rng_meta.shuffle(&mut pool);
        pool.truncate(count);
        let id = format!("command.{}", self.next_uid());
        self.command_drafts
            .push(json!({"id": id, "choiceId": choice_id, "cards": pool}));
        true
    }

    pub fn command_draft_cards(&self) -> Vec<Value> {
        self.command_drafts
            .first()
            .into_iter()
            .flat_map(|d| rows(d, "cards"))
            .map(|id| json!({"kind": "command", "id": id}))
            .collect()
    }

    pub fn pick_command_draft(&mut self, idx: usize) -> bool {
        if self.gate().is_err() || self.command.is_none() {
            return false;
        }
        let skill = self
            .command_drafts
            .first()
            .and_then(|d| rows(d, "cards").get(idx))
            .and_then(Value::as_str)
            .and_then(|id| self.skill_row(id));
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
    let line = stage
        .get("rows")?
        .as_array()?
        .get(usize::try_from(sr).ok()?)?
        .as_str()?;
    let glyph = line
        .encode_utf16()
        .nth(usize::try_from(sc).ok()?)
        .map(|u| String::from_utf16_lossy(&[u]))?;
    stage.get("tiles")?.as_object()?.get(glyph.as_str())
}

fn passable(tile: &Value) -> bool {
    match tile.get("passable") {
        Some(Value::Bool(v)) => *v,
        Some(v) => v
            .as_str()
            .map(|s| s.eq_ignore_ascii_case("ALL"))
            .unwrap_or(false),
        None => false,
    }
}

// bandCommands.js — views and validated use.
impl<'d> Game<'d> {
    pub fn command_reason(&self, skill: &Value) -> Option<&'static str> {
        let Some(state) = st(skill, "effectId").and_then(|id| self.command_record(id)) else {
            return Some("locked");
        };
        match st(skill, "type") {
            Some("ACTIVE") => {}
            Some("NONE") => return Some("locked"),
            _ => return Some("passive"),
        }
        if self.live.is_some() && buffs(skill).iter().any(|b| rule(b).is_none()) {
            return Some("unsupported");
        }
        if state.ready_round > self.round {
            return Some("cooldown");
        }
        let used = match st(skill, "availType") {
            Some("ALL_LIMIT") => Some(state.total_used),
            Some("ROUND_RESET") => Some(if state.round == self.round {
                state.used
            } else {
                0
            }),
            _ => None,
        };
        if used.is_some_and(|n| n as f64 >= jsv::to_number(skill.get("availCount"))) {
            return Some("exhausted");
        }
        if jsv::truthy(skill.get("unusableAtSpecialRecruit")) && !self.offers.is_empty() {
            return Some("specialRecruit");
        }
        (self.funds < state.current_cost).then_some("funds")
    }

    fn usable_skill(&self) -> Option<&'d Value> {
        self.gate().ok()?;
        self.command_skill()
            .filter(|s| self.command_reason(s).is_none())
    }

    pub fn command_usable(&self) -> bool {
        self.usable_skill().is_some()
    }

    pub fn command_usable_no_target(&self) -> Option<&'d str> {
        let skill = self
            .usable_skill()
            .filter(|s| st(s, "targetType") == Some("NO_TARGET"))?;
        st(skill, "effectId")
    }

    pub fn command_cost(&self) -> f64 {
        self.command
            .as_ref()
            .and_then(|c| c.current_effect_id.as_deref())
            .and_then(|id| self.command_record(id))
            .map_or(0.0, |r| r.current_cost)
    }

    pub fn command_targets(&self) -> Vec<CommandTarget> {
        self.usable_skill()
            .map(|skill| self.targets_for(skill))
            .unwrap_or_default()
    }

    fn targets_for(&self, skill: &Value) -> Vec<CommandTarget> {
        let filter = st(skill, "targetFilterType");
        let effects = buffs(skill);
        match st(skill, "targetType") {
            Some("NO_TARGET") => vec![CommandTarget::None],
            Some("COMMON_CHESS") => {
                let gold = effects.iter().any(|b| match rule(b) {
                    Some(Rule::Action(Action::Promote)) => true,
                    Some(Rule::Action(Action::MarkChess)) => Params(b).text("cond") == Some("gold"),
                    _ => false,
                });
                let garr = effects.iter().find(|b| {
                    matches!(
                        rule(b),
                        Some(Rule::Action(Action::Trigger | Action::ExtraTrigger))
                    )
                });
                self.board
                    .v
                    .iter()
                    .map(|(_, p)| p)
                    .chain(self.hand.iter().flatten())
                    .filter_map(|p| {
                        if p.kind != Kind::Chess {
                            return None;
                        }
                        let rec = self.d.ch(p.id);
                        if gold && (rec.is_golden || self.d.golden_chess(p.id).is_none()) {
                            return None;
                        }
                        if let Some(b) = garr {
                            let event = Params(b).text("event")?;
                            if !self.has_event(p.id, event) {
                                return None;
                            }
                        }
                        Some(CommandTarget::Chess(p.uid))
                    })
                    .collect()
            }
            Some("SHOP_SLOT") => {
                let kind = if filter == Some("EQUIP") {
                    Kind::Item
                } else {
                    Kind::Chess
                };
                let mark = effects
                    .iter()
                    .any(|b| rule(b) == Some(Rule::Action(Action::MarkItem)));
                self.shop
                    .slots
                    .iter()
                    .enumerate()
                    .filter_map(|(i, s)| {
                        let slot = s.as_ref()?;
                        if slot.sold || slot.kind != kind {
                            return None;
                        }
                        if mark {
                            let item = &self.d.it(slot.id).raw;
                            if st(item, "itemType") != Some("EQUIP")
                                || st(item, "desc").is_some_and(|d| d.contains("装备时销毁"))
                            {
                                return None;
                            }
                        }
                        Some(CommandTarget::Shop(i))
                    })
                    .collect()
            }
            Some("MAP_TILE") => {
                let deploy = (filter == Some("PASSABLE_AND_BUILDABLE")).then(|| {
                    crate::board::build_deploy_map(
                        self.d,
                        self.stage_id.as_deref(),
                        self.deploy_field_of(),
                    )
                });
                let mut out = vec![];
                for row in 9..=12 {
                    for col in 2..=10 {
                        let Some(tile) = stage_tile(self, row, col) else {
                            continue;
                        };
                        if !in_field(row, col) || !passable(tile) {
                            continue;
                        }
                        if filter == Some("PASSABLE")
                            && matches!(st(tile, "tileKey"), Some("tile_start" | "tile_end"))
                        {
                            continue;
                        }
                        if let Some(map) = &deploy {
                            if self.board.has((row, col))
                                || !map.iter().any(|&(k, _)| k == (row, col))
                            {
                                continue;
                            }
                        }
                        let target = CommandTarget::Tile(row as i64, col as i64);
                        let occupied = self.command_marks.iter().any(|m| {
                            mark_active(m, self.round)
                                && m.get("row").and_then(Value::as_i64) == Some(row as i64)
                                && m.get("col").and_then(Value::as_i64) == Some(col as i64)
                        });
                        if !occupied {
                            out.push(target);
                        }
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
        if expected.is_some_and(|id| id != effect) {
            return Err(ERR_BAD_TARGET);
        }
        if let Some(reason) = self.command_reason(skill) {
            return Err(match reason {
                "funds" => ERR_NO_FUNDS,
                "unsupported" => ERR_NOT_PORTED,
                _ => ERR_BAD_TARGET,
            });
        }
        if !self.targets_for(skill).contains(&target) {
            return Err(ERR_BAD_TARGET);
        }
        let plan = command_plan(self, skill, target).ok_or(ERR_BAD_TARGET)?;
        let cost = self
            .command_record(effect)
            .ok_or(ERR_BAD_TARGET)?
            .current_cost;
        if !self.spend(cost) {
            return Err(ERR_NO_FUNDS);
        }
        let round = self.round;
        let state = self.command_record_mut(effect).unwrap();
        state.used += 1;
        state.total_used += 1;
        if st(skill, "availType") == Some("COOLDOWN") {
            state.ready_round = round
                + plan
                    .cooldown()
                    .unwrap_or_else(|| jsv::to_number(skill.get("availCount")) as i64);
        }
        for b in buffs(skill) {
            match passive(b) {
                Some(Passive::RoundCost | Passive::BuyCost) => {
                    state.current_cost = jsv::to_number(skill.get("cost"))
                }
                Some(Passive::UseCost) => state.current_cost += Params(b).num("count", 0.0),
                _ => {}
            }
        }
        plan.apply(self);
        self.after_spend(cost, "command");
        self.recompute();
        Ok(())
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
pub(crate) mod battle;
