use crate::data::{version_dir, Data};
use crate::game::{Dir, Game, Kind};

#[test]
fn layer_garrisons_respect_targets_activity_and_caps() {
    let d = Data::load(&version_dir(), "mode_single_20");
    let mut g = Game::new(&d, 137);
    let mut place = |id, at| {
        let mut piece = g.new_piece(Kind::Chess, d.cid(id).unwrap());
        piece.dir = Some(Dir::Right);
        let uid = piece.uid;
        g.board.set(at, piece);
        uid
    };
    let rendong = place("chess_char_3_13_a", (10, 4));
    let qingzhi = place("chess_char_3_26_a", (10, 5));
    let qiubai = place("chess_char_4_23_a", (9, 4));
    let fengxu = place("chess_char_3_06_a", (9, 5));
    place("chess_char_5_05_a", (9, 6)); // 黍 activates Yan with 仇白 and 风絮.
    g.recompute();

    let layers = |g: &Game, id| g.layers_of(d.bid(id).unwrap());
    g.trigger_garrisons(qiubai, "SERVER_GAIN", None);
    assert_eq!(layers(&g, "yanShip"), 6.0);
    assert_eq!(layers(&g, "skillfulShip"), 6.0);
    g.trigger_garrisons(rendong, "SERVER_GAIN", None);
    assert_eq!(layers(&g, "siracusaShip"), 6.0);
    assert_eq!(layers(&g, "swiftShip"), 6.0);

    // 青枳 and the operator behind her both have Swift. Siracusa is inactive.
    g.trigger_garrisons(qingzhi, "SERVER_PREP_START", None);
    assert_eq!(layers(&g, "swiftShip"), 12.0);
    assert_eq!(layers(&g, "siracusaShip"), 6.0);

    g.rc.gained_chess = 10;
    g.trigger_garrisons(fengxu, "SERVER_PREP_FIN", None);
    assert_eq!(layers(&g, "yanShip"), 6.0 + 16.0);
    assert_eq!(layers(&g, "docShip"), 0.0);
}
