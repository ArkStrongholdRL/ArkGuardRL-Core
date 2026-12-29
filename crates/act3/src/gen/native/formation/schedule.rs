//! Public, timed wave and kit data. No combat calls. Geometry is shared by the
//! legal tactical assignments, the training encoder and the deployed policy.
use super::*;

#[derive(Deserialize, Default, Clone)]
pub(super) struct Kit {
    pub stats: [f32; 16],
    pub grid: Vec<(i32, i32)>,
    pub attack: Vec<(i32, i32)>,
}
#[derive(Deserialize)]
pub(super) struct Details {
    kits: HashMap<String, Kit>,
    items: HashMap<String, [f32; 9]>,
    enemy: HashMap<String, [f32; 9]>,
    stages: HashMap<String, Value>,
    patrols: Vec<String>,
    #[serde(default)]
    pub arrivals: bool,
}

#[derive(Default)]
pub(super) struct Loadout {
    pub kit: Kit,
    pub items: [f32; 4],
    pub mobile: bool,
    pub radius: f32,
    pub boost: f32,
    pub aura_speed: f32,
    pub known: bool,
}
impl Details {
    pub(super) fn base_attack(&self, id: &str) -> f32 {
        self.kits.get(id).map_or(0., |kit| kit.stats[0])
    }

    pub fn loadout(
        &self,
        id: &str,
        p: &Value,
        team: &Value,
        melee: bool,
        raid: bool,
        info: &mut UnitInfo,
    ) -> Loadout {
        let mut l = Loadout {
            kit: self.kits.get(id).cloned().unwrap_or_default(),
            boost: 1.,
            ..Default::default()
        };
        let rec = &p["rec"];
        if rec["stats"].is_object() {
            let st = &rec["stats"];
            let sk = &rec["skill"];
            let s = &mut l.kit.stats;
            s[0] = num(&st["atk"]);
            s[1] = num(&st["maxHp"]);
            s[2] = num(&st["def"]);
            s[3] = num(&st["res"]);
            s[5] = num(&st["aspd"]).max(1.);
            s[4] = (num(&st["bat"]) * 100. / s[5]).max(0.2);
            s[6] = num(&st["tauntLevel"]);
            s[7] = if rec["attackKind"] == "none" { 0.4 } else { 1. };
            s[8] = num(&sk["spCost"]);
            s[9] = num(&sk["initSp"]);
            s[10] = num(&sk["duration"]);
            s[11] = flag(sk["spType"] == "INCREASE_WITH_TIME" || sk["spType"] == "time");
            s[12] = num(&sk["bb"]["atk"]);
            s[13] = num(&sk["bb"]["atk_scale"]).max(1.);
            s[14] = num(&sk["bb"]["attack_speed"]);
            if let Ok(grid) = serde_json::from_value(sk["rangeGrid"].clone()) {
                l.kit.grid = grid;
            }
            s[15] = flag(!l.kit.grid.is_empty());
            info.heal = rec["dmgType"] == "heal" || rec["attackKind"] == "heal";
            info.phys = rec["dmgType"] == "phys";
            info.immune = matches!(
                rec["subProfessionId"].as_str(),
                Some("unyield" | "musha" | "reaper")
            );
            info.block = if melee && rec["attackKind"] != "none" {
                num(&st["blockCnt"])
            } else {
                0.
            };
        }
        let st = &mut l.kit.stats;
        l.known = st[1] > 0.;
        let mut gain = [0.; 4];
        for (j, k) in p["it"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .enumerate()
        {
            if let Some(v) = self.items.get(k) {
                if let Some(slot) = l.items.get_mut(j) {
                    *slot = v[0];
                }
                for h in 0..4 {
                    gain[h] += v[h + 1];
                }
                if melee && info.block > 0. {
                    info.block = (info.block + v[5]).max(0.);
                }
                st[6] += v[6];
                l.radius = l.radius.max(v[7]);
                l.boost = l.boost.max(v[8]);
                if k.starts_with("chess_item_3_01_") {
                    l.aura_speed += v[4];
                }
            }
        }
        l.mobile = raid && team["bonds"]["raidShip"][1].as_f64().unwrap_or(0.) > 0.;
        if l.mobile {
            info.block = 0.;
        }
        if l.known {
            for i in 0..3 {
                st[i] *= 1. + gain[i];
            }
            st[4] *= st[5] / (st[5] + gain[3]).max(1.);
            st[5] += gain[3];
            info.hp = st[1] / 3000.;
            info.dps = if info.heal {
                0.
            } else {
                (st[0] * st[7] / st[4].max(0.2) / 500.).min(5.)
            };
        }
        l
    }
}

#[derive(Default, Clone)]
pub(super) struct Pack {
    pub id: usize,
    pub n: f32,
    pub hp: f32,
    pub defense: f32,
    pub res: f32,
    pub bulk: f32,
    pub range: f32,
    pub lp: f32,
    pub speed: f32,
    pub elite: bool,
    pub boss: bool,
    pub start: f32,
    pub step: f32,
}
/// A group uses its own route even if a different enemy uses the same gate.
/// Retain absolute spawn windows separately from contact/guard information.
pub(super) struct Arrival {
    pub pack: Pack,
    pub route: usize,
    pub origin: (i32, i32),
    pub path: Vec<Cells>,
    pub air: bool,
    pub part: bool,
    pub area: Cells,
}
impl Pack {
    pub fn last(&self) -> f32 {
        self.start + self.step * (self.n - 1.).max(0.)
    }
    pub fn tile_time(&self) -> f32 {
        (2. / self.speed.max(0.05)).clamp(0.4, 6.)
    }
}
impl Lane {
    pub(super) fn add(&mut self, p: Pack) {
        self.count += if p.boss { 10. } else { p.n };
        self.pressure += p.n * (p.hp / 3000.).clamp(0.3, 20.).sqrt() * p.lp.max(1.);
        self.packs.push(p);
    }
    pub(super) fn prefix(&self, tile: Cells, near: Cells, leader: bool) -> Option<Cells> {
        let mut mask = 0;
        let danger = if leader { tile | near } else { tile };
        for &pt in &self.path {
            mask |= pt;
            if pt & danger != 0 {
                return Some(mask);
            }
        }
        None
    }
}

fn rc(z: &Value) -> Option<(i32, i32)> {
    Some((z[0].as_f64()?.round() as i32, z[1].as_f64()?.round() as i32))
}
fn interpolate(pts: &[(i32, i32)]) -> Vec<(i32, i32)> {
    let mut path = vec![];
    for ab in pts.windows(2) {
        let (a, b) = (ab[0], ab[1]);
        let n = (a.0 - b.0).abs().max((a.1 - b.1).abs()).max(1);
        for i in 0..=n {
            let q = (
                a.0 + ((b.0 - a.0) as f32 * i as f32 / n as f32).round() as i32,
                a.1 + ((b.1 - a.1) as f32 * i as f32 / n as f32).round() as i32,
            );
            if path.last() != Some(&q) {
                path.push(q);
            }
        }
    }
    path
}
fn patrol(stage: &Value, pts: &[(i32, i32)]) -> Option<Vec<(i32, i32)>> {
    let mut grid = crate::grid::Grid::new(stage, (0, 5, 0, 20));
    for v in stage["obstacles"].as_array().into_iter().flatten() {
        let (r, c) = rc(v)?;
        grid.set_obstacle(r, c, v[2] == true);
    }
    let mut out = vec![];
    for leg in pts.windows(2) {
        let (a, b) = (leg[0], leg[1]);
        for q in grid.find_path(a.0, a.1, b.0, b.1)? {
            if out.last() != Some(&q) {
                out.push(q);
            }
        }
    }
    Some(out)
}
impl Wave {
    pub(super) fn schedule(
        &mut self,
        model: &Model,
        g: &GenRs,
        s: &Value,
        shift: i32,
    ) -> Option<()> {
        let det = model.details.as_ref()?;
        let stage = s["stage"].as_str()?;
        let record = &s["wave"];
        let groups = record["groups"].as_array()?;
        let patrols = det.patrols.iter().any(|k| record["id"] == k.as_str());
        let mut ground: Vec<Lane> = vec![];
        let mut flying: Vec<Lane> = vec![];
        let mut body = 0;
        for row in groups {
            let part = row[5] == "part";
            if part && !det.arrivals {
                continue;
            }
            let id = row[0].as_str()?;
            let i = row[1].as_u64()? as usize;
            let route = &record["routes"][i];
            let (Some(start), Some(end)) = (rc(&route["s"]), rc(&route["e"])) else {
                continue;
            };
            let boss = row[5] == "boss";
            let attr = det.enemy.get(id).copied().unwrap_or_default();
            let foe = model.threat.get(id).copied().unwrap_or_default();
            let air = route["m"] == "FLY" || attr[7] > 0. || foe[0] > 0.;
            let pack = Pack {
                id: attr[0] as usize,
                n: num(&row[3]).max(1.),
                hp: attr[1],
                defense: attr[2],
                res: attr[3],
                bulk: attr[4],
                range: attr[5],
                lp: attr[6],
                speed: foe[6],
                elite: foe[2] > 0.,
                boss,
                start: num(&row[2]),
                step: num(&row[4]),
            };
            let origin = (start.0 + shift, start.1);
            let still = boss && start == end && route["c"].as_array().is_none_or(Vec::is_empty);
            if still {
                body = self.body;
            }
            if still || (self.leader && !boss && end.1 > 10) {
                if let Some(entries) = &mut self.arrivals {
                    entries.push(Arrival {
                        pack,
                        route: i,
                        origin,
                        air,
                        part,
                        area: if still { body } else { 0 },
                        path: Vec::new(),
                    });
                }
                continue;
            }
            let cp: Vec<_> = route["c"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(rc)
                .collect();
            let mut pts = vec![start];
            pts.extend_from_slice(&cp);
            pts.push(if (boss || part) && patrols && !cp.is_empty() {
                cp[0]
            } else {
                end
            });
            let k = format!("{},{}->{},{}", start.0, start.1, end.0, end.1);
            let mut path = if route["m"] == "FLY" {
                interpolate(&pts)
            } else if (boss || part) && !cp.is_empty() {
                det.stages
                    .get(stage)
                    .and_then(|st| patrol(st, &pts))
                    .unwrap_or_else(|| interpolate(&pts))
            } else {
                g.tab
                    .stages
                    .get(stage)?
                    .get(&k)
                    .cloned()
                    .unwrap_or_else(|| interpolate(&pts))
            };
            path.retain(|&(r, c)| (8..=13).contains(&(r + shift)) && (2..=10).contains(&c));
            if path.len() > 1 {
                path.pop();
            }
            let bits: Vec<_> = path.iter().map(|&(r, c)| cell(r + shift, c)).collect();
            if let Some(entries) = &mut self.arrivals {
                entries.push(Arrival {
                    pack: pack.clone(),
                    route: i,
                    origin,
                    path: bits.clone(),
                    air,
                    part,
                    area: 0,
                });
            }
            if path.is_empty() || part {
                continue;
            }
            let lanes = if air { &mut flying } else { &mut ground };
            let slot = lanes
                .iter()
                .position(|l| l.path == bits)
                .unwrap_or_else(|| {
                    let mask = bits.iter().fold(0, |a, &b| a | b);
                    lanes.push(Lane {
                        path: bits,
                        mask,
                        ..Default::default()
                    });
                    lanes.len() - 1
                });
            lanes[slot].add(pack);
        }
        if ground.is_empty() && flying.is_empty() && body == 0 && !groups.is_empty() {
            return None;
        }
        self.body = body;
        self.scheduled = true;
        self.air = flying.iter().fold(0, |m, l| m | l.mask);
        self.ground = 0;
        self.red = 0;
        self.blue = 0;
        for l in &ground {
            self.ground |= l.mask;
            self.red |= l.path.iter().take(4).fold(0, |m, &x| m | x);
            self.blue |= l.path.iter().rev().take(4).fold(0, |m, &x| m | x);
        }
        self.lanes = ground;
        self.flying = flying;
        Some(())
    }
}
