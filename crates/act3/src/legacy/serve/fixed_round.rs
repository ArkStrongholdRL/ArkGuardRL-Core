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

// Each candidate owns its seat. Use common battle seeds and the same prep/draft
// streams. Score measured prep and settlement gains once, without positional estimates.
fn labels(original: &Game, plans: &[Value], battles: usize, carry: bool) -> (Value, Value) {
    let initial = sig_of(&board_plan(original));
    let before = layers(original);
    let sim = battle::sim_ctx();
    let score = |rows: &Value| -> Option<(f64, f64)> {
        let plan = crate::placement::parse_plan(rows).ok()?;
        let mut ready = original.clone();
        if sig_of(&plan) != initial { crate::placement::apply(&mut ready, &plan).ok()?; }
        ready.set_ready(true).ok()?;
        ready.resolve_stash();
        ready.finish_prep(|_| ());
        let mut next = 0.;
        let mut trials = Vec::with_capacity(battles);
        for i in 0..battles {
            let mut seat = ready.clone();
            seat.seed = crate::rehearsal::seed(original, i);
            let (mut metrics, _) = normal_round(&mut seat, &sim, before, original.lp);
            if carry {
                let gain = next_prep(&mut seat)["all_layers"].as_f64().unwrap_or(0.);
                metrics[2] += gain;
                next += gain;
            }
            trials.push(metrics);
        }
        Some((crate::rehearsal::normal_score(&trials, 0., 1.), next / battles as f64))
    };
    let values: Vec<_> = plans.iter().map(score).collect();
    (json!(values.iter().map(|v| v.map(|x| x.0)).collect::<Vec<_>>()),
     json!(values.iter().map(|v| v.map(|x| x.1)).collect::<Vec<_>>()))
}

fn normal_round(g: &mut Game, sim: &battle::SimCtx, before: f64, lp: f64) -> ([f64; 5], Value) {
    g.phase = Phase::Combat;
    let pp = battle::run_normal_live(g, sim);
    g.phase = Phase::Settle;
    let leaks = pp["leaked"].as_array().into_iter().flatten()
        .filter(|x| x.is_object() && x["counted"] != false).count();
    let kills = pp["killed"].as_f64().unwrap_or(0.);
    settlement::settle_normal(g, &pp);
    let temp = crate::jsv::sum_obj(pp.get("tempLayerGains"));
    ([lp - g.lp, leaks as f64, layers(g) - before, kills, temp], pp)
}

fn settle(game: SendGame, model: Arc<crate::gen::GenRs>, normal20: bool, carry: bool, battles: usize) -> Result<Value, String> {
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
    let original = (battles > 0 && g.boss_wave.is_none()).then(|| g.clone());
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
        normal_round(&mut g, &sim, before, lp)
    };
    if kind { metrics[4] = crate::jsv::sum_obj(pp.get("tempLayerGains")); }
    let mut result =
        json!({"prep_phases":prep_phases,"sig":signature,"source":record[5],"mode":record[4],"ms":ms,"result":metrics});
    if carry && !kind { result["next_prep"] = next_prep(&mut g); }
    if record[3].is_object() {
        // Sampling is gated by ECON_FORMATION_SAMPLE in the training binary.
        // The committed return stays separate from the optional paired labels.
        let mut experience = record[3].clone();
        let plans = experience.as_object_mut().unwrap().remove("prep_plans");
        if let (Some(original), Some(Value::Array(plans))) = (original, plans) {
            let (scores, next) = labels(&original, &plans, battles, carry);
            experience["rehearsal"] = scores;
            if carry { experience["next_layers"] = next; }
        }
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
        let battles = match req.get("label_battles") {
            None => 0,
            Some(n) if !normal20 && paths.len() == 1 && std::env::var_os("ECON_FORMATION_SAMPLE").is_some() =>
                n.as_u64().filter(|n| (2..=64).contains(n)).ok_or("label_battles: expected 2..64")? as usize,
            _ => return Err("label_battles requires a single sampled cookbook policy".into()),
        };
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
                jobs.push(Box::new(move || settle(game, policy, normal20, carry, battles)));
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
