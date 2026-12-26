//! Resolve commander compatibility once per loaded set of tables. Keep the
//! applicable mode separate from the rules supported by the engine.
use super::registry::{rule, Action, BattleRule, Rule, RULES};
use super::{battle_support, buffs, rows, st, Params};
use crate::data::Data;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Default)]
pub(crate) struct Catalog {
    // BTreeMap preserves the historical Python BANDS order without tying
    // simulation eligibility to the frozen strategy token IDs.
    bands: BTreeMap<String, Result<(), String>>,
    skills: HashMap<String, (String, usize)>,
    ambiguous: HashSet<String>,
}

impl Catalog {
    fn build(d: &Data) -> Self {
        let mut catalog = Self::default();
        let Some(bands) = d.file("bands").and_then(Value::as_object) else {
            return catalog;
        };
        for (id, band) in bands {
            let result = validate_chain(d, id, band);
            catalog.bands.insert(id.clone(), result);
        }
        // The draft pool includes other modes' rows. A repeated effectId
        // cannot identify its owner when the player changes commands.
        for (id, band) in bands {
            for (i, skill) in rows(band, "skills").iter().enumerate() {
                let Some(effect) = st(skill, "effectId") else {
                    continue;
                };
                if let Some((first, _)) = catalog.skills.get(effect) {
                    catalog.ambiguous.insert(effect.to_owned());
                    for owner in [id, first] {
                        catalog
                            .bands
                            .insert(owner.clone(), Err(format!("ambiguous effectId {effect}")));
                    }
                } else {
                    catalog.skills.insert(effect.to_owned(), (id.clone(), i));
                }
            }
        }
        catalog
    }
}

impl Data {
    fn catalog(&self) -> &Catalog {
        self.commanders.get_or_init(|| Catalog::build(self))
    }

    /// Live observations need a real, mode-legal identity even when Core
    /// cannot simulate every future upgrade of this commander.
    pub(crate) fn validate_band_identity(&self, id: &str) -> Result<(), String> {
        if self.rec("bands", id).is_none() {
            return Err(format!("unknown band {id}"));
        }
        if !self.band_allowed(id) {
            return Err(format!("{id} is disabled in {}", self.mode_id));
        }
        Ok(())
    }

    /// Simulation must support the entire chain before opening a game.
    pub fn validate_band(&self, id: &str) -> Result<(), String> {
        self.validate_band_identity(id)?;
        self.catalog()
            .bands
            .get(id)
            .ok_or_else(|| format!("unknown band {id}"))?
            .as_ref()
            .map(|_| ())
            .map_err(|message| format!("{id}: {message}"))
    }

    /// Sorted identifiers for the current data and mode. The upstream draft
    /// order remains defined by bands.json, never by this UI list.
    pub fn playable_bands(&self) -> Vec<&str> {
        self.catalog()
            .bands
            .iter()
            .filter(|(id, result)| result.is_ok() && self.band_allowed(id))
            .map(|(id, _)| id.as_str())
            .collect()
    }

    // The server drafts commands from all chains, including bands that can't
    // open a game in this mode. Keep their source order and filter only chains
    // that Core cannot execute.
    pub(super) fn draft_supported(&self, id: &str) -> bool {
        self.catalog().bands.get(id).is_some_and(Result::is_ok)
    }

    pub(super) fn skill_owner(&self, effect: &str) -> Option<(&str, &Value)> {
        let (id, skill) = self.unique_skill_owner(effect)?;
        self.draft_supported(id).then_some((id, skill))
    }

    // A live player may have rolled a command from a chain that the
    // simulator cannot draft. Never guess the owner of a duplicate ID.
    pub(super) fn unique_skill_owner(&self, effect: &str) -> Option<(&str, &Value)> {
        let catalog = self.catalog();
        if effect.is_empty() || catalog.ambiguous.contains(effect) {
            return None;
        }
        let (id, i) = catalog.skills.get(effect)?;
        Some((id, rows(self.rec("bands", id)?, "skills").get(*i)?))
    }
}

fn validate_chain(d: &Data, id: &str, band: &Value) -> Result<(), String> {
    validate_buffs(d, id, band, band, false)?;
    let skills = rows(band, "skills");
    if skills.is_empty() {
        return Err("missing command chain".into());
    }
    for skill in skills {
        let effect = st(skill, "effectId")
            .filter(|s| !s.is_empty())
            .ok_or("missing effectId")?;
        validate_skill(d, id, band, skill, effect).map_err(|why| format!("{effect}: {why}"))?;
    }
    let mut seen = HashSet::new();
    let mut current = &skills[0];
    while let Some(next) = st(current, "next").filter(|v| !v.is_empty()) {
        if !seen.insert(next) {
            return Err(format!("cycle at {next}"));
        }
        current = skills
            .iter()
            .find(|s| st(s, "effectId") == Some(next))
            .ok_or_else(|| format!("missing next skill {next}"))?;
    }
    if seen.len() + 1 != skills.len() {
        return Err("unreachable skill".into());
    }
    Ok(())
}

fn validate_skill(
    d: &Data,
    id: &str,
    band: &Value,
    skill: &Value,
    effect: &str,
) -> Result<(), String> {
    for (field, values) in &RULES.fields {
        if matches!(field.as_str(), "targetType" | "targetFilterType") && skill[field].is_null() {
            continue;
        }
        if !st(skill, field).is_some_and(|s| values.iter().any(|allowed| s == allowed)) {
            return Err(format!("unsupported {field} {}", skill[field]));
        }
    }
    let has_next = st(skill, "next").is_some_and(|s| !s.is_empty());
    if has_next == (st(skill, "unlockType") == Some("band_skill_load")) {
        return Err("next and unlockType do not agree".into());
    }
    validate_buffs(d, id, band, skill, true)?;
    // Combat looks up the active effect independently. A stale effects.json
    // entry would route the two sides of the same command to different buffs.
    let row = d.rec("effects", effect).ok_or("missing effects entry")?;
    if buffs(skill) != buffs(row) {
        return Err("buffs differ from effects entry".into());
    }
    Ok(())
}

fn unported_action(row: &Value, key: &str) -> bool {
    st(row, "type") == Some("ACTIVE") && key == "skill_drop_hp_to_low_gain_coin"
}

// An explicit command cannot be invoked by buying, selling or taking a reward.
// Unknown buffs could carry transaction passives, so fail closed on those.
impl crate::game::Game<'_> {
    pub(crate) fn validate_trade_buffs(&self) -> Result<(), String> {
        let Some(row) = self.band_meta_row() else {
            return Ok(());
        };
        for buff in row["buffs"].as_array().ok_or("missing buffs array")? {
            let key = st(buff, "key").ok_or("missing buff key")?;
            if rule(buff).is_none() && !unported_action(row, key) {
                return Err(format!("unsupported transaction buff {key}"));
            }
        }
        Ok(())
    }
}

fn validate_buffs(
    d: &Data,
    id: &str,
    band: &Value,
    row: &Value,
    skill: bool,
) -> Result<(), String> {
    let mut actions = 0;
    for buff in row
        .get("buffs")
        .and_then(Value::as_array)
        .ok_or("missing buffs array")?
    {
        let key = st(buff, "key").ok_or("missing buff key")?;
        // Protect is absent from the opening pool but can appear in a solo
        // draft from round four. JS rejects its plan before payment because
        // alivePlayers() contains no other seat. No PvP handler is required
        // for this particular draft-only outcome.
        if skill
            && unported_action(row, key)
            && d.is_solo()
            && !d.band_allowed(id)
            && st(row, "targetType") == Some("NO_TARGET")
            && st(row, "targetFilterType").is_none()
        {
            actions += 1;
            continue;
        }
        let rule = rule(buff).ok_or_else(|| match RULES.unsupported.get(key) {
            Some(why) => format!("{key} requires unsupported behavior ({why})"),
            None => format!("unregistered buff {key}"),
        })?;
        if let Rule::Action(action) = rule {
            actions += 1;
            if skill
                && target(action, Params(buff))
                    != (st(row, "targetType"), st(row, "targetFilterType"))
            {
                return Err(format!("incompatible target or filter for {key}"));
            }
        }
        if rule == Rule::Battle(BattleRule::Map) {
            let medical = id == "band_amedic" || st(band, "effectRef") == Some("band_amedic");
            if !medical || !buffs(band).iter().any(|b| super::rule(b) == Some(rule)) {
                return Err("map characters require the opening field-medic grant".into());
            }
        }
        battle_support::validate(d, buff, rule).map_err(|why| format!("{key}: {why}"))?;
    }
    if skill && actions != usize::from(st(row, "type") == Some("ACTIVE")) {
        return Err(format!("unexpected number of command actions ({actions})"));
    }
    Ok(())
}

fn target(action: Action, params: Params<'_>) -> (Option<&'static str>, Option<&'static str>) {
    use Action::*;
    match action {
        Discount | Gold | TakeSome | TakeAll | RefreshHigher | RefreshBoard | RefreshBond
        | RerollItem | GrantByBond => (Some("NO_TARGET"), None),
        RerollSlot => (Some("SHOP_SLOT"), Some("CHAR")),
        ReplaceByBond if crate::jsv::truthy(params.get("in_shop")) => {
            (Some("SHOP_SLOT"), Some("CHAR"))
        }
        MarkItem => (Some("SHOP_SLOT"), Some("EQUIP")),
        MarkTile => (Some("MAP_TILE"), Some("PASSABLE")),
        Chest => (Some("MAP_TILE"), Some("PASSABLE_AND_BUILDABLE")),
        Copy | GrowLayers | Promote | Trigger | UpgradeTier | Sell | ReplaceByBond | MarkChess
        | ExtraTrigger | RaiseLayerCap => (Some("COMMON_CHESS"), Some("CHAR")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn current_single_player_roster_covers_all_enabled_rows() {
        let d = Data::load(&crate::data::version_dir(), "mode_single_20");
        for id in d.band_ids() {
            d.validate_band(&id).unwrap_or_else(|why| panic!("{why}"));
        }
        assert_eq!(d.playable_bands().len(), d.band_ids().len());
        assert!(d
            .validate_band("band_protect")
            .unwrap_err()
            .contains("disabled"));
        assert!(d.draft_supported("band_protect"));
        assert_eq!(d.skill_owner("aceffect_band_94").unwrap().0, "band_protect");
        assert!(d
            .validate_band("absent")
            .unwrap_err()
            .contains("unknown band"));
    }

    #[test]
    fn new_commander_reuses_handlers_without_renumbering_the_policy() {
        let mut d = Data::load(&crate::data::version_dir(), "mode_single_20");
        let mut band = d.rec("bands", "band_bonus").unwrap().clone();
        let old = st(&band["skills"][0], "effectId").unwrap().to_owned();
        let effect = d.rec("effects", &old).unwrap().clone();
        band["bandId"] = json!("band_added");
        band["effectId"] = json!("effect_added");
        band["skills"][0]["effectId"] = json!("effect_added");
        d.raw.get_mut("effects").unwrap()["effect_added"] = effect;
        d.raw.get_mut("bands").unwrap()["band_added"] = band;
        assert!(d.playable_bands().contains(&"band_added"));
        d.validate_band("band_added").unwrap();
        assert_eq!(
            crate::econ::tokens::strategy_code(&d, Some("band_bonus")),
            4
        );
        assert_eq!(
            crate::econ::tokens::strategy_code(&d, Some("band_added")),
            62
        );
    }

    #[test]
    fn unsupported_chain_cannot_return_through_a_draft_or_import() {
        let mut d = Data::load(&crate::data::version_dir(), "mode_single_20");
        let band = &mut d.raw.get_mut("bands").unwrap()["band_upgrade"];
        let skill = &mut band["skills"][0];
        let effect = skill["effectId"].as_str().unwrap().to_owned();
        skill["buffs"][0]["key"] = json!("unknown_active");
        assert!(d
            .validate_band("band_upgrade")
            .unwrap_err()
            .contains("unknown_active"));
        assert!(!d.draft_supported("band_upgrade"));
        assert!(d.skill_owner(&effect).is_none());
        let mut g = crate::game::Game::new(&d, 137);
        g.band_id = Some("band_random".to_owned());
        g.sync_command();
        assert!(crate::live::restore_command(&mut g, &json!({"effectId": effect})).is_err());
        assert_eq!(g.command_band(), Some("band_random"));
    }

    #[test]
    fn duplicate_skill_id_has_no_live_owner() {
        let mut d = Data::load(&crate::data::version_dir(), "mode_multi_abyss");
        d.raw.get_mut("bands").unwrap()["band_bonus"]["skills"][0]["effectId"] =
            json!("aceffect_band_94");
        assert!(d.unique_skill_owner("aceffect_band_94").is_none());
    }

    #[test]
    fn reject_unknown_opening_upgrade_target_or_tag() {
        let d = Data::load(&crate::data::version_dir(), "mode_single_20");
        let mut band = d.rec("bands", "band_takecare").unwrap().clone();
        let check = |b: &Value, expected: &str| {
            let why = validate_chain(&d, "test", b).unwrap_err();
            assert!(why.contains(expected), "{why} should mention {expected}");
        };
        band["skills"][1]["buffs"][0]["key"] = json!("future_upgrade");
        check(&band, "future_upgrade");
        band["buffs"][0]["key"] = json!("future_opening");
        check(&band, "future_opening");
        let mut band = d.rec("bands", "band_evolve").unwrap().clone();
        band["skills"][0]["targetType"] = json!("SHOP_SLOT");
        check(&band, "target");
        band["skills"][0]["targetType"] = json!("COMMON_CHESS");
        band["skills"][0]["buffs"][0]["bbStr"]["tag"] = json!("missing_tag");
        check(&band, "missing_tag");
        let mut band = d.rec("bands", "band_takecare").unwrap().clone();
        band["skills"][0]["next"] = json!("missing_link");
        check(&band, "missing_link");
    }
}
