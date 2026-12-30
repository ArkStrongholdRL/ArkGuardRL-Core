//! Economy garrisons that grant layers. Input order matters for nested layer events.
use crate::data::{BId, Garrison};
use crate::game::{Game, Kind, Piece};

#[derive(Clone, Debug)]
pub(crate) enum Layer {
    Own(f64),
    Listed { bonds: Vec<String>, count: f64 },
    Scaled { bonds: Vec<String>, method: Method, multi: f64, max: Option<f64> },
    Position { offset: i32, amount: Amount },
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Amount {
    Fixed(f64),
    SellPrice(f64),
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Method {
    ShopLevel, Gained, Hand, SameRow, DistinctTiers, Unknown,
}

impl Method {
    pub(super) fn parse(name: &str) -> Self {
        match name {
            "shoplv" => Self::ShopLevel,
            "round_gain_char" => Self::Gained,
            "hand_count" => Self::Hand,
            "same_row" => Self::SameRow,
            "same_bond_diff_lv" => Self::DistinctTiers,
            _ => Self::Unknown,
        }
    }
}

impl Game<'_> {
    pub(crate) fn distinct_tiers(&self, bond: BId) -> f64 {
        let mut tiers = Vec::new();
        for v in self.board_views() {
            if v.kind == Kind::Chess && self.meta_bonds_uid(v.uid, None).contains(&bond) {
                let tier = self.d.ch(v.id).tier.unwrap_or(1);
                if !tiers.contains(&tier) { tiers.push(tier); }
            }
        }
        tiers.len() as f64
    }

    pub(super) fn grant_layers(&mut self, g: &Garrison, layer: &Layer, piece: &Piece, copied: Option<&Piece>) {
        let active = g.require_active;
        match layer {
            Layer::Own(count) => {
                let bonds = self.meta_bonds_uid(piece.uid, Some(piece));
                self.add_all_b(&bonds, *count, active);
            }
            Layer::Listed { bonds, count } => {
                if g.same_row.is_some() {
                    let (_, me) = self.self_view(piece);
                    if !self.row_condition(g, me, copied, piece) { return; }
                }
                // A copied effect uses the recipient's siblings, not the original owner's.
                let siblings = self.d.ch(piece.id).garrisons.iter().filter_map(|id| self.d.garrison(id));
                for b in bonds {
                    let covered = siblings.clone().any(|other| other.multiple_bonds.contains(b) && other.id != g.id
                        && other.desc == g.desc && other.raw["eventType"] == g.raw["eventType"]);
                    if !covered { self.add_all(std::slice::from_ref(b), *count, active); }
                }
            }
            Layer::Scaled { bonds, method, multi, max } => {
                let amount = |n: f64| max.map_or(n * multi, |cap| (n * multi).min(cap));
                let units = match method {
                    Method::ShopLevel => self.shop.level as f64,
                    Method::Gained => self.rc.gained_chess as f64,
                    Method::Hand => self.hand.iter().flatten().filter(|p| p.kind == Kind::Chess).count() as f64,
                    Method::SameRow => self.same_row_count(self.self_view(piece).1) as f64,
                    // 维娜·维多利亚: live counts tiers of the first listed bond for every target.
                    Method::DistinctTiers if crate::livefix::on(crate::livefix::DIFFLV) => {
                        bonds.first().and_then(|b| self.d.bid(b)).map_or(0., |b| self.distinct_tiers(b))
                    }
                    Method::DistinctTiers => {
                        for b in bonds {
                            if let Some(id) = self.d.bid(b) {
                                self.add_all_b(&[id], amount(self.distinct_tiers(id)), active);
                            }
                        }
                        return;
                    }
                    Method::Unknown => return,
                };
                self.add_all(bonds, amount(units), active);
            }
            Layer::Position { offset, amount } => {
                let Some(me) = self.self_view(piece).1 else { return };
                let other = self.front_piece(&me, *offset).filter(|o| o.kind == Kind::Chess && o.uid != me.uid);
                let source = format!("garrison:{}", g.effect_key);
                for target in std::iter::once(me).chain(other) {
                    let n = match amount {
                        Amount::Fixed(n) => *n,
                        Amount::SellPrice(multi) => {
                            let n = self.piece(target.uid).map_or(0., |p| self.sell_price_of(p)) * multi;
                            if !(n > 0.) { continue; }
                            n
                        }
                    };
                    for bond in self.meta_bonds_uid(target.uid, None) {
                        if self.bond_active(bond) { self.add_layers(bond, n, true, &source); }
                    }
                }
            }
        }
    }
}
