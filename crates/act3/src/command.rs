//! Compatibility exports and the existing commander parity suite.
pub use crate::band::{params_of, ERR_NOT_PORTED};

#[cfg(test)]
mod tests {
    use crate::data::{BId, CId, Data};
    use crate::game::*;

    // Opt-in, real upstream reference. Keep the fixture inside this module so
    // the normal Rust suite needs neither a JS checkout nor a Node runtime.
    #[test]
    #[ignore = "requires SP_REPO and V3_1_1 tables/loadout"]
    fn commander_js_parity() {
        use crate::band::CommandTarget;
        use crate::ev::{Ev, Hook};
        use crate::teach::{battle_input, jn, SeatTables};
        use serde_json::{json, Value};

        let root = reference_root();
        let dir = root.join(REFERENCE_DATA);
        let mut cases: Vec<_> = [
            ("band_lmlee", 1, "income"), ("band_lmlee", 2, "income"), ("band_lmlee", 3, "income"),
            ("band_jesica", 7, "prep"), ("band_fang", 8, "prep"), ("band_damaztic", 5, "prep"),
            ("band_equipment", 3, "merge"), ("band_victoria", 3, "buy"),
            ("band_random", 3, "prep"), ("band_kazimier", 3, "shop"), ("band_closeout", 3, "shop"),
            ("band_closeout", 3, "empty"), ("band_fund", 3, "shop"), ("band_yan", 3, "frozen"),
            ("band_limit", 4, "unit"), ("band_evolve", 4, "unit"), ("band_pudd", 4, "unit"),
            ("band_treasure", 13, "chests"),
            ("band_upgrade", 4, "unit"), ("band_jenga", 4, "unit"), ("band_breakaway", 4, "unit"),
        ].into_iter().map(|(band, round, op)| json!({"band":band,"round":round,"op":op,"seed":137})).collect();
        // Followers draft from all skill chains, even commanders disabled in solo.
        cases.push(json!({"band":"band_random","round":4,"op":"protect","seed":8}));
        let js = r#"
import { makeMatch } from './test/match/harness.js';
import { loadData, setData } from './server/data.js';
import { setGameData } from './server/sim/content/support/index.js';
import { SharedPool } from './server/match/pool.js';
import { createRegistry } from './server/match/effectsMeta.js';
import { createRng, deriveSeed } from './server/sim/rng.js';
import { beginCommandPrep, commandBattleInput, commandView } from './server/match/bandCommands.js';

const data = loadData('data/versions/act3autochess-v3_1_1', {log:{warn(){}}});
// createRegistry() keys the item handlers by the process's data: make that this version
setData(data);
setGameData(data);
const chess = Object.values(data.chess).find(c => !c.isGolden && !c.isDiy && c.tier === 4).chessId;
const item = Object.values(data.items).find(i => i.itemType === 'EQUIP' && i.isGolden && !/装备时销毁/.test(i.desc)).id;
const victoria = Object.values(data.chess).find(c => c.bonds.includes('victoriaShip')).chessId;
const cases = JSON.parse(process.argv[1]);
for (const c of cases) {
  const {band, round, seed} = c;
  const h = makeMatch({data, mode:'solo', modeId:'mode_single_20', fake:true, seed, registry:createRegistry()}).start();
  const m = h.m, ps = h.ps('p_0');
  try {
    m.phase = 'PREP'; m.round = round; m.bondChoice = null;
    m.disabledBonds = []; m.bannedChess = []; m.pool = new SharedPool(m.gd);
    m.rngShop = createRng(deriveSeed(seed, 'shop'));
    m.rngMeta = createRng(deriveSeed(seed, 'meta'));
    ps.bandId = band; ps.ready = false; ps.funds = 20; ps.shop.level = 6;
    ps.shop.slots = []; ps.offers = []; ps.commandDrafts = [];
    if (c.op === 'income') {
      if (round > 1) beginCommandPrep(ps);
      const ev = {round, income: m.gd.income(round), pending:0};
      m.dispatch(ps, 'onIncome', ev);
      c.result = {income:ev.income};
    } else if (c.op === 'chests') {
      // Exercise the real command cooldown. Normalize IDs by deployment order.
      c.stage = m.stageId;
      for (const r of [round - 6, round - 3, round]) {
        m.round = r;
        beginCommandPrep(ps);
        if (!ps.useCommand(ps.command.currentEffectId, commandView(ps).targets[0]).ok) throw Error('cannot deploy chest');
      }
      const ids = ps.commandMarks.map(mark => mark.id);
      const survivors = () => commandBattleInput(ps, []).commandMarks.map(mark => ids.indexOf(mark.id));
      const receipt = (first) => ({perfect:true, leaked:[],
        commandChests:ids.slice(first).map((id, i) => ({id, alive:i !== 0}))});
      m.phase = 'SETTLE';
      const unite = {perPlayer:{[ps.playerId]:receipt(0)}};
      m.dispatch(ps, 'onBattleResult', {result:{perfect:true,leaked:[]}, lpLoss:0, perfect:true, unite});
      const assist = survivors();
      m.round++; m.phase = 'FINAL_ASSAULT';
      m.dispatch(ps, 'onBattleResult', {result:receipt(1), lpLoss:0, perfect:true, boss:true});
      m.round++; m.phase = 'PREP'; beginCommandPrep(ps);
      c.result = {assist, hidden:survivors()};
    } else {
      beginCommandPrep(ps);
      if (c.op === 'protect') {
        m.dispatch(ps, 'onPrepStart', {round});
        const draft = ps.commandDrafts[0], effect = data.bands.band_protect.skills[1].effectId;
        if (!ps.pickCommand(draft.id, draft.cards.indexOf(effect)).ok) throw Error('protect missing from ' + draft.cards);
        ps.lp = 27;
        const ok = !!ps.useCommand(effect, {}).ok, view = commandView(ps);
        c.result = {cards:draft.cards, effect:view.effectId, ok, lp:ps.lp, funds:ps.funds,
                    left:view.usesLeft, used:ps.command.records[effect].totalUsed, marks:ps.commandMarks.length};
      } else if (c.op === 'merge') {
        for (let i=0; i<2; i++) m.dispatch(ps, 'onMerge', {kind:'item'});
        c.result = ps.offers.map(o => ({due:o.due, ids:o.slots.map(s=>s.id)}));
      } else if (c.op === 'buy') {
        for (let i=0; i<3; i++) m.dispatch(ps, 'onBuy', {kind:'chess', slot:{id:victoria}});
        c.result = [...ps.hand,...ps.temp].filter(p=>p?.kind==='item').map(p=>p.id);
      } else if (c.op === 'prep') {
        if (band === 'band_random') {
          ps.commandDrafts.push({id:'fixed', cards:[data.bands.band_smith.skills[0].effectId]});
          if (!ps.pickCommand('fixed', 0).ok) throw Error('cannot equip 奥达');
        }
        m.dispatch(ps, 'onPrepStart', {round});
        c.result = {items:[...ps.hand,...ps.temp].filter(p=>p?.kind==='item').map(p=>p.id),
                    drafts:ps.commandDrafts.map(d=>d.cards)};
      } else {
        let target = {}, p;
        if (c.op === 'unit') {
          p = ps.acquireChess(chess, {silent:true});
          ps._detach(ps.find(p.uid)); ps.board.set('10,5',p);
          target = {uid:p.uid};
          if (band === 'band_pudd') { ps.shop.slots = [{kind:'item', id:item}]; target = {slot:0}; }
          if (band === 'band_upgrade') ps.promote(p);
          if (band === 'band_jenga') ps.bonds = {};
        } else if (c.op === 'frozen') {
          ps.shop.layout = {chess:0,item:1};
          ps.shop.slots = [{kind:'item',id:item,frozen:true}];
        } else if (band === 'band_closeout' && c.op !== 'empty') ps.shop.slots = [{kind:'chess',id:chess}];
        const ok = !!ps.useCommand(ps.command.currentEffectId, target).ok;
        const v = commandView(ps);
        c.result = {ok, funds:ps.funds, cost:v.currentCost, left:v.usesLeft, cooldown:v.cooldown,
                    owned:[...ps.board.values(),...ps.hand,...ps.temp].filter(p=>p?.kind==='chess').length};
        if (c.op === 'frozen') c.result.kept = ps.shop.slots.some(s => s?.id === item);
        if (p) {
          const u = {uid:p.uid,kind:'chess',chessId:p.id,items:[],row:10,col:5};
          if (band === 'band_breakaway') {
            const hand = ps.acquireChess(chess, {silent:true});
            const tile = [...ps.deployMap().keys()].map(k=>k.split(',').map(Number))
              .find(([r,c]) => (r !== 10 || c !== 5) && ps._legal(hand,r,c));
            [u.row,u.col] = tile;
            u.dir = 'LEFT';
            c.preview = {tile, stage:m.stageId};
          }
          const input = commandBattleInput(ps,[u]);
          if (band === 'band_breakaway') {
            const [r] = input.commandReserves;
            c.result.reserve = [r.chessId,r.row,r.col,r.dir,r.commandReserveFor === p.uid];
          }
          Object.assign(c.result,{base:p.id, fight:u.chessId, cap:u.commandLayerCapBonus ?? 0, items:u.items});
        }
      }
    }
    if (m.errorCount) throw Error(JSON.stringify(h.logs.error));
  } finally { m.dispose(); }
}
console.log(JSON.stringify({chess,item,victoria,cases}));
"#;
        let out = std::process::Command::new("node").current_dir(&root)
            .args(["--input-type=module", "-e", js]).arg(json!(cases).to_string())
            .output().expect("cannot start Node for commander parity");
        assert!(out.status.success(), "JS reference failed: {}", String::from_utf8_lossy(&out.stderr));
        let reference: Value = serde_json::from_slice(&out.stdout).expect("invalid JS fixture output");
        let expected = reference["cases"].as_array().unwrap();
        assert_eq!(expected.len(), cases.len());
        let d = Data::load(dir.to_str().unwrap(), "mode_single_20");
        let cid = d.cid(reference["chess"].as_str().unwrap()).unwrap();
        let iid = d.iid(reference["item"].as_str().unwrap()).unwrap();
        let seat = SeatTables::from_simdata(&json!({"loadouts":{}, "cultivation":{}}));
        // Cover the whole reference table, including the two reported hash collisions.
        let mut codes = std::collections::HashMap::new();
        for band in d.file("bands").unwrap().as_object().unwrap().values() {
            for skill in band["skills"].as_array().into_iter().flatten() {
                let id = skill["effectId"].as_str().unwrap();
                let digits = crate::econ::cands::command_digits(id).expect("unencoded command ID");
                if let Some(other) = codes.insert(digits.map(f32::to_bits), id) {
                    assert_eq!(id, other, "command encoding collision");
                }
            }
        }
        let mut mid = Game::new(&d, 137);
        crate::live::restore_shop_level(&mut mid, &json!({"level":4}));
        crate::live::restore_stats(&mut mid, &json!({"refreshes":3,"buys":2,"sells":1}));
        assert_eq!(mid.shop.layout.unwrap().0, 5);
        assert_eq!((mid.rc.refreshes,mid.rc.buys,mid.rc.sells), (3,2,1));
        let mut diffs = vec![];
        for (case, result) in cases.iter().zip(expected) {
            let band = case["band"].as_str().unwrap();
            let round = case["round"].as_i64().unwrap();
            let seed = case["seed"].as_u64().unwrap() as u32;
            let mut g = Game::new(&d, seed);
            g.phase = Phase::Prep;
            g.round = round;
            g.bond_choice = None;
            g.disabled_bonds.clear();
            g.banned_chess.clear();
            g.pool = crate::pool::SharedPool::new(&d, &[]);
            g.band_id = Some(band.into());
            g.funds = 20.0;
            g.shop.level = 6;
            let mut ev = Ev { round: Some(round), income: d.income(round), ..Default::default() };
            let got = if case["op"] == "income" {
                if round > 1 { g.sync_command(); }
                g.dispatch(Hook::Income, &mut ev);
                json!({"income":jn(ev.income)})
            } else if case["op"] == "chests" {
                use crate::teach::{empty_per_player, finish_final_seat, settle_normal_stay};
                g.stage_id = result["stage"].as_str().map(str::to_owned);
                for r in [round - 6, round - 3, round] {
                    g.round = r;
                    g.begin_command_prep();
                    assert!(g.use_command(g.command_targets()[0]));
                }
                let ids: Vec<_> = g.command_marks.iter().map(|m| m["id"].clone()).collect();
                assert_eq!(ids.len(), 3);
                let survivors = |g: &Game| crate::band::active_marks(g).iter()
                    .map(|m| ids.iter().position(|id| *id == m["id"]).unwrap()).collect::<Vec<_>>();
                let receipt = |first: usize| {
                    let mut pp = empty_per_player();
                    pp["commandChests"] = json!(ids[first..].iter().enumerate()
                        .map(|(i, id)| json!({"id":id, "alive":i != 0})).collect::<Vec<_>>());
                    pp
                };
                g.phase = Phase::Settle;
                settle_normal_stay(&mut g, &empty_per_player(), None, Some(&receipt(0)));
                let assist = survivors(&g);
                g.round += 1;
                g.phase = Phase::FinalAssault;
                finish_final_seat(&mut g, true, &receipt(1));
                g.round += 1;
                g.phase = Phase::Prep;
                g.begin_command_prep();
                let hidden = survivors(&g);
                assert_eq!(assist, [1, 2]);
                assert_eq!(hidden, [2]);
                json!({"assist":assist, "hidden":hidden})
            } else if case["op"] == "protect" {
                assert!(!d.band_allowed("band_protect"));
                g.begin_command_prep();
                g.dispatch(Hook::PrepStart, &mut ev);
                let cards = g.command_drafts[0]["cards"].clone();
                let effect = &d.rec("bands", "band_protect").unwrap()["skills"][1]["effectId"];
                let idx = cards.as_array().unwrap().iter().position(|id| id == effect).expect("missing protect");
                assert!(g.pick_command_draft(idx));
                g.lp = 27.0;
                assert_eq!(g.command_usable_no_target(), effect.as_str());
                let ok = g.use_command(CommandTarget::None);
                let skill = g.command_skill().unwrap();
                let record = g.command.as_ref().unwrap().records.iter()
                    .find(|s| s.effect_id == effect.as_str().unwrap()).unwrap();
                // Solo has no lower-LP teammate. The use fails before payment or stock consumption.
                assert!(!ok && g.command_marks.is_empty());
                assert_eq!((g.lp, g.funds, record.used, record.total_used), (27.0, 20.0, 0, 0));
                json!({"cards":cards, "effect":skill["effectId"], "ok":ok, "lp":jn(g.lp), "funds":jn(g.funds),
                       "left":skill["availCount"].as_i64().unwrap() - record.used,
                       "used":record.total_used, "marks":g.command_marks.len()})
            } else if case["op"] == "merge" {
                g.begin_command_prep();
                for _ in 0..2 { g.dispatch(Hook::Merge, &mut Ev { kind: Some("item"), ..Default::default() }); }
                json!(g.offers.iter().map(|o| json!({"due":o.due, "ids":o.slots.iter()
                    .map(|s| &d.it(s.id).id).collect::<Vec<_>>()})).collect::<Vec<_>>())
            } else if case["op"] == "buy" {
                g.begin_command_prep();
                let id = d.cid(reference["victoria"].as_str().unwrap()).unwrap();
                for _ in 0..3 {
                    let slot = Slot { kind: Kind::Chess, id, base_price: 0.0, frozen: false, sold: true };
                    g.dispatch(Hook::Buy, &mut Ev { kind: Some("chess"), slot: Some(slot), ..Default::default() });
                }
                json!(g.item_cards().iter().map(|p| &d.it(p.id).id).collect::<Vec<_>>())
            } else if case["op"] == "prep" {
                g.begin_command_prep();
                if band == "band_random" {
                    let smith = &d.rec("bands", "band_smith").unwrap()["skills"][0]["effectId"];
                    g.command_drafts.push(json!({"id":"fixed","cards":[smith]}));
                    assert!(!g.pick_command_draft(1));
                    assert_eq!(g.command_drafts.len(), 1);
                    assert!(g.pick_command_draft(0));
                }
                g.dispatch(Hook::PrepStart, &mut ev);
                json!({"items":g.item_cards().iter().map(|p| &d.it(p.id).id).collect::<Vec<_>>(),
                       "drafts":g.command_drafts.iter().map(|q| &q["cards"]).collect::<Vec<_>>()})
            } else {
                g.begin_command_prep();
                let mut target = CommandTarget::None;
                if case["op"] == "unit" {
                    let uid = g.acquire_chess(cid, "fixture", true, true).unwrap();
                    let piece = g.detach(g.find(uid).unwrap());
                    g.board.set((10,5), piece);
                    target = CommandTarget::Chess(uid);
                    if band == "band_upgrade" { assert!(g.promote(uid)); }
                    if band == "band_jenga" { g.bonds.fill(None); }
                    if band == "band_pudd" {
                        g.shop.slots.push(Some(Slot { kind: Kind::Item, id: iid, base_price: 0.0, frozen: false, sold: false }));
                        target = CommandTarget::Shop(0);
                    }
                } else if case["op"] == "frozen" {
                    g.shop.layout = Some((0, 1));
                    g.shop.slots.push(Some(Slot { kind: Kind::Item, id: iid, base_price: 0.0, frozen: true, sold: false }));
                } else if band == "band_closeout" && case["op"] != "empty" {
                    g.shop.slots.push(Some(Slot { kind: Kind::Chess, id: cid, base_price: 0.0, frozen: false, sold: false }));
                }
                let ok = g.use_command(target);
                let skill = g.command_skill().unwrap();
                let cmd = g.command.as_ref().unwrap();
                let st = cmd.records.iter().find(|r| Some(&r.effect_id) == cmd.current_effect_id.as_ref()).unwrap();
                let limit = skill["availCount"].as_i64().unwrap_or(0);
                let left = match skill["availType"].as_str() {
                    Some("ALL_LIMIT") => Some(limit - st.total_used),
                    Some("ROUND_RESET") => Some(limit - st.used),
                    _ => None,
                };
                let mut state = json!({"ok":ok, "funds":jn(g.funds), "cost":jn(st.current_cost),
                    "left":left, "cooldown":(st.ready_round-round).max(0), "owned":g.all_chess().len()});
                if case["op"] == "frozen" {
                    state["kept"] = json!(g.shop.slots.iter().flatten().any(|s| s.kind == Kind::Item && s.id == iid));
                }
                if case["op"] == "unit" {
                    let mut preview = g.board.clone();
                    if band == "band_breakaway" {
                        g.acquire_chess(cid, "fixture", true, true).unwrap();
                        g.stage_id = result["preview"]["stage"].as_str().map(str::to_owned);
                        let tile = &result["preview"]["tile"];
                        let mut p = preview.delete((10,5)).unwrap();
                        p.dir = Some(Dir::Left);
                        preview.set((tile[0].as_i64().unwrap() as i32, tile[1].as_i64().unwrap() as i32), p);
                    }
                    let input = battle_input(&g, &seat, &preview, &g.bonds);
                    if band == "band_breakaway" {
                        let r = &input["commandReserves"][0];
                        state["reserve"] = json!([r["chessId"],r["row"],r["col"],r["dir"],
                            r["commandReserveFor"] == input["units"][0]["uid"]]);
                    }
                    let u = &input["units"][0];
                    state["base"] = json!(d.ch(g.board.get((10,5)).unwrap().id).id);
                    state["fight"] = u["chessId"].clone();
                    state["cap"] = json!(u["commandLayerCapBonus"].as_i64().unwrap_or(0));
                    state["items"] = u["items"].clone();
                }
                state
            };
            if got != result["result"] {
                diffs.push(format!("{band} R{round} {} seed={seed}\n  JS   {}\n  Rust {got}", case["op"], result["result"]));
            }
        }
        assert!(diffs.is_empty(), "{} / {} mismatches:\n{}", diffs.len(), cases.len(), diffs.join("\n"));
        eprintln!("{} commander cases matched JS", cases.len());
    }

    fn data() -> Option<&'static Data> {
        if std::env::var("ECON_VERSION").is_err() { std::env::set_var("ECON_VERSION", "act3autochess@V3_1_1"); }
        let dir = crate::data::version_dir();
        if !std::path::Path::new(&dir).exists() { eprintln!("skip: no data at {}", dir); return None; }
        Some(Box::leak(Box::new(Data::load(&dir, "mode_single_20"))))
    }
    fn prep(d: &'static Data, band: &str, seed: u32) -> Game<'static> {
        let mut g = Game::new(d, seed);
        g.round = 3; g.phase = Phase::Prep; g.ready = false; g.alive = true; g.bond_choice = None;
        g.band_id = Some(band.to_string());
        g.sync_command();
        g
    }

    #[test]
    fn fund_command_gives_1_to_6_and_cools_down() {
        let Some(d) = data() else { return };
        let mut seen = [false; 7];
        for seed in 1..60u32 {
            let mut g = prep(d, "band_fund", seed);
            let eff = g.command_usable_no_target().expect("小贾斯汀's command is usable at the start").to_string();
            assert_eq!(eff, "aceffect_band_80");
            let f0 = g.funds;
            let mut rm = g.rng_meta.clone();
            g.use_command_effect(&eff).expect("use");
            let gain = g.funds - f0;
            // the remake's draw: mingold + rngMeta.int(maxgold − mingold + 1)
            assert_eq!(gain, 1.0 + rm.int(6.0));
            assert!((1.0..=6.0).contains(&gain), "gain {}", gain);
            seen[gain as usize] = true;
            let rec = g.command.as_ref().unwrap().records[0].clone();
            assert_eq!(rec.ready_round, 3 + gain as i64);
            assert_eq!((rec.used, rec.total_used), (1, 1));
            // cooling down: no second use, this round or before the ready round
            assert!(g.command_usable_no_target().is_none());
            assert!(g.use_command_effect(&eff).is_err());
            for r in 4..3 + gain as i64 {
                g.round = r; g.begin_command_prep();
                assert!(g.command_usable_no_target().is_none(), "round {} (ready {})", r, rec.ready_round);
            }
            g.round = 3 + gain as i64; g.begin_command_prep();
            assert_eq!(g.command_usable_no_target(), Some("aceffect_band_80"));
            // not in another phase
            g.phase = Phase::Combat;
            assert!(g.command_usable_no_target().is_none());
        }
        assert!(seen[1..].iter().all(|&x| x), "every amount 1–6 drawn: {:?}", seen);
    }

    #[test]
    fn passive_bands_have_no_usable_command() {
        let Some(d) = data() else { return };
        for band in ["band_bonus", "band_amiya", "band_takecare"] {
            let mut g = prep(d, band, 7);
            assert!(g.command.is_some(), "{}", band);
            assert!(g.command_usable_no_target().is_none(), "{}", band);
            let eff = g.command.as_ref().unwrap().current_effect_id.clone().unwrap();
            assert!(g.use_command_effect(&eff).is_err(), "{}", band);
            assert!(!g.keeps_funds());
        }
    }

    #[test]
    fn takecare_upgrades_at_shop_level_3_and_5() {
        let Some(d) = data() else { return };
        let mut g = prep(d, "band_takecare", 11);
        let cur = |g: &Game| g.command.as_ref().unwrap().current_effect_id.clone().unwrap();
        let layer = |g: &Game| g.band_meta_params("prep_finish_char_bond_add_layer")[0].get("layer").and_then(|x| x.as_f64()).unwrap();
        assert_eq!((cur(&g).as_str(), layer(&g)), ("aceffect_band_31", 1.0));
        g.shop.level = 2; g.recompute();
        assert_eq!(cur(&g), "aceffect_band_31");
        g.shop.level = 3; g.recompute();
        assert_eq!((cur(&g).as_str(), layer(&g)), ("aceffect_band_32", 2.0));
        g.shop.level = 4; g.recompute();
        assert_eq!(cur(&g), "aceffect_band_32");
        g.shop.level = 5; g.recompute();
        assert_eq!((cur(&g).as_str(), layer(&g)), ("aceffect_band_33", 3.0));
        // monotonic, and a jump 1 → 6 walks the whole chain at once
        let mut h = prep(d, "band_takecare", 12);
        h.shop.level = 6; h.recompute();
        assert_eq!(cur(&h), "aceffect_band_33");
        assert_eq!(h.command.as_ref().unwrap().records.len(), 3);
    }

    /// 华法琳 onPrepEnd: per distinct board tier (ascending), one rngMeta.pick of that tier's board operators (board order);
    /// each of its bonds +layer (requireActive under 规程, the family of this data)
    #[test]
    fn takecare_prep_end_layers() {
        let Some(d) = data() else { return };
        let skip_bond = |bb: BId| matches!(d.bond(bb).id.as_str(), "victoriaShip" | "kjeragShip" | "visiShip" | "miraShip");
        let mut checked = 0;
        for (lvl, n) in [(1i64, 1.0f64), (3, 2.0), (5, 3.0)] {
            // a bond X with two tier-1 and one tier-2 normal operators of the pool: all three fielded, X active
            let mut done = false;
            for x in 0..d.bonds.len() as BId {
                if skip_bond(x) { continue; }
                let mut g = prep(d, "band_takecare", 21 + lvl as u32);
                let ok = |c: CId, t: i64| { let r = d.ch(c); !r.is_golden && r.tier == Some(t) && r.bonds.contains(&x) && !r.bonds.iter().any(|&bb| skip_bond(bb)) && g.pool.has(d.base_chess(c)) && g.pool.left(d.base_chess(c)) > 0 };
                let t1: Vec<CId> = (0..d.chess.len() as CId).filter(|&c| ok(c, 1)).take(2).collect();
                let t2: Vec<CId> = (0..d.chess.len() as CId).filter(|&c| ok(c, 2)).take(1).collect();
                if t1.len() < 2 || t2.is_empty() { continue; }
                g.shop.level = lvl;
                let mut uids = vec![];
                for id in [t1[0], t1[1], t2[0]] {
                    let u = g.acquire_chess(id, "test", true, false).expect("chess");
                    assert!(g.apply_cand(&crate::econ::cands::Act::Field(u)), "field");
                    uids.push(u);
                }
                g.recompute();
                if !g.bond_active(x) { continue; }
                let layers0: Vec<f64> = (0..d.bonds.len() as BId).map(|b| g.layers_of(b)).collect();
                // the expected draws on a copy of the meta stream: tier 1 (board order), then tier 2 (one operator)
                let mut rm = g.rng_meta.clone();
                let order: Vec<u32> = g.board_views().iter().filter(|v| v.kind == Kind::Chess).map(|v| v.uid).collect();
                let tier1: Vec<u32> = order.iter().copied().filter(|u| uids[..2].contains(u)).collect();
                let p1 = tier1[rm.pick_idx(tier1.len()).unwrap()];
                let _ = rm.pick_idx(1);
                let ra = d.regulation_layers();
                let mut want = layers0.clone();
                for p in [p1, uids[2]] { for bb in crate::bonds::piece_bonds(d, g.piece(p).unwrap()) { if !d.no_layers(bb) && (!ra || g.bond_active(bb)) { want[bb as usize] += n; } } }
                assert!(want[x as usize] == layers0[x as usize] + 2.0 * n, "both picks carry the active bond");
                let mut ev = crate::ev::Ev { round: Some(g.round), ..Default::default() };
                g.dispatch(crate::ev::Hook::PrepEnd, &mut ev);
                let got: Vec<f64> = (0..d.bonds.len() as BId).map(|b| g.layers_of(b)).collect();
                assert_eq!(got, want, "shop level {} bond {}", lvl, d.bond(x).id);
                assert_eq!(g.rng_meta.state(), rm.state(), "two meta draws");
                done = true; checked += 1;
                break;
            }
            assert!(done, "no bond with two tier-1 and one tier-2 operators that activates");
        }
        assert_eq!(checked, 3);
    }

    /// 阿米娅 众志合一 (sim/content/misc.rs bands_install, act1autochess_band2_buff of the live command's effect record
    /// aceffect_band_22 in the sim data): with 3 / 4 / ≥ 5 active bonds in the battle input, every operator of the player
    /// gets the band buff ATK / max HP +20 / 30 / 40 % (directMods); fewer: none. The battle is the real normal field of the
    /// prep (teach::normal_opts), its `bonds` replaced by n active ones.
    #[test]
    fn amiya_battle_bonus_by_active_bonds() {
        let Some(d) = data() else { return };
        let path = std::env::var("SH_SIMDATA").unwrap_or_else(|_| "../data/simdata_v3_1_1_diy_p1.json".into());
        if !std::path::Path::new(&path).exists() { eprintln!("skip: no sim data at {}", path); return; }
        // the bundled sim data (data/simdata_v3_1_1_diy_p1.json) is exported at 潜能 1 (SimCtx::load checks ECON_POTENTIAL)
        if std::env::var("ECON_POTENTIAL").is_err() && path.contains("_p1") { std::env::set_var("ECON_POTENTIAL", "1"); }
        let sim = crate::teach::SimCtx::load(&path);
        let mut g = prep(d, "band_amiya", 31);
        assert_eq!(g.command.as_ref().unwrap().current_effect_id.as_deref(), Some("aceffect_band_22"));
        let ops: Vec<CId> = (0..d.chess.len() as CId).filter(|&c| { let r = d.ch(c); !r.is_golden && r.tier == Some(1) && g.pool.has(d.base_chess(c)) && g.pool.left(d.base_chess(c)) > 0 }).take(3).collect();
        for id in ops { let u = g.acquire_chess(id, "test", true, false).expect("chess"); assert!(g.apply_cand(&crate::econ::cands::Act::Field(u)), "field"); }
        let plan: crate::teach::Plan = g.board.v.iter().filter(|x| x.1.kind == Kind::Chess).map(|x| (x.1.uid, x.0, x.1.dir.unwrap_or(Dir::Right))).collect();
        assert_eq!(plan.len(), 3);
        let wave = crate::teach::normal_wave(d, &g.setup, g.round);
        let spec = crate::teach::normal_opts(&mut g, &sim.seat, &wave, &plan, 1);
        assert_eq!(spec["players"][0]["commandEffectId"], "aceffect_band_22");
        for (n, want) in [(0usize, 0.0f64), (2, 0.0), (3, 0.2), (4, 0.3), (5, 0.4), (7, 0.4)] {
            let mut s = spec.clone();
            let mut bonds = serde_json::Map::new();
            for (i, &b) in d.bond_ids.iter().enumerate() {
                bonds.insert(d.bond(b).id.clone(), serde_json::json!({ "count": 2, "active": i < n, "tier": if i < n { 1 } else { 0 }, "layers": 0 }));
            }
            s["players"][0]["bonds"] = serde_json::Value::Object(bonds);
            let b = crate::sim::Battle::new(sim.data.clone(), &s, 1, "r:ai_0");
            let units: Vec<usize> = b.ally_units.iter().copied().filter(|&u| b.units[u].kind == crate::sim::unit::Kind::Op && b.units[u].owner_id.as_deref() == Some("ai_0")).collect();
            assert_eq!(units.len(), 3, "the three operators");
            for u in units {
                let buf = b.units[u].find_buff("band:band_amiya");
                if want == 0.0 { assert!(buf.is_none(), "{} active bonds: no bonus", n); continue; }
                let mods = buf.expect("the band buff").borrow().mods.clone().unwrap();
                let get = |k: &str| mods.iter().find(|m| m.0 == k).map(|m| m.1).unwrap_or(0.0);
                assert_eq!((get("atkPct"), get("hpPct")), (want, want), "{} active bonds", n);
            }
        }
    }

    /// The upstream revision the engine is checked against: sganggs/Stronghold-Protocol, branch dev, 2026-12-13 — the
    /// one devfix.rs names, with the fixes the engine already carries (简易通讯机 296bcc21, 棘刺 811854b8, the most-bond
    /// pick f53a69e4). Moving it is a reviewed migration: change it here together with the data tree and
    /// tools/reference/act3autochess-v3_1_1.sha256, never by following dev.
    const REFERENCE_COMMIT: &str = "8772b8fc778f38d7cbeb5e588c0f8bd5d81d22d4";
    /// the git tree of data/versions/act3autochess-v3_1_1 at that revision (the files' SHA-256 are in tools/reference)
    const REFERENCE_DATA_TREE: &str = "8faabf915dc08c010610b516474398ce720fa7f0";
    const REFERENCE_DATA: &str = "data/versions/act3autochess-v3_1_1";

    /// The checkout the JS parity tests run in (SP_REPO, else a sibling of this repository), which must be the
    /// reference revision with its data unmodified. PARITY_ANY_REF=1 runs another one: its differences are then not
    /// the engine's to answer for.
    fn reference_root() -> std::path::PathBuf {
        let root = std::env::var_os("SP_REPO").map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../Stronghold-Protocol"));
        assert!(root.join(REFERENCE_DATA).is_dir(), "set SP_REPO to a Stronghold-Protocol checkout with V3_1_1");
        if std::env::var("PARITY_ANY_REF").is_ok_and(|v| v == "1") { return root; }
        let git = |args: &[&str]| std::process::Command::new("git").current_dir(&root).args(args).output().ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
        let head = git(&["rev-parse", "HEAD"]);
        assert_eq!(head, REFERENCE_COMMIT, "SP_REPO is not at the reference revision (PARITY_ANY_REF=1 to run anyway)");
        assert_eq!(git(&["rev-parse", &format!("HEAD:{REFERENCE_DATA}")]), REFERENCE_DATA_TREE, "the reference data tree");
        let dirty = git(&["status", "--porcelain", "--", REFERENCE_DATA, "server", "shared", "test/match"]);
        assert!(dirty.is_empty(), "the reference checkout has local changes:\n{dirty}");
        root
    }

    /// The JS half of `econ_walk_js_parity`: for every case it plays the upstream PlayerState through `rounds` prep
    /// phases, choosing `steps` actions per prep with its own generator (never the match's streams), and prints every
    /// action with the state after it.
    const WALK_JS: &str = r#"
import { execSync } from 'node:child_process';
import { makeMatch } from './test/match/harness.js';
import { loadData, setData } from './server/data.js';
import { setGameData } from './server/sim/content/support/index.js';
import { SharedPool } from './server/match/pool.js';
import { createRegistry } from './server/match/effectsMeta.js';
import { createRng, deriveSeed } from './server/sim/rng.js';
import { beginCommandPrep, commandView } from './server/match/bandCommands.js';

const cfg = JSON.parse(process.argv[1]);
const data = loadData('data/versions/act3autochess-v3_1_1', {log:{warn(){}}});
// createRegistry() keys the item handlers by the process's data: make that this version
setData(data);
setGameData(data);
let commit = null; try { commit = execSync('git rev-parse --short HEAD', {encoding:'utf8'}).trim(); } catch {}
const pieceS = (p) => (p ? [p.uid, p.kind, p.id, p.dir ?? null, (p.items || []).map((x) => [x.uid, x.id]), p.poolCopies ?? 0,
  p.boughtRound ?? null, p.count ?? null, p.ownerUid ?? null, p.meta || {}] : null);
// Bookkeeping the port keeps elsewhere, brought to its shape. A strategy's per-round counter is a field of the round
// record there: upstream keeps the round in `k:r` and the count in `k`, or `k:r` alone as a once-per-round flag (count
// 1). A spent command discount is dropped there instead of kept at remaining 0.
const roundS = (m, ps) => {
  const counters = { ...(ps.counters || {}) }, round = { ...(ps.round || {}) };
  for (const k of Object.keys(counters)) {
    if (!k.endsWith(':r') || !k.startsWith('band:')) continue;
    const base = k.slice(0, -2);
    if (counters[k] === m.round) round[base] = counters[base] ?? 1;
    delete counters[k]; delete counters[base];
  }
  return { counters, round };
};
const stateS = (m, ps) => ({
  ph: m.phase, f: ps.funds, pf: ps.pendingFunds, lp: ps.lp, cap: ps.deployCap, dc: ps.deployCount,
  shop: [ps.shop.level, ps.shop.upgradePrice, ps.shop.freeRefreshes, !!ps.shop.frozen,
    ps.shop.slots.map((s) => (s ? [s.kind, s.id, s.sold ? 1 : 0, ps.priceOf(s), s.basePrice ?? null, !!s.frozen] : null))],
  board: [...ps.board.entries()].map(([k, p]) => [k, ...pieceS(p)]),
  hand: ps.hand.map(pieceS), temp: ps.temp.map(pieceS),
  bonds: Object.entries(ps.bonds || {}).filter(([, v]) => v && (v.count || v.layers || v.active)).map(([b, v]) => [b, v.count, v.tier, v.layers || 0, !!v.active]),
  layers: Object.entries(ps.layers || {}).filter(([, v]) => v),
  offers: (ps.offers || []).map((o) => [o.tier ?? null, o.source ?? null, (o.slots || []).map((s) => [s.kind, s.id, s.sold ? 1 : 0])]),
  bounties: (ps.bounties || []).map((b) => [b.id, b.roundsLeft, b.card?.effectId ?? b.card?.id ?? null]),
  eff: (ps.effects || []).map((e) => [e.id, e.key, e.counter ?? null, e.data ?? null]),
  ...roundS(m, ps), stats: ps.stats || {},
  rng: [m.rngShop.state(), m.rngWaves.state(), m.rngDraft.state(), m.rngBots.state(), m.rngMeta.state()],
  uid: m.uidSeq,
  pool: [...m.pool.entries].filter(([, e]) => e.left !== e.cap).map(([id, e]) => [id, e.left]),
  ipool: [...(m.itemPool?.debt || [])],
  cmd: { c: ps.command ?? null, m: ps.commandMarks ?? [], d: ps.commandDrafts ?? [], x: (ps.commandDiscounts ?? []).filter((d) => d.remaining > 0) },
});
const out = [];
for (const c of cfg.cases) {
  const { band, seed } = c;
  const h = makeMatch({data, mode:'solo', modeId:'mode_single_20', fake:true, seed, registry:createRegistry()}).start();
  const m = h.m, ps = h.ps('p_0'), evs = [];
  // the walk's own generator
  let x = (Math.imul(seed, 2654435761) ^ 0x9e3779b9) >>> 0;
  const rnd = () => ((x = (Math.imul(x, 1664525) + 1013904223) >>> 0) / 4294967296);
  const int = (n) => Math.floor(rnd() * n);
  const errs = () => h.logs.error.length;
  let fail = null;
  const rec = (ev, more = {}) => { evs.push(JSON.stringify({ ev, r: m.round, ...more, st: stateS(m, ps) })); };
  try {
    m.bondChoice = null; m.disabledBonds = []; m.bannedChess = []; m.pool = new SharedPool(m.gd);
    for (const k of ['Shop', 'Waves', 'Draft', 'Bots', 'Meta']) m['rng' + k] = createRng(deriveSeed(seed, k.toLowerCase()));
    ps.bandId = band;
    for (let r = 1; r <= cfg.rounds && !fail; r++) {
      // phases.js _startRoundAfterOffers (no wave), then prep.js enterPrep
      m.phase = 'ROUND_START'; m.round = r;
      ps.startRound(r);
      m.dispatch(ps, 'onRoundStart', { round: r });
      ps.recompute();
      m.phase = 'PREP'; ps.ready = false;
      beginCommandPrep(ps);
      ps.checkItemMerges({ releaseDeferred: true });
      ps.recompute();
      try { m.dispatch(ps, 'onPrepStart', { round: r }); } finally { delete ps.tempLayers; }
      ps.recompute();
      ps.funds += cfg.grant;
      rec('prep');
      for (let i = 0; i < cfg.steps; i++) {
        const chess = (a) => a.filter((p) => p && p.kind === 'chess');
        const onBoard = chess([...ps.board.values()]), inHand = chess(ps.hand);
        const items = [...ps.hand, ...ps.temp].filter((p) => p && p.kind === 'item');
        const menu = [];
        const add = (w, a) => menu.push([w, a]);
        if (ps.commandDrafts?.length) add(12, () => ({ t: 'draft', id: ps.commandDrafts[0].id, idx: int((ps.commandDrafts[0].cards || []).length + 1) }));
        if (ps.offers.length) add(10, () => ({ t: 'reward', idx: int(ps.offers[0].slots.length) }));
        const v = commandView(ps);
        if (v && v.type === 'ACTIVE') {
          if (v.usable && v.targets.length) add(10, () => ({ t: 'cmd', effect: v.effectId, target: v.targets[int(v.targets.length)] }));
          else add(0.5, () => ({ t: 'cmd', effect: v.effectId, target: v.targets[0] ?? {} }));
        }
        const open = ps.shop.slots.map((s, k) => (s && !s.sold ? k : -1)).filter((k) => k >= 0);
        if (open.length) add(5, () => ({ t: 'buy', idx: open[int(open.length)] }));
        add(2, () => ({ t: 'refresh' }));
        add(0.3, () => ({ t: 'freeze' }));
        add(1, () => ({ t: 'level' }));
        if (inHand.length) add(5, () => {
          const p = inHand[int(inHand.length)];
          const tiles = [...ps.deployMap().keys()].map((k) => k.split(',').map(Number)).filter(([row, col]) => ps._legal(p, row, col));
          const [row, col] = tiles.length ? tiles[int(tiles.length)] : [10, 5];
          return { t: 'board', uid: p.uid, row, col, dir: ['LEFT', 'RIGHT', 'UP', 'DOWN'][int(4)] };
        });
        if (onBoard.length) add(0.7, () => ({ t: 'hand', uid: onBoard[int(onBoard.length)].uid, idx: Math.max(0, ps.hand.findIndex((q) => !q)) }));
        if (onBoard.length + inHand.length) add(1, () => { const a = [...onBoard, ...inHand]; return { t: 'sell', uid: a[int(a.length)].uid }; });
        if (items.length && onBoard.length + inHand.length) add(6, () => {
          const a = [...onBoard, ...inHand];
          return { t: 'equip', item: items[int(items.length)].uid, target: a[int(a.length)].uid };
        });
        let pick = rnd() * menu.reduce((s, e) => s + e[0], 0), a = null;
        for (const [w, f] of menu) { pick -= w; if (pick < 0) { a = f(); break; } }
        if (!a) a = menu[menu.length - 1][1]();
        // the ids behind the action's uids and slot, for the report only
        const idOf = (uid) => ps.find(uid)?.piece?.id;
        a.ids = [a.uid, a.item, a.target].filter((u) => u != null).map(idOf);
        if (a.t === 'buy') a.ids = [ps.shop.slots[a.idx]?.id];
        if (a.t === 'cmd' && a.target?.uid != null) a.ids = [idOf(a.target.uid)];
        const before = errs();
        let res;
        switch (a.t) {
          case 'draft': res = ps.pickCommand(a.id, a.idx); break;
          case 'reward': res = ps.pickReward(a.idx); break;
          case 'cmd': res = ps.useCommand(a.effect, a.target); break;
          case 'buy': res = ps.buy(a.idx); break;
          case 'refresh': res = ps.refresh(); break;
          case 'freeze': res = ps.freeze(); break;
          case 'level': res = ps.levelUp(); break;
          case 'board': res = ps.move(a.uid, { area: 'board', row: a.row, col: a.col }, a.dir); break;
          case 'hand': res = ps.move(a.uid, { area: 'hand', idx: a.idx }); break;
          case 'sell': res = ps.sell(a.uid); break;
          case 'equip': res = ps.equip(a.item, a.target); break;
        }
        rec('act', { i, a, ok: !!res?.ok, err: res?.ok ? null : (res?.err ?? res?.code ?? null) });
        if (errs() > before) { fail = 'JS handler error: ' + h.logs.error.slice(before).join(' | '); break; }
      }
      if (fail) break;
      // prep.js endPrep, then an empty perfect battle (combat.js _normalOpts, settle.js)
      const before = errs();
      ps.resolveTemp();
      m.dispatch(ps, 'onPrepEnd', { round: r });
      ps.endPrep();
      rec('end');
      m.phase = 'COMBAT';
      m.dispatch(ps, 'onBattleStart', { input: ps.battleInput({ side: 'L', colOffset: 0 }), kind: 'normal', round: r, spawns: [], waveSpawns: [], routes: undefined });
      m.phase = 'SETTLE';
      ps.pendingLayerGains = null;
      ps.stats.perfectRounds++; ps.stats.perfectStreak = (ps.stats.perfectStreak || 0) + 1;
      for (const b of ps.bounties) b.roundsLeft--;
      ps.bounties = ps.bounties.filter((b) => b.roundsLeft > 0);
      m.dispatch(ps, 'onBattleResult', { result: { leaked: [], perfect: true, coins: 0, layerGains: {}, killed: 0, damageDealt: 0 }, lpLoss: 0, perfect: true, unite: null });
      ps.recompute();
      rec('settle');
      if (errs() > before) fail = 'JS handler error: ' + h.logs.error.slice(before).join(' | ');
    }
  } catch (e) { fail = 'JS threw: ' + (e?.stack || e); }
  finally { try { m.dispose(); } catch {} }
  out.push({ band, seed, evs: evs.map((e) => JSON.parse(e)), fail });
}
console.log(JSON.stringify({ commit, cases: out }));
"#;

    /// Step-by-step economy parity with the upstream server (opt-in, as `commander_js_parity`): every strategy plays
    /// PARITY_ROUNDS (6) prep phases of PARITY_STEPS (12) random actions on PARITY_SEEDS (1) seeds from PARITY_SEED0
    /// (137); PARITY_BANDS (a comma list) narrows the strategies, PARITY_GRANT (12) is the extra gold per prep.
    /// The JS side picks the actions. Rust compares the whole state after each one, stopping on the first difference.
    /// By default a prep-end difference confined to bonds/layers gets a separate full replay with reference layer
    /// rules. PARITY_STRICT=1 disables that retry and fails on every difference in the original Rust trajectory.
    /// Rust shares the environment’s phase methods (round start, prep start, prep end, an
    /// empty perfect battle) on a match without bans whose streams were reseeded: the training policy, the 机变 draft and
    /// real battles are not under test.
    #[test]
    #[ignore = "requires SP_REPO and V3_1_1 tables/loadout"]
    fn econ_walk_js_parity() {
        use crate::band::CommandTarget;
        use serde_json::{json, Value};

        let env_n = |k: &str, d: u64| std::env::var(k).ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(d);
        let root = reference_root();
        let dir = root.join(REFERENCE_DATA);
        let d = Data::load(dir.to_str().unwrap(), "mode_single_20");
        let only: Option<Vec<String>> = std::env::var("PARITY_BANDS").ok().filter(|v| !v.is_empty()).map(|v| v.split(',').map(|s| s.trim().to_string()).collect());
        if !std::env::var("PARITY_ANY_REF").is_ok_and(|v| v == "1") {
            assert_eq!(d.playable_bands(), crate::env::PORTED_BANDS, "pinned roster changed");
        }
        let all: Vec<String> = d.file("bands").unwrap().as_object().unwrap().keys().cloned().collect();
        let (mut bands, mut skipped) = (vec![], vec![]);
        for b in all {
            if only.as_ref().is_some_and(|o| !o.contains(&b)) { continue; }
            if !d.band_allowed(&b) { skipped.push(b); continue; }
            d.validate_band(&b).unwrap_or_else(|why| panic!("unhandled reference commander: {why}"));
            bands.push(b);
        }
        let strict = std::env::var("PARITY_STRICT").is_ok_and(|v| v == "1");
        let live_rules: Vec<_> = [
            ("difflv", crate::livefix::DIFFLV),
            ("toplayer", crate::livefix::TOPLAYER),
        ].into_iter().filter_map(|(name, bit)| crate::livefix::on(bit).then_some(name)).collect();
        let (seeds, seed0) = (env_n("PARITY_SEEDS", 1), env_n("PARITY_SEED0", 137));
        let cases: Vec<Value> = bands.iter().flat_map(|b| (0..seeds).map(move |i| json!({"band": b, "seed": seed0 + i}))).collect();
        assert!(!cases.is_empty(), "no ported commander cases selected");
        let cfg = json!({"cases": cases, "rounds": env_n("PARITY_ROUNDS", 6), "steps": env_n("PARITY_STEPS", 12), "grant": env_n("PARITY_GRANT", 12)});
        let out = std::process::Command::new("node").current_dir(&root)
            .args(["--input-type=module", "-e", WALK_JS]).arg(cfg.to_string())
            .output().expect("cannot start Node for the economy walk");
        assert!(out.status.success(), "JS reference failed: {}", String::from_utf8_lossy(&out.stderr));
        let reference: Value = serde_json::from_slice(&out.stdout).expect("invalid JS walk output");

        // null and a missing key are the same; numbers compare as f64
        fn diff(js: &Value, rs: &Value, path: &str, out: &mut Vec<String>) {
            if out.len() >= 4 { return; }
            match (js, rs) {
                (Value::Number(a), Value::Number(b)) => { if a.as_f64() != b.as_f64() { out.push(format!("{path}: JS {a} Rust {b}")); } }
                (Value::Object(a), Value::Object(b)) => {
                    let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
                    keys.sort(); keys.dedup();
                    for k in keys { diff(a.get(k).unwrap_or(&Value::Null), b.get(k).unwrap_or(&Value::Null), &format!("{path}.{k}"), out); }
                }
                (Value::Array(a), Value::Array(b)) => {
                    if a.len() != b.len() { out.push(format!("{path}: JS {} Rust {}", js, rs)); return; }
                    for (i, (x, y)) in a.iter().zip(b).enumerate() { diff(x, y, &format!("{path}[{i}]"), out); }
                }
                _ => if js != rs { out.push(format!("{path}: JS {js} Rust {rs}")); }
            }
        }
        // the Rust record in the JS walk's shape
        fn state(g: &mut Game) -> Value {
            let mut s = g.state_value();
            let o = s.as_object_mut().unwrap();
            o.remove("econ");
            if let Some(Value::Array(shop)) = o.get_mut("shop") {
                shop.remove(4);
                if let Some(Value::Array(slots)) = shop.get_mut(4) {
                    for slot in slots.iter_mut() { if let Value::Array(a) = slot {
                        let extra = a.pop().unwrap();
                        a.push(extra["basePrice"].clone()); a.push(extra["frozen"].clone());
                    } }
                }
            }
            if let Some(Value::Array(rng)) = o.get_mut("rng") { rng.pop(); rng.remove(0); }
            if let Some(Value::Array(b)) = o.get_mut("bounties") { for x in b.iter_mut() { if let Value::Array(a) = x { a.truncate(3); } } }
            let disc = o.get_mut("counters").and_then(|c| c.as_object_mut()).and_then(|c| c.remove("c1:command_discounts"));
            if let Some(x) = disc { o["cmd"]["x"] = x; }
            s
        }

        // The first four printed differences may all concern bonds even if a
        // later field diverged too. Check all other fields before allowing a retry.
        fn only_layer_fields(js: &Value, rs: &Value) -> bool {
            let (Some(a), Some(b)) = (js.as_object(), rs.as_object()) else { return false };
            let mut other = Vec::new();
            for key in a.keys().chain(b.keys().filter(|k| !a.contains_key(*k))) {
                if matches!(key.as_str(), "bonds" | "layers") { continue; }
                diff(&js[key], &rs[key], key, &mut other);
                if !other.is_empty() { return false; }
            }
            true
        }

        fn diagnostic(trail: &[String], what: &str) -> String {
            let n = trail.len();
            let tail = trail[n.saturating_sub(6)..].join(" ");
            format!("step {n}\n    {what}\n    last: {tail}")
        }

        let (mut diffs, mut js_fail) = (vec![], vec![]);
        let (mut matched, mut steps, mut replay_steps) = (0usize, 0usize, 0usize);
        let mut reference_only = Vec::new();
        let results = reference["cases"].as_array().expect("JS cases");
        assert_eq!(results.len(), cases.len());
        for (case, requested) in results.iter().zip(&cases) {
            assert_eq!(case["band"], requested["band"]);
            assert_eq!(case["seed"], requested["seed"]);
            let band = case["band"].as_str().unwrap();
            let seed = case["seed"].as_u64().unwrap() as u32;
            if let Some(f) = case["fail"].as_str() {
                js_fail.push(format!("{band} seed={seed}: {}", f.lines().next().unwrap_or("")));
                continue; // A truncated JS trajectory cannot establish parity.
            }
            let evs = case["evs"].as_array().unwrap();
            assert!(!evs.is_empty(), "{band} seed={seed}: no events, JS error {}", case["fail"]);
            let replay = |trail: &mut Vec<String>, steps: &mut usize, allow_retry: bool| -> Option<(String, bool)> {
                let mut g = Game::new(&d, seed);
                g.bond_choice = None;
                g.disabled_bonds.clear();
                g.banned_chess.clear();
                g.pool = crate::pool::SharedPool::new(&d, &[]);
                crate::seat::reseed(&mut g, seed);
                g.band_id = Some(band.into());
                for e in evs {
                    let r = e["r"].as_i64().unwrap();
                    let mut ok = None;
                    match e["ev"].as_str().unwrap() {
                        "prep" => {
                            g.phase = Phase::RoundStart; g.round = r; g.wave = None; g.boss_wave = None;
                            g.ps_start_round(r);
                            g.finish_round_start();
                            g.enter_prep();
                            g.funds += cfg["grant"].as_f64().unwrap();
                            trail.push(format!("R{r}"));
                        }
                        "act" => {
                            let a = &e["a"];
                            let n = |k: &str| a[k].as_i64().unwrap_or(-1);
                            let u = |k: &str| a[k].as_u64().unwrap_or(0) as u32;
                            trail.push(a.to_string());
                            ok = Some(match a["t"].as_str().unwrap() {
                                "draft" => g.pick_command_draft(n("idx") as usize),
                                "reward" => g.pick_reward(n("idx") as usize).is_ok(),
                                "cmd" => {
                                    let t = &a["target"];
                                    let target = if let Some(uid) = t["uid"].as_u64() { CommandTarget::Chess(uid as u32) }
                                        else if let Some(slot) = t["slot"].as_u64() { CommandTarget::Shop(slot as usize) }
                                        else if let Some(row) = t["row"].as_i64() { CommandTarget::Tile(row, t["col"].as_i64().unwrap()) }
                                        else { CommandTarget::None };
                                    g.use_command(target)
                                }
                                "buy" => g.buy(n("idx") as usize).is_ok(),
                                "refresh" => g.refresh().is_ok(),
                                "freeze" => g.freeze().is_ok(),
                                "level" => g.level_up().is_ok(),
                                "board" => g.move_to_board(u("uid"), n("row") as i32, n("col") as i32, Dir::parse(a["dir"].as_str().unwrap()).unwrap()).is_ok(),
                                "hand" => g.move_to_hand(u("uid"), n("idx") as usize).is_ok(),
                                "sell" => g.sell(u("uid")).is_ok(),
                                "equip" => g.equip(u("item"), u("target")).is_ok(),
                                t => panic!("unknown action {t}"),
                            });
                        }
                        "end" => {
                            g.resolve_stash();
                            g.finish_prep(false);
                            trail.push("end".into());
                        }
                        "settle" => {
                            g.start_empty_battle();
                            g.settle_empty_battle();
                            trail.push("settle".into());
                        }
                        ev => panic!("unknown event {ev}"),
                    }
                    *steps += 1;
                    let mut out = vec![];
                    if let Some(ok) = ok { if e["ok"] != json!(ok) { out.push(format!("ok: JS {} ({}) Rust {ok}", e["ok"], e["err"])); } }
                    let rs = state(&mut g);
                    diff(&e["st"], &rs, "", &mut out);
                    if !out.is_empty() {
                        let retry = allow_retry && e["ev"] == "end" && only_layer_fields(&e["st"], &rs);
                        return Some((out.join("\n    "), retry));
                    }
                }
                None
            };
            let run = |trail: &mut Vec<String>, count: &mut usize, allow_retry| {
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| replay(trail, count, allow_retry))) {
                    Ok(x) => x,
                    Err(p) => {
                        let msg = p.downcast_ref::<String>().cloned()
                            .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
                        Some((format!("Rust panicked: {msg}"), false))
                    }
                }
            };

            let mut trail = Vec::new();
            let Some((first, retry)) = run(&mut trail, &mut steps, !strict && !live_rules.is_empty()) else {
                matched += 1;
                continue;
            };
            let mut failure = format!("{band} seed={seed} {}", diagnostic(&trail, &first));
            if retry {
                // Start from the seed. Every state, including the triggering
                // prep end and all subsequent rounds, must now match JS.
                let step = trail.len();
                trail.clear();
                let second = crate::livefix::with_reference_layers(|| run(&mut trail, &mut replay_steps, false));
                if let Some((msg, _)) = second {
                    failure.push_str(&format!("\n  reference layers: {}", diagnostic(&trail, &msg)));
                } else {
                    let round = &evs[step - 1]["r"];
                    let field: String = first.lines().next().unwrap_or_default().chars().take(100).collect();
                    reference_only.push(format!("{band} seed={seed} R{round} step {step} {field}"));
                    continue;
                }
            }
            diffs.push(failure);
        }
        eprintln!(
            "upstream {}: {} cases, {matched} original matches, {} reference-only matches, {} diverged, {} JS errors; mode disabled: {:?}",
            reference["commit"], cases.len(), reference_only.len(), diffs.len(), js_fail.len(), skipped
        );
        eprintln!(
            "compared states: {steps} original, {replay_steps} reference replay; live layer rules: {live_rules:?}; PARITY_STRICT={}",
            u8::from(strict)
        );
        for case in reference_only.iter().take(12) {
            eprintln!("  reference-only: {case}");
        }
        if reference_only.len() > 12 {
            eprintln!("  ... {} more (PARITY_STRICT=1 reports all original differences)", reference_only.len() - 12);
        }
        assert!(js_fail.is_empty() && diffs.is_empty(),
            "{} JS errors, {} divergent cases:\n{}", js_fail.len(), diffs.len(),
            js_fail.iter().chain(&diffs).cloned().collect::<Vec<_>>().join("\n"));
    }
}
