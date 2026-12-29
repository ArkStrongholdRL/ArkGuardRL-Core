//! Single20 formation policy. All proposals are functions of the preparation snapshot.
//! Training uses these same legal assignments and features in the offline battle pool.
use super::*;
use serde::Deserialize;

mod context;
mod egir;
mod features;
mod graph;
mod joint;
mod options;
mod policy;
mod schedule;

#[derive(Deserialize, Clone)]
struct UnitInfo {
    role: usize,
    block: f32,
    dps: f32,
    hp: f32,
    heal: bool,
    immune: bool,
    phys: bool,
    prep: f32,
    copy: usize,
    grant: Vec<(usize, Vec<String>, f32)>,
    growth: Vec<(usize, Vec<String>, f32, f32)>,
    aura: bool,
    crowd: bool,
}

#[derive(Deserialize)]
pub(super) struct Model {
    details: Option<schedule::Details>,
    traits: HashMap<String, UnitInfo>,
    areas: HashMap<String, [f32; 4]>,
    threat: HashMap<String, [f32; 7]>,
    priors: HashMap<String, [Vec<(usize, u8)>; 2]>,
    policy: Option<policy::Policy>,
    templates: Option<context::Library>,
}

#[inline]
fn flag(b: bool) -> f32 {
    if b {
        1.
    } else {
        0.
    }
}

type Cells = u128;
// On the solo field combat rows 0..=7 correspond to prep rows 7..=14.
// Include cells beyond the deploy map: a giant can be hit there as well.
#[inline]
fn cell(r: i32, c: i32) -> Cells {
    if (7..=14).contains(&r) && (0..16).contains(&c) {
        1 << ((r - 7) * 16 + c)
    } else {
        0
    }
}
fn bit(t: i32) -> Cells {
    cell(t / NC, t % NC)
}
fn size(x: Cells) -> f32 {
    x.count_ones() as f32
}
fn offset(t: i32, d: usize, sign: i32) -> Cells {
    cell(t / NC + DVEC[d].0 * sign, t % NC + DVEC[d].1 * sign)
}
fn around(t: i32) -> Cells {
    O8.iter()
        .fold(0, |m, (dr, dc)| m | cell(t / NC + dr, t % NC + dc))
}

#[derive(Default)]
struct Lane {
    packs: Vec<schedule::Pack>,
    count: f32,
    pressure: f32,
    path: Vec<Cells>,
    mask: Cells,
}
#[derive(Default)]
struct Wave {
    arrivals: Option<Vec<schedule::Arrival>>,
    ground: Cells,
    air: Cells,
    red: Cells,
    blue: Cells,
    body: Cells,
    near: Cells,
    lanes: Vec<Lane>,
    flying: Vec<Lane>,
    scheduled: bool,
    enemy: [f32; 7],
    count: f32,
    shell: bool,
    leader: bool,
    phase: usize,
}

fn segment(a: (i32, i32), b: (i32, i32), shift: i32) -> Cells {
    let n = (a.0 - b.0).abs().max((a.1 - b.1).abs()).max(1);
    (0..=n).fold(0, |m, i| {
        m | cell(
            a.0 + ((b.0 - a.0) as f32 * i as f32 / n as f32).round() as i32 + shift,
            a.1 + ((b.1 - a.1) as f32 * i as f32 / n as f32).round() as i32,
        )
    })
}

impl Wave {
    fn new(model: &Model, g: &GenRs, s: &Value) -> Option<Wave> {
        let stage = s["stage"].as_str()?;
        let mut w = Wave {
            leader: s["boss"] == true,
            ..Default::default()
        };
        let shift = if w.leader {
            -crate::sim::BOSS_ROW_OFFSET
        } else {
            0
        };
        let mut seen = HashSet::new();
        for route in s["wave"]["routes"].as_array()? {
            if !route["s"].is_array() || !route["e"].is_array() {
                continue;
            }
            let rc =
                |a: &Value| Some((a[0].as_f64()?.round() as i32, a[1].as_f64()?.round() as i32));
            let a = rc(&route["s"])?;
            let b = rc(&route["e"])?;
            if w.leader && a == b {
                if let Some([dy, dx, h, width]) = s["bossId"]
                    .as_str()
                    .and_then(|id| model.areas.get(id))
                    .copied()
                {
                    for r in 7..=14 {
                        for c in 0..16 {
                            if ((r - a.0 - shift) as f32 - dy).abs() < (h + 1.) * 0.5
                                && ((c - a.1) as f32 - dx).abs() < (width + 1.) * 0.5
                            {
                                w.body |= cell(r, c);
                            }
                        }
                    }
                }
                continue;
            }
            if route["m"] == "FLY" {
                let mut cur = a;
                for point in route["c"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(rc)
                    .chain(std::iter::once(b))
                {
                    w.air |= segment(cur, point, shift);
                    cur = point;
                }
                continue;
            }
            if !seen.insert((a, b)) {
                continue;
            }
            let path: Vec<_> = g
                .tab
                .route_tiles(stage, route)
                .ok()?
                .iter()
                .map(|(r, c)| cell(r + shift, *c))
                .filter(|&m| m != 0)
                .collect();
            if path.is_empty() {
                continue;
            }
            let mask = path.iter().fold(0, |m, x| m | x);
            w.red |= path.iter().take(4).fold(0, |m, x| m | x);
            w.blue |= path.iter().rev().take(4).fold(0, |m, x| m | x);
            w.ground |= mask;
            w.lanes.push(Lane {
                path,
                mask,
                ..Default::default()
            });
        }
        if model.details.as_ref().is_some_and(|d| d.arrivals) {
            w.arrivals = Some(Vec::new());
        }
        if model.details.is_some() {
            let _ = w.schedule(model, g, s, shift);
        }
        for (k, amount) in s["wave"]["enemies"].as_object()? {
            let n = amount.as_f64()? as f32;
            w.count += n;
            if let Some(attr) = model.threat.get(k) {
                for (v, x) in w.enemy.iter_mut().zip(attr) {
                    *v += x * n;
                }
            }
            w.shell |= k.starts_with("enemy_1112_emppnt");
        }
        for v in &mut w.enemy {
            *v /= w.count.max(1.);
        }
        for t in 0..G as i32 {
            if (bit(t) & w.ground) != 0 {
                w.near |= around(t);
            }
        }
        w.phase = if w.leader {
            if w.body != 0 {
                3
            } else {
                4
            }
        } else {
            match s["round"].as_i64()? {
                1..=4 => 0,
                5..=8 => 1,
                _ => 2,
            }
        };
        Some(w)
    }
}

#[derive(Clone, Copy, Default)]
struct Edge {
    legal: bool,
    tile: Cells,
    front: Cells,
    back: Cells,
    near: Cells,
    hit: Cells,
    skill: Cells,
    high: bool,
    lane: f32,
    red: f32,
    blue: f32,
    air: f32,
    giant: f32,
    ground: f32,
    human: f32,
    rule: f32,
    safe: f32,
    progress: f32,
}

struct Unit {
    egir: bool,
    base_atk: f32,
    base_block: f32,
    info: UnitInfo,
    loadout: schedule::Loadout,
    row: usize,
    sid: usize,
    tier: f32,
    elite: f32,
    items: f32,
    melee: bool,
    fly: bool,
    power: f32,
    active: f32,
    grants: [f32; 3],
    grow: [f32; 6],
    cap: [f32; 6],
    holder: u8,
    pinned: bool,
    edges: Vec<Edge>,
}

struct Field<'a> {
    egir_tier: f32,
    egir_layers: f32,
    context: Option<context::Context<'a>>,
    wave: Wave,
    units: Vec<Unit>,
    detailed: bool,
    tiles: &'a [i32],
    links: Vec<f32>,
    base: Vec<usize>,
    fixed: Cells,
    stage: usize,
    boss_id: usize,
    round: i64,
    lp: f32,
    layers: f32,
}

fn num(v: &Value) -> f32 {
    v.as_f64().unwrap_or_default() as f32
}

impl Model {
    fn field<'a>(
        &'a self,
        g: &'a GenRs,
        s: &'a Value,
        f: &'a Feats,
        plan: &[Value],
    ) -> Option<Field<'a>> {
        let wave = Wave::new(self, g, s)?;
        let stage = s["stage"].as_str()?;
        if !s["side"].is_null() || f.tiles.len() > 64 {
            return None;
        }
        let active = |name: &str| num(&s["bonds"][name][1]) > 0.;
        let mut units = vec![];
        let mut base = vec![];
        let mut fixed = 0;
        let mut owners = HashSet::new();
        for r in plan {
            if !f
                .fsl
                .iter()
                .any(|&slot| f.kind[slot] == K_FIELD && r[0] == f.pieces[slot]["uid"])
            {
                fixed |= bit(tile_index(r[1].as_str()?)?);
                if let Some(sm) = s["summons"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|v| v["uid"] == r[0])
                {
                    owners.insert(sm["own"].as_u64()?);
                }
            }
        }
        let nt = f.tiles.len();
        for (i, &slot) in f.fsl.iter().enumerate() {
            if f.kind[slot] != K_FIELD {
                continue;
            }
            let p = &f.pieces[slot];
            let row = plan.iter().position(|r| r[0] == p["uid"])?;
            let dest = tile_index(plan[row][1].as_str()?)?;
            let z = f.tiles.iter().position(|&t| t == dest)? * 4 + di(plan[row][2].as_str()?)?;
            base.push(z);
            let id = p["id"].as_str()?;
            let mut info = self.traits.get(id)?.clone();
            let rec = g.tab.chess.get(id)?;
            let sid = f.sid[slot];
            let priors = self.priors.get(&format!("{stage}/{}/{sid}", wave.phase));
            let mut probs = [[0f32; 216]; 2];
            if let Some(priors) = priors {
                for (table, counts) in probs.iter_mut().zip(priors) {
                    for &(j, v) in counts {
                        *table.get_mut(j)? = v as f32 / 255.;
                    }
                }
            }
            let pinned = f.pinned[i] || owners.contains(&p["uid"].as_u64()?);
            let active_count = if let Some(arr) = p["rec"]["bonds"].as_array() {
                arr.iter()
                    .filter(|b| b.as_str().is_some_and(active))
                    .count()
            } else {
                rec.bonds.iter().filter(|b| active(b)).count()
            } as f32;
            let mut grants = [0.; 3];
            for (j, bonds, n) in &info.grant {
                grants[*j] += n * bonds.iter().filter(|b| active(b)).count() as f32;
            }
            let mut grow = [0.; 6];
            let mut cap = [0.; 6];
            for (j, bonds, n, c) in &info.growth {
                let mult = if bonds.first().is_some_and(|s| !s.is_empty()) {
                    bonds.iter().filter(|b| active(b)).count() as f32
                } else {
                    active_count.max(1.)
                };
                grow[*j] += n * mult;
                cap[*j] += c * mult;
            }
            let elite = num(&p["e"]);
            let tier = num(&p["t"]);
            let items = p["it"].as_array().map_or(0, Vec::len) as f32;
            let melee = p["rec"]["position"].as_str().or(rec.position.as_deref()) == Some("MELEE");
            let raid = p["rec"]["bonds"].as_array().map_or_else(
                || rec.bonds.iter().any(|b| b == "raidShip"),
                |a| a.iter().any(|b| b == "raidShip"),
            );
            let egir = active("egirShip") && p["rec"]["bonds"].as_array().map_or_else(
                || rec.bonds.iter().any(|b| b == "egirShip"),
                |a| a.iter().any(|b| b == "egirShip"),
            );
            let base_atk = if p["rec"]["stats"].is_object() {
                num(&p["rec"]["stats"]["atk"])
            } else {
                self.details.as_ref().map_or(0., |q| q.base_attack(id))
            };
            let base_block = info.block;
            let loadout = self
                .details
                .as_ref()
                .map(|q| q.loadout(id, p, s, melee, raid, &mut info))
                .unwrap_or_default();
            let power = if info.heal {
                0.
            } else {
                (0.4 + info.dps * 0.6) * (0.45 + tier * 0.15 + 0.35 * elite + items * 0.14)
            };
            let fly = p["rec"]["canHitFly"].as_bool().unwrap_or(rec.hitfly);
            let mut edges = Vec::with_capacity(nt * 4);
            for (j, &t) in f.tiles.iter().enumerate() {
                let (r, c) = (t / NC, t % NC);
                let tile = bit(t);
                let near = around(t);
                let compatible = matches!(
                    (f.pcls[slot], f.tcls[j]),
                    (C_ANY, 1 | 2) | (C_MELEE, 1) | (C_HIGH, 2)
                );
                let safe = !(stage.ends_with("_m06") && c == 7 && (10..=12).contains(&r)
                    || stage.ends_with("_m10") && (9..=10).contains(&r) && (5..=7).contains(&c));
                let progress = wave
                    .lanes
                    .iter()
                    .filter_map(|l| {
                        l.path
                            .iter()
                            .position(|&q| q == tile)
                            .map(|k| k as f32 / l.path.len() as f32)
                    })
                    .fold(0f32, f32::max);
                for (d, &dir) in DIRS.iter().enumerate() {
                    let k = j * 4 + d;
                    let legal = tile != 0
                        && compatible
                        && tile & fixed == 0
                        && (!pinned || z == k)
                        && !f.xm.as_ref().is_some_and(|mask| !mask[i * nt * 4 + k]);
                    let mut hit = 0;
                    let grid = if loadout.kit.attack.is_empty() || p["rec"].is_object() {
                        &f.rg[slot]
                    } else {
                        &loadout.kit.attack
                    };
                    for &(dr, dc) in grid {
                        let (a, b) = rot(dr, dc, dir);
                        hit |= cell(r + a, c + b);
                    }
                    let mut skill = 0;
                    for &(dr, dc) in &loadout.kit.grid {
                        let (a, b) = rot(dr, dc, dir);
                        skill |= cell(r + a, c + b);
                    }
                    if loadout.kit.grid.is_empty() {
                        skill = hit;
                    }
                    let ix = (((r - 8) * 9 + c - 2) * 4 + d as i32) as usize;
                    edges.push(Edge {
                        legal,
                        tile,
                        front: offset(t, d, 1),
                        back: offset(t, d, -1),
                        near,
                        hit,
                        skill,
                        high: f.tcls[j] == 2,
                        lane: size(hit & wave.ground),
                        red: size(hit & wave.red),
                        blue: size(hit & wave.blue),
                        air: size(hit & wave.air) * flag(fly),
                        giant: size(hit & wave.body),
                        ground: flag(tile & wave.ground != 0),
                        human: probs[0].get(ix).copied().unwrap_or(0.),
                        rule: probs[1].get(ix).copied().unwrap_or(0.),
                        safe: flag(safe),
                        progress,
                    });
                }
            }
            if !edges[z].legal {
                return None;
            }
            units.push(Unit {
                egir,
                base_atk,
                base_block,
                info,
                loadout,
                row,
                sid,
                elite,
                items,
                tier,
                power,
                active: active_count,
                grants,
                grow,
                cap,
                holder: f.lpk.get(i).copied().unwrap_or(0),
                pinned,
                fly,
                melee,
                edges,
            });
        }
        let n = units.len();
        if n == 0 || n > 16 || (self.details.is_some() && n > 10) {
            return None;
        }
        let mut links = Vec::with_capacity(n * n);
        for i in 0..n {
            for j in 0..n {
                links.push(f.lpv.get(i * f.fsl.len() + j).copied().unwrap_or(0.) * 16.);
            }
        }
        let mut field = Field {
            egir_tier: num(&s["bonds"]["egirShip"][1]),
            egir_layers: num(&s["bonds"]["egirShip"][2]),
            context: None,
            detailed: self.details.is_some(),
            wave,
            units,
            tiles: &f.tiles,
            links,
            base,
            fixed,
            stage: f.stage,
            boss_id: f.bossid,
            round: s["round"].as_i64()?,
            lp: num(&s["lp"]),
            layers: num(&s["actLayers"]),
        };
        if let Some(lib) = &self.templates {
            field.context = Some(context::Context::new(lib, g, s, f, &field)?);
        }
        Some(field)
    }
}

impl Field<'_> {
    fn to_plan(&self, base: &[Value], p: &[usize]) -> Vec<Value> {
        let mut out = base.to_vec();
        for (u, &z) in self.units.iter().zip(p) {
            out[u.row][1] = json!(tile_key(self.tiles[z / 4]));
            out[u.row][2] = json!(DIRS[z % 4]);
        }
        out
    }

    fn from_plan(&self, base: &[Value], plan: &[Value]) -> Option<Vec<usize>> {
        let mut out = vec![];
        for u in &self.units {
            let a = plan.iter().find(|p| p[0] == base[u.row][0])?;
            let t = tile_index(a[1].as_str()?)?;
            let j = self.tiles.iter().position(|&v| v == t)?;
            out.push(j * 4 + di(a[2].as_str()?)?);
        }
        Some(out)
    }
    // Score links in both directions. The target's own active bonds matter for prep.
    fn link(&self, i: usize, z: usize, j: usize, w: usize) -> (f32, f32) {
        let (a, b) = (&self.units[i], &self.units[j]);
        let e = a.edges[z];
        let tile = b.edges[w].tile;
        let mut pos = 0.;
        let prep = a.info.prep;
        if (if prep < 0. { e.back } else { e.front }) & tile != 0 {
            pos += prep.abs() * b.active;
        }
        if a.info.copy > 0 && e.front & tile != 0 {
            pos += b.grants[a.info.copy - 1];
            if a.info.copy == 2 && b.info.prep > 0. {
                pos += b.info.prep * (a.active + b.active);
            }
        }
        let target = match a.holder {
            1 => e.front,
            2 => e.back,
            3 => e.near,
            _ => 0,
        };
        let battle = if target & tile != 0 {
            self.links[i * self.units.len() + j]
        } else {
            0.
        };
        (pos, battle)
    }
}

impl GenRs {
    pub fn formation_audit(&self, s: &Value, base: &Value) -> Option<Value> {
        let plan = base.as_array()?;
        let model = self.formation.as_ref()?;
        let f = self.tab.feats(s, self.has_summon()).ok()?;
        let field = model.field(self, s, &f, plan)?;
        let mut flags = vec![];
        for (name, p) in field.options() {
            let v = field.violations(&p);
            let proposal = field.to_plan(plan, &p);
            if self.tab.plan_legal(s, &proposal).is_none() {
                flags.push(json!([name, v]));
            }
        }
        Some(json!({"giant":field.wave.body!=0,"scheduled":field.wave.scheduled,"options":flags}))
    }

    /// Generate training alternatives around a supplied baseline without inspecting rewards.
    pub fn formation_options(&self, s: &Value, base: &Value) -> Option<Value> {
        let plan = base.as_array()?;
        let model = self.formation.as_ref()?;
        let f = self.tab.feats(s, self.has_summon()).ok()?;
        let field = model.field(self, s, &f, plan)?;
        let mut out = vec![];
        for (name, p) in field.options() {
            let proposal = field.to_plan(plan, &p);
            if self.tab.plan_legal(s, &proposal).is_none() {
                out.push(json!([name, proposal]));
            }
        }
        Some(Value::Array(out))
    }
}
