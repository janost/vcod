//! What each player method of the stock CoD4 scripts does to its player,
//! on `war` at mp_crash (`game::player_methods`). Needs `COD4_DIR`; without
//! it every test passes.

use vcod_cod4::net::fields::CLIENT_STATE;
use vcod_cod4::pmove::{button, pm_type, pmf, weapon::wf};
use vcod_cod4::ps_word as ps;

use crate::game::cod4::level::Cod4Level;
use crate::game::player_methods::Want::{By, Is, Moves};
use crate::game::player_methods::{
    Players, Row, answer, assert_covered, off_body, rows, run, sent,
};
use crate::game::script::ScriptRuntime;

use super::*;

/// The methods the stock scripts call that have no row, with why.
const LEFT_OUT: &[(&str, &str)] = &[
    (
        "clearalltextafterhudelem cleartargetent destroy fadeovertime moveovertime scaleovertime \
         setplayernamestring setpulsefx setshader settargetent settenthstimer settext settimer \
         setvalue setwaypoint",
        "a hud element's",
    ),
    (
        "cleargoalyaw cleartargetyaw clearturrettarget fireweapon setdamagestage setgoalyaw \
         setmaxpitchroll setneargoalnotifydist setspeed settargetyaw setturningability \
         setturrettargetent setturrettargetvec setvehgoalpos setvehweapon setyawspeed",
        "a helicopter's: hardpoint_tests",
    ),
    (
        "damageconetrace delete detonate itemweaponsetammo movegravity moveto movez notsolid \
         physicslaunch placespawnpoint rotatepitch rotateroll rotateto rotatevelocity rotateyaw \
         setcandamage showpart sightconetrace solid",
        "called on the scripts' own entities, never on a player",
    ),
    (
        "clientclaimtrigger clientreleasetrigger istouching releaseclaimedtrigger sethintstring \
         setteamfortrigger",
        "a trigger's: use_key and builtins::cod2_trigger have the tests",
    ),
    ("getcorpseanim isragdoll startragdoll", "a corpse's"),
    ("isonladder", "wants a ladder: cod4_combat's own test"),
    ("ismantling", "wants a wall: cod4_combat's own test"),
    ("radiusdamage", "the blast walk's: game::cod4::radius"),
    (
        "buttonpressed devaddpitch devaddroll devaddyaw playrumbleonentity stoprumble logstring",
        "empty on retail's dedicated server",
    ),
];

struct Two {
    level: Cod4Level,
    now: i32,
}

impl Players for Two {
    fn rt(&mut self) -> &mut ScriptRuntime {
        &mut self.level.rt
    }

    fn frame(&mut self, keys: i32) {
        self.now += FRAME_MS;
        for (slot, buttons) in [(0, keys as u32), (1, 0)] {
            let ps = self.level.pm_state(slot).unwrap();
            let cmd = UserCmd {
                server_time: self.now,
                buttons,
                angles: vcod_cod4::net::conn::cmd_angles(ps.view_angles, ps.delta_angles),
                weapon: ps.weapon as u8,
                offhand: ps.off_hand_index as u8,
                ..Default::default()
            };
            self.level.client_think(slot, &cmd);
        }
        self.level.run_frame(self.now);
    }
}

fn word(t: &mut Two, w: usize) -> i32 {
    t.level.playerstate(0).unwrap().word(w) as i32
}

fn float(t: &mut Two, w: usize) -> f32 {
    f32::from_bits(word(t, w) as u32)
}

/// The speed scale in hundredths, then the perks of his client state and of his playerstate.
fn kept(t: &mut Two) -> i32 {
    let scale = (float(t, ps!("moveSpeedScaleMultiplier")) * 100.0) as i32;
    let cs = t.level.client_state(0).0[vcod_cod4::net::delta::cs_word("perks")] as i32;
    scale * 100 + cs * 10 + word(t, ps!("perks"))
}

fn guid(t: &Two) -> String {
    t.level.rt.host.cod4().clients[0].guid.clone()
}

fn stat(t: &mut Two, k: usize) -> i32 {
    t.level.playerstate(0).unwrap().stats[k]
}

/// A word of client 0's body as the others are sent it.
fn body(t: &mut Two, name: &str) -> i32 {
    let e = t.level.entities().remove(&0).expect("client 0's body");
    let table = EntityState::table(e.etype());
    e.0[table.iter().find(|f| f.name == name).unwrap().word()] as i32
}

/// The temp entities of `event` with a parm at client 0's feet.
fn heard(t: &mut Two, event: &str) -> i32 {
    let names = vcod_cod4::net::events::EVENT_NAMES;
    let event = names.iter().position(|n| *n == event).unwrap() as u32;
    let at = t.level.pm_state(0).unwrap().origin;
    let parm = |e: &EntityState| {
        let table = EntityState::table(e.etype());
        e.0[table.iter().find(|f| f.name == "eventParm").unwrap().word()]
    };
    (t.level.entities().values())
        .filter(|e| e.etype() == 17 + event && parm(e) > 0)
        .filter(|e| glam::Vec3::from(e.origin()).distance(at) < 2.0)
        .count() as i32
}

/// What `viewer`'s snapshot holds.
fn seen(t: &mut Two, viewer: usize) -> Vec<EntityState> {
    let world = t.level.world_round();
    t.level.client_entities(viewer, &world)
}

/// Whether client 1 sees client 0's body.
fn shown(t: &mut Two) -> i32 {
    i32::from(seen(t, 1).iter().any(|e| e.number() == 0))
}

/// Whether client 1 sees client 0's body in a killcam of this frame.
fn replayed(t: &mut Two) -> i32 {
    let at = Some(t.level.level_time());
    t.level.players[1].as_mut().unwrap().killcam_at = at;
    let shown = shown(t);
    t.level.players[1].as_mut().unwrap().killcam_at = None;
    shown
}

/// `level.hold` in client 0's snapshot, and twice that in client 1's.
fn held_seen(t: &mut Two) -> i32 {
    let vcod_gsc::Value::Entity(hold) = t.level.rt.level_field("hold") else {
        return -1;
    };
    let sees = |t: &mut Two, v| i32::from(seen(t, v).iter().any(|e| e.number() == hold.0));
    sees(t, 0) + 2 * sees(t, 1)
}

/// The sounds at client 0's feet in his snapshot, and ten times those in client 1's.
fn sounds(t: &mut Two) -> i32 {
    let at = t.level.pm_state(0).unwrap().origin;
    let mut near = |v| {
        let near = |e: &&EntityState| glam::Vec3::from(e.origin()).distance(at) < 2.0;
        let sound = |e: &&EntityState| e.etype() == 17 + 3;
        seen(t, v).iter().filter(near).filter(sound).count() as i32
    };
    near(0) + 10 * near(1)
}

/// Whether client 0's playerstate ring holds `EV_PLAY_FX_ON_TAG`.
fn fx_on_him(t: &mut Two) -> i32 {
    let ps = t.level.pm_state(0).unwrap();
    i32::from(ps.events.contains(&56))
}

/// The outer and the inner radius of the `physicsJolt` client 0 is sent, as `outer * 1000 + inner`,
/// while its force is the least there is.
fn jolted(t: &mut Two) -> i32 {
    let jolt = seen(t, 0).into_iter().find(|e| e.etype() == 17 + 59);
    jolt.map_or(-1, |e| {
        let table = EntityState::table(e.etype());
        let word = |name: &str| e.0[table.iter().find(|f| f.name == name).unwrap().word()];
        let [inner, x, y] = [0, 1, 2].map(|k| word(&format!("lerp.u.anonymous.data[{k}]")));
        assert_eq!((x, y), (f32::MIN_POSITIVE.to_bits(), 0), "a zero force");
        word("eventParm") as i32 * 1000 + f32::from_bits(inner) as i32
    })
}

/// How many parts of `level.hold` the wire hides.
fn hidden_parts(t: &mut Two) -> i32 {
    let vcod_gsc::Value::Entity(hold) = t.level.rt.level_field("hold") else {
        return -1;
    };
    let Some(e) = t.level.entities().remove(&hold.0) else {
        return -1;
    };
    let table = EntityState::table(e.etype());
    let words = table.iter().filter(|f| f.name.starts_with("partBits"));
    words.map(|f| e.0[f.word()].count_ones() as i32).sum()
}

/// Whether the ambient configstring fades out two seconds from now.
fn ambient_ends(t: &mut Two) -> i32 {
    let slot = t.level.rt.host.profile.spawn.ambient_slot;
    i32::from(t.level.rt.host.configstrings[slot] == format!("t\\{}", t.now - FRAME_MS + 2000))
}

fn guns(t: &mut Two) -> i32 {
    t.level
        .pm_state(0)
        .unwrap()
        .weapons
        .iter()
        .map(|w| w.count_ones())
        .sum::<u32>() as i32
}

/// The weapons client 0 holds of `inventoryType` 0.
fn primaries(t: &mut Two) -> i32 {
    let c4 = t.level.rt.host.cod4();
    let held = c4.clients[0].loadout.held();
    held.filter(|&w| c4.table.defs[w].inventory_type == 0)
        .count() as i32
}

/// The reserve and the clip of the weapon in client 0's hands.
fn rounds(t: &mut Two) -> (i32, i32) {
    let ps = t.level.pm_state(0).unwrap();
    let def = &t.level.rt.host.cod4().table.defs[ps.weapon as usize];
    (ps.ammo[def.ammo_slot], ps.ammoclip[def.clip_slot])
}

fn roster(t: &mut Two, name: &str) -> i32 {
    let at = cs_word(name);
    t.level.client_state(0).0[at] as i32
}

fn attached(t: &mut Two) -> i32 {
    (0..6)
        .filter(|&k| {
            let at = vcod_cod4::net::delta::word_at(&CLIENT_STATE, "attachModelIndex", k);
            t.level.client_state(0).0[at] != 0
        })
        .count() as i32
}

/// Whether a corpse lies in one of client 0's death anims.
fn fell(t: &mut Two) -> i32 {
    let p = &crate::game::cod4::COD4_HOST_PROTO;
    let host = &t.level.rt.host;
    let deaths = crate::game::builtins::cod4_combat::death_choices(host, 0);
    let legs: Vec<u32> = (host.bodies.entities())
        .map(|(_, e)| e.field_i32(p, "legsAnim") as u32 & 0x1ff)
        .collect();
    i32::from((legs.iter()).any(|l| deaths.iter().any(|d| d.legs_anim & 0x1ff == *l)))
}

/// `level.<name>` against weapon number `n`'s name.
fn named(t: &mut Two, name: &str, n: usize) -> i32 {
    let want = t.level.rt.host.cod4().table.get(n).unwrap().name.clone();
    i32::from(t.level.rt.level_field_str(name) == want)
}

fn frozen(t: &mut Two) -> i32 {
    word(t, ps!("pm_flags")) & pmf::FROZEN as i32
}

fn disabled(t: &mut Two) -> i32 {
    word(t, ps!("weapFlags")) & wf::DISABLED as i32
}

fn sighted(t: &mut Two) -> i32 {
    word(t, ps!("pm_flags")) & pmf::SIGHT as i32
}

/// What `allowADS`, `allowSprint` and `allowJump` bar.
fn barred(t: &mut Two) -> i32 {
    word(t, ps!("weapFlags")) & wf::NO_ADS as i32
        | word(t, ps!("pm_flags")) & (pmf::NO_SPRINT | pmf::NO_JUMP) as i32
}

/// Everything a script did to him that ends with his life.
fn held_down(t: &mut Two) -> i32 {
    let flash = word(t, ps!("eFlags")) & 0x40_0000;
    frozen(t) | disabled(t) | barred(t) | flash | word(t, ps!("shellshockDuration"))
}

/// Height over `level.at` * 10000 + yaw * 10 + `pm_type`.
fn stands(t: &mut Two) -> i32 {
    let vcod_gsc::Value::Vector(at) = t.level.rt.level_field("at") else {
        return -1;
    };
    let ps = t.level.pm_state(0).unwrap();
    let up = (ps.origin.z - at[2]).round() as i32;
    up * 10_000 + ps.view_angles[1].round() as i32 * 10 + word(t, ps!("pm_type"))
}

/// Whether the vote's four configstrings read `want`.
fn vote(t: &mut Two, want: &str) -> i32 {
    i32::from(t.level.rt.host.configstrings[13..=16].join("|") == want)
}

fn winner(t: &mut Two) -> i32 {
    let text = t.level.rt.host.configstrings[19].strip_prefix("\\winner\\");
    text.unwrap().parse().unwrap()
}

/// `spreadOverrideState` and `spreadOverride`, two digits.
fn spread(t: &mut Two) -> i32 {
    word(t, ps!("spreadOverrideState")) * 100 + word(t, ps!("spreadOverride"))
}

const SETUP: &str = "level.gun = self getCurrentWeapon(); level.body = self.model;";

/// How far the view stands off the prone body ([`off_body`]).
fn prone_view(t: &mut Two) -> i32 {
    let script = t.level.rt.level_field("view");
    let ps = t.level.pm_state(0).unwrap();
    let body = [ps.prone_torso_pitch, ps.prone_direction];
    off_body(script, ps.view_angles, body)
}

const ROWS: &[Row<Two>] = rows! {
    getentitynumber: "level.r = self getEntityNumber();" => answer, Is(0);
    getguid: "level.guid = self getGuid();"
        => |t| i32::from(t.level.rt.level_field_str("guid") == guid(t)), Is(1);
    getxuid: "level.r = self getXuid();" => answer, Is(0);
    getorigin: "level.r = distance(self getOrigin(), self.origin) < 1;" => answer, Is(1);
    geteye: "eye = self getEye(); level.r = int(eye[2] - self.origin[2] + 0.5);" => answer, Is(40);
    gettagorigin: "level.r = distance(self getTagOrigin(\"j_head\"), self getEye()) < 20;"
        => answer, Is(1);
    gettagangles: "level.r = isDefined(self getTagAngles(\"j_head\"));" => answer, Is(1);
    getplayerangles: "self setPlayerAngles((0, 100, 0)); a = self getPlayerAngles(); \
         level.r = int(a[1] + 0.5);" => answer, Is(100);
    playerads [button::ADS_MODE]: "level.r = int(self playerADS() * 100);" => answer, Is(100);
    getvelocity: "level.r = length(self getVelocity()) < 1;" => answer, Is(1);
    isonground: "level.r = self isOnGround();" => answer, Is(1);
    getstance: "level.r = self getStance() == \"stand\";" => answer, Is(1);
    getstance [button::CROUCH]: "level.r = self getStance() == \"crouch\";" => answer, Is(1);
    getstance [button::PRONE]: "level.r = self getStance() == \"prone\";" => answer, Is(1);
    attackbuttonpressed [button::ATTACK]: "level.r = self attackButtonPressed();" => answer, Is(1);
    usebuttonpressed [button::USE_RELOAD]: "level.r = self useButtonPressed();" => answer, Is(1);
    meleebuttonpressed [button::MELEE]: "level.r = self meleeButtonPressed();" => answer, Is(1);
    fragbuttonpressed [button::FRAG]: "level.r = self fragButtonPressed();" => answer, Is(1);
    secondaryoffhandbuttonpressed [button::SMOKE]: "level.r = self secondaryOffhandButtonPressed();"
        => answer, Is(1);
    // The commands.
    closemenu: "self closeMenu();" => |t| sent(t, "u"), By(1);
    closeingamemenu: "self closeInGameMenu();" => |t| sent(t, "L"), By(1);
    openmenu: "self openMenu(game[\"menu_team\"]);" => |t| sent(t, "t "), By(1);
    setclientdvar: "self setClientDvar(\"x\", 1);" => |t| sent(t, "v x"), By(1);
    setclientdvars: "self setClientDvars(\"x\", 1, \"y\", 2);" => |t| sent(t, "v x"), By(1);
    iprintln: "self iprintln(\"x\");" => |t| sent(t, ""), By(1);
    iprintlnbold: "self iprintlnBold(\"x\");" => |t| sent(t, ""), By(1);
    sayall: "self sayAll(\"x\");" => |t| sent(t, ""), By(1);
    sayteam: "self sayTeam(\"x\");" => |t| sent(t, ""), By(1);
    updatescores: "self updateScores();" => |t| sent(t, "H "), By(1);
    updatedmscores: "self updateDMScores();" => |t| sent(t, "I "), By(2);
    showscoreboard: "self showScoreboard();" => |t| sent(t, "b 2 0 0 "), By(1);
    playlocalsound: "self playLocalSound(\"mp_bomb_plant\");" => |t| sent(t, "s "), By(1);
    stoplocalsound: "self stopLocalSound(\"mp_bomb_plant\", 2);" => |t| sent(t, "k "), By(1);
    switchtoweapon: "self switchToWeapon(level.gun);" => |t| sent(t, "a "), By(1);
    switchtooffhand: "self switchToOffhand(\"frag_grenade_mp\");" => |t| sent(t, "C "), By(1);
    setstat: "self setStat(3100, 7);" => |t| sent(t, "N 3100 7"), By(1);
    getstat: "level.r = self getStat(3100);" => answer, Is(7);
    // The body and what hangs on it.
    playsound: "self playSound(\"mp_bomb_plant\");" => |t| heard(t, "EV_SOUND_ALIAS"), By(1);
    playsoundasmaster: "self playSoundAsMaster(\"mp_bomb_plant\");"
        => |t| heard(t, "EV_SOUND_ALIAS_AS_MASTER"), By(1);
    playsoundtoteam: "self playSoundToTeam(\"mp_bomb_plant\", \"allies\");"
        => |t| heard(t, "EV_SOUND_ALIAS"), By(1);
    playsoundtoplayer: "self playSoundToPlayer(\"mp_bomb_plant\", self);" => sounds, By(1);
    playfxontag: "playFxOnTag(1, self, \"J_Head\");" => fx_on_him, Is(1);
    hide: "self hide();" => shown, Is(0);
    // `r.broadcastTime` goes ahead of the mask, 300 ms past the loop too, but not in a killcam.
    playloopsound: "self playLoopSound(\"mp_bomb_plant\");"
        => |t| shown(t) + 10 * replayed(t), Is(1);
    stoploopsound [button::USE_RELOAD]: "self stopLoopSound();" => shown, By(0);
    showtoplayer: "self showToPlayer(self);" => shown, By(0);
    showtoplayer: "self showToPlayer(getEntArray(\"player\", \"classname\")[1]);" => shown, Is(1);
    showtoplayer: "level.hold = spawn(\"script_model\", self.origin); \
         level.hold setModel(level.body); level.hold hide(); level.hold showToPlayer(self);"
        => held_seen, Is(1);
    show: "level.hold show();" => held_seen, Is(3);
    linkto: "level.hold delete(); level.hold = spawn(\"script_origin\", (0, 0, 0)); \
         level.hold linkTo(self, \"J_Spine4\", (0, 0, 0), (0, 0, 0));"
        => |t| t.level.rt.host.links.tagged().count() as i32, By(1);
    linkto: "level.r = distance(level.hold.origin, self getTagOrigin(\"j_spine4\")) < 1; \
         level.hold.origin = self.origin + (0, 0, 100); \
         level.hold linkTo(self, \"j_spine4\");" => answer, Is(1);
    linkto: "level.r = int(level.hold.origin[2] - self.origin[2] + 0.5); level.hold delete();"
        => answer, Is(100);
    pingplayer: "self pingPlayer();" => |t| body(t, "lerp.eFlags") & 0x40_0000, Is(0x40_0000);
    getattachsize: "level.r = self getAttachSize();"
        => |t| i32::from(answer(t) == attached(t)), Is(1);
    getattachmodelname: "level.head = self getAttachModelName(0); level.r = level.head != \"\";"
        => answer, Is(1);
    getattachtagname: "level.tag = self getAttachTagName(0); level.r = isDefined(level.tag);"
        => answer, Is(1);
    detach: "self detach(level.head, level.tag);" => attached, By(-1);
    attach: "self attach(level.head, level.tag);" => attached, By(1);
    setmodel: "self setModel(getWeaponModel(level.gun));" => |t| roster(t, "modelindex"), Moves;
    setviewmodel: "self setModel(level.body); self setViewModel(getWeaponModel(level.gun));"
        => |t| word(t, ps!("viewmodelIndex")), Moves;
    setrank: "self setRank(7);" => |t| roster(t, "rank"), Is(7);
    // The playerstate.
    clearperks: "self clearPerks();" => |t| word(t, ps!("perks")), Is(0);
    setperk: "self setPerk(\"specialty_fastreload\");" => |t| word(t, ps!("perks")), Moves;
    hasperk: "level.r = self hasPerk(\"specialty_fastreload\");" => answer, Is(1);
    beginlocationselection: "self beginLocationSelection(\"map_artillery_selector\", 500);"
        => |t| word(t, ps!("locationSelectionInfo")), Moves;
    endlocationselection: "self endLocationSelection();"
        => |t| word(t, ps!("locationSelectionInfo")), Is(0);
    setdepthoffield: "self setDepthOfField(0, 128, 512, 4000, 6, 1.8);"
        => |t| float(t, ps!("dofFarEnd")) as i32, Is(4000);
    setviewmodeldepthoffield: "self setViewModelDepthOfField(2, 9);"
        => |t| (float(t, ps!("dofViewmodelStart")) * 10.0 + float(t, ps!("dofViewmodelEnd"))) as i32,
        Is(29);
    setviewmodeldepthoffield: "self setViewModelDepthOfField(9, 9);"
        => |t| (float(t, ps!("dofViewmodelStart")) * 10.0 + float(t, ps!("dofViewmodelEnd"))) as i32,
        Is(0);
    setspreadoverride: "self setSpreadOverride(63);" => spread, Is(263);
    // The next cmds close the spread and end the state.
    resetspreadoverride: "self resetSpreadOverride();"
        => |t| i32::from(float(t, ps!("aimSpreadScale")) > 200.0 && spread(t) == 163), Is(1);
    setmovespeedscale: "self setMoveSpeedScale(0.5);"
        => |t| (float(t, ps!("moveSpeedScaleMultiplier")) * 100.0) as i32, Is(50);
    setactionslot: "self setActionSlot(4, \"weapon\", level.gun);"
        => |t| word(t, ps!("actionSlotType[3]")), Is(1);
    setoffhandsecondaryclass: "self setOffhandSecondaryClass(\"flash\");"
        => |t| word(t, ps!("offhandSecondary")), Is(1);
    // What holds him.
    linkto: "level.hold = spawn(\"script_origin\", self.origin); self linkTo(level.hold);"
        => |t| word(t, ps!("pm_type")), Is(pm_type::NORMAL_LINKED);
    unlink: "self unlink(); level.hold delete();"
        => |t| word(t, ps!("pm_type")), Is(pm_type::NORMAL);
    freezecontrols: "self freezeControls(true);" => frozen, Is(pmf::FROZEN as i32);
    freezecontrols: "self freezeControls(false);" => frozen, Is(0);
    disableweapons: "self disableWeapons();" => disabled, Is(wf::DISABLED as i32);
    enableweapons: "self enableWeapons();" => disabled, Is(0);
    allowads [button::ADS_MODE]: "self allowADS(false);" => sighted, Is(0);
    playerads [button::ADS_MODE]: "level.r = int(self playerADS() * 100); self allowADS(true);"
        => answer, Is(0);
    allowsprint: "self allowSprint(false);" => barred, Is(pmf::NO_SPRINT as i32);
    allowjump: "self allowSprint(true); self allowJump(false);" => barred, Is(pmf::NO_JUMP as i32);
    allowjump: "self allowJump(true);" => barred, Is(0);
    shellshock: "self shellShock(\"flashbang\", 2);"
        => |t| word(t, ps!("shellshockDuration")), Is(2000);
    stopshellshock: "self stopShellShock();" => |t| word(t, ps!("shellshockDuration")), Is(0);
    // The weapons, the rifle in hand.
    setspawnweapon: "self setSpawnWeapon(level.gun);" => |t| sent(t, "a "), By(1);
    getcurrentweapon: "level.held = self getCurrentWeapon();"
        => |t| { let held = word(t, ps!("weapon")); named(t, "held", held as usize) }, Is(1);
    getweaponslist: "list = self getWeaponsList(); level.r = list.size;"
        => |t| i32::from(answer(t) == guns(t)), Is(1);
    getweaponslistprimaries: "level.r = self getWeaponsListPrimaries().size;"
        => |t| i32::from(answer(t) == primaries(t)), Is(1);
    weapontype: "level.r = weaponType(\"frag_grenade_mp\") == \"grenade\";" => answer, Is(1);
    weaponisboltaction: "level.r = weaponIsBoltAction(\"m40a3_mp\") \
         + 2 * weaponIsBoltAction(\"m16_mp\");" => answer, Is(1);
    weaponissemiauto: "level.r = weaponIsSemiAuto(\"m14_mp\") \
         + 2 * weaponIsSemiAuto(\"m16_mp\");" => answer, Is(1);
    setweaponammostock: "self setWeaponAmmoStock(level.gun, 11);" => |t| rounds(t).0, Is(11);
    getweaponammostock: "level.r = self getWeaponAmmoStock(level.gun);" => answer, Is(11);
    setweaponammoclip: "self setWeaponAmmoClip(level.gun, 7);" => |t| rounds(t).1, Is(7);
    getweaponammoclip: "level.r = self getWeaponAmmoClip(level.gun);" => answer, Is(7);
    getfractionmaxammo: "f = self getFractionMaxAmmo(level.gun) * weaponMaxAmmo(level.gun); \
         level.r = (f > 10.99 && f < 11.01) + int(self getFractionMaxAmmo(\"nosuch_mp\"));"
        => answer, Is(2);
    getfractionstartammo: "level.r = int(self getFractionStartAmmo(level.gun) * weaponStartAmmo(level.gun) + 0.5) \
         + 1000 * int(self getFractionStartAmmo(\"nosuch_mp\"));" => answer, Is(1011);
    getammocount: "level.r = self getAmmoCount(level.gun);" => answer, Is(18);
    anyammoforweaponmodes: "level.r = self anyAmmoForWeaponModes(level.gun);" => answer, Is(1);
    givemaxammo: "self giveMaxAmmo(level.gun);" => |t| rounds(t).0, Moves;
    givestartammo: "self setWeaponAmmoClip(level.gun, 1); self giveStartAmmo(level.gun);"
        => |t| rounds(t).1, Moves;
    giveweapon: "self giveWeapon(\"uzi_mp\");" => guns, By(1);
    hasweapon: "level.r = self hasWeapon(\"uzi_mp\");" => answer, Is(1);
    dropitem: "self dropItem(\"uzi_mp\");" => guns, By(-1);
    takeweapon: "self takeWeapon(\"frag_grenade_mp\");" => guns, By(-1);
    takeallweapons: "self takeAllWeapons();" => guns, Is(0);
    // It takes this frame's hits their feedback, and no more (cod4-gsc.md 9.5).
    viewkick: "self finishPlayerDamage(self, self, 20, 0, \"MOD_FALLING\", \"none\", self.origin, \
         (0, 0, 1), \"none\", 0); self viewKick(40, self.origin + (100, 0, 0));"
        => |t| word(t, ps!("damageEvent")), By(0);
    finishplayerdamage: "self finishPlayerDamage(self, self, 20, 0, \"MOD_FALLING\", \"none\", \
         self.origin, (0, 0, 1), \"none\", 0); self.health = 100;" => |t| word(t, ps!("damageEvent")), By(1);
    setplayerangles [button::PRONE]:
        "self setPlayerAngles((60, self.angles[1] + 180, 0)); level.view = self getPlayerAngles();"
        => prone_view, Is(85_045);
    // The mark on the same tag is where retail's own link puts one.
    linkto: "level.at = self.origin; level.hold = spawn(\"script_model\", self.origin + (0, 0, 200)); \
         level.hold setModel(level.body); level.hold.angles = (10, 30, 5); \
         level.mark = spawn(\"script_origin\", (0, 0, 0)); \
         level.mark linkTo(level.hold, \"j_head\", (5, 7, 11), (0, 0, 0)); \
         self linkTo(level.hold, \"j_head\", (5, 7, 11), (0, 90, 0));"
        => |t| word(t, ps!("pm_type")), Is(pm_type::NORMAL_LINKED);
    linkto: "level.r = distance(self.origin, level.mark.origin) < 0.01 \
         && distance(self.origin, level.hold.origin) > 50; \
         self unlink(); self setOrigin(level.at); level.mark delete();" => answer, Is(1);
    hidepart: "level.hold hidePart(\"j_head\"); level.hold hidePart(\"j_spine4\");"
        => hidden_parts, Is(2);
    showallparts: "level.hold showAllParts();" => hidden_parts, Is(0);
    // The level's, on no player.
    physicsjolt: "level.hold delete(); physicsJolt(self.origin, 100, 50, (0, 0, 0));"
        => jolted, Is(100_050);
    vectorlerp: "level.r = distance(vectorLerp((1, 2, 3), (11, -8, 1003), 0.3), (4, -1, 303)) < 0.01;"
        => answer, Is(1);
    vectorfromlinetopoint: "v = vectorFromLineToPoint((0, 0, 5), (10, 0, 5), (40, 3, 1)); \
         level.r = distance(v, (0, 3, -4)) < 0.01;" => answer, Is(1);
    soundexists: "level.r = soundExists(\"MP_bomb_plant\") + 2 * soundExists(\"nosuch_alias\");"
        => answer, Is(1);
    // The lines a retail server sends for the same calls (cod4-gsc.md 9.5.3).
    setreverb: "self setReverb(\"snd_enveffectsprio_level\", \"cave\", 0.3, 0.123456789, 2);"
        => |t| sent(t, "r 1 \"cave\" 0.3 0.123457 2"), By(1);
    setchannelvolumes: "self setChannelVolumes(\"snd_channelvolprio_shellshock\", \"nosuch\", 0.1);"
        => |t| sent(t, "E 3 0 0.1"), By(1);
    deactivatereverb: "self deactivateReverb(\"snd_enveffectsprio_level\", 0.1); \
         self deactivateChannelVolumes(\"snd_channelvolprio_pain\");" => |t| sent(t, ""), By(0);
    setvotestring: "setDvar(\"sv_serverid\", 16); setVoteString(\"again\");"
        => |t| vote(t, "0 16|again|0|0"), Is(1);
    setvotetime: "setVoteTime(12345);" => |t| vote(t, "12345 16|again|0|0"), Is(1);
    setvotenocount: "setVoteYesCount(7); setVoteNoCount(9);"
        => |t| vote(t, "12345 16|again|7|9"), Is(1);
    setwinningteam: "setWinningTeam(\"allies\");" => winner, Is(-2);
    setwinningplayer: "setWinningPlayer(self);" => winner, Is(1);
    distance2d: "level.r = int(distance2D((0, 0, 50), (30, 40, 0)));" => answer, Is(50);
    ambientstop: "ambientStop(2);" => ambient_ends, Is(1);
    getpartname: "m = \"body_mp_usmc_assault\"; level.r = 100 * getNumParts(m) \
         + 10 * getNumParts(\"nosuch_model\") + (getPartName(m, 23) == \"j_spine4\");"
        => answer, Is(5121);
    // What goes ahead of a spawn ends with the old life, what follows acts on the new one.
    spawn: "level.at = self.origin; level.hold = spawn(\"script_origin\", level.at); \
         self setPlayerAngles((0, 40, 0)); self setOrigin(level.at + (0, 0, 90)); \
         self linkTo(level.hold); self spawn(level.at, (0, 60, 0));" => stands, Is(600);
    spawn: "self spawn(level.at, (0, 60, 0)); self setPlayerAngles((0, 123, 0)); \
         self setOrigin(level.at + (0, 0, 90)); self linkTo(level.hold);" => stands, Is(911_231);
    unlink: "self unlink(); level.hold delete();"
        => |t| word(t, ps!("pm_type")), Is(pm_type::NORMAL);
    // A spot's pitch is the view's too (`SetClientViewAngle`, 0x80a77f6).
    spawn: "self spawn(self.origin, (20, 60, 0));"
        => |t| float(t, ps!(3 "viewangles")[0]).round() as i32, Is(20);
    // The session keeps the speed scale and the client state's perks.
    spawn: "self setPerk(\"specialty_fastreload\"); self setMoveSpeedScale(0.25); \
         self spawn(self.origin, self.angles);" => kept, Is(2540);
    // `r.clientMask` is the entity's, which a spawn leaves alone.
    hide: "self hide(); self spawn(self.origin, self.angles);" => shown, Is(0);
    show: "self show();" => shown, Is(1);
    // Last, what ends the life.
    finishplayerdamage: "self finishPlayerDamage(self, self, 20, 0, \"MOD_FALLING\", \
         \"none\", self.origin, (0, 0, 1), \"none\", 0);"
        => |t| stat(t, 0), By(-20);
    getnormalhealth: "m = spawn(\"script_origin\", self.origin); m.health = 3; \
         level.r = int(self getNormalHealth() * 100 + 0.5) + 1000 * int(m getNormalHealth()); \
         m delete();" => answer, Is(3080);
    setnormalhealth: "self setNormalHealth(0.5);" => |t| stat(t, 0), Is(50);
    // What moves him leaves his velocity to his next cmd.
    setorigin: "level.hold = spawn(\"script_origin\", self.origin); \
         self finishPlayerDamage(self, self, 20, 0, \"MOD_RIFLE_BULLET\", \"none\", self.origin, \
         (1, 0, 0), \"none\", 0); self setOrigin(self.origin); self linkTo(level.hold); \
         self unlink(); level.hold delete();" => |t| float(t, ps!("velocity[0]")) as i32, Is(24);
    allowspectateteam: "self allowSpectateTeam(\"axis\", true);"
        => |t| i32::from(t.level.rt.host.clients[0].no_spectate) & 2, Is(0);
    cloneplayer: "self clonePlayer(1000);"
        => |t| t.level.rt.host.bodies.entities().count() as i32, By(1);
    suicide: "self suicide();" => fell, Is(1);
    spawn: "self.sessionstate = \"playing\"; self spawn(self.origin, self.angles);"
        => |t| stat(t, 4), By(1);
    // His contents go as the killed callback returns.
    suicide [button::CROUCH]: "a = self.origin + (-20, 0, 30); b = self.origin + (20, 0, 30); \
         level.r = 10 * sightTracePassed(a, b, 1, undefined); self suicide(); \
         level.r += sightTracePassed(a, b, 1, undefined);" => answer, Is(1);
    spawn: "self spawn(self.origin, self.angles);" => |t| stat(t, 4), By(1);
    // A spawn frees him, of what his last frame did too.
    freezecontrols: "self freezeControls(true); self pingPlayer(); \
         self shellShock(\"flashbang\", 5); self allowADS(false); self allowSprint(false); \
         self allowJump(false);" => held_down, Moves;
    spawn: "self disableWeapons(); self spawn(self.origin, self.angles);" => held_down, Is(0);
    // All nineteen slots taken, of which the wire has room for six.
    attach: "for (i = self getAttachSize(); i < 19; i++) self attach(level.head, \"tag_\" + i);"
        => attached, Is(6);
    detachall: "self detachAll();" => attached, Is(0);
};

#[test]
fn every_method_the_stock_scripts_call_reaches_the_player() {
    let Some(vm) = crate::game::cod4::census::base_scripts() else {
        return;
    };
    let calls = crate::game::builtins::set::BuiltinSet::cod4().method_calls(&vm);
    assert_covered(&calls, ROWS, LEFT_OUT);
    let (mut sv, mut probes, mut now) = super::vote_tests::two_playing().unwrap();
    // Past the prematch, which holds the two.
    super::vote_tests::run_ms(&mut sv, &mut probes, &mut now, 20_000);
    let level = sv.game.level.take().unwrap();
    let now = level.level_time();
    run(&mut Two { level, now }, SETUP, ROWS);
}

/// The icons' places among `war`'s on mp_crash: the two friend icons, then the quick messages'.
#[test]
fn a_head_icon_reaches_the_other_players() {
    let Some((mut sv, mut probes, mut now)) = super::vote_tests::two_playing() else {
        return;
    };
    super::vote_tests::run_ms(&mut sv, &mut probes, &mut now, 20_000);
    let level = sv.game.level.take().unwrap();
    let now = level.level_time();
    let mut t = Two { level, now };
    let he = t.level.rt.client_entity(0).unwrap();
    for (k, (icon, team, want)) in [
        ("headicon_american", "allies", (1, 2)),
        ("talkingicon", "axis", (3, 1)),
        ("", "none", (0, 0)),
    ]
    .into_iter()
    .enumerate()
    {
        let src =
            format!("wear{k}() {{ self.headicon = \"{icon}\"; self.headiconteam = \"{team}\"; }}");
        t.level.rt.install_for_test(&src);
        t.level.rt.start_thread_for_test(he, &format!("wear{k}"));
        t.frame(0);
        let sent = seen(&mut t, 1);
        let e = sent.iter().find(|e| e.number() == 0).expect("his body");
        let words = ["iHeadIcon", "iHeadIconTeam"].map(|n| {
            let table = EntityState::table(e.etype());
            e.0[table.iter().find(|f| f.name == n).unwrap().word()]
        });
        assert_eq!((words[0], words[1]), want, "{icon:?}");
    }
}
