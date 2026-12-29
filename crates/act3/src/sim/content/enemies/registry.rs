//! Single enemy ID dispatch. The encounter overrides run first, before the r129 kit match.
use super::{
    Ability, EnemyAb, dot, element, fly, invisible, leaders, orchestra, passengers, reflection, regulation,
    special, times,
};
use super::archetypes::{
    ally_aura, bleed, block_weight, death_boom, enemy_aura, ep, face_crowd, front_guard, husk, low_hp_buff,
    max_targets, on_hit_status, polluted, prisoner, reborn_inv, refraction, run_when_hit, self_fear, statue,
    stealth, times, unblockable,
};
use crate::sim::content::encounters;
use crate::sim::unit::*;
use crate::sim::Battle;
use std::cell::RefCell;
use std::rc::Rc;

/// The 0.4.1 importer omits hasKit for 炫目刀技厨师 and 畸变恶性瘤.
pub fn missing_import_flag(key: &str) -> bool {
    matches!(key, "enemy_10229_agactr_2" | "enemy_1138_tumor")
}

/// SH_REAL_FIXES=orchestra: enemies of the training pool with a client skill the remake has no kit for (hasKit false, no KITS
/// entry upstream either): 残党 / 巫王乐团圆号手 and 鼓手 (特训敌人·致命 pool, so a T slot of any normal round). Off = no kit.
pub fn real_has_kit(key: &str) -> bool {
    if encounters::builder(key).is_some() { return true; }
    match key {
        "enemy_1373_ltnhor" | "enemy_1373_ltnhor_2" | "enemy_1376_ltndru" | "enemy_1376_ltndru_2" => crate::realfix::on(crate::realfix::ORCHESTRA),
        _ => false,
    }
}

pub fn kit_for(_b: &mut Battle, _e: UId, key: &str, ab: &Rc<RefCell<EnemyAb>>) -> Vec<Ability> {
    let ab = ab.borrow();
    if let Some(build) = encounters::builder(key) { return build(&ab); }
    match key {
        "enemy_1116_liprr" | "enemy_1116_liprr_2" | "enemy_1118_lidbox_2" | "enemy_1119_vofsd" => vec![prisoner(&ab, false)],
        "enemy_1121_lifbos" | "enemy_1121_lifbos_2" => vec![prisoner(&ab, true)],
        "enemy_1009_lurker" | "enemy_1019_jshoot" | "enemy_1019_jshoot_2" | "enemy_1023_jmage" | "enemy_1389_winbab_2" | "enemy_10042_prtrop" | "enemy_10042_prtrop_2" | "enemy_1283_sgkill" | "enemy_1283_sgkill_2" => vec![stealth()],
        "enemy_1299_ymkilr" | "enemy_1299_ymkilr_2" => vec![stealth(), invisible::shadow_killer(&ab)],
        "enemy_10027_vtsk" => special::vtsk(&ab),
        "enemy_1222_dpvt" | "enemy_1222_dpvt_2" | "enemy_1223_dmech" | "enemy_1223_dmech_2" => vec![regulation::death_rattle(&ab)],
        "enemy_1021_bslime" => vec![death_boom(ab.t(&["boom.atk_scale"]).unwrap_or(0.0), "phys", 1.25)],
        "enemy_1017_defdrn" => vec![enemy_aura(ab.t(&["defup.range_radius"]).unwrap_or(2.5), "ab:defdrn", vec![("defFlat".into(), ab.t(&["defup.def"]).unwrap_or(0.0))])],
        "enemy_1169_duphlx" | "enemy_1169_duphlx_2" => reflection::phalanx(_b, _e, &ab),
        "enemy_10083_hlbird" => vec![self_fear(&ab)],
        "enemy_10085_hllevi_2" => fly::hllevi(&ab),
        "enemy_1067_snslime" => special::snslime(_b, _e, &ab),
        "enemy_2021_syfish" => vec![ep("erosion", ab.t(&["EpDamage.attack@ep_damage_ratio"]).unwrap_or(0.0))],
        "enemy_1081_sotisd" => special::sotisd(&ab),
        "enemy_1288_duskls" | "enemy_1288_duskls_2" | "enemy_1292_duskld" => vec![husk(ab.t(&["Revive[Trigger].prop_max_hp"]).unwrap_or(f64::NAN), ab.t(&["Revive[Trigger].interval"]).unwrap_or(f64::NAN), true, false, "ab:ember")],
        "enemy_1191_krgrg" | "enemy_1191_krgrg_2" => regulation::krgrg(&ab),
        "enemy_10094_crstf" => vec![ep("neural", ab.t(&["ep.ep_damage_ratio"]).unwrap_or(0.0))],
        "enemy_1328_cbjedi" => vec![leaders::unbalanced_bleed(&ab)],
        "enemy_10112_ymgds" => leaders::ymgds(&ab),
        // TIMES 频次
        "enemy_1196_msfyin" | "enemy_1196_msfyin_2" | "enemy_1198_msfshu" | "enemy_1198_msfshu_2" | "enemy_1200_msfjin" | "enemy_1200_msfjin_2"
        | "enemy_1202_msfzhi" | "enemy_1202_msfzhi_2" | "enemy_1208_msfji" | "enemy_1208_msfji_2" | "enemy_1210_msfden" | "enemy_1210_msfden_2" => vec![times(false), unblockable()],
        "enemy_1204_msfhu" | "enemy_1204_msfhu_2" => vec![times(true), unblockable()],
        "enemy_1195_sfyin" | "enemy_1195_sfyin_2" | "enemy_1197_sfshu" | "enemy_1197_sfshu_2" | "enemy_1199_sfjin" => vec![times::ink_death_spawn(&ab)],
        // 清明 / 堂皇: death spawn + 辉光照耀 (范围隐匿 for the talent's duration on the enemies around)
        "enemy_1209_sfden" | "enemy_1209_sfden_2" => times::sfden(_b, _e, &ab),
        // 愧悔魂灵圣杯: shares the damage of the ground enemies around (enemies.rs chalice_share)
        "enemy_1430_lrrook" => special::lrrook(&ab),
        // REFLECTION 折射
        "enemy_1165_duhond" | "enemy_1165_duhond_2" | "enemy_1166_dusbr" | "enemy_1166_dusbr_2" | "enemy_1168_dumage" | "enemy_1168_dumage_2"
        | "enemy_1170_dushld" | "enemy_1170_dushld_2" => vec![refraction(ab.t(&["refracting.magic_resistance", "Refracting.magic_resistance"]).unwrap_or(0.0), 0.0)],
        // special
        "enemy_1329_cbshld" | "enemy_1329_cbshld_2" => vec![special::def_decay(&ab)],
        "enemy_1249_lysdb_2" => special::lysdb(&ab),
        "enemy_1422_lrsldr" | "enemy_1422_lrsldr_2" => vec![special::infection_arts()],
        "enemy_1320_wdrrl_2" => special::first_aoe(&ab),
        // 乌萨斯突击者队长 (V3_1_1, kitUcommd): 「只能被阻挡数大于等于2的单位阻挡」 — block weight 2
        "enemy_1111_ucommd_2" => vec![block_weight(2.0)],
        "enemy_1406_chghmr" => vec![regulation::chghmr(&ab)],
        "enemy_1375_ltnclr" | "enemy_1375_ltnclr_2" => vec![regulation::ltnclr(&ab)],
        "enemy_1388_wingnt" | "enemy_1388_wingnt_2" => vec![regulation::wingnt(&ab)],
        "enemy_1409_bdguad_2" => regulation::bdguad(&ab),
        "enemy_1431_lrmzrd" | "enemy_1431_lrmzrd_2" => regulation::lrmzrd(&ab),
        "enemy_9040_accrit" => vec![regulation::accrit(&ab)],
        "enemy_1361_dthrow" | "enemy_1361_dthrow_2" => regulation::dthrow(&ab),
        "enemy_1363_spnshd_2" => regulation::spnshd(&ab),
        "enemy_1360_dfello" => regulation::dfello(&ab),
        "enemy_1064_snsbr" => vec![regulation::snsbr(&ab)],
        "enemy_1067_snslime_2" => regulation::snslime_2(_b, _e, &ab),
        "enemy_1385_winbom" | "enemy_1385_winbom_2" => regulation::winbom(&ab),
        "enemy_1429_lrwzrd" | "enemy_1429_lrwzrd_2" => regulation::lrwzrd(&ab),
        "enemy_1220_dzoms" | "enemy_1220_dzoms_2" | "enemy_1221_dzomg" | "enemy_1221_dzomg_2" => vec![regulation::reborn_creation(&ab)],
        "enemy_1224_dsuply" | "enemy_1224_dsuply_2" => regulation::dsuply(&ab),
        "enemy_1403_gunsho" | "enemy_1403_gunsho_2" => regulation::gunsho(&ab),
        "enemy_1405_boomer_2" => vec![regulation::boomer(&ab)],
        "enemy_1309_mhboar_2" => regulation::mhboar(&ab),
        "enemy_10163_mnctur_2" => regulation::mnctur(&ab),
        "enemy_1436_dsdivi" | "enemy_1436_dsdivi_2" => vec![regulation::dsdivi(&ab)],
        "enemy_1103_wdkght_2" => vec![regulation::wdkght(&ab)],
        "enemy_1226_dklord" | "enemy_1226_dklord_2" => vec![regulation::dklord(&ab)],
        "enemy_1225_dkmage" | "enemy_1225_dkmage_2" => regulation::dkmage(&ab),
        "enemy_1437_dsfull" | "enemy_1437_dsfull_2" => vec![regulation::dsfull(&ab)],
        "enemy_1133_harchn" | "enemy_1133_harchn_2" | "enemy_1131_sbeast" | "enemy_1131_sbeast_2" | "enemy_1132_sarchn" | "enemy_1132_sarchn_2" => regulation::harchn(&ab),
        "enemy_9031_acrefd" => regulation::acrefd(&ab),
        "enemy_1104_lfkght_3" | "enemy_1104_lfkght" => regulation::lfkght3(&ab),
        "enemy_9039_acrefm" => regulation::acrefm(&ab),
        "enemy_1362_dfat" | "enemy_1362_dfat_2" => regulation::dfat(&ab),
        "enemy_9030_acpara" => vec![regulation::acpara(&ab)],
        "enemy_9009_acfort" => fly::black_cloud(_b, _e, &ab),
        "enemy_1404_msnip" => invisible::crossbow(_b, &ab),
        "enemy_1272_nhtank" | "enemy_1272_nhtank_2" => vec![dot::tank(_b, _e, &ab)],
        "enemy_10156_mncrer" => special::mncrer(&ab),
        "enemy_1172_dugago" | "enemy_1172_dugago_2" => vec![refraction(ab.t(&["refracting.magic_resistance", "Refracting.magic_resistance"]).unwrap_or(0.0), 0.0), statue(&ab)],
        "enemy_9007_acelem" => element::parasite(&ab),
        "enemy_1234_dsubrl" | "enemy_1234_dsubrl_2" => dot::dsubrl(&ab),
        "enemy_9010_acpupp" => times::acpupp(&ab),
        "enemy_1504_cqbw" => leaders::cqbw(_b, _e, &ab),
        "enemy_1275_dwlock_2" => element::death_eye(_b, _e, &ab),
        "enemy_10084_hlegle" => fly::steal(&ab),
        "enemy_10067_ftsjc" => vec![element::flame_vine(&ab)],
        "enemy_1203_sfhu" | "enemy_1203_sfhu_2" => times::teapot(&ab),
        "enemy_1367_dseed" => special::dseed(&ab),
        "enemy_1513_dekght_2" => leaders::dekght2(_b, _e, &ab),
        "enemy_1175_dushdo_2" => invisible::shadow_blade(&ab),
        "enemy_1502_crowns" => leaders::crowns(&ab),
        "enemy_1158_divman" => vec![element::deepsea_swim(&ab)],
        "enemy_1160_hvyslr" | "enemy_1160_hvyslr_2" => element::hvyslr(&ab),
        "enemy_1270_nhstlk" | "enemy_1270_nhstlk_2" => vec![bleed(&ab)],
        "enemy_1174_duholy" | "enemy_1174_duholy_2" => reflection::holy_guard(&ab),
        "enemy_1161_tidmag" | "enemy_1161_tidmag_2" => element::tidmag(&ab),
        "enemy_1207_sfji" | "enemy_1207_sfji_2" => vec![times::blades(&ab)],
        "enemy_1267_nhpbr" | "enemy_1267_nhpbr_2" => vec![polluted(&ab)],
        "enemy_1425_lrcmra" | "enemy_1425_lrcmra_2" => vec![special::chimera(&ab)],
        "enemy_1439_dslntf" | "enemy_1439_dslntf_2" => vec![element::nucleus(&ab)],
        "enemy_1229_darmy" | "enemy_1229_darmy_2" => vec![ep("apoptosis", ab.t(&["epdamage.attack@ep_damage_ratio"]).unwrap_or(0.0))],
        "enemy_1501_demonk" | "enemy_10018_sgrobh" => vec![max_targets(2.0)],
        // SH_REAL_FIXES=orchestra (real_has_kit gates the call: off, these arms are never reached)
        "enemy_1373_ltnhor" | "enemy_1373_ltnhor_2" => vec![orchestra::horn(&ab)],
        "enemy_1376_ltndru" | "enemy_1376_ltndru_2" => vec![orchestra::drummer(&ab)],
        "enemy_1112_emppnt" | "enemy_1112_emppnt_2" => fly::emppnt(),
        "enemy_2025_syufo" => element::syufo(&ab),
        "enemy_1273_stmgun_2" => special::stmgun(_b, &ab),
        "enemy_10034_cnvsax" => invisible::cnvsax(_b, _e, &ab),
        "enemy_10141_xdpeng_2" => leaders::xdpeng(&ab),
        "enemy_2004_balloon" => leaders::balloon(&ab),
        "enemy_1516_jakill" => leaders::jakill(&ab),
        "enemy_1512_mcmstr" => leaders::mcmstr(&ab),
        "enemy_1219_mtrbty" => regulation::mtrbty(&ab),
        "enemy_10097_crshd" => special::crshd(&ab),
        "enemy_9034_acblk" => regulation::acblk(&ab),
        "enemy_1500_skulsr" => leaders::skulsr(&ab),
        "enemy_10122_uacann_2" => dot::uacann(&ab),
        "enemy_10031_cnvsld" => vec![stealth()],
        "enemy_10099_crvln" => vec![ep("neural", ab.t(&["inside.attack@ep_damage_ratio"]).unwrap_or(0.0))],
        "enemy_2009_csaudc" => vec![ep("neural", ab.t(&["combat.attack@ep_damage_ratio"]).unwrap_or(0.0))],
        "enemy_10098_crhro" => vec![ep("neural", ab.t(&["inside.attack@ep_damage_ratio"]).unwrap_or(0.0)), reborn_inv(ab.t(&["reborn.duration"]).unwrap_or(0.0), ab.t(&["reborn.invincible"]).unwrap_or(0.0), None, None)],
        "enemy_1025_reveng" => vec![low_hp_buff(0.5, vec![("atkPct".into(), ab.t(&["atkup.atk"]).unwrap_or(0.0))], "ab:lowhp")],
        "enemy_1026_aghost" => vec![unblockable()],
        "enemy_1062_rager_2" => special::rager(&ab),
        "enemy_1069_icebrk_2" => special::icebrk(&ab),
        "enemy_2034_sythef" | "enemy_2034_sythef_2" => vec![stealth(), on_hit_status("stun", ab.t(&["Combat.attack@stun"]))],
        "enemy_2085_skzjxd" | "enemy_2085_skzjxd_2" => vec![unblockable(), front_guard(ab.t(&["Weakness.damage_resistance"]).unwrap_or(0.0), face_crowd())],
        "enemy_2001_duckmi" | "enemy_2001_duckmi_2" => vec![unblockable(), run_when_hit(ab.t(&["run.attack@move_speed"]).unwrap_or(0.0))],
        "enemy_1183_mlasrt" => special::mlasrt(&ab),
        "enemy_1407_hummbd" => fly::hummbd(&ab),
        "enemy_10044_wintun" => special::wintun(&ab),
        "enemy_10087_hlchgr" => special::hlchgr(&ab),
        "enemy_10116_ymgtop" => special::ymgtop(&ab),
        "enemy_10118_ymgprc" => special::ymgprc(&ab),
        "enemy_10127_rkmbst_2" => special::rkmbst(&ab),
        "enemy_1050_lslime" => leaders::lslime(&ab),
        "enemy_2003_rockman" => leaders::rockman(_b, _e, &ab),
        "enemy_2005_axetro" => leaders::axetro(&ab),
        "enemy_2008_flking" => leaders::flking(&ab),
        "enemy_2048_smgrd" => leaders::smgrd(&ab),
        "enemy_1509_mousek" => leaders::mousek(_b, &ab),
        "enemy_1511_mdrock" => leaders::mdrock(&ab),
        "enemy_2050_smsha" => leaders::smsha(_b, _e, &ab),
        "enemy_2052_smgia" => leaders::smgia(&ab),
        "enemy_1539_reid" => leaders::reid(&ab),
        "enemy_1162_magmot" => element::magmot(&ab), // element.js 术师快艇
        "enemy_1321_wdarft" => fly::wdarft(&ab),
        "enemy_1269_nhfly" => fly::nhfly(),
        "enemy_10138_xdsnow" => leaders::xdsnow(&ab),
        "enemy_10054_cjhot" => dot::cjhot(_b, _e, &ab),
        "enemy_10065_ftzlc" => element::ftzlc(&ab),
        "enemy_10045_parrot" => special::parrot(&ab),
        "enemy_9008_acbunn" => invisible::acbunn(),
        "enemy_9038_achest" => regulation::achest(),
        "enemy_1040_bombd" => fly::bombd(&ab),
        "enemy_1427_lrnazg" => special::lrnazg(_b, _e),
        "enemy_10162_mnctpt" => special::mnctpt(&ab),
        "enemy_1302_ymtro_2" => vec![block_weight(4.0), passengers::passenger_bus(&ab, false)], // special.js “越长尘”
        "enemy_10159_mntrjn" => vec![unblockable(), passengers::passenger_bus(&ab, true)],      // special.js 伊利昂的木驮兽
        "enemy_10081_mpplai" => leaders::mpplai(_b, _e, &ab),
        "enemy_1513_dekght" => leaders::dekght(_b, &ab),
        "enemy_1517_xi" => leaders::xi(_b, _e, &ab),
        "enemy_9006_actoxi" => dot::actoxi(&ab),
        "enemy_10001_trslim" => special::trslim(&ab),
        "enemy_1042_frostd" => vec![ally_aura(ab.t(&["defup.range_radius"]).unwrap_or(2.5), "ab:frost", vec![("aspd".into(), ab.t(&["atkSpeedDown.attack_speed"]).unwrap_or(0.0) * 100.0)])],
        "enemy_1355_mrfly" | "enemy_1355_mrfly_2" => fly::mrfly(_b, _e, &ab),
        "enemy_1402_tgshd_2" => vec![special::expose_on_hit(&ab)],
        "enemy_9011_acrefr" => vec![refraction(ab.t(&["Refracting.magic_resistance"]).unwrap_or(0.0), ab.t(&["Refracting.max_hp"]).unwrap_or(0.0))],
        "enemy_1045_hammer" | "enemy_1045_hammer_2" => special::hammer(&ab),
        "enemy_1072_dlancer" => vec![special::rush(&ab)],
        "enemy_1148_dssbr" | "enemy_1148_dssbr_2" => vec![ep("neural", ab.t(&["epdamage.attack@ep_damage_ratio"]).unwrap_or(0.0))],
        "enemy_1305_mhslim" | "enemy_1305_mhslim_2" => vec![ep("burn", ab.t(&["EpDamage.attack@ep_damage_ratio"]).unwrap_or(0.0))],
        "enemy_1525_blkswb" => leaders::mace(_b, &ab),
        "enemy_1535_wlfmster" => leaders::wolf_lord(_b, &ab),
        "enemy_10229_agactr_2" => regulation::agactr(&ab),
        "enemy_1138_tumor" => regulation::tumor(&ab),
        k => todo!("enemy kit {}", k),
    }
}
