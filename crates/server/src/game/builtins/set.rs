//! The builtins one game version answers, from `tools/re/dump_builtins.py` over the game modules
//! (object model doc 9). A call to a name retail's tables lack is a script compile error that drops
//! the level, so `ScriptRuntime::load_from` refuses such a closure. No version drops a name of the
//! one before it: each later list holds only what that version adds.

use std::collections::HashMap;
use std::sync::OnceLock;

use vcod_common::game::Game;
use vcod_common::net::protocol::Cod1Wire;
use vcod_gsc::Vm;
use vcod_gsc::bytecode::Op;

use super::Builtin;

/// One version's builtins by folded name: function, method (any of the per-class tables) and vcod's
/// handler. A listed name without a handler compiles and fails when a thread reaches it.
pub struct BuiltinSet {
    /// The game whose tables bound the handlers: they run only on a host
    /// holding that game's state (`GameHost::builtin`).
    pub game: Game,
    names: HashMap<&'static str, Entry>,
}

#[derive(Clone, Copy)]
struct Entry {
    function: bool,
    method: bool,
    imp: Option<Builtin>,
}

impl BuiltinSet {
    /// The set for `proto`'s game version (`HostProfile::cod1`'s), built on
    /// first use.
    pub fn of(proto: &Cod1Wire) -> &'static BuiltinSet {
        (crate::game::profile::HostProfile::cod1(proto).builtins)()
    }

    pub fn v11() -> &'static BuiltinSet {
        static V1: OnceLock<BuiltinSet> = OnceLock::new();
        V1.get_or_init(|| Self::build(Game::Cod1, &[FUNCTIONS_11], &[METHODS_11]))
    }

    /// 1.5's: 1.1's names and what 1.5b adds.
    pub fn v15() -> &'static BuiltinSet {
        static V15: OnceLock<BuiltinSet> = OnceLock::new();
        V15.get_or_init(|| {
            Self::build(
                Game::Cod1,
                &[FUNCTIONS_11, FUNCTIONS_15],
                &[METHODS_11, METHODS_15],
            )
        })
    }

    /// United Offensive 1.51's: 1.5's names and what UO adds.
    pub fn uo() -> &'static BuiltinSet {
        static UO: OnceLock<BuiltinSet> = OnceLock::new();
        UO.get_or_init(|| {
            Self::build(
                Game::Cod1,
                &[FUNCTIONS_11, FUNCTIONS_15, FUNCTIONS_UO],
                &[METHODS_11, METHODS_15, METHODS_UO],
            )
        })
    }

    /// CoD2 1.3's set: `cod2_lnxded`'s own tables, which drop four 1.1
    /// names and add 82 (cod2-gsc-diff.md 1.2), so it builds on no CoD1
    /// list.
    pub fn cod2() -> &'static BuiltinSet {
        static COD2: OnceLock<BuiltinSet> = OnceLock::new();
        COD2.get_or_init(|| {
            let mut set = Self::build(Game::Cod2, &[FUNCTIONS_COD2], &[METHODS_COD2]);
            for &(n, imp) in super::cod2::NAMES
                .iter()
                .chain(super::cod2_fx::NAMES)
                .chain(super::cod2_trigger::NAMES)
                .chain(super::file::NAMES)
            {
                let e = set
                    .names
                    .get_mut(n)
                    .expect("a CoD2 handler for a name CoD2 lists");
                e.imp = Some(imp);
            }
            for n in super::cod2::LACKS {
                set.names.get_mut(n).expect("a name CoD2 lists").imp = None;
            }
            set
        })
    }

    /// CoD4 1.7's set: `cod4_lnxded`'s six tables (`cod4_names`, generated
    /// by `tools/re/cod4_builtins.py`; cod4-gsc.md 2), the shared handlers
    /// bound by name and CoD4's own (`builtins::cod4`) over them.
    pub fn cod4() -> &'static BuiltinSet {
        use super::cod4_names as t;
        static COD4: OnceLock<BuiltinSet> = OnceLock::new();
        COD4.get_or_init(|| {
            let names = |rows: &[&[(&'static str, bool)]]| -> Vec<&'static str> {
                rows.iter()
                    .flat_map(|r| r.iter().map(|&(n, _)| n))
                    .collect()
            };
            let functions = names(&[t::FUNCTIONS]);
            let methods = names(&[
                t::PLAYER_METHODS,
                t::SCRIPTENT_METHODS,
                t::VEHICLE_METHODS,
                t::ENTITY_METHODS,
                t::HUDELEM_METHODS,
            ]);
            let mut set = Self::build(Game::Cod4, &[&functions], &[&methods]);
            for &(n, imp) in super::cod4::NAMES
                .iter()
                .chain(super::cod4_client::NAMES)
                .chain(super::cod4_combat::NAMES)
                .chain(super::cod4_script::NAMES)
                .chain(super::cod4_vehicle::NAMES)
                .chain(super::cod4_trace::NAMES)
            {
                let e = set
                    .names
                    .get_mut(n)
                    .expect("a CoD4 handler for a name CoD4 lists");
                e.imp = Some(imp);
            }
            set
        })
    }

    /// Every name this set lists, function or method, for
    /// `Loader::set_builtins`.
    pub fn table(&'static self) -> vcod_gsc::load::BuiltinTable {
        Box::new(move |n| self.names.contains_key(n))
    }

    fn build(game: Game, functions: &[&[&'static str]], methods: &[&[&'static str]]) -> BuiltinSet {
        let mut imps: HashMap<&'static str, Builtin> = implementations().collect();
        if game == Game::Cod1 {
            imps.extend(super::cod1::NAMES.iter().copied());
        }
        let mut names: HashMap<&'static str, Entry> = HashMap::new();
        let mut add = |n: &'static str, method: bool| {
            let e = names.entry(n).or_insert(Entry {
                function: false,
                method: false,
                imp: imps.get(n).copied(),
            });
            if method {
                e.method = true;
            } else {
                e.function = true;
            }
        };
        for &n in functions.iter().flat_map(|t| t.iter()) {
            add(n, false);
        }
        for &n in methods.iter().flat_map(|t| t.iter()) {
            add(n, true);
        }
        BuiltinSet { game, names }
    }

    /// vcod's handler for a folded name, if this version lists it.
    pub fn get(&self, folded: &str) -> Option<Builtin> {
        self.names.get(folded).and_then(|e| e.imp)
    }

    /// Whether this version lists the name, as a method when the call has a
    /// receiver and as a function when it has none.
    pub fn knows(&self, folded: &str, method: bool) -> bool {
        self.names
            .get(folded)
            .is_some_and(|e| if method { e.method } else { e.function })
    }

    /// The builtin calls in `vm`'s closure this version's compiler refuses, as retail words them
    /// (`function 'x'`, `method 'x'`).
    pub fn unknown_calls(&self, vm: &Vm) -> Vec<BuiltinCall> {
        first_calls(vm, |n, method| {
            let kind = if method { "method" } else { "function" };
            (!self.knows(n, method)).then(|| format!("{kind} '{n}'"))
        })
    }

    /// The methods of this version `vm`'s closure calls, sorted.
    #[cfg(test)]
    pub fn method_calls(&self, vm: &Vm) -> std::collections::BTreeSet<String> {
        (vm.functions())
            .flat_map(|f| f.code.iter())
            .filter_map(|op| match *op {
                Op::CallBuiltin {
                    name,
                    has_recv: true,
                    ..
                } => Some(vm.interner().resolve_folded(name).to_string()),
                _ => None,
            })
            .filter(|n| self.knows(n, true))
            .collect()
    }

    /// The calls to a name this version lists that vcod has no handler for.
    pub fn unimplemented_calls(&self, vm: &Vm) -> Vec<BuiltinCall> {
        first_calls(vm, |n, _| {
            let e = self.names.get(n)?;
            e.imp.is_none().then(|| n.to_string())
        })
    }
}

/// A script's call of a builtin.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct BuiltinCall {
    pub name: String,
    /// The canonical path, `maps/mp/_load`.
    pub file: String,
    pub at: vcod_gsc::Pos,
}

/// Each file's first call of each builtin that `name` names, given its folded name and whether it
/// is a method; by name, then file.
fn first_calls(vm: &Vm, name: impl Fn(&str, bool) -> Option<String>) -> Vec<BuiltinCall> {
    let mut out = Vec::new();
    for f in vm.functions() {
        for (op, &at) in f.code.iter().zip(&f.at) {
            if let Op::CallBuiltin {
                name: atom,
                has_recv,
                ..
            } = *op
                && let Some(name) = name(vm.interner().resolve_folded(atom), has_recv)
            {
                let file = vm.interner().resolve_folded(f.file).to_string();
                out.push(BuiltinCall { name, file, at });
            }
        }
    }
    out.sort();
    out.dedup_by(|b, a| (&a.name, &a.file) == (&b.name, &b.file));
    out
}

/// Every handler vcod has, across all versions. A name appears once
/// (`implementations_are_unique`).
pub fn implementations() -> impl Iterator<Item = (&'static str, Builtin)> {
    use super::*;
    [
        entity::NAMES,
        math::NAMES,
        fx::NAMES,
        hud::NAMES,
        sound::NAMES,
        attach::NAMES,
        client::NAMES,
        combat::NAMES,
        mover::NAMES,
        cvar::NAMES,
        precache::NAMES,
        score::NAMES,
        objective::NAMES,
        uo::NAMES,
        vehicle::NAMES,
        env::NAMES,
        io::NAMES,
    ]
    .into_iter()
    .flat_map(|t| t.iter().copied())
}

/// 1.1d `functions` (0x7e508, `Scr_GetFunction` 0x5c15c), 106 rows.
const FUNCTIONS_11: &[&str] = &[
    "print",
    "println",
    "iprintln",
    "iprintlnbold",
    "print3d",
    "line",
    "getent",
    "getentarray",
    "spawn",
    "spawnstruct",
    "assert",
    "isdefined",
    "isalive",
    "getcvar",
    "getcvarint",
    "getcvarfloat",
    "setcvar",
    "gettime",
    "getentbynum",
    "getweaponmodel",
    "getweaponclassname",
    "getanimlength",
    "animhasnotetrack",
    "getbrushmodelcenter",
    "objective_add",
    "objective_delete",
    "objective_state",
    "objective_icon",
    "objective_position",
    "objective_onentity",
    "objective_current",
    "bullettrace",
    "getmovedelta",
    "getangledelta",
    "randomint",
    "randomfloat",
    "randomintrange",
    "randomfloatrange",
    "sin",
    "cos",
    "tan",
    "asin",
    "acos",
    "atan",
    "distance",
    "distancesquared",
    "length",
    "lengthsquared",
    "closer",
    "vectordot",
    "vectornormalize",
    "vectortoangles",
    "anglestoup",
    "anglestoright",
    "anglestoforward",
    "musicplay",
    "musicstop",
    "soundfade",
    "ambientplay",
    "ambientstop",
    "precachemodel",
    "precacheshellshock",
    "precacheitem",
    "precacheshader",
    "precachestring",
    "loadfx",
    "playfx",
    "playfxontag",
    "playloopedfx",
    "setcullfog",
    "setexpfog",
    "grenadeexplosioneffect",
    "radiusdamage",
    "setplayerignoreradiusdamage",
    "getnumparts",
    "getpartname",
    "earthquake",
    "newhudelem",
    "newclienthudelem",
    "newteamhudelem",
    "resettimeout",
    "isplayer",
    "isplayernumber",
    "setwinningplayer",
    "setwinningteam",
    "announcement",
    "clientannouncement",
    "getteamscore",
    "setteamscore",
    "setclientnamemode",
    "updateclientnames",
    "getteamplayersalive",
    "objective_team",
    "logprint",
    "worldentnumber",
    "obituary",
    "positionwouldtelefrag",
    "getstarttime",
    "precachemenu",
    "precachestatusicon",
    "precacheheadicon",
    "map_restart",
    "exitlevel",
    "addtestclient",
    "makecvarserverinfo",
    "setarchive",
];

/// 1.1d's four method tables, in `Scr_GetMethod`'s (0x5f724) order: player
/// (0x733dc, 46), scriptent (0x78d40, 12), hudelem (0x749b4, 14), entity (0x7ea00, 38).
const METHODS_11: &[&str] = &[
    "giveweapon",
    "takeweapon",
    "takeallweapons",
    "getcurrentweapon",
    "hasweapon",
    "switchtoweapon",
    "givestartammo",
    "givemaxammo",
    "getfractionstartammo",
    "getfractionmaxammo",
    "setorigin",
    "setplayerangles",
    "usebuttonpressed",
    "attackbuttonpressed",
    "meleebuttonpressed",
    "isonground",
    "pingplayer",
    "setviewmodel",
    "getviewmodel",
    "sayall",
    "sayteam",
    "allowcomplaint",
    "showscoreboard",
    "setspawnweapon",
    "dropitem",
    "finishplayerdamage",
    "suicide",
    "openmenu",
    "openmenunomouse",
    "closemenu",
    "freezecontrols",
    "setreverb",
    "getweaponslotweapon",
    "setweaponslotweapon",
    "getweaponslotammo",
    "setweaponslotammo",
    "getweaponslotclipammo",
    "setweaponslotclipammo",
    "iprintln",
    "iprintlnbold",
    "spawn",
    "setentertime",
    "cloneplayer",
    "setclientcvar",
    "islookingat",
    "playlocalsound",
    "moveto",
    "movex",
    "movey",
    "movez",
    "movegravity",
    "rotateto",
    "rotatepitch",
    "rotateyaw",
    "rotateroll",
    "rotatevelocity",
    "solid",
    "notsolid",
    "settext",
    "setshader",
    "settimer",
    "settimerup",
    "settenthstimer",
    "settenthstimerup",
    "setclock",
    "setclockup",
    "setvalue",
    "fadeovertime",
    "scaleovertime",
    "moveovertime",
    "reset",
    "destroy",
    "attach",
    "detach",
    "detachall",
    "getattachsize",
    "getattachmodelname",
    "getattachtagname",
    "linkto",
    "unlink",
    "enablelinkto",
    "getorigin",
    "geteye",
    "useby",
    "istouching",
    "lockdoor",
    "unlockdoor",
    "isdoorlocked",
    "playsound",
    "playloopsound",
    "stoploopsound",
    "delete",
    "setmodel",
    "getnormalhealth",
    "setnormalhealth",
    "show",
    "hide",
    "setcontents",
    "setcursorhint",
    "sethintstring",
    "shellshock",
    "stopshellshock",
    "viewkick",
    "localtoworldcoords",
    "getentitynumber",
    "enablegrenadetouchdamage",
    "disablegrenadetouchdamage",
    "enablegrenadebounce",
    "disablegrenadebounce",
    "placespawnpoint",
];

/// What 1.5b's `functions` (0x83c40, 110 rows) adds to 1.1d's; it drops none.
const FUNCTIONS_15: &[&str] = &["spawnturret", "precacheturret", "prof_begin", "prof_end"];

/// What 1.5b's method tables add to 1.1d's: player (0x82ca0, 54) and entity
/// (0x84180, 44); scriptent and hudelem are unchanged and none drops a name.
const METHODS_15: &[&str] = &[
    "saysquad",
    "disableweapon",
    "enableweapon",
    "allowspectateteam",
    "getguid",
    "autodemostart",
    "autodemostop",
    "autoscreenshot",
    "getattachignorecollision",
    "getstance",
    "setrightarc",
    "setleftarc",
    "settoparc",
    "setbottomarc",
];

/// What UO 1.51b's `functions` (0xadde0, 120 rows, `precacheturret` twice) adds
/// to 1.5b's; it drops none.
const FUNCTIONS_UO: &[&str] = &[
    "spawntriggermount",
    "isvalidplayer",
    "getfullclipammo",
    "precachevehicle",
    "getnumvehicles",
    "rewindfx",
    "playfxonplayer",
    "setwind",
    "exec",
];

/// What UO 1.51b's method tables add to 1.5b's: player (0xacc80, 60), the
/// vehicle table (0xaec80, 31) and entity (0xae380, 56 rows, `getentitynumber`
/// twice); none drops a name.
const METHODS_UO: &[&str] = &[
    "giveclipammo",
    "isads",
    "isinvehicle",
    "playlocalannouncersound",
    "getfatigue",
    "setfatigue",
    "attachpath",
    "startpath",
    "setswitchnode",
    "setwaitnode",
    "setwaitspeed",
    "setspeed",
    "resumespeed",
    "joltbody",
    "freevehicle",
    "getwheelsurface",
    "getspeedmph",
    "getvehicleowner",
    "startenginesound",
    "stopenginesound",
    "makevehicleusable",
    "makevehicleunusable",
    "addvehicletocompass",
    "removevehiclefromcompass",
    "setturrettargetvec",
    "setturrettargetent",
    "clearturrettarget",
    "fireturret",
    "firealtturret",
    "firegunner",
    "isturretready",
    "get_fire_time",
    "getaltheat",
    "getgunnerheat",
    "getaltoverheating",
    "getgunneroverheating",
    "getdismountspot",
    "dodamage",
    "dodamagemod",
    "settakedamage",
    "unlinkfromworld",
    "linkintoworld",
    "verifyposition",
    "clearvehicleposition",
    "setbounds",
    "spawnduplicate",
    "getturretheat",
    "getturretoverheating",
];

/// CoD2 1.3 `functions` (cod2_lnxded 0x8188040, `Scr_GetFunction` 0x8117cb2), 145 rows.
const FUNCTIONS_COD2: &[&str] = &[
    "print",
    "println",
    "iprintln",
    "iprintlnbold",
    "print3d",
    "line",
    "getent",
    "getentarray",
    "spawn",
    "spawnturret",
    "precacheturret",
    "spawnstruct",
    "assert",
    "assertex",
    "assertmsg",
    "isdefined",
    "isstring",
    "isalive",
    "getcvar",
    "getcvarint",
    "getcvarfloat",
    "setcvar",
    "gettime",
    "getentbynum",
    "getweaponmodel",
    "getanimlength",
    "animhasnotetrack",
    "getbrushmodelcenter",
    "objective_add",
    "objective_delete",
    "objective_state",
    "objective_icon",
    "objective_position",
    "objective_onentity",
    "objective_current",
    "bullettrace",
    "bullettracepassed",
    "sighttracepassed",
    "physicstrace",
    "getmovedelta",
    "getangledelta",
    "getnorthyaw",
    "randomint",
    "randomfloat",
    "randomintrange",
    "randomfloatrange",
    "sin",
    "cos",
    "tan",
    "asin",
    "acos",
    "atan",
    "int",
    "distance",
    "distancesquared",
    "length",
    "lengthsquared",
    "closer",
    "vectordot",
    "vectornormalize",
    "vectortoangles",
    "anglestoup",
    "anglestoright",
    "anglestoforward",
    "issubstr",
    "getsubstr",
    "tolower",
    "strtok",
    "musicplay",
    "musicstop",
    "soundfade",
    "ambientplay",
    "ambientstop",
    "precachemodel",
    "precacheshellshock",
    "precacheitem",
    "precacheshader",
    "precachestring",
    "precacherumble",
    "loadfx",
    "playfx",
    "playfxontag",
    "playloopedfx",
    "setcullfog",
    "setexpfog",
    "grenadeexplosioneffect",
    "radiusdamage",
    "setplayerignoreradiusdamage",
    "getnumparts",
    "getpartname",
    "earthquake",
    "newhudelem",
    "newclienthudelem",
    "newteamhudelem",
    "resettimeout",
    "isplayer",
    "isplayernumber",
    "setwinningplayer",
    "setwinningteam",
    "announcement",
    "clientannouncement",
    "getteamscore",
    "setteamscore",
    "setclientnamemode",
    "updateclientnames",
    "getteamplayersalive",
    "objective_team",
    "logprint",
    "worldentnumber",
    "obituary",
    "positionwouldtelefrag",
    "getstarttime",
    "precachemenu",
    "precachestatusicon",
    "precacheheadicon",
    "map_restart",
    "exitlevel",
    "addtestclient",
    "makecvarserverinfo",
    "setarchive",
    "allclientsprint",
    "clientprint",
    "mapexists",
    "isvalidgametype",
    "matchend",
    "setplayerteamrank",
    "sendranks",
    "endparty",
    "setvotestring",
    "setvotetime",
    "setvoteyescount",
    "setvotenocount",
    "openfile",
    "closefile",
    "fprintln",
    "freadln",
    "fgetarg",
    "kick",
    "ban",
    "map",
    "playrumbleonpos",
    "playlooprumbleonpos",
    "stopallrumbles",
    "soundexists",
    "issplitscreen",
];

/// CoD2 1.3's four method tables in table order: player (0x8158a40, 59), scriptent
/// (0x815e3a0, 12), generic entity (0x8188720, 59) and hudelem (0x815a180, 18).
const METHODS_COD2: &[&str] = &[
    "giveweapon",
    "takeweapon",
    "takeallweapons",
    "getcurrentweapon",
    "getcurrentoffhand",
    "hasweapon",
    "switchtoweapon",
    "switchtooffhand",
    "givestartammo",
    "givemaxammo",
    "getfractionstartammo",
    "getfractionmaxammo",
    "setorigin",
    "setplayerangles",
    "getplayerangles",
    "usebuttonpressed",
    "attackbuttonpressed",
    "meleebuttonpressed",
    "playerads",
    "isonground",
    "pingplayer",
    "setviewmodel",
    "getviewmodel",
    "sayall",
    "sayteam",
    "showscoreboard",
    "setspawnweapon",
    "dropitem",
    "finishplayerdamage",
    "suicide",
    "openmenu",
    "openmenunomouse",
    "closemenu",
    "closeingamemenu",
    "freezecontrols",
    "disableweapon",
    "enableweapon",
    "setreverb",
    "deactivatereverb",
    "setchannelvolumes",
    "deactivatechannelvolumes",
    "getweaponslotweapon",
    "setweaponslotweapon",
    "getweaponslotammo",
    "setweaponslotammo",
    "getweaponslotclipammo",
    "setweaponslotclipammo",
    "setweaponclipammo",
    "iprintln",
    "iprintlnbold",
    "spawn",
    "setentertime",
    "cloneplayer",
    "setclientcvar",
    "islookingat",
    "playlocalsound",
    "istalking",
    "allowspectateteam",
    "getguid",
    "moveto",
    "movex",
    "movey",
    "movez",
    "movegravity",
    "rotateto",
    "rotatepitch",
    "rotateyaw",
    "rotateroll",
    "rotatevelocity",
    "solid",
    "notsolid",
    "attach",
    "detach",
    "detachall",
    "getattachsize",
    "getattachmodelname",
    "getattachtagname",
    "getattachignorecollision",
    "getammocount",
    "getclanid",
    "getclanname",
    "getclandescription",
    "getclanmotto",
    "getclanurl",
    "linkto",
    "unlink",
    "enablelinkto",
    "getorigin",
    "geteye",
    "useby",
    "setstablemissile",
    "istouching",
    "playsound",
    "playsoundasmaster",
    "playloopsound",
    "stoploopsound",
    "playrumble",
    "playlooprumble",
    "stoprumble",
    "delete",
    "setmodel",
    "getnormalhealth",
    "setnormalhealth",
    "show",
    "hide",
    "showtoplayer",
    "setcontents",
    "setcursorhint",
    "sethintstring",
    "shellshock",
    "stopshellshock",
    "viewkick",
    "localtoworldcoords",
    "setrightarc",
    "setleftarc",
    "settoparc",
    "setbottomarc",
    "getentitynumber",
    "enablegrenadetouchdamage",
    "disablegrenadetouchdamage",
    "enablegrenadebounce",
    "disablegrenadebounce",
    "enableaimassist",
    "disableaimassist",
    "placespawnpoint",
    "updatescores",
    "setteamfortrigger",
    "clientclaimtrigger",
    "clientreleasetrigger",
    "releaseclaimedtrigger",
    "settext",
    "setplayernamestring",
    "setmapnamestring",
    "setgametypestring",
    "setshader",
    "settimer",
    "settimerup",
    "settenthstimer",
    "settenthstimerup",
    "setclock",
    "setclockup",
    "setvalue",
    "setwaypoint",
    "fadeovertime",
    "scaleovertime",
    "moveovertime",
    "reset",
    "destroy",
];

/// Every stock CoD2 gametype and map script, compiled; `None` without
/// `COD2_DIR`.
#[cfg(test)]
pub(crate) fn stock_cod2_scripts() -> Option<Vm> {
    let fs = vcod_common::testing::cod2_fs()?;
    let entries: Vec<String> = fs
        .list_prefix("maps/mp/")
        .into_iter()
        .filter(|p| {
            p.ends_with(".gsc")
                && (p.starts_with("maps/mp/mp_") || p.starts_with("maps/mp/gametypes/"))
        })
        .map(|p| p.trim_end_matches(".gsc").to_string())
        .collect();
    assert!(entries.len() > 20, "{entries:?}");
    let mut vm = Vm::new();
    let mut loader = vcod_gsc::Loader::with_dialect(
        Box::new(crate::game::script::PakScripts::new(
            std::rc::Rc::new(fs),
            None,
        )),
        vcod_gsc::Dialect::Cod2,
    );
    loader.set_builtins(BuiltinSet::cod2().table());
    for e in &entries {
        loader
            .load(&mut vm, e)
            .unwrap_or_else(|err| panic!("{e}: {err:?}"));
    }
    drop(loader);
    Some(vm)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcod_common::net::protocol::{PROTOCOL_V1, PROTOCOL_V6, PROTOCOL_V22};

    #[test]
    fn every_builtin_answers_on_its_own_games_host() {
        use crate::game::profile::{COD1_11, COD1_15, COD1_UO, COD2, COD4};
        for profile in [&COD1_11, &COD1_15, &COD1_UO, &COD2, &COD4] {
            let set = (profile.builtins)();
            assert_eq!(set.game, profile.game);
            let mut names: Vec<&str> = (set.names.iter())
                .filter_map(|(&n, e)| e.imp.map(|_| n))
                .collect();
            names.sort_unstable();
            let src: String = (names.iter().enumerate())
                .map(|(i, n)| format!("f{i}() {{ {n}(); }} m{i}() {{ self {n}(); }}\n"))
                .collect();
            let mut vm = Vm::new();
            let ast = vcod_gsc::parse::parse_file(&src).unwrap();
            let fns = vcod_gsc::compile::compile_file(&ast, "every", vm.interner_mut()).unwrap();
            vm.install(fns).unwrap();
            let program = vm.program();
            let mut panicked = Vec::new();
            for (i, name) in names.iter().enumerate() {
                for method in [false, true] {
                    let mut vm = Vm::from_program(&program);
                    let mut host =
                        crate::game::host::GameHost::new(profile, vec![String::new(); 2048]);
                    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let recv = (method)
                            .then(|| vm.with_cx(|cx| host.connect_client(cx, 0, "p0")))
                            .flatten()
                            .map(vcod_gsc::Target::Entity);
                        let f =
                            vm.func_ref("every", &format!("{}{i}", ["f", "m"][method as usize]));
                        let _ = vm.call_now(&mut host, f, recv, Vec::new());
                    }));
                    if run.is_err() {
                        panicked.push((*name, method));
                    }
                }
            }
            assert!(
                panicked.is_empty(),
                "{:?} panics in {panicked:?}",
                profile.game
            );
        }
    }

    #[test]
    fn another_games_set_runs_nothing_on_a_host() {
        use vcod_gsc::Host;
        let mut vm = Vm::new();
        let mut host = crate::game::host::GameHost::new(
            &crate::game::profile::COD4,
            vec![String::new(); 2048],
        );
        host.profile = &crate::game::profile::COD2;
        vm.with_cx(|cx| {
            let name = cx.intern_folded("setstablemissile");
            assert_eq!(
                host.builtin(cx, name, None, &[]),
                Err(crate::game::host::wrong_game("setstablemissile"))
            );
        });
    }

    #[test]
    fn cod4_add_test_client_answers_undefined() {
        let add = BuiltinSet::cod4().get("addtestclient").unwrap();
        let mut vm = vcod_gsc::Vm::new();
        let mut host = crate::game::host::GameHost::new(
            &crate::game::profile::COD4,
            vec![String::new(); 2048],
        );
        host.test_clients.svs_time_ms = 5000;
        vm.with_cx(|cx| {
            for _ in 0..2 {
                assert_eq!(
                    add(&mut host, cx, None, &[]),
                    Ok(vcod_gsc::Value::Undefined)
                );
            }
        });
    }

    #[test]
    fn implementations_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for (n, _) in implementations().chain(super::super::cod1::NAMES.iter().copied()) {
            assert!(seen.insert(n), "{n} has two handlers");
        }
    }

    #[test]
    fn every_handler_is_a_retail_name() {
        let uo = BuiltinSet::of(&PROTOCOL_V22);
        for (n, _) in implementations().chain(super::super::cod1::NAMES.iter().copied()) {
            assert!(uo.get(n).is_some(), "{n} is in no retail table");
        }
    }

    #[test]
    fn each_version_lists_its_own_names() {
        let v1 = BuiltinSet::of(&PROTOCOL_V1);
        let v15 = BuiltinSet::of(&PROTOCOL_V6);
        let uo = BuiltinSet::of(&PROTOCOL_V22);
        // 1.1d: 106 functions and 110 methods (46 + 12 + 14 + 38).
        let count = |s: &BuiltinSet, m: bool| {
            s.names
                .values()
                .filter(|e| e.function && !m || e.method && m)
                .count()
        };
        assert_eq!((count(v1, false), count(v1, true)), (106, 110));
        assert_eq!((count(v15, false), count(v15, true)), (110, 124));
        assert!(v1.get("getguid").is_none() && v15.get("getguid").is_some());
        assert!(v15.get("getnumvehicles").is_none() && uo.get("getnumvehicles").is_some());
        assert!(!v1.knows("setspeed", true) && uo.knows("setspeed", true));
        // `iprintln` is both a function and a player method.
        assert!(v1.knows("iprintln", false) && v1.knows("iprintln", true));
        assert!(!v1.knows("delete", false) && v1.knows("delete", true));
    }

    /// cod2-gsc-diff.md 1.2.
    #[test]
    fn cod2_lists_its_own_tables() {
        let c = BuiltinSet::cod2();
        let count = |m: bool| {
            c.names
                .values()
                .filter(|e| e.function && !m || e.method && m)
                .count()
        };
        assert_eq!((count(false), count(true)), (145, 148));
        assert!(!c.knows("getweaponclassname", false));
        assert!(!c.knows("lockdoor", true) && !c.knows("allowcomplaint", true));
        assert!(c.knows("strtok", false) && c.knows("setwaypoint", true));
        assert!(!BuiltinSet::of(&PROTOCOL_V22).knows("strtok", false));
        // A CoD2 handler answers only CoD2's set.
        assert!(c.get("issplitscreen").is_some());
        assert!(BuiltinSet::of(&PROTOCOL_V22).get("issplitscreen").is_none());
        let mut seen = std::collections::HashSet::new();
        for (n, _) in super::super::cod2::NAMES {
            assert!(seen.insert(n), "{n} has two CoD2 handlers");
        }
    }

    /// `weaponfiretime` is listed twice.
    #[test]
    fn cod4_lists_its_own_tables() {
        let c = BuiltinSet::cod4();
        let count = |m: bool| {
            c.names
                .values()
                .filter(|e| e.function && !m || e.method && m)
                .count()
        };
        assert_eq!((count(false), count(true)), (204, 230));
        assert!(c.knows("tablelookup", false) && c.knows("setperk", true));
        assert!(!c.knows("getcvar", false) && c.knows("getdvar", false));
        assert!(c.get("tablelookup").is_some());
        assert!(BuiltinSet::cod2().get("tablelookup").is_none());
        let mut seen = std::collections::HashSet::new();
        for (n, _) in super::super::cod4::NAMES {
            assert!(seen.insert(n), "{n} has two CoD4 handlers");
        }
    }

    /// Each page's `Script functions` bullet holds what a mod's scripts miss there; 1.5's and UO's
    /// add to the list before them. A version that misses nothing has no bullet.
    #[test]
    fn the_feature_pages_list_every_script_function_without_a_handler() {
        let bullet = |page: &str, head: &str| -> Vec<String> {
            let path = format!("../../docs/features/{page}.md");
            let text = std::fs::read_to_string(path).unwrap();
            let Some(from) = text.find(head) else {
                return Vec::new();
            };
            let list = &text[from + head.len()..];
            let ends = ["\n- ", "\n\n"].map(|e| list.find(e).unwrap_or(list.len()));
            let list = &list[..ends[0].min(ends[1])];
            list.split('`')
                .skip(1)
                .step_by(2)
                .map(str::to_string)
                .collect()
        };
        let v11 = bullet("cod1", "Script functions a mod may call and vcod lacks:");
        let v15 = [
            v11.clone(),
            bullet("cod1", "Script functions 1.5 adds that vcod lacks:"),
        ];
        let uo = [
            v15.concat(),
            bullet("uo", "Script functions UO adds that vcod lacks:"),
        ];
        let own = |page| bullet(page, "Script functions a mod may call and vcod lacks:");
        for (set, listed) in [
            (BuiltinSet::v11(), v11),
            (BuiltinSet::v15(), v15.concat()),
            (BuiltinSet::uo(), uo.concat()),
            (BuiltinSet::cod2(), own("cod2")),
            (BuiltinSet::cod4(), own("cod4")),
        ] {
            let mut missing: Vec<&str> = (set.names.iter())
                .filter_map(|(&n, e)| e.imp.is_none().then_some(n))
                .collect();
            missing.sort_unstable();
            let mut listed: Vec<String> = listed.iter().map(|n| n.to_lowercase()).collect();
            listed.sort_unstable();
            assert_eq!(listed, missing, "{:?}, {} names", set.game, set.names.len());
        }
    }

    #[test]
    fn cod2_stock_scripts_call_only_cod2_builtins() {
        let Some(vm) = stock_cod2_scripts() else {
            return;
        };
        let set = BuiltinSet::cod2();
        let unknown = set.unknown_calls(&vm);
        assert!(unknown.is_empty(), "{unknown:?}");
        // 1.1's set refuses CoD2's own calls.
        let v1 = BuiltinSet::of(&PROTOCOL_V1).unknown_calls(&vm);
        assert!(
            v1.iter().any(|c| c.name == "function 'issplitscreen'"),
            "{v1:?}"
        );
    }

    #[test]
    fn stock_scripts_call_only_their_versions_builtins() {
        use crate::game::script::PakScripts;
        use std::rc::Rc;
        use vcod_common::net::protocol::install_protocol;
        use vcod_common::pk3::Pk3Fs;
        use vcod_common::testing;
        let uo = testing::game_dir().join("uo");
        let installs = [
            testing::stock_fs(),
            uo.is_dir()
                .then(|| Pk3Fs::open_search(&uo, None, None, true).ok())
                .flatten(),
        ];
        for fs in installs.into_iter().flatten() {
            let proto = install_protocol(&fs);
            let entries: Vec<String> = fs
                .list_prefix("maps/mp/")
                .into_iter()
                .filter(|p| {
                    p.ends_with(".gsc")
                        && (p.starts_with("maps/mp/mp_") || p.starts_with("maps/mp/gametypes/"))
                })
                .map(|p| p.trim_end_matches(".gsc").to_string())
                .collect();
            assert!(!entries.is_empty());
            let fs = Rc::new(fs);
            let mut vm = Vm::new();
            let mut loader = vcod_gsc::Loader::new(Box::new(PakScripts::new(fs, None)));
            for e in &entries {
                loader
                    .load(&mut vm, e)
                    .unwrap_or_else(|err| panic!("{e}: {err:?}"));
            }
            let unknown = BuiltinSet::of(proto).unknown_calls(&vm);
            assert!(
                unknown.is_empty(),
                "protocol {}: {unknown:?}",
                proto.transport.version
            );
            // And one version down refuses UO's or 1.5's own calls.
            if proto.is_uo() {
                let v15 = BuiltinSet::of(&PROTOCOL_V6).unknown_calls(&vm);
                assert!(
                    v15.iter().any(|c| c.name == "function 'precachevehicle'"),
                    "{v15:?}"
                );
            }
        }
    }
}
