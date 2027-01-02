//! What each player method of the stock CoD2 scripts does to its player, on `dm` at mp_toujane
//! (`player_methods`).

use vcod_cod2::net::EntityState2;
use vcod_cod2::pmove::{pm_type, pmf, weapon::wpf};

use super::cod2_fight::fight;
use super::cod2_replay::Drive;
use super::player_methods::Want::{By, Is, Moves};
use super::player_methods::{Players, Row, answer, assert_covered, off_body, rows, run, sent};
use super::script::ScriptRuntime;

/// The methods the stock scripts call that have no row, with why.
const LEFT_OUT: &[(&str, &str)] = &[
    (
        "destroy fadeovertime scaleovertime setclock setshader settenthstimer settext settimer \
         setvalue setwaypoint",
        "a hud element's",
    ),
    (
        "delete getattachignorecollision movegravity moveto notsolid placespawnpoint \
         rotateroll rotateto rotatevelocity solid",
        "called on the scripts' own entities, never on a player",
    ),
    (
        "clientclaimtrigger clientreleasetrigger istouching sethintstring setteamfortrigger",
        "a trigger's: cod2_use and builtins::cod2_trigger have the tests",
    ),
    ("playrumble stoprumble", "empty on retail's PC build"),
];

impl Players for Drive {
    fn rt(&mut self) -> &mut ScriptRuntime {
        &mut self.level.rt
    }

    fn frame(&mut self, keys: i32) {
        // The view stays where the level left it.
        let view = self.level.players[0].as_ref().unwrap().ps.view_angles;
        (self.buttons[0], self.aim[0]) = (keys, [view[0], view[1]]);
        Drive::frame(self);
    }
}

fn ps(f: &mut Drive, name: &str) -> i32 {
    f.level.wire_playerstate(0, 0).unwrap().i32(name)
}

fn stat(f: &mut Drive, k: usize) -> i32 {
    f.level.wire_playerstate(0, 0).unwrap().stats[k]
}

/// What client 1's snapshot holds.
fn seen(f: &mut Drive) -> Vec<EntityState2> {
    let world = f.level.world_entities(f.now);
    let ps = f.level.wire_playerstate(1, 0).unwrap();
    let world = world.iter().map(|(n, (e, b))| (*n, e, *b));
    let live = f.level.prepare_cull(world, f.now);
    f.level.snapshot_entities(&live, 1, &ps).0
}

/// A word of client 0's body in client 1's snapshot.
fn body(f: &mut Drive, name: &str) -> i32 {
    let seen = seen(f);
    seen.iter().find(|e| e.number == 0).unwrap().i32(name)
}

/// The temp entities of `event` in client 1's snapshot at client 0's feet.
fn heard(f: &mut Drive, event: i32) -> i32 {
    let at = f.level.players[0].as_ref().unwrap().ps.origin;
    let near =
        |e: &EntityState2| (0..3).all(|k| (e.f32(&format!("pos.trBase[{k}]")) - at[k]).abs() < 2.0);
    let etype = vcod_cod2::net::events::ET_EVENTS + event;
    (seen(f).iter())
        .filter(|e| e.i32("eType") == etype && e.i32("eventParm") > 0 && near(e))
        .count() as i32
}

/// Whether client 1 sees client 0's body.
fn shown(f: &mut Drive) -> i32 {
    i32::from(seen(f).iter().any(|e| e.number == 0))
}

/// Whether client 0's playerstate ring holds `EV_PLAY_FX_ON_TAG`.
fn fx_on_him(f: &mut Drive) -> i32 {
    let event = vcod_cod2::net::events::EV_PLAY_FX_ON_TAG;
    i32::from((0..4).any(|k| ps(f, &format!("events[{k}]")) == event))
}

/// How far past the last frame, one after the row's, the ambient configstring's fade ends.
fn ambient_ends(f: &mut Drive) -> i32 {
    let host = &f.level.rt.host;
    let slot = host.profile.spawn.ambient_slot;
    let end = host.configstrings[slot].strip_prefix("t\\");
    end.map_or(-1, |t| t.parse::<i32>().unwrap() - host.level_time_ms)
}

/// Whether `level.hud` reads as a new element of client 0's.
fn fresh_hud(f: &mut Drive) -> i32 {
    let vcod_gsc::Value::Entity(hud) = f.level.rt.level_field("hud") else {
        return -1;
    };
    let e = f.level.rt.host.ents.get(hud).unwrap();
    let new = super::entity::HudState {
        owner: 0,
        ..Default::default()
    };
    i32::from(
        e.hud == Some(new) && e.engine == super::entity::hud_defaults(f.level.rt.host.profile.game),
    )
}

/// The weapons client 0 holds.
fn guns(f: &mut Drive) -> i32 {
    (0..2)
        .map(|k| ps(f, &format!("weapons[{k}]")).count_ones() as i32)
        .sum()
}

/// The reserve and the clip of the weapon in client 0's hands.
fn rounds(f: &mut Drive) -> (i32, i32) {
    let held = usize::from(f.level.rt.host.clients[0].weapons.current);
    let def = f.level.rt.host.weapons.get(held).unwrap();
    let (a, c) = (def.ammo_index, def.clip_index);
    let w = f.level.wire_playerstate(0, 0).unwrap();
    (w.ammo[a], w.ammoclip[c])
}

/// A word of client 0's row in the snapshot's roster.
fn roster(f: &mut Drive, name: &str) -> i32 {
    use vcod_cod2::net::{delta::field_index, fields::CLIENT_STATE_FIELDS};
    f.level.client_state(0).f[field_index(&CLIENT_STATE_FIELDS, name)] as i32
}

fn attached(f: &mut Drive) -> i32 {
    (0..6)
        .filter(|k| roster(f, &format!("attachModelIndex[{k}]")) != 0)
        .count() as i32
}

/// Whether the newest corpse lies in one of client 0's death anims.
fn fell(f: &mut Drive) -> i32 {
    let p = vcod_cod2::net::PROTOCOL_118.as_cod1_shim();
    let deaths = super::builtins::cod2::death_choices(&f.level.rt.host, 0);
    let bodies = f.level.rt.host.bodies.entities();
    let legs = bodies.map(|(_, e)| e.field_i32(p, "legsAnim") & !vcod_cod2::weapon::ANIM_TOGGLEBIT);
    i32::from(legs.into_iter().any(|l| deaths.iter().any(|d| d.0 == l)))
}

/// Whether `level.<name>` names the weapon `word` numbers.
fn named(f: &mut Drive, name: &str, word: &str) -> i32 {
    let index = ps(f, word) as usize;
    let weapon = f.level.rt.host.weapon_name(index);
    i32::from(weapon == Some(f.level.rt.level_field_str(name)))
}

/// Whether the vote's four configstrings read `want`.
fn vote(f: &mut Drive, want: &str) -> i32 {
    i32::from(f.level.rt.host.configstrings[15..=18].join("|") == want)
}

fn winner(f: &mut Drive) -> i32 {
    let text = f.level.rt.host.configstrings[22].strip_prefix("\\winner\\");
    text.unwrap().parse().unwrap()
}

/// How many entities on the wire hold `eFlags` 0x800.
fn aim_assisted(f: &mut Drive) -> i32 {
    let world = f.level.world_entities(f.now);
    let p = vcod_cod2::net::PROTOCOL_118.as_cod1_shim();
    let flags = world.values().map(|(e, _)| e.field_i32(p, "eFlags"));
    flags.filter(|f| f & 0x800 != 0).count() as i32
}

/// The arcs of `level.mg`: down, up, left and right, a byte each.
fn arcs(f: &mut Drive) -> i32 {
    let vcod_gsc::Value::Entity(gun) = f.level.rt.level_field("mg") else {
        return -1;
    };
    let gun = &f.level.rt.host.turrets[&gun];
    let ([top, bottom], [right, left]) = (gun.pitch_range, gun.yaw_range);
    [bottom, -top, left, -right]
        .iter()
        .fold(0, |n, &d| n << 8 | d as i32)
}

const SETUP: &str = "level.gun = self getCurrentWeapon(); level.body = self.model;";

const ROWS: &[Row<Drive>] = rows! {
    getentitynumber: "level.r = self getEntityNumber();" => answer, Is(0);
    getguid: "level.r = self getGuid();" => answer, Is(0);
    getorigin: "level.r = distance(self getOrigin(), self.origin) < 1;" => answer, Is(1);
    setplayerangles: "self setPlayerAngles((10, 70, 0));" => |f| ps(f, "viewangles[1]"), Moves;
    isonground: "level.r = self isOnGround();" => answer, Is(1);
    getplayerangles: "self setPlayerAngles((10, 30, 0)); a = self getPlayerAngles(); \
         level.r = int(a[1] + 0.5);" => answer, Is(30);
    setplayerangles [vcod_cod2::pmove::button::PRONE]:
        "self setPlayerAngles((60, self.angles[1] + 180, 0)); level.view = self getPlayerAngles();"
        => prone_view, Is(45_015);
    attackbuttonpressed [1]: "level.r = self attackButtonPressed();" => answer, Is(1);
    meleebuttonpressed [4]: "level.r = self meleeButtonPressed();" => answer, Is(1);
    usebuttonpressed [8]: "level.r = self useButtonPressed();" => answer, Is(1);
    playerads: "level.r = self playerADS() == 0;" => answer, Is(1);
    // The commands.
    showscoreboard: "self showScoreboard();" => |f| sent(f, "b "), By(1);
    closemenu: "self closeMenu();" => |f| sent(f, "u"), By(1);
    closeingamemenu: "self closeInGameMenu();" => |f| sent(f, "K"), By(1);
    openmenu: "self openMenu(game[\"menu_team\"]);" => |f| sent(f, "t "), By(1);
    setclientcvar: "self setClientCvar(\"x\", 1);" => |f| sent(f, "v x"), By(1);
    iprintln: "self iprintln(\"x\");" => |f| sent(f, ""), By(1);
    sayall: "self sayAll(\"x\");" => |f| sent(f, ""), By(1);
    sayteam: "self sayTeam(\"x\");" => |f| sent(f, ""), By(1);
    updatescores: "self updateScores();" => |f| sent(f, "H "), By(1);
    playlocalsound: "self playLocalSound(\"MP_bomb_plant\");" => |f| sent(f, "s "), By(1);
    switchtoweapon: "self switchToWeapon(level.gun);" => |f| sent(f, "a "), By(1);
    switchtooffhand: "self switchToOffhand(self getCurrentOffhand());" => |f| sent(f, "C "), By(1);
    // The body and what hangs on it.
    playsound: "self playSound(\"MP_bomb_plant\");"
        => |f| heard(f, vcod_cod2::net::events::EV_SOUND_ALIAS), By(1);
    playsoundasmaster: "self playSoundAsMaster(\"MP_bomb_plant\");"
        => |f| heard(f, vcod_cod2::net::events::EV_SOUND_ALIAS_AS_MASTER), By(1);
    playfxontag: "playFxOnTag(1, self, \"J_Head\");" => fx_on_him, Is(1);
    hide: "self hide();" => shown, Is(0);
    show: "self show();" => shown, Is(1);
    hide: "self hide();" => shown, Is(0);
    // `r.broadcastTime` goes ahead of the mask, 300 ms past the loop too.
    playloopsound: "self playLoopSound(\"MP_bomb_plant\");" => shown, Is(1);
    stoploopsound [8]: "self stopLoopSound();" => shown, By(0);
    showtoplayer: "self showToPlayer(self);" => shown, By(0);
    showtoplayer: "self showToPlayer(getEntArray(\"player\", \"classname\")[1]);" => shown, Is(1);
    // The spine marker of AWE's stance check.
    linkto: "level.hold = spawn(\"script_origin\", (0, 0, 0)); \
         level.hold linkTo(self, \"J_Spine4\", (0, 0, 0), (0, 0, 0));"
        => |f| f.level.rt.host.links.tagged().count() as i32, By(1);
    linkto: "up = level.hold.origin - self.origin; \
         level.r = length((up[0], up[1], 0)) < 15 && up[2] > 40 && up[2] < 60; \
         level.hold.origin = self.origin + (0, 0, 100); level.hold linkTo(self, \"j_spine4\");"
        => answer, Is(1);
    linkto: "level.r = int(level.hold.origin[2] - self.origin[2] + 0.5); level.hold delete();"
        => answer, Is(100);
    pingplayer: "self pingPlayer();" => |f| body(f, "eFlags") & 0x40_0000, Is(0x40_0000);
    getattachsize: "level.r = self getAttachSize();"
        => |f| i32::from(answer(f) == attached(f)), Is(1);
    getattachmodelname: "level.head = self getAttachModelName(0); level.r = level.head != \"\";"
        => answer, Is(1);
    getattachtagname: "level.tag = self getAttachTagName(0); level.r = isDefined(level.tag);"
        => answer, Is(1);
    detach: "self detach(level.head, level.tag);" => attached, By(-1);
    attach: "self attach(level.head, level.tag);" => attached, By(1);
    setmodel: "self setModel(level.head);" => |f| roster(f, "modelindex"), Moves;
    setviewmodel: "self setModel(level.body); self setViewModel(level.head);"
        => |f| ps(f, "viewmodelIndex"), Moves;
    getviewmodel: "level.r = self getViewModel() == level.head;" => answer, Is(1);
    // What holds him.
    linkto: "level.hold = spawn(\"script_origin\", self.origin); self linkTo(level.hold);"
        => |f| ps(f, "pm_type"), Is(pm_type::NORMAL_LINKED);
    unlink: "self unlink(); level.hold delete();" => |f| ps(f, "pm_type"), Is(0);
    linkto: "self setPlayerAngles((20, 30, 0)); \
         level.hold = spawn(\"script_origin\", self.origin); self linkTo(level.hold);"
        => |f| ps(f, "pm_type"), Is(pm_type::NORMAL_LINKED);
    // `sd` never unlinks a planter: it deletes the bombzone he is linked to.
    // Its free leaves his angles at the whole view, where `getPlant` traces from, to his next cmd.
    unlink: "was = self.angles[0]; level.hold delete(); v = self getPlayerAngles(); \
         level.r = (was == 0) + 10 * (self.angles == v) + 100 * (v[0] > 10);"
        => |f| answer(f) + 1000 * ps(f, "pm_type"), Is(111);
    freezecontrols: "self freezeControls(true);" => frozen, Is(pmf::FROZEN as i32);
    freezecontrols: "self freezeControls(false);" => frozen, Is(0);
    disableweapon: "self disableWeapon();" => disabled, Is(wpf::DISABLED as i32);
    enableweapon: "self enableWeapon();" => disabled, Is(0);
    shellshock: "self shellShock(\"default\", 2);" => |f| ps(f, "shellshockDuration"), Is(2000);
    stopshellshock: "self stopShellShock();" => |f| ps(f, "shellshockDuration"), Is(0);
    // The weapons, the rifle in hand.
    getcurrentweapon: "level.held = self getCurrentWeapon();"
        => |f| named(f, "held", "weapon"), Is(1);
    getcurrentoffhand: "level.off = self getCurrentOffhand();"
        => |f| named(f, "off", "offHandIndex"), Is(1);
    getweaponslotweapon: "level.r = self getWeaponSlotWeapon(\"primary\") == level.gun;"
        => answer, Is(1);
    setweaponslotammo: "self setWeaponSlotAmmo(\"primary\", 7);" => |f| rounds(f).0, Is(7);
    getweaponslotammo: "level.r = self getWeaponSlotAmmo(\"primary\");" => answer, Is(7);
    setweaponslotclipammo: "self setWeaponSlotClipAmmo(\"primary\", 2);" => |f| rounds(f).1, Is(2);
    getweaponslotclipammo: "level.r = self getWeaponSlotClipAmmo(\"primary\");" => answer, Is(2);
    getammocount: "level.r = self getAmmoCount(level.gun);" => answer, Is(9);
    setweaponclipammo: "self setWeaponClipAmmo(level.gun, 3);" => |f| rounds(f).1, Is(3);
    hasweapon: "level.r = self hasWeapon(level.gun) + self hasWeapon(\"mp40_mp\") * 2 \
         + self hasWeapon(\"nosuch_mp\") * 4;" => answer, Is(1);
    givemaxammo: "self giveMaxAmmo(level.gun);" => |f| rounds(f).0, Moves;
    setweaponslotammo: "self setWeaponSlotAmmo(\"primary\", 0);" => |f| rounds(f).0, Is(0);
    givestartammo: "self giveStartAmmo(level.gun);" => |f| rounds(f).0, Moves;
    setweaponslotweapon: "self setWeaponSlotWeapon(\"primaryb\", \"mp40_mp\");"
        => |f| ps(f, "weaponslots[0]"), Moves;
    takeweapon: "self takeWeapon(\"mp40_mp\");" => guns, By(-1);
    giveweapon: "self giveWeapon(\"mp40_mp\");" => guns, By(1);
    setspawnweapon: "self setSpawnWeapon(\"mp40_mp\");" => |f| ps(f, "weapon"), Moves;
    dropitem: "self dropItem(\"mp40_mp\");" => guns, By(-1);
    // It takes this frame's hits their feedback, and no more (cod2-gsc-diff.md 5.2.2).
    viewkick: "self finishPlayerDamage(self, self, 20, 0, \"MOD_FALLING\", \"none\", self.origin, \
         (0, 0, 1), \"none\", 0); self viewKick(40, self.origin + (100, 0, 0));"
        => |f| ps(f, "damageEvent"), By(0);
    viewkick: "self viewKick(40, self.origin + (100, 0, 0)); \
         self finishPlayerDamage(self, self, 20, 0, \"MOD_FALLING\", \"none\", self.origin, \
         (0, 0, 1), \"none\", 0); self.health = 100;" => |f| ps(f, "damageEvent"), By(1);
    // The body a script blasts is the new life's.
    spawn: "old = self.origin + (0, 0, 10); self setOrigin(self.origin); \
         self spawn(old + (0, 0, 110), self.angles); radiusDamage(old, 60, 30, 30); \
         radiusDamage(self.origin + (0, 0, 10), 60, 20, 20);" => |f| stat(f, 0), By(-20);
    spawn: "self setPlayerAngles((10, 30, 0)); self spawn(self.origin, (0, 200, 0)); \
         a = self getPlayerAngles(); level.r = int(a[1] + 0.5);" => answer, Is(200);
    // The mark on the same tag is where retail's own link puts one.
    linkto: "level.at = self.origin; level.hold = spawn(\"script_model\", self.origin + (0, 0, 200)); \
         level.hold setModel(self.model); level.hold.angles = (10, 30, 5); \
         level.mark = spawn(\"script_origin\", (0, 0, 0)); \
         level.mark linkTo(level.hold, \"J_Head\", (5, 7, 11), (0, 0, 0)); \
         self linkTo(level.hold, \"J_Head\", (5, 7, 11), (0, 90, 0));"
        => |f| ps(f, "pm_type"), Is(pm_type::NORMAL_LINKED);
    linkto: "level.r = distance(self.origin, level.mark.origin) < 0.01 \
         && distance(self.origin, level.hold.origin) > 50; self unlink(); \
         self setOrigin(level.at); level.mark delete(); level.hold delete();" => answer, Is(1);
    // The level's, on no player.
    getweaponmodel: "level.r = (getWeaponModel(\"MP40_mp\") == \"xmodel/weapon_MP40\") \
         + 2 * (getWeaponModel(\"nosuch_mp\") == \"\");" => answer, Is(3);
    mapexists: "level.r = mapExists(\"mp_carentan\") + 2 * mapExists(\"mp_nosuch\") \
         + 4 * isDefined(mapExists());" => answer, Is(1);
    ambientstop: "ambientStop(2);" => ambient_ends, Is(1950);
    reset: "level.hud = newClientHudElem(self); level.hud.x = 9; level.hud.fontscale = 2; \
         level.hud setTimer(5);" => fresh_hud, Is(0);
    reset: "level.hud reset();" => fresh_hud, Is(1);
    getfractionmaxammo: "self setWeaponSlotWeapon(\"primaryb\", \"mp40_mp\"); \
         self setWeaponSlotAmmo(\"primaryb\", 50); \
         level.r = int(self getFractionMaxAmmo(\"mp40_mp\") * 1000000);" => answer, Is(260_416);
    getfractionstartammo: "level.r = int(self getFractionStartAmmo(\"mp40_mp\") * 1000000) \
         + int(self getFractionStartAmmo(\"nosuch_mp\"));" => answer, Is(260_417);
    // The lines a retail server sends for the same calls (cod2-gsc-diff.md 5.2.3).
    setreverb: "self setReverb(\"snd_enveffectsprio_level\", \"cave\", 0.3, 0.123456789, 2);"
        => |f| sent(f, "r 1 \"cave\" 0.3 0.123457 2"), By(1);
    setreverb: "self setReverb(\"snd_enveffectsprio_shellshock\", \"ca\\\"ve\");"
        => |f| sent(f, "r 2 \"ca've\" 1 0.5 0"), By(1);
    setchannelvolumes: "self setChannelVolumes(\"snd_channelvolprio_pain\", \"default\", 1.5);"
        => |f| sent(f, "E 2 1 1.5"), By(1);
    setchannelvolumes: "self setChannelVolumes(\"snd_channelvolprio_shellshock\", \"nosuch\");"
        => |f| sent(f, "E 3 0 0"), By(1);
    deactivatereverb: "self deactivateReverb(\"snd_enveffectsprio_level\", 0.1); \
         self deactivateChannelVolumes(\"snd_channelvolprio_pain\");" => |f| sent(f, ""), By(0);
    setentertime: "self setEnterTime(5);" => |f| sent(f, ""), By(0);
    setvotestring: "setVoteString(\"again\"); setVoteString();" => |f| vote(f, "0|again|0|0"), Is(1);
    setvotetime: "setVoteTime(12345);" => |f| vote(f, "12345|again|0|0"), Is(1);
    setvoteyescount: "setVoteYesCount(7);" => |f| vote(f, "12345|again|7|0"), Is(1);
    setvotenocount: "setVoteNoCount(9);" => |f| vote(f, "12345|again|7|9"), Is(1);
    setvoteyescount: "setVoteYesCount(8);" => |f| vote(f, "12345|again|8|0"), Is(1);
    setwinningteam: "setWinningTeam(\"allies\");" => winner, Is(-2);
    setwinningteam: "setWinningTeam(\"axis\");" => winner, Is(-1);
    setwinningplayer: "setWinningPlayer(self);" => winner, Is(1);
    setwinningteam: "setWinningTeam(\"none\");" => winner, Is(0);
    getclanid: "level.r = self getClanId() == \"0\" && self getClanName() == \"\" \
         && self getClanDescription() == \"\" && self getClanMotto() == \"\" \
         && self getClanURL() == \"\";" => answer, Is(1);
    getbrushmodelcenter: "at = self.origin; self spawn(at, self.angles); \
         level.r = int(distance(getBrushModelCenter(self), at + (0, 0, 35)) * 100);" => answer, Is(0);
    enableaimassist: "level.bm = spawn(\"script_brushmodel\", self.origin - (0, 0, 9000)); \
         level.bm enableAimAssist();" => aim_assisted, By(1);
    disableaimassist: "level.bm disableAimAssist(); level.bm delete();" => aim_assisted, By(-1);
    settoparc: "level.mg = spawnTurret(\"misc_turret\", self.origin + (0, 0, 300), \
         \"mg42_bipod_stand_mp\"); \
         level.mg setTopArc(3); level.mg setBottomArc(4); level.mg setLeftArc(5); \
         level.mg setRightArc(6);" => arcs, Is(0x0403_0506);
    settoparc: "level.mg setTopArc(-3); level.mg setBottomArc(-4); level.mg setLeftArc(-5); \
         level.mg setRightArc(-6);" => arcs, Is(0);
    // `r.clientMask` is the entity's, which a spawn leaves alone.
    hide: "self hide(); self spawn(self.origin, self.angles);" => shown, Is(0);
    show: "self show();" => shown, Is(1);
    // Last, what ends the life.
    finishplayerdamage: "self finishPlayerDamage(self, self, 20, 0, \"MOD_FALLING\", \
         \"none\", self.origin, (0, 0, 1), \"none\", 0);"
        => |f| stat(f, 0), By(-20);
    setnormalhealth: "self setNormalHealth(0.5);" => |f| stat(f, 0), Is(50);
    getnormalhealth: "m = spawn(\"script_origin\", self.origin); m.health = 3; \
         level.r = int(self getNormalHealth() * 100 + 0.5) + 1000 * int(m getNormalHealth()); \
         m delete();" => answer, Is(3050);
    allowspectateteam: "self allowSpectateTeam(\"axis\", false);"
        => |f| i32::from(f.level.rt.host.clients[0].no_spectate), Moves;
    cloneplayer: "self clonePlayer(1000);"
        => |f| f.level.rt.host.bodies.entities().count() as i32, By(1);
    suicide: "self suicide();" => fell, Is(1);
    spawn: "self spawn(self.origin, self.angles);" => |f| stat(f, 5), By(1);
    // A spawn frees him, of what his last frame did too.
    freezecontrols: "self freezeControls(true); self pingPlayer(); \
         self shellShock(\"default\", 5);" => held_down, Moves;
    spawn: "self disableWeapon(); self spawn(self.origin, self.angles);" => held_down, Is(0);
    // All seven slots taken, of which the wire has room for six.
    attach: "for (i = self getAttachSize(); i < 7; i++) self attach(level.head, \"tag_\" + i);"
        => attached, Is(6);
    detachall: "self detachAll();" => attached, Is(0);
};

/// How far the view stands off the prone body ([`off_body`]).
fn prone_view(f: &mut Drive) -> i32 {
    let script = f.level.rt.level_field("view");
    let ps = &f.level.players[0].as_ref().unwrap().ps;
    let body = [ps.prone_torso_pitch, ps.prone_direction];
    off_body(script, ps.view_angles, body)
}

fn frozen(f: &mut Drive) -> i32 {
    ps(f, "pm_flags") & pmf::FROZEN as i32
}

fn disabled(f: &mut Drive) -> i32 {
    ps(f, "pm_flags") & wpf::DISABLED as i32
}

/// Everything a script did to him that ends with his life.
fn held_down(f: &mut Drive) -> i32 {
    let flash = ps(f, "eFlags") & vcod_cod2::net::flags::EF_PING;
    frozen(f) | disabled(f) | flash | ps(f, "shellshockDuration")
}

#[test]
fn every_method_the_stock_scripts_call_reaches_the_player() {
    let Some(vm) = super::builtins::set::stock_cod2_scripts() else {
        return;
    };
    let calls = super::builtins::set::BuiltinSet::cod2().method_calls(&vm);
    assert_covered(&calls, ROWS, LEFT_OUT);
    let mut f = fight().unwrap();
    f.face_off();
    // His back to client 1, whom the attack key's round would kill.
    f.aim[0][1] += 180.0;
    f.frames(2);
    (f.level.rt.host).precache_items_for_test(&["mg42_bipod_stand_mp"]);
    run(&mut f, SETUP, ROWS);
}

fn thread(f: &mut Drive, name: &str) {
    let me = f.level.rt.client_entity(0).unwrap();
    f.level.rt.start_thread_for_test(me, name);
}

/// `sd` calls it on a planter.
#[test]
fn a_planter_s_rifle_stays_down_until_enabled() {
    let Some(mut f) = fight() else {
        return;
    };
    let fired = |f: &Drive| {
        let p = f.level.players[0].as_ref().unwrap();
        let rounds: i32 = p.ws.clip.iter().sum();
        (rounds, f.level.combat.missiles.len())
    };
    let gun = |f: &Drive| f.level.players[0].as_ref().unwrap().ws.weapon;
    let (rifle, before) = (gun(&f), fired(&f));
    let src = "down() { self disableWeapon(); } up() { self enableWeapon(); }\n";
    f.level.rt.install_for_test(src);
    thread(&mut f, "down");
    f.frames(20);
    assert_eq!(gun(&f), 0);
    for key in [1, vcod_cod2::pmove::weapon::key::FRAG] {
        f.buttons[0] = key;
        f.frames(10);
        f.buttons[0] = 0;
        f.frames(10);
    }
    assert_eq!(fired(&f), before);
    thread(&mut f, "up");
    f.frames(30);
    assert_eq!(gun(&f), rifle);
    f.buttons[0] = 1;
    f.frames(2);
    assert_eq!(fired(&f).0, before.0 - 1);
}

/// The stock scripts run it on a live player who changes team.
#[test]
fn a_script_suicide_falls_as_any_death() {
    let Some(mut f) = fight() else {
        return;
    };
    f.level.rt.install_for_test(
        "fall() { level.callbackPlayerKilled = ::killed; self suicide(); }
         killed(i, a, d, m, w, v, h, offset, duration) {
             self.sessionstate = \"dead\";
             level.fall = duration;
         }\n",
    );
    f.level.rt.host.cod2_mut().clients[0].flags |= super::cod2_cmds::FL_GODMODE;
    f.aim[0] = [0.0, 270.0];
    f.frame();
    thread(&mut f, "fall");
    f.frame();
    let p = f.level.players[0].as_ref().unwrap();
    assert_eq!(p.ps.pm_type, pm_type::DEAD);
    assert_eq!(p.ps.flinch_yaw, 0, "no blow to flinch from");
    let legs = p.ps.legs_anim & !vcod_cod2::weapon::ANIM_TOGGLEBIT;
    let deaths = super::builtins::cod2::death_choices(&f.level.rt.host, 0);
    let drawn = deaths.iter().find(|a| a.0 == legs);
    let (_, duration) = *drawn.expect("the body in a death anim");
    assert!(duration > 0);
    let fall = f.level.rt.level_field("fall");
    assert_eq!(fall, vcod_gsc::Value::Int(duration));
}
