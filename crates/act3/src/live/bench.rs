//! Single-field replay. No shop decisions, inventory fill, wave draws or replacement of a failed layout.
use super::{import::seat, layout::{benchmark_layout, Prepared}, list, wave::live_leader, Res};
use crate::battle;
use crate::diy::ViewGuard;
use crate::env::Shared;
use crate::game::{settlement, Game, Phase};
use crate::placement::{plan, positional};
use serde_json::{json, Value};

fn layers(g: &Game) -> f64 {
    g.layers.iter().map(|(_, n)| n).sum()
}

fn checked_plan(g: &mut Game) -> Res<Value> {
    let plan = plan::plan_out(&plan::board_plan(g));
    if let Some(reason) = plan::gen_check(g, plan.as_array().unwrap()) {
        return Err(reason);
    }
    Ok(plan)
}

pub fn benchmark(sh: &Shared, place: Option<Prepared>, req: &Value) -> Res<Value> {
    let _view = ViewGuard::new();
    let (mut g, others) = seat(sh, req)?;
    if !g.d.is_solo() || !others.is_some_and(|v| v.is_empty()) {
        return Err("need a unique solo wave".into());
    }
    let own = &req["state"]["self"];
    if g.board.v.len() != list(own, "board").len() || g.deploy_count() == 0 || g.lp <= 0. {
        return Err("empty, unread or overlapping board".into());
    }
    if list(own, "board").iter().any(|p| p["dir"].as_str().and_then(crate::game::Dir::parse).is_none()) {
        return Err("missing or invalid board direction".into());
    }
    let seed = req["seed"].as_u64().and_then(|x| u32::try_from(x).ok()).filter(|&s| s > 0).ok_or("seed")?;
    crate::seat::reseed(&mut g, seed);
    g.preps_ended = g.round - 1;
    checked_plan(&mut g)?;
    if let Some(f) = place {
        benchmark_layout(&mut g, f, req)?;
    }
    let board = checked_plan(&mut g)?;
    let position = positional::prep_positional(&g, &plan::board_plan(&g));
    let (lp, before) = (g.lp, layers(&g));
    g.set_ready(true).map_err(|e| format!("ready: {e:?}"))?;
    g.resolve_stash();
    g.finish_prep(|_| ());
    let mut metrics = json!({"prepLayers": layers(&g) - before, "position": position});
    let sim = battle::sim_ctx();
    if g.boss_wave.is_some() {
        let id = live_leader(&g).ok_or("unknown leader")?;
        if !sim.data.raw["game"]["bossRules"]["poolHp"][id].is_number()
            || g.d.round_cfg(g.round).and_then(|r| r["bossTemplates"].get(id)).is_none() {
            return Err("unknown leader template".into());
        }
        let hidden = g.round != g.d.boss_round();
        g.phase = if hidden { Phase::HiddenCore } else { Phase::FinalAssault };
        g.hidden_layer_sum = g.bonds.iter().flatten().filter(|b| b.active).map(|b| b.layers).sum();
        let mut team = g.lp;
        let out = battle::run_final(&mut g, &sim, hidden, &mut team);
        settlement::finish_final(&mut g, &sim, hidden, &out, team);
        metrics["cleared"] = json!(out.victory);
        metrics["progress"] = json!((1. - out.pool.0 / out.pool.1).clamp(0., 1.));
        if out.victory {
            metrics["killSeconds"] = json!(out.elapsed_real);
        }
    } else {
        g.phase = Phase::Combat;
        let pp = battle::run_normal_live(&mut g, &sim);
        g.phase = Phase::Settle;
        settlement::settle_normal(&mut g, &pp);
        metrics["leaks"] = json!(g.stats.leaks);
        metrics["leaked"] = json!(g.stats.leaks > 0.);
        metrics["died"] = json!(g.lp <= 0.);
    }
    metrics["loss"] = json!(lp - g.lp);
    metrics["layers"] = json!(layers(&g) - before);
    Ok(json!({"metrics": metrics, "board": board}))
}
