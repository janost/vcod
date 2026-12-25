//! The cvars a server keeps and answers a query for, and that change
//! nothing: a set by hand says so ([`no_effect`]).

use vcod_common::game::Game::{self, Cod1, Cod2, Cod4};

const ALL: &[Game] = &[Cod1, Cod2, Cod4];
const DEBUG: &str = "vcod has none of the retail server's debug output";

/// The games whose server ignores the cvars, the cvars, and what holds
/// instead, `""` when there is nothing to say.
const NO_EFFECT: &[(&[Game], &[&str], &str)] = &[
    (
        &[Cod1, Cod2],
        &["g_inactivity", "g_inactivityspectator"],
        "idle players stay; remove one with `clientkick`",
    ),
    (
        &[Cod1, Cod2],
        &["sv_fps", "com_maxfps"],
        "the server always runs 20 frames a second",
    ),
    (
        &[Cod4],
        &["com_maxfps"],
        "`sv_fps` sets the server's frame rate",
    ),
    (
        &[Cod1],
        &["sv_floodProtect"],
        "flood protection is always on",
    ),
    (
        &[Cod1],
        &["sv_zombietime"],
        "a dropped player's slot is free again after 2 seconds",
    ),
    (
        &[Cod1],
        &["sv_reconnectlimit"],
        "a player can connect again after 3 seconds",
    ),
    (
        ALL,
        &["g_banIPs"],
        "ban a player with `banUser` or `banClient`",
    ),
    (ALL, &["g_voiceChatsAllowed"], "quick chat has no limit"),
    (
        ALL,
        &["nextmap"],
        "`sv_mapRotation` names the maps that follow",
    ),
    (
        ALL,
        &["sv_killserver"],
        "the `killserver` command stops the server",
    ),
    (ALL, &["net_lanauthorize"], "vcod checks no CD keys"),
    (
        ALL,
        &["logfile", "journal"],
        "the server logs to stderr, which the shell can send to a file",
    ),
    (ALL, &["fs_cdpath"], "the game files come from `--game-dir`"),
    (
        ALL,
        &[
            "bg_debugWeaponAnim",
            "bg_debugWeaponState",
            "com_animCheck",
            "com_speeds",
            "com_statmon",
            "fs_debug",
            "g_debugAlloc",
            "g_debuganim",
            "g_debugBullets",
            "g_debugLocDamage",
            "g_debugMove",
            "g_debugProneCheck",
            "g_debugProneCheckDepthCheck",
            "g_debugShowHit",
            "g_dumpAnims",
            "g_listEntity",
            "g_no_script_spam",
            "g_vehicleDebug",
            "g_vehicleDrawPath",
            "g_vehicleTrafficStressTest",
            "net_profile",
            "net_showprofile",
            "showdrop",
            "showpackets",
            "sv_packet_info",
            "sv_showAverageBPS",
            "sv_showCommands",
            "sv_showloss",
            "viewlog",
        ],
        DEBUG,
    ),
    (&[Cod1, Cod2], &["developer_script"], DEBUG),
    (&[Cod1], &["g_synchronousClients"], ""),
    // CoD1's, which the two tables start from, and the games' own.
    (
        &[Cod2, Cod4],
        &[
            "bg_duck2prone_time",
            "bg_prone2duck_time",
            "bg_prone_softyawedge",
            "bg_swingSpeed",
            "bg_viewheight_crouched",
            "bg_viewheight_prone",
            "bg_viewheight_standing",
            "fs_basegame",
            "g_friendlyNameDist",
            "g_redCrosshairs",
            "g_useholdspawndelay",
            "sv_keywords",
            "sv_pakNames",
            "sv_paks",
            "sv_referencedPakNames",
            "sv_referencedPaks",
            "vc_bot_vehicles",
        ],
        "",
    ),
    (
        &[Cod4],
        &[
            "con_gameMsgWindow3Filter",
            "g_ScoresBanner_Allies",
            "g_ScoresBanner_Axis",
            "g_ScoresBanner_None",
            "g_ScoresBanner_Spectators",
        ],
        "",
    ),
    (
        ALL,
        &[
            "arch",
            "cg_atmos",
            "cl_languagewarnings",
            "cl_languagewarningsaserrors",
            "cl_paused",
            "cl_running",
            "cl_xmodelcheck",
            "cm_noCurves",
            "cm_playerCurveClip",
            "com_expectedhunkusage",
            "com_hunkMegs",
            "com_introplayed",
            "com_recommendedSet",
            "fixedtime",
            "fs_ignoreLozalized",
            "g_bounds_height_standing",
            "g_bounds_width",
            "g_intermissionDelay",
            "g_scriptMap",
            "g_smoothClients",
            "g_vehicleForceBulletDamage",
            "g_vehicleForceGrenadeDamage",
            "loc_forceEnglish",
            "loc_language",
            "net_noudp",
            "net_qport",
            "pmove_fixed",
            "pmove_msec",
            "r_uiFullScreen",
            "sv_onlyVisibleClients",
            "sv_padPackets",
            "sv_serverRestarting",
            "username",
        ],
        "",
    ),
];

/// The line for a set of `name` that changes nothing on `game`'s server.
pub fn no_effect(game: Game, name: &str) -> Option<String> {
    let (_, names, instead) = NO_EFFECT.iter().find(|(games, names, _)| {
        games.contains(&game) && names.iter().any(|n| n.eq_ignore_ascii_case(name))
    })?;
    let name = names.iter().find(|n| n.eq_ignore_ascii_case(name))?;
    Some(match *instead {
        "" => format!("{name} has no effect in vcod"),
        instead => format!("{name} has no effect: {instead}"),
    })
}

/// What the process reads once, at its start.
const START_ONLY: &[&str] = &["net_ip", "net_port", "ttycon"];

/// The line for a console's set of `name` on a running server that changes
/// nothing.
pub fn no_effect_now(game: Game, name: &str) -> Option<String> {
    let start = START_ONLY.iter().find(|n| n.eq_ignore_ascii_case(name));
    start
        .map(|n| format!("{n} has no effect now: start the server with `--set {n}=`"))
        .or_else(|| no_effect(game, name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cod2::Cod2Game;
    use crate::cod4::Cod4Game;
    use crate::cvars::{Cvars, flag};
    use crate::engine::GameModule;
    use std::collections::BTreeMap;
    use std::path::Path;

    /// The tables that register a cvar or name it for a flag. A name
    /// anywhere else in the source is a read.
    const TABLES: &[&str] = &[
        "ENGINE_MIRRORED",
        "ENGINE_DEFAULTS",
        "ENGINE_CVARS",
        "COM_INIT_DOMAINS",
        "SV_INIT_DOMAINS",
        "DVAR_FLAGS",
        "SERVERINFO",
        "SYSTEMINFO",
        "ARCHIVED",
        "COD2_DVARS",
        "DVARS",
    ];

    /// Cvars that the stock scripts or the client read.
    const READ_ELSEWHERE: &[&str] = &[
        "fs_copyfiles",
        "g_compassShowEnemies",
        "g_debugDamage",
        "g_useGear",
        "hurtgentrees",
    ];

    /// Named beside the shared bot cvars, read by CoD1's server alone.
    const COD1_BOTS: &str = "vc_bot_vehicles";

    /// The games whose server runs the code of `path`, under the crate's
    /// `src/`.
    fn games_of(path: &str) -> &'static [Game] {
        if path.contains("cod4") {
            &[Cod4]
        } else if path.starts_with("cod2/") {
            &[Cod2]
        } else if path.starts_with("game/cod2") || path == "engine/conn.rs" {
            &[Cod2, Cod4]
        } else if path.starts_with("server") {
            &[Cod1]
        } else {
            ALL
        }
    }

    /// A source file without its comments, attributes, test modules and
    /// [`TABLES`].
    fn production(text: &str) -> String {
        let mut out = String::new();
        let mut table = false;
        let mut lines = text.lines().peekable();
        while let Some(line) = lines.next() {
            let start = line.trim_start();
            let inline = |l: &&str| l.contains("mod ") && l.ends_with('{');
            if line == "#[cfg(test)]" && lines.peek().is_some_and(inline) {
                lines.find(|l| *l == "}");
            } else if !start.starts_with("//") && !start.starts_with("#[") {
                table |= line.contains("const ")
                    && TABLES.iter().any(|t| line.contains(&format!(" {t}: &[")));
                if !table {
                    out.push_str(line);
                    out.push('\n');
                }
                table &= !line.ends_with("];");
            }
        }
        out
    }

    /// Every quoted word of the server's production source, lower case, and
    /// the games whose server runs the code around it.
    fn named_in_source() -> BTreeMap<String, Vec<Game>> {
        fn walk(dir: &Path, files: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, files);
                } else {
                    files.push(path);
                }
            }
        }
        let crates = Path::new(vcod_common::manifest_dir!()).join("..");
        let mut named: BTreeMap<String, Vec<Game>> = BTreeMap::new();
        for (dir, games) in [
            ("server/src", None),
            ("common/src/pmove", Some(&[Cod1][..])),
            ("cod2/src/pmove", Some(&[Cod2][..])),
            ("cod4/src/pmove", Some(&[Cod4][..])),
        ] {
            let root = crates.join(dir);
            let mut files = Vec::new();
            walk(&root, &mut files);
            for file in files {
                let path = file.strip_prefix(&root).unwrap().to_str().unwrap();
                let path = path.replace('\\', "/");
                // `configstrings.rs` writes names into the info strings.
                let skip = path.starts_with("cvars/")
                    || path == "configstrings.rs"
                    || ["tests.rs", "_ab.rs", "_soak.rs"]
                        .iter()
                        .any(|e| path.ends_with(e));
                if skip || !path.ends_with(".rs") {
                    continue;
                }
                let text = production(&std::fs::read_to_string(&file).unwrap());
                for word in text.split('"') {
                    if !word.is_empty()
                        && word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    {
                        let of = named.entry(word.to_ascii_lowercase()).or_default();
                        of.extend(games.unwrap_or_else(|| games_of(&path)));
                    }
                }
            }
        }
        named
    }

    /// Each game's cvars are read by its server or in [`NO_EFFECT`], never
    /// both.
    #[test]
    fn a_cvar_is_read_or_says_that_it_does_nothing() {
        let named = named_in_source();
        let read = |game, name: &str| {
            if name == COD1_BOTS {
                return game == Cod1;
            }
            READ_ELSEWHERE.contains(&name)
                || (named.get(&name.to_ascii_lowercase())).is_some_and(|g| g.contains(&game))
        };
        for (games, names, _) in NO_EFFECT {
            for (game, name) in games
                .iter()
                .flat_map(|g| names.iter().map(move |n| (*g, n)))
            {
                assert!(
                    !read(game, name),
                    "{name} is read on {game:?}: take it out of NO_EFFECT"
                );
            }
        }
        let cod2 = crate::cod2::Cod2Server::new(
            crate::cod2::Cod2Config {
                map: "mp_x".into(),
                gametype: "dm".into(),
                hostname: "x".into(),
                max_clients: 1,
                gametype_script: None,
            },
            1,
            std::time::Instant::now(),
        );
        let cod4 = crate::cod4::Cod4Server::new(
            crate::cod4::Cod4Config {
                map: "mp_x".into(),
                gametype: "dm".into(),
                hostname: "x".into(),
                max_clients: 1,
            },
            1,
        );
        let mut silent = Vec::new();
        let mut check = |game, name: &str, flags: u16| {
            // Clients act on a systeminfo or mirrored cvar; nobody can set
            // a read-only one.
            let elsewhere = flags & (flag::ROM | flag::SYSTEMINFO | flag::MIRRORED) != 0;
            if !elsewhere && !read(game, name) && no_effect(game, name).is_none() {
                silent.push((game, name.to_string()));
            }
        };
        let mut check_table = |game, cvars: &Cvars| {
            for name in cvars.names() {
                let mirrored = cvars.mirrored().any(|(n, _)| n == name);
                let mirrored = if mirrored { flag::MIRRORED } else { 0 };
                check(game, name, cvars.flags(name).unwrap() | mirrored);
            }
        };
        for protocol in [1, 6, 22] {
            check_table(Cod1, &Cvars::for_protocol(protocol));
        }
        check_table(Cod2, <Cod2Game as GameModule>::cvars(&cod2).unwrap());
        check_table(Cod4, <Cod4Game as GameModule>::cvars(&cod4).unwrap());
        for (name, _, _, flags) in crate::game::builtins::cvar::COD2_DVARS {
            check(Cod2, name, *flags);
        }
        for (name, _, _, flags) in crate::game::cod4::dvars::DVARS {
            check(Cod4, name, *flags);
        }
        assert!(
            silent.is_empty(),
            "nothing reads these; list them in NO_EFFECT: {silent:?}"
        );
    }
}
