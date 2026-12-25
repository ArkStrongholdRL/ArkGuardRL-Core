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

    /// An available commander must work from the opening through every
    /// possible command upgrade. Report the first unsupported dependency.
    pub fn validate_band(&self, id: &str) -> Result<(), String> {
        let Some(result) = self.catalog().bands.get(id) else {
            return Err(format!("unknown band {id}"));
        };
        if !self.band_allowed(id) {
            return Err(format!("{id} is disabled in {}", self.mode_id));
        }
        result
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

    pub(super) fn skill_owner(&self, effect: &str) -> Option<(&str, &Value)> {
        let (id, i) = self.catalog().skills.get(effect)?;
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
