//! Paired, single-use roster benchmarks. Only model paths and snapshot IDs
//! are accepted. Each policy commits a single layout before the ordinary game
//! code advances its copy through preparation, combat and settlement.
use super::{SendGame, Server};
use crate::battle;
use crate::game::{settlement, Game, Phase};
use crate::placement::plan::{board_plan, sig_of};
use crate::placement::generator::{GenCfg, Generator};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

fn layers(g: &Game) -> f64 {
    g.layers.iter().map(|(_, n)| *n).sum()
}

// Continue the already committed seat once. No fresh game or alternative plan.
fn next_prep(g: &mut Game) -> Value {
    let r = g.round + 1;
    if !g.alive || g.lp <= 0. || !g.d.supports_round(r) { return Value::Null; }
    g.open_round(r);
    g.finish_round_start();
    let mut draft = Value::Null;
    if g.d.sp_rounds().contains(&r) {
        if let Some((_, cards)) = crate::choices::generate_draft(g, r) {
            g.phase = Phase::SpDraft;
            if let Some(card) = cards.iter().find(|c| c["kind"] != "item" ||
                c["id"].as_str().and_then(|id| g.d.iid(id)).is_some_and(|id| g.item_can_gain(id))) {
                g.apply_card(card);
                draft = card["id"].clone();
            }
        }
    }
    let before = layers(g);
    let mut ev = crate::ev::Ev { prep_credit: Some(Vec::new()), ..Default::default() };
    g.enter_prep_event(&mut ev);
    json!({"round":r,"draft":draft,"all_layers":layers(g)-before,"links":ev.prep_credit})
}

fn settle(game: SendGame, model: Arc<crate::gen::GenRs>, normal20: bool, carry: bool) -> Result<Value, String> {
    let mut g = game.0;
    if normal20
        && (g.d.mode_id != "mode_single_20"
            || g.d.mode["enemyScale"]["14"]["hp"].as_f64() != Some(3.583181))
    {
        return Err("normal20 needs the unmodified Single20 V3_1_1 round table".into());
    }
    let _view = crate::diy::ViewGuard::new();
    if let Some(st) = g.diy.as_ref() {
        crate::diy::restore_view(st);
    }
    let cfg = GenCfg {
        ports: vec![],
        all: true,
        mode: Some("b".into()),
        k: None,
    };
    let mut provider = Generator::native(&cfg, &model, None);
    let before = layers(&g);
    let lp = g.lp;
    let start = std::time::Instant::now();
    let record = crate::placement::decide(&mut g, &mut provider)?.ok_or("no deployable roster")?;
    let ms = start.elapsed().as_secs_f64() * 1000.;
    if !record[6].is_null() {
        return Err(format!(
            "R{} {} fallback {}",
            g.round, model.path, record[6]
        ));
    }
    let prep_phases = crate::placement::positional::phases(&g, &board_plan(&g));
    let signature = sig_of(&board_plan(&g));
    let kind = crate::placement::round_kind(&g).ok_or("missing live wave")?;
    g.set_ready(true).map_err(|e| format!("ready: {e:?}"))?;
    g.resolve_stash();
    g.finish_prep(|_| ());
    let sim = crate::battle::sim_ctx();
    let (mut metrics, pp) = if kind {
        let hidden = g.round != g.d.boss_round();
        g.hidden_layer_sum = g
            .bonds
            .iter()
            .flatten()
            .filter(|b| b.active)
            .map(|b| b.layers)
            .sum();
        let mut team_lp = g.lp.max(0.);
        g.phase = if hidden {
            Phase::HiddenCore
        } else {
            Phase::FinalAssault
        };
        let out = battle::run_final_profile(&mut g, &sim, hidden, &mut team_lp, None, normal20);
        let (hp, max_hp) = out.pool;
        let share = if max_hp > 0. {
            (1. - hp / max_hp).clamp(0., 1.)
        } else {
            0.
        };
        settlement::finish_final(&mut g, &sim, hidden, &out, team_lp);
        (
            [
                share,
                u8::from(out.victory) as f64,
                out.elapsed_real,
                layers(&g) - before,
                0.,
            ],
            out.pp,
        )
    } else {
        g.phase = Phase::Combat;
        let pp = battle::run_normal_live(&mut g, &sim);
        g.phase = Phase::Settle;
        let leaks = pp["leaked"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|x| x.is_object() && x["counted"] != false)
            .count();
        let kills = pp["killed"].as_f64().unwrap_or(0.);
        settlement::settle_normal(&mut g, &pp);
        (
            [lp - g.lp, leaks as f64, layers(&g) - before, kills, 0.],
            pp,
        )
    };
    metrics[4] = pp["tempLayerGains"]
        .as_object()
        .into_iter()
        .flat_map(|x| x.values())
        .filter_map(Value::as_f64)
        .sum();
    let mut result =
        json!({"prep_phases":prep_phases,"sig":signature,"source":record[5],"mode":record[4],"ms":ms,"result":metrics});
    if carry && !kind { result["next_prep"] = next_prep(&mut g); }
    if record[3].is_object() {
        // Sampling is gated by ECON_FORMATION_SAMPLE in the training binary.
        // Only the chosen action has a target. The committed layer difference
        // already includes the end-of-prep effects.
        let mut experience = record[3].clone();
        // Preserve the score of the committed plan from Generator::propose.
        experience["return"] = json!(metrics);
        if carry { experience["next_prep"] = result["next_prep"].clone(); }
        result["experience"] = experience;
    }
    Ok(result)
}

impl Server {
    pub(super) fn fixed_round(&mut self, req: &Value) -> Result<Value, String> {
        let normal20 = match req["difficulty"].as_str() {
            Some("normal20") => true,
            None | Some("cookbook") => false,
            Some(_) => return Err("unknown difficulty profile".into()),
        };
        if normal20
            && (std::env::var_os("SH_ENEMY_BUFFS").is_some()
                || std::env::var_os("SH_ENEMY_BLEND").is_some())
        {
            return Err("normal20 cannot use extra enemy buffs".into());
        }
        let ids = req["ids"].as_array().ok_or("missing ids")?;
        let paths = req["models"].as_array().ok_or("missing models")?;
        if paths.is_empty() || req.get("plans").is_some() || req.get("seeds").is_some() {
            return Err("expected fixed models and game IDs".into());
        }
        let carry = req["next_prep"].as_bool().unwrap_or(false);
        if paths.len() != 1 && (carry || std::env::var_os("ECON_FORMATION_SAMPLE").is_some()) {
            return Err("one policy per training field".into());
        }
        let mut models = vec![];
        let mut names = HashSet::new();
        for value in paths {
            let path = value.as_str().ok_or("invalid path")?;
            if !names.insert(path) {
                return Err("repeated model".into());
            }
            if !self.players.contains_key(path) {
                let m = crate::gen::GenRs::load_current(path)?;
                self.players.insert(path.to_owned(), Arc::new(m));
            }
            models.push(Arc::clone(&self.players[path]));
        }
        let mut jobs: Vec<Box<dyn FnOnce() -> Result<Value, String> + Send>> = vec![];
        let mut requested = HashSet::new();
        for id in ids {
            let id = id.as_u64().ok_or("invalid id")?;
            if !requested.insert(id) {
                return Err("repeated snapshot id".into());
            }
            let b = self
                .states
                .get(&id)
                .ok_or("unknown or already settled snapshot")?;
            if b.co.is_some() {
                return Err("solo rosters only".into());
            }
            for model in &models {
                let game = SendGame::of(&b.g.0);
                let policy = Arc::clone(model);
                jobs.push(Box::new(move || settle(game, policy, normal20, carry)));
            }
        }
        let mut rows = vec![];
        for job in self.pool.map(jobs) {
            rows.push(job??);
        }
        // Consume single-use snapshots only after the whole batch succeeds.
        for id in requested {
            self.states.remove(&id);
        }
        Ok(
            json!({"op":"fixed_round","ids":ids,"difficulty":if normal20 {"normal20"}else{"cookbook"},"rows":rows.chunks(models.len()).collect::<Vec<_>>()}),
        )
    }
}
