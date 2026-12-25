//! Seeded bot-vs-bot matches: the one measuring stick for bot changes. Each map and seed runs one
//! match with the bots' fire on until the map ends (`exitLevel`) or
//! `TICKS` run out, and reads the script's `logPrint` lines: kills,
//! deaths, damage, the time from a bot's first hit on a victim to the
//! kill, objective actions (`A;`: plants, defuses, pickups, captures),
//! wins (`W;`: a round's in `sd`, `re` and UO's `bas`, the match's
//! elsewhere; a restart with no `W;` since the last counts a `draw`) and the
//! team scores. Each bot-tick adds its life, its wounds (health first
//! under 50 in a fight this life) and those it died of within 5 s, the
//! retreats it starts (hurt, dry), and the ticks it holds a cover spot and
//! leans, the grenades it throws and the clip it starts each fight on
//! (grenade kills come off the `K;` lines), and its aim: rounds fired (a
//! bullet gun's clip drops), bullet hits off the `D;`/`K;` lines, and the
//! time from acquiring a target with none tracked to the first round at
//! it. It also counts the bot-ticks 12 s within 150 units, as
//! `ship_stalls` does, split into `held` (holding still on purpose,
//! `BotBody::holds`, on any tick of the 12 s) and `stalled` (the rest),
//! and apart from them `gated`, the same windows by the bot gates' rule
//! (an engaged or crew-holding tick left out of the window), and the
//! edges the followers gave up on, with those by another body
//! (`edges`, `by a body`: `Server::bot_edge_stalls`), and the mean time
//! from a round's start (the match's, or the last `W;` line) to its first
//! `A;` line (`to objective`),
//! how close
//! a team keeps: each playing bot-tick's distance to its nearest teammate
//! and whether two or more stand within 400 units, the hits bots answer
//! with fire at the attacker within 1 s and the deaths to a killer the
//! bot never targeted. It counts peeks from cover, those that repeat the
//! spot and pose of the one before, hunts that reach a lost enemy's spot
//! (or the vantage over it), and the deaths within 2 s of each. A fight
//! is a bot's ticks on one target with gaps under 1 s; it counts
//! how fights end (target down, the bot down, broken off) and the
//! re-engagements: the same bot on the same target again within 10 s of
//! a fight broken off with both alive. On United Offensive and CoD4 it
//! counts the run ticks and the share of them sprinted (`sprint P% of R
//! run ticks`).
//! Run, with `COD_DIR=<install>`:
//! `cargo run --release -p vcod-server --example bot_match -- [seed...]
//! [KEY=VALUE...]`. Every knob, its default and what it does is in
//! [`KNOBS`], the one list: a `KEY=VALUE` argument wins over the
//! environment, an unknown key or a bad value stops the run with the
//! table, and the first line of output names every knob given. Seeds
//! default to 1..=8 (1..=4 on CoD2 and CoD4). A CoD1 map without the
//! gametype's spawns, whose script aborts the level, is skipped with a line
//! on stderr.
//!
//! `VEHICLES=0|1` sets `vc_bot_vehicles` for every CoD1 match (UO): run it
//! twice for the off/on comparison `bot_vehicles` prints per seed. That
//! example stays for its own columns and the baselines taken with it.
//!
//! `AXIS_SKILL=` / `ALLIES_SKILL=` add the bots per side at those
//! `vc_bot_skill` levels, half each (dm: `SKILLS=a,b,...`, one bot per
//! entry); without them `BOTS` join by balance at `vc_bot_skill`. An arm
//! (`COVER=` to `BASTAKE=`) takes `all`, `none`, `axis`, `allies` or `alt`
//! (axis on odd seeds, allies on even, so the map's own asymmetry cancels);
//! `dm` has no sides, so there an odd slot takes axis's arm and an even one
//! allies'. `ESCORT=` to `NEAROUT=` turn on rules that are off by default;
//! `POSTS=`, `DUCK=`, `PATROL=`, `STEPS=`, `EYES=`, `FOLLOW=`, `QUIET=`,
//! `RETAKE=`, `PLANT=`, `PUSH=`, `DOMTAKE=`, `ROAM=` and `BASTAKE=` are on
//! unless set to `none`.
//! `PUSH=`'s parts `PUSH_ENTRY=0` and `PUSH_AIM=0` turn its held entry or
//! its pre-aim off alone. `EYES=`'s parts `EYES_SPOT`, `EYES_ROLL`, `EYES_SIDES`,
//! `EYES_GUARD`, `EYES_LOOK` and `EYES_SWITCH` (`0` or `1`) set that part
//! alone where given and leave each bot's own where not, with `EYES=` given
//! or not ([`eyes_parts`]). `BOARD_WRITE=1` writes both sides' threat
//! boards in every gametype, read or not, for `SIGHT_SPLIT`'s cues.
//! On CoD2 and CoD4 any one-sided arm keys the `sight`, `lockstep` and
//! `sd` lines by arm (its one-sided features joined by `+`, else
//! `control`) instead of by team.
//! On `ctf` the actions add each carry and how it ended ([`CtfCarries`]).
//! With an arm one-sided the totals add a row per arm, named by the
//! one-sided features on for it.
//!
//! `DIGEST=1` (any game) prints a line per match, `digest <map>
//! <gametype> seed <s> ticks <n> <hex>`: a running FNV-1a 64 over each
//! bot's last run cmd and its origin, velocity, health and weapon, folded
//! after every tick in slot order. `DIGEST=<N>` adds `digest@<tick>` lines
//! every N ticks, so two runs' first differing line names the window where
//! a bot first did something else. It only reads: the other lines match a
//! run without it.
//!
//! `NETDIGEST=<N>` joins one observer client (a spectator that never picks
//! a team, at a non-LAN address so rates and `snaps` pace it) before the
//! first tick and folds every datagram the server sends each tick, to
//! anyone, in send order (address, length, bytes), into a second FNV-1a
//! 64 printed as `net@<tick>` every N ticks and `net <map> <gametype> seed
//! <s> ticks <n> <hex>` per match. The observer is a client, so it changes
//! the match: compare `NETDIGEST` runs only with `NETDIGEST` runs. CoD2's
//! challenge is salted with the wall clock, which keys every netchan byte;
//! under `NETDIGEST` the CoD2 server salts it with the frame clock
//! (`Cod2Server::test_frame_clock`). Every game masks its challenges under
//! a per-process key; `NETDIGEST` pins it to the seed
//! (`Engine::test_pin_challenges`). CoD4's observer is an in-process 1.7
//! client (`cod4::Spectator4`), its datagrams the server's own.
//! `NETDUMP=<dir>` writes the datagrams themselves, a line each
//! (`<tick> <to> <len> <hex>`), to
//! `<dir>/<game>_<map>_<gametype>_s<seed>.net`, to find the bytes behind a
//! `net@` window that parted.
//!
//! `OBSERVERS=<N>` joins N more such spectators, each at its own address,
//! whose datagrams no digest folds: a server with N human clients to build
//! snapshots for. They change the match as the `NETDIGEST` one does. On
//! CoD4 they are in-process 1.7 clients (`cod4::Spectator4`). With
//! `OBSERVERS_PLAY=1` (CoD1 and CoD4) they answer the team and weapon
//! menus and walk a canned circle, firing every other second: clients
//! in the world, whose snapshots carry the entities they see.
//!
//! `VCOD_TICK_TRACE=<dir>` writes each match's tick step log
//! (`vcod_server::tick_trace`) to `<dir>/<game>_<map>_<gametype>_s<seed>.trace`,
//! `<game>` `11`, `uo`, `cod2` or `cod4`.
//!
//! `GAME=cod2` runs CoD2 matches instead (`COD2_DIR=<install>`, maps
//! `mp_toujane` by default, `GAMETYPE=` any stock one, `dm` by default,
//! `SET=` cvars before the load): the bots of
//! `vcod-server --game cod2 --bots N --bots-shoot` (`bots::cod2`), with
//! kills, deaths, suicides, falls with each one's `fall` spot as on CoD1,
//! hits, rounds fired and the 12 s stalls split as above (held:
//! `BotBody::holds`' engaged, cover, retreat or objective, frozen by the
//! script, or on a mounted gun, on any tick of the window; `STALLS=1` prints
//! every 20th stalled bot-tick to stderr as CoD4's does; for CoD1 where
//! each stalled window begins), plus the cover-hold and lean ticks, the
//! retreats, the smoke grenades thrown and the hits answered within 1 s,
//! and the wins as CoD1's (`W;`, and a restart with none a `draw`).
//! The mounted guns' mounts, seconds manned and kills (`GUNS=0`:
//! bots leave the guns alone).
//! `SKILLS=` (one level a bot, in join order) or `AXIS_SKILL=` /
//! `ALLIES_SKILL=` set the levels; the totals split kills, hits, rounds,
//! sighted rounds and time-to-kill by weapon class and by skill, and count
//! the guns bots picked up. The feature arms and `UO` are CoD1's only.
//! `SPIKE_MS=<ms>` prints every tick past it with its phases, as CoD4's;
//! `RESTART=<n>` runs a console `map_restart` every `n` ticks, so every
//! bot spawns in one frame (the spawn wave, cod4-server-frame.md 9). Both
//! work on CoD1 too.
//!
//! `GAME=cod4` runs CoD4 1.7 matches (`COD4_DIR=<install>`, maps
//! `mp_crash` by default, `GAMETYPE=` any stock one, `war` by default,
//! `SET=` cvars before the load): the bots of `vcod-server --game cod4
//! --bots N --bots-shoot` (`bots::cod4`), with kills, deaths, suicides
//! (by means of death, `suicide means`), the `MOD_FALLING` ones among them
//! as falls with each one's `fall` spot as on CoD1, hits, rounds fired,
//! the 12 s stalls split as CoD2's, ladder ticks, the frag throws and
//! mantles, the frags' hits and kills on other players (`frags`), the
//! levels run past the first (`restarts`, a round's `fast_restart`;
//! `spawns`, a map loaded by the match's end and rotation; the maps in
//! order), the objectives' actions read off the
//! scripts each tick (bomb `pickup`, `plant`, `defuse`, `explode`, zone
//! `capture`), the wins (each level that reached `postgame`, won by the
//! side whose team score rose more over the level, else a `draw`; no
//! stock script logs `W;`), and every distinct script error the levels raised
//! (`ScriptRuntime::aborts`) with its count, per match and summed.
//! `LEAVE=<tick>,...` drops the lowest scoring bot at each of those ticks
//! (`removebot 1`), a client leaving mid-match; `OBJ=0` keeps the bots off
//! the objectives (`Cod4Bots::objectives`). `SPIKE_MS=<ms>` prints every
//! tick past it with its phases (`vcod_server::tick_profile`).
//!
//! Each match prints a `{map} seed {n} {key}: sight ...` line a key (on CoD1
//! and UO the looker's arm, on CoD2 and CoD4 its team): the lookers
//! pre-aimed when a line between two opposing bots opens after 60 quiet
//! ticks, who spots first against who stands still, the ticks to aim, and
//! the missed sights (`Onsets`). A `{key}: sight near in range pre-aimed P%
//! of N out of range P% of M` line splits its `near` onsets by whether the
//! enemy stood within the farthest a step carries to the looker
//! (`step_reach`). `SIGHTS=0` turns both off. A `{key}: lockstep P%
//! of N side S` line follows: the share of a bot's goal changes that two or
//! more teammates make to the same goal within 0.5 s (`Lockstep`). A
//! `{team}: lockstep-team P% of N side S` line per team (`axis`, `allies`)
//! counts the same changes by team, for a run keyed by arm alone (1.1 and UO,
//! `control` for both teams). It reads
//! each brain's state, which costs a second pass of the goal logic in
//! `head/bots`: `LOCKSTEP=0` turns both off (the CPU runs).
//!
//! Every `sd` match prints, per key, an `sd attack` and an `sd defend` line
//! (the role off `game["attackers"]` at each round's end), the counter
//! lines `sd plant-guard`, `sd push`, `sd step-looks`, `sd step-src`,
//! `sd step-only` and `sd step-free` (the attacking key) and `sd retake`,
//! `sd retake-frag`, `sd retake-why`, `sd retake-go` and `sd
//! planted-alive` (the defending key), and under `SIGHTS` an `sd
//! bomb-line` line ([`SdRoles`], [`SdCounts`]). The counters that read a
//! brain's `why` or its quiet stretch (`sd step-*`) need `LOCKSTEP` on.
//!
//! The respawn modes print one line a team ([`Respawn`]), keyed as the
//! `sd` lines on CoD2 and CoD4 and, on CoD1 and UO, by the looker's arm
//! with one one-sided, else by team:
//! `tdm ticks T roam R first-contact F deaths D` (`tdm`, `war`: playing
//! bot-ticks, those whose brain state reads `roam`, the median ms from a
//! spawn to the first tick fighting; the brain's state is read on these
//! gametypes whatever `LOCKSTEP` says), `zone held H of Z takers K of T
//! deaths D` (`dom`, `hq`, `koth`; then a `zone captures X wait W` line
//! a team: its captures and the live-zone ticks it waited for them, each
//! from the zone last not being its own), `ctf carry C of T captures X home H
//! deaths D` (then a `ctf drops D picked P wait W escorted E` line a team: its carries
//! ended short of a capture, those picked up again before the flag went
//! home, the ticks the flag lay out before each, and the carry ticks with
//! a playing teammate within 500 u of the carrier), `sab plants P blown B defuses X carrier-deaths Q deaths D`
//! (then a `sab escort E near N of T carry C escorted A to-plant W` line a
//! team: its bot-ticks dealt as the carrier's escort and those within 500 u
//! of him (both 0, as no deal reaches `sab`), of its playing bot-ticks, its
//! ticks carrying the bomb, those with a playing teammate within 500 u, and
//! the ticks from each plant's pickup to it)
//! and `bas breached B killed K plants P defuses X deaths D` (then a `bas
//! room open O near N cover C ticking T near M cover K takers X of P` line
//! a team: the ticks a base of the other side lay breached with no charge,
//! its playing bot-ticks within 500 u of that base's charge spot, and the
//! ticks with two or more of them there; the same for a charge ticking on
//! one of its own bases; its bot-ticks dealt a taker's part, of its
//! playing bot-ticks).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::{Duration, Instant};
use vcod_server::bots::StepSrc;
use vcod_server::bots::trial::Trials;

const TICK_MS: u64 = 50;
/// A carrier's death this near a goal (or his pickup) counts as there.
const NEAR_GOAL: f32 = 600.0;

/// What a knob's value may be.
#[derive(Clone, Copy)]
enum Kind {
    /// A whole number.
    Count,
    /// Whole numbers, comma separated.
    Counts,
    /// A number, fractions allowed.
    Ms,
    /// A `vc_bot_skill` level: a decimal in 0 to 3.
    Level,
    /// Levels, comma separated.
    Levels,
    /// `0` or `1`.
    Flag,
    /// An arm: `all`, `none`, `axis`, `allies` or `alt`; `0` and `1` where a
    /// game reads it as off or on.
    Arm,
    /// One of these words.
    Pick(&'static [&'static str]),
    /// Names in `bots::trial::TRIALS`, comma separated.
    Trials,
    /// A name, a list, a path.
    Text,
}

/// Every knob bot_match reads: name, default, kind, what it does. A
/// `KEY=VALUE` argument wins over the environment, and an unknown key or a
/// bad value stops the run before it starts.
const KNOBS: &[(&str, &str, Kind, &str)] = &[
    (
        "GAME",
        "cod1",
        Kind::Pick(&["cod1", "cod2", "cod4"]),
        "the game",
    ),
    (
        "MAPS",
        "per game",
        Kind::Text,
        "comma list (mp_carentan, mp_toujane, mp_crash)",
    ),
    ("MAP", "", Kind::Text, "alias of MAPS"),
    (
        "GAMETYPE",
        "per game",
        Kind::Text,
        "tdm on CoD1, dm on CoD2, war on CoD4",
    ),
    ("BOTS", "6", Kind::Count, "bots a match"),
    (
        "TICKS",
        "per game",
        Kind::Count,
        "12000 on CoD1, 6000 on CoD2 and CoD4",
    ),
    (
        "LEVELS",
        "1",
        Kind::Count,
        "CoD1: the exitLevels a match runs through",
    ),
    (
        "JOBS",
        "4",
        Kind::Count,
        "matches run in parallel; with more than one, each bots' pass runs on one thread (unless VCOD_BOT_THREADS says how many)",
    ),
    (
        "NAVCACHE",
        "",
        Kind::Text,
        "a directory that keeps the nav graphs between runs, over builds that change no graph code",
    ),
    ("SET", "", Kind::Text, "name=value,... cvars"),
    ("UO", "0", Kind::Flag, "CoD1: a United Offensive server"),
    (
        "VEHICLES",
        "",
        Kind::Pick(&["0", "1"]),
        "UO: vc_bot_vehicles for every match (unset: the server's default)",
    ),
    (
        "SKILLS",
        "",
        Kind::Levels,
        "a vc_bot_skill a bot, in join order",
    ),
    ("AXIS_SKILL", "", Kind::Level, "the axis bots' vc_bot_skill"),
    (
        "ALLIES_SKILL",
        "",
        Kind::Level,
        "the allied bots' vc_bot_skill",
    ),
    ("VERBOSE", "0", Kind::Flag, "print every kill"),
    (
        "DIGEST",
        "0",
        Kind::Count,
        "1: a digest line a match; N: and every N ticks",
    ),
    (
        "NETDIGEST",
        "0",
        Kind::Count,
        "N: hash every datagram, an observer joined",
    ),
    (
        "NETDUMP",
        "",
        Kind::Text,
        "a directory for the datagrams themselves",
    ),
    (
        "OBSERVERS",
        "0",
        Kind::Count,
        "spectator clients the server builds snapshots for",
    ),
    (
        "OBSERVERS_PLAY",
        "0",
        Kind::Flag,
        "CoD1, CoD4: the observers play, walking",
    ),
    (
        "VCOD_TICK_TRACE",
        "",
        Kind::Text,
        "a directory for each match's tick step log",
    ),
    (
        "TICKSTATS",
        "0",
        Kind::Pick(&["0", "1", "insns"]),
        "each phase's times, or its instructions",
    ),
    (
        "TICKDUMP",
        "",
        Kind::Text,
        "with TICKSTATS, a directory for each tick's phases",
    ),
    (
        "SPIKE_MS",
        "",
        Kind::Ms,
        "print every tick slower than this",
    ),
    ("RESTART", "0", Kind::Count, "a map_restart every N ticks"),
    (
        "STALLS",
        "0",
        Kind::Flag,
        "print stalled bot samples to stderr",
    ),
    (
        "LOCKSTEP",
        "1",
        Kind::Flag,
        "0: no `lockstep` line a match, and no brain state read (the CPU runs)",
    ),
    (
        "SIGHTS",
        "1",
        Kind::Flag,
        "0: no `sight` line a match (the crowd and CPU runs)",
    ),
    (
        "SIGHT_SPLIT",
        "0",
        Kind::Flag,
        "a `split` line per sight onset with a stiller: each side's state, angle off its view, the other's motion across it, the range, and who held the other first; and a `split-cue` line: the stiller's fight and its cues' angles off the mover",
    ),
    (
        "STILL_BY",
        "0",
        Kind::Flag,
        "an `obj <side> still by` line a match: near-objective ticks and still ticks per brain state",
    ),
    (
        "REDRAW",
        "0",
        Kind::Flag,
        "CoD1: a control, the bots' streams drawn off another seed",
    ),
    (
        "TRIAL",
        "",
        Kind::Trials,
        "CoD1: candidate rules on from the first tick (bots::trial)",
    ),
    ("CTF_TRACE", "0", Kind::Flag, "ctf: print each carry's end"),
    (
        "GUNS",
        "1",
        Kind::Flag,
        "CoD2, CoD4: 0 keeps bots off mounted guns",
    ),
    (
        "OBJ",
        "1",
        Kind::Flag,
        "CoD4: 0 keeps bots off the objectives",
    ),
    ("THROWBACK", "1", Kind::Flag, "CoD4: 0 throws no frag back"),
    (
        "LEAVE",
        "",
        Kind::Counts,
        "CoD4: ticks at which the lowest scoring bot leaves",
    ),
    ("COVER", "all", Kind::Arm, "cover and lean"),
    ("RETREAT", "all", Kind::Arm, "the retreat"),
    ("TEAMPLAY", "all", Kind::Arm, "team play"),
    ("AWARE", "all", Kind::Arm, "awareness"),
    ("FOOTWORK", "all", Kind::Arm, "moving while fighting"),
    ("WARY", "all", Kind::Arm, "varied peeks and hunts"),
    ("SQUAD", "all", Kind::Arm, "spacing out"),
    ("AIM", "all", Kind::Arm, "the hand's aim"),
    ("TACTICS", "all", Kind::Arm, "objective tactics"),
    (
        "CONVERGE",
        "all",
        Kind::Arm,
        "defenders converge on a site under attack",
    ),
    ("LANES", "all", Kind::Arm, "lanes to the objective"),
    ("FAR", "all", Kind::Arm, "far rule"),
    ("CUES", "all", Kind::Arm, "cues"),
    ("TRAVEL", "all", Kind::Arm, "travel rule"),
    ("CARRY", "all", Kind::Arm, "carry"),
    ("ESCORT", "off", Kind::Arm, "off unless set"),
    ("ROUTE", "off", Kind::Arm, "off unless set"),
    ("HOLD", "off", Kind::Arm, "off unless set"),
    ("SPRINT", "off", Kind::Arm, "off unless set"),
    ("WATCH", "off", Kind::Arm, "off unless set"),
    ("CLOSE", "off", Kind::Arm, "off unless set"),
    ("NEAROUT", "off", Kind::Arm, "off unless set"),
    ("POSTS", "all", Kind::Arm, "cover posts"),
    ("DUCK", "all", Kind::Arm, "a near miss ducks the bot"),
    ("PATROL", "all", Kind::Arm, "patrol, glances, circuit"),
    ("STEPS", "all", Kind::Arm, "a heard step turns the look"),
    (
        "EYES",
        "all",
        Kind::Arm,
        "spotting by angle, size and motion, still looks and target switches",
    ),
    (
        "FOLLOW",
        "all",
        Kind::Arm,
        "bots answer a player's \"Follow me\"",
    ),
    (
        "RETAKE",
        "all",
        Kind::Arm,
        "defenders retake a planted bomb from two ways",
    ),
    (
        "PLANT",
        "all",
        Kind::Arm,
        "S&D attackers cover the planter and the bomb from the retake's ways",
    ),
    (
        "PUSH",
        "all",
        Kind::Arm,
        "attackers enter a site apart and pre-aim its spots",
    ),
    (
        "QUIET",
        "all",
        Kind::Arm,
        "S&D attackers crouch the last stretch to a site, with no step sound",
    ),
    (
        "ROAM",
        "all",
        Kind::Arm,
        "tdm and war: the roam scored by the threat board",
    ),
    (
        "DOMTAKE",
        "all",
        Kind::Arm,
        "dom: takers dealt to the flags, the rest guard the held ones",
    ),
    (
        "BASTAKE",
        "all",
        Kind::Arm,
        "UO bas: one bot plants or defuses a charge, others hold its room",
    ),
    (
        "PUSH_ENTRY",
        "1",
        Kind::Flag,
        "PUSH's held entry, on under it unless 0",
    ),
    (
        "PUSH_AIM",
        "1",
        Kind::Flag,
        "PUSH's pre-aim, on under it unless 0",
    ),
    (
        "EYES_SPOT",
        "1",
        Kind::Flag,
        "EYES's spotting by chance; set, only where given",
    ),
    (
        "EYES_ROLL",
        "1",
        Kind::Flag,
        "EYES's roll for a moving looker's far central view; set, only where given",
    ),
    (
        "EYES_SIDES",
        "1",
        Kind::Flag,
        "EYES's walker watch on the openings beside its path; set, only where given",
    ),
    (
        "EYES_GUARD",
        "1",
        Kind::Flag,
        "EYES's guard watch on a way in; set, only where given",
    ),
    (
        "EYES_LOOK",
        "1",
        Kind::Flag,
        "EYES's still look; set, only where given",
    ),
    (
        "EYES_SWITCH",
        "1",
        Kind::Flag,
        "EYES's switch to a newcomer; set, only where given",
    ),
    (
        "BOARD_WRITE",
        "0",
        Kind::Flag,
        "1: both sides' threat boards written in every gametype, read or not",
    ),
];

/// The command line: the `KEY=VALUE` knobs and the seeds.
struct Args {
    given: HashMap<String, String>,
    seeds: Vec<u64>,
}

static ARGS: std::sync::OnceLock<Args> = std::sync::OnceLock::new();

/// Whether `v` is a value `kind` takes.
fn valid(kind: Kind, v: &str) -> bool {
    let count = |s: &str| s.trim().parse::<u64>().is_ok();
    let level = |s: &str| {
        s.trim()
            .parse::<f32>()
            .is_ok_and(|l| (0.0..=f32::from(vcod_server::bots::MAX_LEVEL)).contains(&l))
    };
    match kind {
        Kind::Count => count(v),
        Kind::Counts => v.split(',').all(count),
        Kind::Ms => v.parse::<f32>().is_ok_and(f32::is_finite),
        Kind::Level => level(v),
        Kind::Levels => v.split(',').all(level),
        Kind::Flag => matches!(v, "0" | "1"),
        Kind::Arm => matches!(v, "all" | "none" | "axis" | "allies" | "alt" | "0" | "1"),
        Kind::Pick(words) => words.contains(&v),
        Kind::Trials => v.split(',').all(|n| Trials::named(n).is_ok()),
        Kind::Text => true,
    }
}

/// The knob table, for an error.
fn knob_table() -> String {
    let mut out = String::from("knobs (KEY=VALUE beside the seeds, or in the environment):\n");
    for (name, default, _, help) in KNOBS {
        out += &format!("  {name:<16} {default:<9} {help}\n");
    }
    out
}

/// Reads the command line and checks every knob given, as an argument or
/// in the environment; prints the given ones as the run's first line.
fn parse_args(argv: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut given = HashMap::new();
    let mut seeds = Vec::new();
    for a in argv {
        if let Some((k, v)) = a.split_once('=') {
            if !KNOBS.iter().any(|n| n.0 == k) {
                return Err(format!("unknown key {k}\n{}", knob_table()));
            }
            given.insert(k.to_string(), v.to_string());
        } else {
            seeds.push(a.parse().map_err(|_| format!("{a}: a seed or KEY=VALUE"))?);
        }
    }
    for &(name, _, kind, _) in KNOBS {
        let v = given
            .get(name)
            .cloned()
            .or_else(|| std::env::var(name).ok());
        if let Some(v) = v.filter(|v| !valid(kind, v)) {
            return Err(format!(
                "{name}={v} is not a value it takes\n{}",
                knob_table()
            ));
        }
    }
    Ok(Args { given, seeds })
}

/// The parsed command line; exits with the knob table on a bad one.
fn args() -> &'static Args {
    ARGS.get_or_init(|| {
        parse_args(std::env::args().skip(1)).unwrap_or_else(|e| {
            eprintln!("bot_match: {e}");
            std::process::exit(2)
        })
    })
}

/// Knob `k`, an argument first, then the environment. `k` must be in
/// [`KNOBS`]: a read the table lacks is the tool drifting from its list.
fn knob(k: &str) -> Result<String, std::env::VarError> {
    assert!(
        KNOBS.iter().any(|n| n.0 == k),
        "bot_match reads {k}, which KNOBS lacks"
    );
    args()
        .given
        .get(k)
        .cloned()
        .ok_or(std::env::VarError::NotPresent)
        .or_else(|_| std::env::var(k))
}

/// The seeds the command line names.
fn seeds() -> Vec<u64> {
    args().seeds.clone()
}

/// Runs a match with its bots' pass on the match's own thread when matches
/// run side by side: helper threads that spin take the other matches' cores
/// and change no digest. `VCOD_BOT_THREADS` wins.
fn bot_threads<R>(side_by_side: bool, run: impl FnOnce() -> R) -> R {
    if side_by_side && std::env::var_os("VCOD_BOT_THREADS").is_none() {
        vcod_server::bots::with_threads(1, run)
    } else {
        run()
    }
}

/// The run's first line: every knob given and its value.
fn print_knobs() {
    let set: Vec<String> = KNOBS
        .iter()
        .filter_map(|&(k, ..)| knob(k).ok().map(|v| format!("{k}={v}")))
        .collect();
    if set.is_empty() {
        println!("knobs: defaults");
    } else {
        println!("knobs: {}", set.join(" "));
    }
}

/// `ctf` carries, UO's and CoD2's, off the
/// flags each tick: per flag its carrier, where he stood and his side's
/// score. A carry counts `ctf_carries`; it ends in `ctf_carry_captured`
/// (his side's score rose), else `ctf_carry_down` (he fell or dropped it),
/// with `ctf_carry_down_near_goal` those within [`NEAR_GOAL`] of the goal
/// and `ctf_carry_down_on_run` the rest. Carries running at the end count
/// `ctf_carry_at_end`. `CTF_TRACE=1` prints each carry's end to stderr:
/// its length, the run, and where the killer stood against the way home.
#[derive(Default)]
struct CtfCarries {
    last: Vec<Option<(usize, [f32; 3])>>,
    scores: [i32; 2],
    /// Per flag, the tick and place its carry started, and the ticks of it
    /// with a teammate playing within [`ESCORTED`].
    start: Vec<Option<(usize, [f32; 3])>>,
    escorted: Vec<u32>,
    /// This tick's kills, victim to killer.
    killers: HashMap<usize, usize>,
    /// Each client's team as last seen playing: a bot's rank on its side
    /// by slot, odd ranks guarding their flag (`Bot::uo_target`).
    sides: BTreeMap<usize, i32>,
    trace: Option<String>,
}

impl CtfCarries {
    fn new(label: String) -> Self {
        CtfCarries {
            trace: (crate::knob("CTF_TRACE").as_deref() == Ok("1")).then_some(label),
            ..Default::default()
        }
    }

    /// A `K;` line's victim and killer, client numbers.
    fn killed(&mut self, victim: &str, killer: &str) {
        if let (Ok(v), Ok(k)) = (victim.parse(), killer.parse()) {
            self.killers.insert(v, k);
        }
    }

    /// `bodies`: each playing body's client, team and feet.
    fn step(
        &mut self,
        tick: usize,
        flags: &[vcod_server::game::script::CtfFlag],
        origin: impl Fn(usize) -> Option<[f32; 3]>,
        bodies: &[(usize, i32, [f32; 3])],
        scores: [i32; 2],
        actions: &mut BTreeMap<String, u32>,
    ) {
        use vcod_server::game::script::TEAM_AXIS;
        let mut count = |k: &str| *actions.entry(k.to_string()).or_default() += 1;
        self.last.resize(flags.len(), None);
        self.start.resize(flags.len(), None);
        self.escorted.resize(flags.len(), 0);
        let killers = std::mem::take(&mut self.killers);
        for b in bodies {
            self.sides.insert(b.0, b.1);
        }
        let sides = &self.sides;
        let guards = |k: usize| {
            sides
                .get(&k)
                .is_some_and(|t| sides.iter().filter(|(s, u)| **s < k && *u == t).count() % 2 == 1)
        };
        for (((f, last), start), escorted) in flags
            .iter()
            .zip(self.last.iter_mut())
            .zip(self.start.iter_mut())
            .zip(self.escorted.iter_mut())
        {
            // Scores are [axis, allies]; the carrier is the other side's.
            let side = usize::from(f.team == TEAM_AXIS);
            match (*last, f.carrier) {
                (Some((c, _)), Some(n)) if c == n => {}
                (Some((c, at)), _) => {
                    if let (Some(label), Some((t0, from))) = (&self.trace, *start) {
                        let v = glam::Vec3::from;
                        let goal: [f32; 3] =
                            std::array::from_fn(|i| (f.goal.0[i] + f.goal.1[i]) * 0.5);
                        let home = (v(goal) - v(at)).truncate().normalize_or_zero();
                        let killer =
                            killers
                                .get(&c)
                                .and_then(|&k| Some((k, origin(k)?)))
                                .map(|(k, p)| {
                                    let to = (v(p) - v(at)).truncate();
                                    (
                                        to.length().round(),
                                        (to.normalize_or_zero().dot(home) * 100.0).round() / 100.0,
                                        k,
                                        if guards(k) { "guard" } else { "taker" },
                                        v(p).distance(v(from)).round(),
                                    )
                                });
                        eprintln!(
                            "{label} t{tick} carrier {c} carried {} s ({} escorted), goal {:.0} to {:.0} off, at {:?}, scored {} killer (distance, cos to the way home, slot, role, off the flag's home) {killer:?}",
                            (tick - t0) as f32 * TICK_MS as f32 / 1000.0,
                            *escorted as f32 * TICK_MS as f32 / 1000.0,
                            v(from).distance(v(goal)),
                            v(at).distance(v(goal)),
                            at.map(f32::round),
                            scores[side] > self.scores[side],
                        );
                    }
                    if scores[side] > self.scores[side] {
                        count("ctf_carry_captured");
                    } else {
                        count("ctf_carry_down");
                        let goal = std::array::from_fn(|i| (f.goal.0[i] + f.goal.1[i]) * 0.5);
                        count(
                            if glam::Vec3::from(at).distance(glam::Vec3::from(goal)) < NEAR_GOAL {
                                "ctf_carry_down_near_goal"
                            } else {
                                "ctf_carry_down_on_run"
                            },
                        );
                    }
                }
                _ => {}
            }
            *last = f.carrier.map(|c| {
                let kept = last.filter(|(l, _)| *l == c).map(|(_, at)| at);
                if kept.is_none() {
                    count("ctf_carries");
                    *start = origin(c).map(|p| (tick, p));
                    *escorted = 0;
                }
                count("ctf_carry_ticks");
                if let Some(&(_, team, at)) = bodies.iter().find(|b| b.0 == c)
                    && bodies.iter().any(|b| {
                        b.0 != c
                            && b.1 == team
                            && glam::Vec3::from(b.2).distance(glam::Vec3::from(at)) < ESCORTED
                    })
                {
                    *escorted += 1;
                    count("ctf_escorted_ticks");
                }
                (c, origin(c).or(kept).unwrap_or_default())
            });
        }
        self.scores = scores;
    }

    fn end(&self, actions: &mut BTreeMap<String, u32>) {
        let n = self.last.iter().flatten().count() as u32;
        if n > 0 {
            *actions.entry("ctf_carry_at_end".into()).or_default() += n;
        }
    }
}

/// A carry tick is escorted with a teammate this near ([`CtfCarries`],
/// the `sab escort` line).
const ESCORTED: f32 = 500.0;
/// A bot this near a `bas` charge spot is at it (the `bas room` line):
/// inside the charge's 500-unit blast.
const IN_ROOM: f32 = 500.0;

const WINDOW: usize = 240;
const RADIUS: f32 = 150.0;
/// A bot-tick is packed with this many teammates or more within
/// `PACK_RANGE` of it.
const PACK: usize = 2;
const PACK_RANGE: f32 = 400.0;

/// Which side a feature is on for (`COVER=`, `RETREAT=`, `TEAMPLAY=`,
/// `AWARE=`, `FOOTWORK=`, `WARY=`, `AIM=`).
#[derive(Clone, Copy, PartialEq)]
enum Arm {
    All,
    None,
    Axis,
    Allies,
    Alt,
}

impl Arm {
    fn parse(k: &str) -> Arm {
        Arm::read(k, crate::knob(k).ok().as_deref())
    }

    /// `k`'s arm off the value `v` given for it, `all` while unset.
    fn read(k: &str, v: Option<&str>) -> Arm {
        match v.unwrap_or("all") {
            "all" => Arm::All,
            "none" => Arm::None,
            "axis" => Arm::Axis,
            "allies" => Arm::Allies,
            "alt" => Arm::Alt,
            v => panic!("{k}={v}: all, none, axis, allies or alt"),
        }
    }

    /// An arm off by default as its knob gives it, `1` and `0` as `all` and
    /// `none`; `None` while it is unset, which leaves every bot's default.
    fn given(v: Option<&str>) -> Option<Arm> {
        Some(match v? {
            "1" | "all" => Arm::All,
            "0" | "none" => Arm::None,
            "axis" => Arm::Axis,
            "allies" => Arm::Allies,
            "alt" => Arm::Alt,
            v => panic!("{v}: all, none, axis, allies or alt"),
        })
    }

    /// Whether the feature is on for `team` ("axis", "allies", "none") in
    /// `seed`'s match.
    fn on(self, team: &str, seed: u64) -> bool {
        match self {
            Arm::All => true,
            Arm::None => false,
            Arm::Axis => team == "axis",
            Arm::Allies => team == "allies",
            Arm::Alt => team == if seed % 2 == 1 { "axis" } else { "allies" },
        }
    }

    fn one_sided(self) -> bool {
        matches!(self, Arm::Axis | Arm::Allies | Arm::Alt)
    }
}

#[derive(Clone)]
struct Opts {
    maps: Vec<String>,
    gametype: String,
    bots: usize,
    ticks: usize,
    /// `LEVELS=`: the `exitLevel`s a match runs through before it stops.
    levels: u32,
    uo: bool,
    set: Vec<(String, String)>,
    /// Console lines run once the level is up (the per-side `addbot`s).
    console: Vec<String>,
    verbose: bool,
    /// cover, retreat, team play, awareness, footwork, wariness, squad,
    /// aim, tactics, converge, lanes, far, cues, travel, carry, escort,
    /// route, hold, sprint, watch, close, nearout, posts, duck, patrol,
    /// steps, eyes, follow, retake, plant, push, quiet, roam, domtake,
    /// bastake.
    arms: [Arm; 35],
}

const FEATURES: [&str; 35] = [
    "cover", "retreat", "teamplay", "aware", "footwork", "wary", "squad", "aim", "tactics",
    "converge", "lanes", "far", "cues", "travel", "carry", "escort", "route", "hold", "sprint",
    "watch", "close", "nearout", "posts", "duck", "patrol", "steps", "eyes", "follow", "retake",
    "plant", "push", "quiet", "roam", "domtake", "bastake",
];
const ARMS: [&str; 35] = [
    "COVER", "RETREAT", "TEAMPLAY", "AWARE", "FOOTWORK", "WARY", "SQUAD", "AIM", "TACTICS",
    "CONVERGE", "LANES", "FAR", "CUES", "TRAVEL", "CARRY", "ESCORT", "ROUTE", "HOLD", "SPRINT",
    "WATCH", "CLOSE", "NEAROUT", "POSTS", "DUCK", "PATROL", "STEPS", "EYES", "FOLLOW", "RETAKE",
    "PLANT", "PUSH", "QUIET", "ROAM", "DOMTAKE", "BASTAKE",
];

/// The side a client's arms follow: its team, or in `dm` its slot's
/// parity (odd plays axis's arm).
fn arm_side(num: &str, team: &str, dm: bool) -> &'static str {
    match (dm, team) {
        (true, _) => match num.parse::<usize>() {
            Ok(s) if s % 2 == 1 => "axis",
            Ok(_) => "allies",
            Err(_) => "none",
        },
        (false, "axis") => "axis",
        (false, "allies") => "allies",
        _ => "none",
    }
}

impl Opts {
    /// The one-sided features on for `team`, the arm its tallies land in.
    fn arm(&self, team: &str, seed: u64) -> String {
        arm_key(FEATURES.into_iter().zip(self.arms), team, seed)
    }

    /// A [`Respawn`] line's key: [`Self::arm`] with an arm one-sided, else
    /// the team, as [`MatchArms::key`], so a run with no arm keeps its
    /// teams apart.
    fn team_key(&self, team: &str, seed: u64) -> String {
        if self.arms.iter().any(|a| a.one_sided()) {
            self.arm(team, seed)
        } else {
            team.into()
        }
    }
}

/// The arm key of a client on `side` in `seed`'s match: the one-sided
/// features of `arms` on for it, joined by `+`, else `control`.
fn arm_key(arms: impl IntoIterator<Item = (&'static str, Arm)>, side: &str, seed: u64) -> String {
    let on: Vec<&str> = (arms.into_iter())
        .filter(|(_, a)| a.one_sided() && a.on(side, seed))
        .map(|(f, _)| f)
        .collect();
    if on.is_empty() {
        "control".into()
    } else {
        on.join("+")
    }
}

/// One side of the tally: a team, or a skill level.
#[derive(Default, Clone)]
struct Tally {
    kills: u32,
    deaths: u32,
    suicides: u32,
    /// Deaths to `MOD_FALLING`, counted among the suicides too.
    falls: u32,
    team_kills: u32,
    damage: u64,
    ttk_ms: Vec<u64>,
    /// Bot-ticks played and the lives they made up.
    life_ticks: u64,
    lives: u32,
    /// Wounds, and those died of within 5 s.
    wounds: u32,
    wound_deaths: u32,
    /// Retreats started hurt and dry.
    hurt: u32,
    dry: u32,
    /// Retreats ended, by how ([`RETREAT_ENDS`]), and those that reached
    /// their cover.
    retreat_ends: [u32; RETREAT_ENDS.len()],
    retreat_reached: u32,
    /// Bot-ticks holding a cover spot, and leaning.
    hold: u64,
    lean: u64,
    /// Hits a bot took from an enemy (one per attacker until answered or
    /// 1 s on), those whose attacker it targeted within 1 s, and those it
    /// answered within 1 s with its trigger down and that attacker its
    /// target.
    hits_taken: u32,
    turned: u32,
    answered: u32,
    /// A bot's deaths to an enemy, and those whose killer it never
    /// targeted this life.
    killed: u32,
    blindsided: u32,
    /// Bot-ticks playing with a teammate playing, the sum of their
    /// distances to the nearest one, and those with [`PACK`] or more
    /// teammates inside [`PACK_RANGE`].
    mate_ticks: u64,
    mate_dist: f64,
    packed: u64,
    aim: Aim,
    kit: Kit,
    peeks: Peeks,
    /// Walking bot-ticks (`BotBody::walking` this tick and the last), the
    /// sum of their view turns in degrees, and those that turned more than
    /// [`SNAP_DEG`].
    walk_ticks: u64,
    walk_turn: f64,
    snaps: u64,
    fights: Fights,
}

/// A walking view turned more than this in one tick has snapped.
const SNAP_DEG: f32 = 30.0;

/// Grenades and the clip a fight starts on: throws, the hits and kills
/// their blasts made on others (`MOD_GRENADE_SPLASH`), the throwers they
/// killed (`own`) and the teammates (`team`), engagements started with a
/// bullet weapon in hand and the clip fractions they started on, summed;
/// last, the throws into a held `bas` room (`room`).
#[derive(Default, Clone)]
struct Kit {
    throws: u32,
    room_throws: u32,
    grenade_hits: u32,
    grenade_kills: u32,
    own_frags: u32,
    team_frags: u32,
    engages: u32,
    clip_sum: f64,
}

impl Kit {
    fn add(&mut self, o: &Kit) {
        self.throws += o.throws;
        self.room_throws += o.room_throws;
        self.grenade_hits += o.grenade_hits;
        self.grenade_kills += o.grenade_kills;
        self.own_frags += o.own_frags;
        self.team_frags += o.team_frags;
        self.engages += o.engages;
        self.clip_sum += o.clip_sum;
    }

    fn line(&self) -> String {
        format!(
            "grenades thrown {:4} hits {:3} kills {:3} own {:2} team {:2} engagements {:5} clip at start {:3.0}% room {:2}",
            self.throws,
            self.grenade_hits,
            self.grenade_kills,
            self.own_frags,
            self.team_frags,
            self.engages,
            100.0 * self.clip_sum / f64::from(self.engages.max(1)),
            self.room_throws,
        )
    }

    /// One bot-tick: the throws since `life`'s last count, and an
    /// engagement on the tick tracking starts.
    fn step(life: &mut Life, body: Option<&vcod_server::bots::BotBody>) -> Kit {
        let mut k = Kit::default();
        let throws = body.map_or(life.throws, |b| b.throws);
        k.throws = throws.saturating_sub(life.throws);
        life.throws = throws;
        let room = body.map_or(life.room_throws, |b| b.room_throws);
        k.room_throws = room.saturating_sub(life.room_throws);
        life.room_throws = room;
        let engaged = body.is_some_and(|b| b.playing && b.engaged);
        if engaged
            && !life.engaged
            && let Some(b) = body.filter(|b| b.clip_size > 0 && b.clip >= 0)
        {
            k.engages = 1;
            k.clip_sum = f64::from(b.clip) / f64::from(b.clip_size);
        }
        life.engaged = engaged;
        k
    }
}

/// The aim columns: rounds fired, bullet hits,
/// targets acquired with none tracked, and the ms from each to its first
/// round and its first bullet hit at that target.
#[derive(Default, Clone)]
struct Aim {
    shots: u64,
    hits: u64,
    acquired: u32,
    first_shot_ms: Vec<u64>,
    first_hit_ms: Vec<u64>,
}

impl Aim {
    fn add(&mut self, o: &Aim) {
        self.shots += o.shots;
        self.hits += o.hits;
        self.acquired += o.acquired;
        self.first_shot_ms.extend(&o.first_shot_ms);
        self.first_hit_ms.extend(&o.first_hit_ms);
    }

    fn line(&self) -> String {
        let spread = |v: &[u64]| {
            let mut t = v.to_vec();
            t.sort_unstable();
            let mean = t.iter().sum::<u64>() / t.len().max(1) as u64;
            let pct = 100.0 * t.len() as f32 / self.acquired.max(1) as f32;
            (mean, t.get(t.len() / 2).copied().unwrap_or(0), pct)
        };
        let (shot, shot_mid, shot_pct) = spread(&self.first_shot_ms);
        let (hit, hit_mid, hit_pct) = spread(&self.first_hit_ms);
        format!(
            "shots {:6} hits {:5} accuracy {:4.1}% sight to shot mean {:4} median {:4} ms, {:4.1}% of {} acquired fired on; sight to hit mean {:4} median {:4} ms, {:4.1}% hit",
            self.shots,
            self.hits,
            100.0 * self.hits as f32 / self.shots.max(1) as f32,
            shot,
            shot_mid,
            shot_pct,
            self.acquired,
            hit,
            hit_mid,
            hit_pct,
        )
    }
}

/// A live bot's view turned more than these in one tick, yaw or pitch
/// (degrees), has snapped.
const VIEW_SNAP_YAW: f32 = 30.0;
const VIEW_SNAP_PITCH: f32 = 20.0;
/// A view pitched more than this down (degrees) with no target tracked,
/// off a ladder, looks low.
const LOW_LOOK_DEG: f32 = 30.0;
/// A body moved further than this in one tick (units) was put there: a
/// spawn or a round's restart, whose new view is no snap.
const VIEW_TELEPORT: f32 = 128.0;

/// The view line on every engine, `{map} seed {n}: view snaps S per
/// bot-minute low-look P% path S1 other S2`: a live bot's ticks, those
/// whose view snapped since its live tick before ([`VIEW_SNAP_YAW`],
/// [`VIEW_SNAP_PITCH`]), and those that looked low ([`LOW_LOOK_DEG`]). The
/// snaps split into those on a tick whose view the walk needed on its path
/// (`BotBody::path_view`) and the others. A death, a spell off the field
/// or a teleport ([`VIEW_TELEPORT`]) starts the bot's view afresh.
#[derive(Default, Clone)]
struct View {
    /// Each live bot's view angles and origin on its last tick.
    last: HashMap<usize, ([f32; 3], [f32; 3])>,
    ticks: u64,
    snaps: u64,
    path_snaps: u64,
    low: u64,
}

/// One live tick for [`View::step`]: the view angles (degrees, pitch down
/// positive), the origin, and whether the bot tracks a target, is on a
/// ladder and has the path's view (`BotBody::path_view`).
#[derive(Clone, Copy)]
struct ViewTick {
    angles: [f32; 3],
    at: [f32; 3],
    engaged: bool,
    ladder: bool,
    path: bool,
}

/// An angle in degrees as -180 to 180.
fn signed_deg(a: f32) -> f32 {
    (a + 180.0).rem_euclid(360.0) - 180.0
}

impl View {
    /// One tick of the bot in `slot`, `None` while it does not play.
    fn step(&mut self, slot: usize, live: Option<ViewTick>) {
        let Some(ViewTick {
            angles,
            at,
            engaged,
            ladder,
            path,
        }) = live
        else {
            self.last.remove(&slot);
            return;
        };
        self.ticks += 1;
        if let Some((was, from)) = self.last.insert(slot, (angles, at))
            && glam::Vec3::from(at).distance(glam::Vec3::from(from)) <= VIEW_TELEPORT
        {
            let yaw = signed_deg(angles[1] - was[1]).abs();
            let pitch = (signed_deg(angles[0]) - signed_deg(was[0])).abs();
            let snap = yaw > VIEW_SNAP_YAW || pitch > VIEW_SNAP_PITCH;
            self.snaps += u64::from(snap);
            self.path_snaps += u64::from(snap && path);
        }
        self.low += u64::from(!engaged && !ladder && signed_deg(angles[0]) > LOW_LOOK_DEG);
    }

    fn line(&self) -> String {
        let minutes = self.ticks as f64 * TICK_MS as f64 / 60_000.0;
        let per = |n: u64| n as f64 / minutes.max(f64::MIN_POSITIVE);
        format!(
            "view snaps {:.2} per bot-minute low-look {:.2}% path {:.2} other {:.2}",
            per(self.snaps),
            100.0 * self.low as f64 / self.ticks.max(1) as f64,
            per(self.path_snaps),
            per(self.snaps - self.path_snaps),
        )
    }
}

/// `LOCKSTEP=0` turns the [`Lockstep`] tally off, and with it the brain
/// state it reads (`Bot::why`).
fn lockstep() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| knob("LOCKSTEP").as_deref() != Ok("0"))
}

/// `SIGHTS=0` turns the sight onset tally ([`Onsets`]) off.
fn sights() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| knob("SIGHTS").as_deref() != Ok("0"))
}

/// `SIGHT_SPLIT=1`: print each onset with a stiller ([`SplitRow`]).
fn sight_split() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| knob("SIGHT_SPLIT").as_deref() == Ok("1"))
}

/// Ticks of closed line, or of a pair beyond [`vcod_server::bots::SHOOT_RANGE`], before an
/// opening line is an onset, and of life both bots need.
const ONSET_QUIET: u32 = 60;
/// The line is sampled every this many ticks; targets and aim every tick.
const SIGHT_EVERY: usize = 2;
/// The angle off a bot's view forward within which it is pre-aimed (degrees).
const PRE_AIM_DEG: f32 = 20.0;
/// Ticks after an onset in which the first holder of the other as a target
/// is the one who spotted first.
const SPOT_TICKS: u32 = 60;
/// Mean speeds closer than this (units a second) over [`SPEED_TICKS`] tell
/// no stiller from a mover.
const SPEED_GAP: f32 = 20.0;
const SPEED_TICKS: usize = 20;
/// An onset this near (units) is missed when its line stays open
/// [`MISSED_TICKS`] with neither bot targeting the other.
const MISSED_RANGE: f32 = 600.0;
const MISSED_TICKS: u32 = 40;
/// An onset's aim delays are read for this many ticks, as long as its line
/// stays open.
const AIM_TICKS: u32 = 100;

/// A CoD2 or CoD4 client's side for [`Onsets`]: `axis`, `allies`, else `none`.
fn sight_team(team: &str) -> &str {
    match team {
        "axis" | "allies" => team,
        _ => "none",
    }
}

/// Sets a brain's flag for an arm.
type SetFlag = fn(&mut vcod_server::bots::Bot, bool);

/// The arms set only when given, and the brain flag each sets on CoD2
/// and CoD4. `ESCORT=` is off by default,
/// `EYES=`, `FOLLOW=`, `QUIET=`, `RETAKE=`, `PLANT=`, `PUSH=`, `DOMTAKE=`,
/// `ROAM=` and `BASTAKE=` on. CoD1 sets them through its test hooks.
const OFF_ARMS: [(&str, SetFlag); 10] = [
    ("ESCORT", |b, on| b.ctf_escort = on),
    ("EYES", |b, on| b.eyes = on),
    ("FOLLOW", |b, on| b.follow = on),
    ("RETAKE", |b, on| b.retake = on),
    ("PLANT", |b, on| b.plant_watch = on),
    ("PUSH", |b, on| b.push = on),
    ("QUIET", |b, on| b.quiet = on),
    ("ROAM", |b, on| b.roam_board = on),
    ("DOMTAKE", |b, on| b.dom_take = on),
    ("BASTAKE", |b, on| b.bas_take = on),
];

/// `PUSH=`'s parts as `value` gives them: the held entry and the pre-aim,
/// each on unless `0`.
fn push_parts(value: impl Fn(&str) -> Option<String>) -> (bool, bool) {
    let on = |k: &str| value(k).as_deref() != Some("0");
    (on("PUSH_ENTRY"), on("PUSH_AIM"))
}

/// `EYES=`'s part knobs, in `Part`'s order (`Bot::eyes_parts`).
const EYES_PARTS: [&str; 6] = [
    "EYES_SPOT",
    "EYES_ROLL",
    "EYES_SIDES",
    "EYES_GUARD",
    "EYES_LOOK",
    "EYES_SWITCH",
];

/// `EYES=`'s parts as `value` gives them: `Some` only where a knob is
/// given, on unless `0`, so an unset part keeps the bot's own.
fn eyes_parts(value: impl Fn(&str) -> Option<String>) -> [Option<bool>; 6] {
    EYES_PARTS.map(|k| value(k).map(|v| v != "0"))
}

/// `BOARD_WRITE=1`: both sides' boards written in every gametype.
fn board_write() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| knob("BOARD_WRITE").as_deref() == Ok("1"))
}

/// What a CoD2 or CoD4 match reads of the arm knobs, once: the one-sided
/// arms its lines key by, the arms set only when given ([`OFF_ARMS`]),
/// `PUSH=`'s parts and `EYES=`'s.
struct MatchArms {
    one_sided: Vec<(&'static str, Arm)>,
    off: Vec<(Arm, SetFlag)>,
    /// [`push_parts`].
    push_parts: (bool, bool),
    /// [`eyes_parts`].
    eyes_parts: [Option<bool>; 6],
}

impl MatchArms {
    /// The arms off the knob values `value` gives (`None` for unset).
    fn read(value: impl Fn(&str) -> Option<String>) -> Self {
        let given = |k: &str| Arm::given(value(k).as_deref());
        MatchArms {
            one_sided: (ARMS.into_iter().zip(FEATURES))
                .filter_map(|(k, f)| Some((f, given(k)?)))
                .filter(|(_, a)| a.one_sided())
                .collect(),
            off: (OFF_ARMS.into_iter())
                .filter_map(|(k, set)| Some((given(k)?, set)))
                .collect(),
            push_parts: push_parts(&value),
            eyes_parts: eyes_parts(&value),
        }
    }

    /// The tally key of the client in `slot` on `team`: with an arm
    /// one-sided, its arm as CoD1 keys its lines ([`Opts::arm`]), else its
    /// team, as those engines' `obj` lines are keyed, or `dm` off one.
    fn key(&self, slot: usize, team: &str, dm: bool, seed: u64) -> String {
        if self.one_sided.is_empty() {
            return match sight_team(team) {
                "none" => "dm".into(),
                t => t.into(),
            };
        }
        let side = arm_side(&slot.to_string(), team, dm);
        arm_key(self.one_sided.iter().copied(), side, seed)
    }

    /// The arms given on `bots`, each bot by its side (its team, in `dm`
    /// its slot). An unset arm leaves every bot's default. `PUSH=`'s parts
    /// and the `EYES=` parts given apply with or without an arm.
    fn apply<'a>(
        &self,
        bots: impl Iterator<Item = (&'a usize, &'a mut vcod_server::bots::Bot)>,
        dm: bool,
        seed: u64,
    ) {
        if self.off.is_empty() && self.eyes_parts == [None; 6] && self.push_parts == (true, true) {
            return;
        }
        for (slot, bot) in bots {
            bot.eyes_parts = bot.eyes_parts.with(self.eyes_parts);
            (bot.push_entry, bot.push_aim) = self.push_parts;
            if self.off.is_empty() {
                continue;
            }
            let side = arm_side(&slot.to_string(), bot.team(), dm);
            for (arm, set) in &self.off {
                set(bot, arm.on(side, seed));
            }
        }
    }
}

/// The farthest an enemy's step carries to a bot of `hearing`
/// (`Skill::hearing`), units: a sprinted step's.
fn step_reach(hearing: f32) -> f32 {
    vcod_server::bots::HEAR_SPRINT * hearing
}

/// Within [`OBJ_NEAR`] of the objective's `point`.
fn near_objective(at: [f32; 3], point: Option<[f32; 3]>) -> bool {
    point.is_some_and(|p| glam::Vec3::from(at).distance(glam::Vec3::from(p)) < OBJ_NEAR)
}

/// One live bot's tick for [`Onsets`].
struct SightBot {
    slot: usize,
    /// `axis`, `allies` or `none`: two bots on the same side but `none` are
    /// no pair.
    team: String,
    /// The tally key: the looker's arm.
    key: String,
    origin: [f32; 3],
    /// Its eye and chest, the points the sight trace runs between.
    eye: [f32; 3],
    chest: [f32; 3],
    /// Its view angles in degrees, pitch down positive.
    view: [f32; 3],
    /// Within [`OBJ_NEAR`] of its objective's point.
    near_obj: bool,
    /// The farthest an enemy's step carries to it ([`step_reach`]).
    reach: f32,
    /// Its target, and the enemy a seen recall remembers.
    target: Option<usize>,
    recall: Option<usize>,
    /// Its fight code aims at the target this tick.
    aimed: bool,
    /// Its brain's state (`Server::bot_still_why`), for [`SplitRow`].
    why: &'static str,
    /// With `SIGHT_SPLIT`, what its cues point at, for [`SplitCue`].
    cues: Option<SightCues>,
}

/// What a bot's cues point at this tick, for `SIGHT_SPLIT`: its target's
/// chest, the board contacts it reads with each one's age in ms
/// (`test_board_read`), where the enemy comes from (`test_enemy_from`) and
/// what its post watches (`test_post_watched`).
#[derive(Clone, Default)]
struct SightCues {
    target: Option<[f32; 3]>,
    board: Vec<([f32; 3], i32)>,
    enemy_from: Option<[f32; 3]>,
    watched: Option<[f32; 3]>,
}

/// The stiller's side of an onset for the `split-cue` line: whether it
/// fights another enemy, that one's range and whether it lies in the
/// central view, and the flat angles between the mover's bearing and its
/// freshest read board contact, its nearest one, `enemy_from` and its
/// post's watch (`None` prints `-`).
#[derive(Clone, Default, PartialEq, Debug)]
struct SplitCue {
    fight: bool,
    target_range: Option<f32>,
    target_central: Option<bool>,
    board_fresh: Option<f32>,
    board_best: Option<f32>,
    from: Option<f32>,
    way: Option<f32>,
}

impl SplitCue {
    /// The stiller `st`'s cues at its onset with the mover `mv`.
    fn of(st: &SightBot, mv: &SightBot) -> SplitCue {
        let Some(c) = st.cues.as_ref() else {
            return SplitCue::default();
        };
        let fight = st.target.is_some_and(|t| t != mv.slot);
        let target = c.target.filter(|_| fight);
        let off = |at: [f32; 3]| cue_angle(st.origin, mv.origin, at);
        let fresh = (c.board.iter()).min_by_key(|(_, age)| *age);
        SplitCue {
            fight,
            target_range: target.map(|t| glam::Vec3::from(t).distance(glam::Vec3::from(st.eye))),
            target_central: target
                .and_then(|t| off_view_at(st, t))
                .map(|d| d <= vcod_server::bots::CENTRAL_DEG),
            board_fresh: fresh.and_then(|(at, _)| off(*at)),
            board_best: (c.board.iter())
                .filter_map(|(at, _)| off(*at))
                .min_by(f32::total_cmp),
            from: c.enemy_from.and_then(off),
            way: c.watched.and_then(off),
        }
    }

    /// The line past its `{map} seed {n} {key}: ` head.
    fn line(&self) -> String {
        let deg = |d: Option<f32>| d.map_or("-".into(), |d| format!("{d:.0}"));
        format!(
            "split-cue fight {} target-range {} target-central {} board-fresh {} board-best {} from {} way {}",
            u8::from(self.fight),
            deg(self.target_range),
            self.target_central
                .map_or("-".into(), |c| u8::from(c).to_string()),
            deg(self.board_fresh),
            deg(self.board_best),
            deg(self.from),
            deg(self.way),
        )
    }
}

/// Degrees between the flat bearings from `from` to `mover` and to `cue`,
/// 0 to 180; none when either lies straight above or below.
fn cue_angle(from: [f32; 3], mover: [f32; 3], cue: [f32; 3]) -> Option<f32> {
    let yaw = |p: [f32; 3]| {
        let d = glam::Vec2::new(p[0] - from[0], p[1] - from[1]);
        (d != glam::Vec2::ZERO).then(|| d.y.atan2(d.x).to_degrees())
    };
    let d = (yaw(cue)? - yaw(mover)?).rem_euclid(360.0);
    Some(if d > 180.0 { 360.0 - d } else { d })
}

/// One onset with a stiller, for `SIGHT_SPLIT`: the still and the moving
/// side's state, speed, angle off its view to the other's chest, eye
/// height, the other's motion across its line of sight, the range, and who spotted
/// first (`S`, `M`, `T` a tie, `N` none in [`SPOT_TICKS`]) and when.
#[derive(Clone)]
struct SplitRow {
    key: String,
    why: [&'static str; 2],
    speed: [f32; 2],
    off: [f32; 2],
    height: [f32; 2],
    across: [f32; 2],
    range: f32,
    outcome: char,
    age: u32,
    /// The stiller's cues, printed as the `split-cue` line after it.
    cue: SplitCue,
}

/// One tally key's counts, printed as the `sight` line.
#[derive(Default, Clone)]
struct SightLine {
    /// Lookers at an onset, those pre-aimed, and the same near their
    /// objective.
    looks: u64,
    pre: u64,
    near_looks: u64,
    near_pre: u64,
    /// Of those near, the onsets within the looker's [`SightBot::reach`]
    /// of the enemy, and those pre-aimed; the rest are out of range.
    in_looks: u64,
    in_pre: u64,
    /// Onsets with a stiller and a spotter, those the stiller side spotted
    /// first, and ties.
    spots: u64,
    stiller_first: u64,
    ties: u64,
    /// Ticks from an onset to each side's first aimed tick. A median over the
    /// onsets whose bot aimed before its line shut or [`AIM_TICKS`] passed:
    /// a slower reaction is not counted, so the median reads low.
    delay_stiller: Vec<u32>,
    delay_mover: Vec<u32>,
    /// Onsets within [`MISSED_RANGE`], by looker, and those missed.
    close: u64,
    missed: u64,
}

fn median(v: &[u32]) -> u32 {
    let mut v = v.to_vec();
    v.sort_unstable();
    v.get(v.len() / 2).copied().unwrap_or(0)
}

impl SightLine {
    fn line(&self) -> String {
        let pct = |n: u64, of: u64| 100.0 * n as f64 / of.max(1) as f64;
        format!(
            "sight pre-aimed {:.1}% of {} near {:.1}% of {} first-sight stiller {:.1}% of {} ties {} aim-delay stiller {} mover {} missed {:.1}% of {}",
            pct(self.pre, self.looks),
            self.looks,
            pct(self.near_pre, self.near_looks),
            self.near_looks,
            pct(self.stiller_first, self.spots),
            self.spots,
            self.ties,
            median(&self.delay_stiller),
            median(&self.delay_mover),
            pct(self.missed, self.close),
            self.close,
        )
    }

    /// The `near` share split by hearing range: in and out of it.
    fn range_line(&self) -> String {
        let pct = |n: u64, of: u64| 100.0 * n as f64 / of.max(1) as f64;
        let (out_looks, out_pre) = (self.near_looks - self.in_looks, self.near_pre - self.in_pre);
        format!(
            "sight near in range pre-aimed {:.1}% of {} out of range {:.1}% of {}",
            pct(self.in_pre, self.in_looks),
            self.in_looks,
            pct(out_pre, out_looks),
            out_looks,
        )
    }
}

/// How an onset's missed-sight check stands.
#[derive(Clone, Copy, PartialEq)]
enum Missing {
    /// Not within range, or settled.
    Off,
    Watching,
}

/// An onset's pending reads.
#[derive(Clone)]
struct Episode {
    start: u32,
    /// The side the lower mean speed puts still, as a slot.
    stiller: Option<usize>,
    /// Its row in `Onsets::split`, with `SIGHT_SPLIT`.
    row: Option<usize>,
    spot_open: bool,
    /// Whether each bot has aimed at the other since the onset, lower slot
    /// first; its delay is recorded on the first such tick.
    aimed: [bool; 2],
    missing: Missing,
}

/// A pair of opposing bots, the lower slot first.
#[derive(Clone)]
struct Pair {
    born: u32,
    last_open: Option<u32>,
    was_open: bool,
    episode: Option<Episode>,
}

/// The sight onset tally on one engine: when a line between two opposing
/// bots opens after a quiet spell, who is already looking, who spots first
/// (the stiller or the mover), how long each takes to aim, and the onsets
/// nobody answers. One [`SightLine`] a key (the looker's arm); an onset's
/// pair reads go to the key of the stiller (a tie or no stiller: the lower
/// slot), its aim delays to each bot's own, the rest to each looker's. A
/// pair's missed sight counts for both lookers, so across an `alt` run's
/// arms the `missed` shares are equal: compare them between runs.
#[derive(Default, Clone)]
struct Onsets {
    lines: BTreeMap<String, SightLine>,
    pairs: HashMap<(usize, usize), Pair>,
    /// Ticks each present bot has lived, and its last origins.
    life: HashMap<usize, u32>,
    trail: HashMap<usize, VecDeque<[f32; 3]>>,
    /// `SIGHT_SPLIT`'s rows.
    split: Vec<SplitRow>,
}

impl Onsets {
    /// The `sight` line of each key.
    fn print(&self, map: &str, seed: u64) {
        for (k, l) in &self.lines {
            println!("{map} seed {seed} {k}: {}", l.line());
            println!("{map} seed {seed} {k}: {}", l.range_line());
        }
        for r in &self.split {
            println!(
                "{map} seed {seed} {}: split still {} mover {} speed {:.0} {:.0} off {:.0} {:.0} height {:.0} {:.0} across {:.0} {:.0} range {:.0} first {} age {}",
                r.key,
                r.why[0],
                r.why[1],
                r.speed[0],
                r.speed[1],
                r.off[0],
                r.off[1],
                r.height[0],
                r.height[1],
                r.across[0],
                r.across[1],
                r.range,
                r.outcome,
                r.age,
            );
            println!("{map} seed {seed} {}: {}", r.key, r.cue.line());
        }
    }

    /// The last tick's velocity of `slot`, units a second.
    fn velocity(&self, slot: usize) -> glam::Vec3 {
        let t = &self.trail[&slot];
        match (t.iter().nth_back(1), t.back()) {
            (Some(a), Some(b)) => {
                (glam::Vec3::from(*b) - glam::Vec3::from(*a)) * (1000.0 / TICK_MS as f32)
            }
            _ => glam::Vec3::ZERO,
        }
    }

    /// Mean speed (units a second) over the trail's steps.
    fn speed(&self, slot: usize) -> f32 {
        let t = &self.trail[&slot];
        let path: f32 = t
            .iter()
            .zip(t.iter().skip(1))
            .map(|(a, b)| glam::Vec3::from(*a).distance(glam::Vec3::from(*b)))
            .sum();
        path / (t.len().saturating_sub(1).max(1) as f32 * TICK_MS as f32 / 1000.0)
    }

    /// One tick: every live bot (`bots`), and `line(from, to)`, whether
    /// `from`'s sight reaches `to`, asked every [`SIGHT_EVERY`] ticks.
    fn step(&mut self, tick: usize, bots: &[SightBot], mut line: impl FnMut(usize, usize) -> bool) {
        let now = tick as u32;
        let slots: HashSet<usize> = bots.iter().map(|b| b.slot).collect();
        self.life.retain(|s, _| slots.contains(s));
        self.trail.retain(|s, _| slots.contains(s));
        for b in bots {
            let t = self.trail.entry(b.slot).or_default();
            // A body put elsewhere (a spawn, a round's restart) starts its life afresh.
            if t.back().is_some_and(|p| {
                glam::Vec3::from(*p).distance(glam::Vec3::from(b.origin)) > VIEW_TELEPORT
            }) {
                t.clear();
                self.life.remove(&b.slot);
            }
            t.push_back(b.origin);
            if t.len() > SPEED_TICKS + 1 {
                t.pop_front();
            }
            *self.life.entry(b.slot).or_default() += 1;
            self.lines.entry(b.key.clone()).or_default();
        }
        let by_slot: HashMap<usize, &SightBot> = bots.iter().map(|b| (b.slot, b)).collect();
        self.pairs.retain(|(a, b), _| {
            by_slot.get(a).is_some_and(|x| {
                by_slot
                    .get(b)
                    .is_some_and(|y| x.team != y.team || x.team == "none")
            })
        });
        let mut slots: Vec<usize> = slots.into_iter().collect();
        slots.sort_unstable();
        for (i, &a) in slots.iter().enumerate() {
            for &b in &slots[i + 1..] {
                let (x, y) = (by_slot[&a], by_slot[&b]);
                if x.team == y.team && x.team != "none" {
                    continue;
                }
                self.pair(now, x, y, &mut line);
            }
        }
    }

    fn pair(
        &mut self,
        now: u32,
        a: &SightBot,
        b: &SightBot,
        line: &mut impl FnMut(usize, usize) -> bool,
    ) {
        let key = (a.slot, b.slot);
        let sample = (now as usize).is_multiple_of(SIGHT_EVERY);
        let dist = glam::Vec3::from(a.origin).distance(glam::Vec3::from(b.origin));
        let open = sample.then(|| {
            dist <= vcod_server::bots::SHOOT_RANGE && (line(a.slot, b.slot) || line(b.slot, a.slot))
        });
        let mut p = self.pairs.remove(&key).unwrap_or(Pair {
            born: now,
            last_open: None,
            was_open: false,
            episode: None,
        });
        let holds = a.target == Some(b.slot)
            || b.target == Some(a.slot)
            || a.recall == Some(b.slot)
            || b.recall == Some(a.slot);
        // The pending reads of the onset under way.
        if let Some(mut e) = p.episode.take() {
            let age = now - e.start;
            let alive = open != Some(false) && age <= AIM_TICKS;
            // A line shut before the 40 ticks are up is no missed sight.
            if alive {
                self.read(&mut e, now, a, b);
                p.episode = Some(e);
            }
        }
        if open == Some(true) {
            let quiet = now - p.last_open.unwrap_or(p.born);
            let lived = [a.slot, b.slot]
                .iter()
                .all(|s| self.life.get(s).copied().unwrap_or(0) > ONSET_QUIET);
            if !p.was_open && quiet >= ONSET_QUIET && lived && !holds {
                p.episode = Some(self.onset(now, a, b, dist));
            }
            p.last_open = Some(now);
            p.was_open = true;
        } else if open == Some(false) {
            p.was_open = false;
        }
        self.pairs.insert(key, p);
    }

    /// An onset at `now`: the lookers' pre-aim and the stiller.
    fn onset(&mut self, now: u32, a: &SightBot, b: &SightBot, dist: f32) -> Episode {
        for (me, to) in [(a, b), (b, a)] {
            let l = self.lines.entry(me.key.clone()).or_default();
            let pre = pre_aimed(me, to);
            l.looks += 1;
            l.pre += u64::from(pre);
            if me.near_obj {
                l.near_looks += 1;
                l.near_pre += u64::from(pre);
                if dist <= me.reach {
                    l.in_looks += 1;
                    l.in_pre += u64::from(pre);
                }
            }
            if dist < MISSED_RANGE {
                l.close += 1;
            }
        }
        let (sa, sb) = (self.speed(a.slot), self.speed(b.slot));
        let stiller =
            ((sa - sb).abs() >= SPEED_GAP).then_some(if sa < sb { a.slot } else { b.slot });
        let row = stiller.filter(|_| sight_split()).map(|s| {
            let (st, mv) = if s == a.slot { (a, b) } else { (b, a) };
            let across = |me: &SightBot, to: &SightBot| {
                let line =
                    (glam::Vec3::from(to.chest) - glam::Vec3::from(me.eye)).normalize_or_zero();
                let v = self.velocity(to.slot);
                (v - line * v.dot(line)).length()
            };
            self.split.push(SplitRow {
                key: st.key.clone(),
                why: [st.why, mv.why],
                speed: [self.speed(st.slot), self.speed(mv.slot)],
                off: [off_view(st, mv), off_view(mv, st)].map(|d| d.unwrap_or(0.0)),
                height: [st.eye[2] - st.origin[2], mv.eye[2] - mv.origin[2]],
                across: [across(st, mv), across(mv, st)],
                range: dist,
                outcome: 'N',
                age: 0,
                cue: SplitCue::of(st, mv),
            });
            self.split.len() - 1
        });
        Episode {
            start: now,
            stiller,
            row,
            spot_open: true,
            aimed: [false; 2],
            missing: if dist < MISSED_RANGE {
                Missing::Watching
            } else {
                Missing::Off
            },
        }
    }

    /// One tick of an onset's reads: the first holder of the other, the
    /// first aimed ticks, and the missed check.
    fn read(&mut self, e: &mut Episode, now: u32, a: &SightBot, b: &SightBot) {
        let age = now - e.start;
        let holds = [a.target == Some(b.slot), b.target == Some(a.slot)];
        // The first sight counts only within SPOT_TICKS of the onset.
        if e.spot_open && age > SPOT_TICKS {
            e.spot_open = false;
        }
        if e.spot_open && holds != [false; 2] {
            e.spot_open = false;
            // The stiller's arm owns the onset's first-sight reads; with no
            // stiller, a tie goes to the lower slot's.
            let key = match e.stiller {
                Some(s) if s == b.slot => &b.key,
                _ => &a.key,
            };
            if let Some(r) = e.row {
                let spotter = if holds[0] { a.slot } else { b.slot };
                let r = &mut self.split[r];
                r.age = age;
                r.outcome = match holds {
                    [true, true] => 'T',
                    _ if Some(spotter) == e.stiller => 'S',
                    _ => 'M',
                };
            }
            if holds == [true; 2] {
                self.lines.entry(key.clone()).or_default().ties += 1;
            } else if let Some(s) = e.stiller {
                let spotter = if holds[0] { a.slot } else { b.slot };
                let l = self.lines.entry(key.clone()).or_default();
                l.spots += 1;
                l.stiller_first += u64::from(spotter == s);
            }
        }
        if let Some(s) = e.stiller {
            for (i, (me, to)) in [(a, b), (b, a)].into_iter().enumerate() {
                if !e.aimed[i] && me.aimed && me.target == Some(to.slot) {
                    e.aimed[i] = true;
                    let l = self.lines.entry(me.key.clone()).or_default();
                    if me.slot == s {
                        l.delay_stiller.push(age);
                    } else {
                        l.delay_mover.push(age);
                    }
                }
            }
        }
        if e.missing == Missing::Watching {
            if holds != [false; 2] {
                e.missing = Missing::Off;
            } else if age >= MISSED_TICKS {
                e.missing = Missing::Off;
                for me in [a, b] {
                    self.lines.entry(me.key.clone()).or_default().missed += 1;
                }
            }
        }
    }
}

/// Degrees between `me`'s view forward and the line from its eye to `to`'s
/// chest; none when the two meet.
fn off_view(me: &SightBot, to: &SightBot) -> Option<f32> {
    off_view_at(me, to.chest)
}

/// [`off_view`] to the point `at`.
fn off_view_at(me: &SightBot, at: [f32; 3]) -> Option<f32> {
    let [pitch, yaw, _] = me.view.map(f32::to_radians);
    let forward = glam::Vec3::new(
        pitch.cos() * yaw.cos(),
        pitch.cos() * yaw.sin(),
        -pitch.sin(),
    );
    let want = glam::Vec3::from(at) - glam::Vec3::from(me.eye);
    want.try_normalize()
        .map(|w| forward.dot(w).clamp(-1.0, 1.0).acos().to_degrees())
}

/// Whether `me`'s view forward is within [`PRE_AIM_DEG`] of the line from
/// its eye to `to`'s chest.
fn pre_aimed(me: &SightBot, to: &SightBot) -> bool {
    off_view(me, to).is_some_and(|d| d <= PRE_AIM_DEG)
}

/// Ticks around a goal change within which a teammate's change to the same
/// label makes it lockstep (0.5 s).
const LOCKSTEP_TICKS: u32 = 10;
/// Ticks after a spawn in which a change is not counted.
const LOCKSTEP_SPAWN: u32 = 40;

/// A live bot's tick for [`Lockstep`]: its `why()` label as the still split
/// reads it.
struct LockBot {
    slot: usize,
    team: String,
    /// The tally key: the bot's arm.
    key: String,
    why: &'static str,
    /// Dealt a `ctf` carrier's escort: its goal moves with the carrier's
    /// by design, so its changes are not tallied.
    escort: bool,
}

/// The label a change is counted under: a post, a corner peek or a step
/// back is `post`.
fn fold_label(why: &'static str) -> &'static str {
    if why.starts_with("post") || why.contains("corner") {
        "post"
    } else {
        why
    }
}

/// Whether `label` is a goal, not a reaction to a shared stimulus.
fn is_goal(label: &str) -> bool {
    !(label.starts_with("enemy")
        || matches!(
            label,
            "target" | "duck" | "frag" | "give way" | "stage" | "gather" | "retake" | "none"
        ))
}

/// One goal change, counted by [`Lockstep`].
#[derive(Clone)]
struct LockChange {
    tick: u32,
    slot: usize,
    team: String,
    key: String,
    label: &'static str,
}

/// How often teammates change goal together: a bot's change to a goal
/// label counts as lockstep when two or more teammates also changed to it
/// within [`LOCKSTEP_TICKS`]. Changes in a bot's first [`LOCKSTEP_SPAWN`]
/// ticks are not counted, nor are they partners; nor is a bot's while it
/// escorts a `ctf` carrier. One line per key, with the
/// mean team size: it sets the share chance alone would give. A second set of
/// lines tallies the same changes per team (`lockstep-team`), so a run keyed
/// by arm alone (1.1 and UO, `control` for both teams) still compares team
/// for team.
#[derive(Default, Clone)]
struct Lockstep {
    /// Each present bot's last folded label and the tick it appeared.
    last: HashMap<usize, (&'static str, u32)>,
    changes: Vec<LockChange>,
    /// Per key: the sum of live team sizes over its (tick, team) groups, and
    /// their count.
    sizes: BTreeMap<String, (u64, u64)>,
    /// [`Self::sizes`] per team.
    team_sizes: BTreeMap<String, (u64, u64)>,
}

impl Lockstep {
    fn step(&mut self, tick: usize, bots: &[LockBot]) {
        let now = tick as u32;
        self.last.retain(|s, _| bots.iter().any(|b| b.slot == *s));
        let mut groups: BTreeMap<(&str, &str), u64> = BTreeMap::new();
        for b in bots {
            *groups.entry((&b.key, &b.team)).or_default() += 1;
            let label = fold_label(b.why);
            let Some((was, born)) = self.last.get(&b.slot).copied() else {
                self.last.insert(b.slot, (label, now));
                continue;
            };
            self.last.insert(b.slot, (label, born));
            if was != label && now - born >= LOCKSTEP_SPAWN && is_goal(label) && !b.escort {
                self.changes.push(LockChange {
                    tick: now,
                    slot: b.slot,
                    team: b.team.clone(),
                    key: b.key.clone(),
                    label,
                });
            }
        }
        for ((key, team), n) in groups {
            for (map, k) in [(&mut self.sizes, key), (&mut self.team_sizes, team)] {
                let s = map.entry(k.to_string()).or_default();
                s.0 += n;
                s.1 += 1;
            }
        }
    }

    /// Per key: the changes counted, those in lockstep.
    fn counts(&self) -> BTreeMap<&str, [u64; 2]> {
        self.tally(|c| &c.key)
    }

    /// [`Self::counts`] per team.
    fn team_counts(&self) -> BTreeMap<&str, [u64; 2]> {
        self.tally(|c| &c.team)
    }

    fn tally<'a>(&'a self, key: impl Fn(&'a LockChange) -> &'a str) -> BTreeMap<&'a str, [u64; 2]> {
        let mut out: BTreeMap<&str, [u64; 2]> = BTreeMap::new();
        for c in &self.changes {
            let partners = self
                .changes
                .iter()
                .filter(|p| {
                    p.slot != c.slot
                        && p.team == c.team
                        && p.label == c.label
                        && p.tick.abs_diff(c.tick) <= LOCKSTEP_TICKS
                })
                .map(|p| p.slot)
                .collect::<HashSet<_>>()
                .len();
            let n = out.entry(key(c)).or_default();
            n[0] += 1;
            n[1] += u64::from(partners >= 2);
        }
        out
    }

    /// The `lockstep` line of each key, then the `lockstep-team` line of
    /// each team (same fields, keyed `axis` or `allies`).
    fn print(&self, map: &str, seed: u64) {
        for (word, sizes, counts) in [
            ("lockstep", &self.sizes, self.counts()),
            ("lockstep-team", &self.team_sizes, self.team_counts()),
        ] {
            for (k, (sum, groups)) in sizes {
                if word == "lockstep-team" && sd_side(k).is_none() {
                    continue;
                }
                let [all, lock] = counts.get(k.as_str()).copied().unwrap_or_default();
                println!(
                    "{map} seed {seed} {k}: {word} {:.1}% of {all} side {:.1}",
                    100.0 * lock as f64 / all.max(1) as f64,
                    *sum as f64 / (*groups).max(1) as f64,
                );
            }
        }
    }
}

/// An attacker this near a site stand has pushed to it (`sd push`), and a
/// heard step this near one is a step look near a site (`sd step-looks`).
const SD_SITE_NEAR: f32 = 600.0;
/// A defender this near the bomb is in (`first-in`).
const SD_FIRST_IN: f32 = 300.0;
/// The `sd bomb-line` samples every this many ticks, an attacker this far
/// from the bomb or farther.
const SD_LINE_EVERY: usize = 10;
const SD_LINE_FAR: f32 = 400.0;

/// A playing client's tick in an `sd` round, for [`SdRoles`].
#[derive(Clone, Debug)]
struct SdBody {
    slot: usize,
    /// `axis` or `allies`.
    team: &'static str,
    /// In the world and alive, held by a plant or a defuse too.
    alive: bool,
    at: [f32; 3],
    /// `Bot::why`, which `LOCKSTEP` (on unless 0) has the brain record.
    why: &'static str,
    /// The heard point of its step look (`test_step_look`).
    step: Option<[f32; 3]>,
    /// A retaker whose side's retake go came (`test_retake_went`).
    went: bool,
}

/// `axis` or `allies` off a team name, else `None`.
fn sd_side(team: &str) -> Option<&'static str> {
    match team {
        "axis" => Some("axis"),
        "allies" => Some("allies"),
        _ => None,
    }
}

fn sd_other(team: &'static str) -> &'static str {
    if team == "axis" { "allies" } else { "axis" }
}

fn sd_dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    glam::Vec3::from(a).distance(glam::Vec3::from(b))
}

/// The counter lines of a key: the retake's as defender, the plant guard's,
/// the push's and the step looks' as attacker.
#[derive(Default, Clone, Debug)]
struct SdCounts {
    /// Rounds the key attacked.
    rounds: u32,
    /// Plants, and those whose deal found no bomb-line post.
    plants: u32,
    no_bomb_line: u32,
    /// Attacker lives within [`SD_SITE_NEAR`] of a site, and those of them
    /// whose `why` turned `entry wait`.
    lives: u32,
    staged: u32,
    /// The defenders' step looks started on a point within
    /// [`SD_SITE_NEAR`] of a site, in rounds the key attacked.
    step_near: u32,
    /// Defender lives whose `why` turned `gather`, those killed while
    /// gathering ([`SdSlot::gathering`]), and the frags thrown in a retake.
    gathers: u32,
    gather_deaths: u32,
    frags: u32,
    /// Retake throwers dealt a frag, those whose throw of it started, and
    /// those that dropped it away from their gather.
    dealt: u32,
    started: u32,
    dropped: u32,
    /// Of the frags dealt and never started, how the window ended and what
    /// held each most (`SdProbe::retake_why`).
    why: [u32; 16],
    /// Planted rounds and those won, by what brought the retake's go
    /// (`SdProbe::retake_go`: `none` 0, `once` 1 with no gather, `all` 2,
    /// `capped` 3, `late` 4), and the gathers' waits from the first
    /// arrival to the go, ms summed and counted.
    go: [[u32; 2]; 5],
    wait: [u64; 2],
    /// Planted rounds and those won, by the defenders alive at the plant
    /// (5 or more in the last).
    alive: [[u32; 2]; 6],
    /// The `heard-steps`, by what held the source's quiet stretch shut.
    src: StepSrcs,
}

/// `sd step-free`: sets of `StepSrc::TERMS` a gate could drop together.
const STEP_LEVERS: [(&str, &[&str]); 2] = [
    ("fight", &["fight", "after-fight"]),
    (
        "no-fight",
        &["far", "objective", "after-fight", "loud", "deaf"],
    ),
];

/// A [`STEP_LEVERS`] set's bits in `StepSrc::shut`.
fn lever_mask(terms: &[&str]) -> u16 {
    (StepSrc::TERMS.iter().enumerate())
        .filter(|(_, t)| terms.contains(t))
        .fold(0, |m, (i, _)| m | 1 << i)
}

/// `sd step-src`, `sd step-only` and `sd step-free`: an attack round's
/// `heard-steps` split by the source's last think against the quiet stretch
/// (`StepSrc`), read as if `QUIET` were on.
#[derive(Default, Clone, Debug)]
struct StepSrcs {
    /// By the first term that held it shut, in `StepSrc::TERMS` order.
    first: [u32; StepSrc::TERMS.len()],
    /// Each term that alone held it shut: what dropping that term frees.
    only: [u32; StepSrc::TERMS.len()],
    /// The stretch open, the cmd standing and crouched; and steps with no
    /// attacker's think behind them.
    open: [u32; 2],
    none: u32,
    /// Holding a heard-only recall: of all, and of the open.
    heard: [u32; 2],
    /// Per [`STEP_LEVERS`] set, the steps held shut by its terms alone:
    /// what dropping them together frees.
    free: [u32; STEP_LEVERS.len()],
}

impl StepSrcs {
    fn add(&mut self, s: StepSrc) {
        if !s.attacker {
            self.none += 1;
            return;
        }
        match s.first() {
            Some(t) => {
                self.first[t] += 1;
                if s.shut.is_power_of_two() {
                    self.only[t] += 1;
                }
                for (f, (_, terms)) in self.free.iter_mut().zip(STEP_LEVERS) {
                    *f += u32::from(s.shut & !lever_mask(terms) == 0);
                }
            }
            None => self.open[usize::from(s.crouched)] += 1,
        }
        self.heard[0] += u32::from(s.heard);
        self.heard[1] += u32::from(s.heard && s.first().is_none());
    }

    fn sum(&mut self, o: &StepSrcs) {
        for (a, b) in self.first.iter_mut().zip(o.first) {
            *a += b;
        }
        for (a, b) in self.only.iter_mut().zip(o.only) {
            *a += b;
        }
        self.open[0] += o.open[0];
        self.open[1] += o.open[1];
        self.none += o.none;
        self.heard[0] += o.heard[0];
        self.heard[1] += o.heard[1];
        for (a, b) in self.free.iter_mut().zip(o.free) {
            *a += b;
        }
    }

    fn lines(&self) -> [String; 3] {
        let mut src = "sd step-src".to_string();
        let mut only = "sd step-only".to_string();
        for ((n, f), o) in StepSrc::TERMS.iter().zip(self.first).zip(self.only) {
            src += &format!(" {n} {f}");
            only += &format!(" {n} {o}");
        }
        src += &format!(
            " open-stand {} open-crouch {} none {} heard-recall {} heard-open {}",
            self.open[0], self.open[1], self.none, self.heard[0], self.heard[1]
        );
        let mut free = "sd step-free".to_string();
        for ((n, _), f) in STEP_LEVERS.iter().zip(self.free) {
            free += &format!(" {n} {f}");
        }
        [src, only, free]
    }
}

impl SdCounts {
    fn retake_line(&self) -> String {
        format!(
            "sd retake gathers {} gather-deaths {} frags {}",
            self.gathers, self.gather_deaths, self.frags
        )
    }

    fn retake_why_line(&self) -> String {
        const NAMES: [&str; 16] = [
            "died",
            "dropped",
            "go",
            "far",
            "lead",
            "other",
            "objective",
            "away",
            "fight",
            "range",
            "busy",
            "rest",
            "lob",
            "starts",
            "no-point",
            "left",
        ];
        let mut s = "sd retake-why".to_string();
        for (n, c) in NAMES.iter().zip(self.why) {
            s += &format!(" {n} {c}");
        }
        s
    }

    fn retake_go_line(&self) -> String {
        let mut s = "sd retake-go".to_string();
        for (n, [p, w]) in ["none", "once", "all", "capped", "late"]
            .iter()
            .zip(self.go)
        {
            s += &format!(" {n} {p} {w}");
        }
        s + &format!(" wait {} of {}", self.wait[0], self.wait[1])
    }

    fn planted_alive_line(&self) -> String {
        let mut s = "sd planted-alive".to_string();
        for (n, [p, w]) in self.alive.iter().enumerate() {
            s += &format!(" {n} {p} {w}");
        }
        s
    }

    fn retake_frag_line(&self) -> String {
        format!(
            "sd retake-frag dealt {} started {} dropped {}",
            self.dealt, self.started, self.dropped
        )
    }

    fn plant_guard_line(&self) -> String {
        format!(
            "sd plant-guard plants {} no-bomb-line {}",
            self.plants, self.no_bomb_line
        )
    }

    fn push_line(&self) -> String {
        format!("sd push lives {} staged {}", self.lives, self.staged)
    }

    fn step_looks_line(&self) -> String {
        format!(
            "sd step-looks near {} rounds {}",
            self.step_near, self.rounds
        )
    }
}

/// A key's `sd attack` line.
#[derive(Default, Clone, Debug)]
struct SdAttack {
    rounds: u32,
    won: u32,
    plants: u32,
    planter_deaths: u32,
    deaths_before_plant: u32,
    planted_won: u32,
    /// `heard-steps`: [`SdRoles::heard`].
    heard_steps: u32,
    /// `sd bomb-line`: samples, and those with a line.
    line: [u32; 2],
}

/// A key's `sd defend` line.
#[derive(Default, Clone, Debug)]
struct SdDefend {
    rounds: u32,
    won: u32,
    defuses: u32,
    defuser_deaths: u32,
    planted: u32,
    planted_won: u32,
    /// Per planted round a defender reached, the ms from the plant.
    first_in_ms: Vec<u64>,
}

/// One slot's state in the round under way.
#[derive(Default, Clone, Debug)]
struct SdSlot {
    team: &'static str,
    alive: bool,
    why: &'static str,
    step: Option<[f32; 3]>,
    /// This life came within [`SD_SITE_NEAR`] of a site, its `why` turned
    /// `entry wait`, and `gather`.
    near: bool,
    staged: bool,
    gathered: bool,
    /// Its `why` turned `gather` before its side's retake go, and has not
    /// turned `retake` since nor seen the go: a death counts as a gather
    /// death whatever the last label.
    gathering: bool,
}

/// The round under way.
#[derive(Default, Clone, Debug)]
struct SdRound {
    /// The last frame's `game["attackers"]`: at the round's end, its
    /// attackers.
    attackers: Option<&'static str>,
    winner: Option<&'static str>,
    plant: Option<usize>,
    defused: bool,
    deaths_before_plant: u32,
    planter_deaths: u32,
    defuser_deaths: u32,
    first_in: Option<usize>,
    heard_steps: u32,
    bomb: Option<([f32; 3], [f32; 3])>,
    held: Vec<usize>,
    /// The last non-empty list of site stands: it empties once a bomb is down.
    sites: Vec<[f32; 3]>,
    line: [u32; 2],
    retake_frags: u32,
    /// `SdProbe`'s retake frags dealt, started and dropped, and why the
    /// dealt ones never started.
    retake_steps: [u32; 3],
    retake_why: [u32; 16],
    /// The latched `SdProbe::retake_go` and `retake_wait`, and the
    /// defenders alive at the plant.
    retake_go: u8,
    retake_wait: Option<i32>,
    def_alive: Option<usize>,
    counts: SdCounts,
    slots: HashMap<usize, SdSlot>,
}

/// The `sd` measures by role. A round runs from one restart to the next;
/// it counts with a win line, or as a draw where the caller says one
/// ended (CoD1's [`Rounds`], CoD4's postgame), and its lines go to the
/// key of the team the script names attacker at its end and to the
/// other's as defender. `deaths-before-plant` counts the attackers' deaths
/// before the plant's tick (every one with no plant), suicides too;
/// `planter-deaths` attackers killed held at a site before the plant;
/// `defuser-deaths` defenders killed held at the bomb; `planted-won A of
/// B` the planted rounds won; `first-in` the median ms from the plant to
/// the first living defender within [`SD_FIRST_IN`] of the bomb;
/// `heard-steps` the attackers' steps an enemy bot heard within
/// [`SD_SITE_NEAR`] of a site before the plant ([`Self::heard`]). Under
/// `SIGHTS`, every [`SD_LINE_EVERY`] ticks with a bomb down, whether a
/// living attacker [`SD_LINE_FAR`] or farther from it has a line to it.
#[derive(Default, Clone)]
struct SdRoles {
    bomb_line: bool,
    round: SdRound,
    attack: BTreeMap<String, SdAttack>,
    defend: BTreeMap<String, SdDefend>,
    counts: BTreeMap<String, SdCounts>,
}

impl SdRoles {
    fn new(bomb_line: bool) -> Self {
        SdRoles {
            bomb_line,
            ..Default::default()
        }
    }

    /// One tick, after its log lines: the probe (`None` off `sd`), each
    /// client on a side, and the eye-to-point line (`test_line_to`).
    fn step(
        &mut self,
        tick: usize,
        probe: Option<&vcod_server::bots::SdProbe>,
        bodies: &[SdBody],
        mut line_to: impl FnMut(usize, [f32; 3]) -> bool,
    ) {
        let Some(p) = probe else {
            return;
        };
        let r = &mut self.round;
        use vcod_server::game::script::{TEAM_ALLIES, TEAM_AXIS};
        r.attackers = match p.attackers {
            TEAM_AXIS => Some("axis"),
            TEAM_ALLIES => Some("allies"),
            _ => r.attackers,
        };
        if p.bomb.is_some() && r.plant.is_none() {
            r.plant = Some(tick);
        }
        r.bomb = p.bomb;
        r.held.clone_from(&p.held);
        if !p.sites.is_empty() {
            r.sites.clone_from(&p.sites);
        }
        r.retake_frags = r.retake_frags.max(p.retake_frags);
        let steps = [p.retake_dealt, p.retake_started, p.retake_dropped];
        for (r, p) in r.retake_steps.iter_mut().zip(steps) {
            *r = (*r).max(p);
        }
        for (r, p) in r.retake_why.iter_mut().zip(p.retake_why) {
            *r = (*r).max(p);
        }
        r.retake_go = r.retake_go.max(p.retake_go);
        r.retake_wait = p.retake_wait.or(r.retake_wait);
        // Once a planted round: the attackers' deal found no bomb-line post.
        if p.bomb.is_some() && p.bomb_line == Some(false) {
            r.counts.no_bomb_line = 1;
        }
        let Some(att) = r.attackers else {
            return;
        };
        if r.plant == Some(tick) && r.def_alive.is_none() {
            r.def_alive = Some(bodies.iter().filter(|b| b.alive && b.team != att).count());
        }
        let near_site =
            |at: [f32; 3], sites: &[[f32; 3]]| sites.iter().any(|s| sd_dist(at, *s) < SD_SITE_NEAR);
        for b in bodies {
            let was = r.slots.remove(&b.slot).unwrap_or_default();
            let mut s = if b.alive && !was.alive {
                SdSlot::default()
            } else {
                was.clone()
            };
            (s.team, s.alive, s.why, s.step) = (b.team, b.alive, b.why, b.step);
            if b.alive && b.team == att {
                if !s.near && near_site(b.at, &r.sites) {
                    s.near = true;
                    r.counts.lives += 1;
                    r.counts.staged += u32::from(s.staged);
                }
                if !s.staged && b.why == "entry wait" {
                    s.staged = true;
                    r.counts.staged += u32::from(s.near);
                }
            } else if b.alive {
                if !s.gathered && b.why == "gather" {
                    s.gathered = true;
                    r.counts.gathers += 1;
                }
                s.gathering = match (b.why, b.went) {
                    ("retake", _) | (_, true) => false,
                    ("gather", false) => true,
                    _ => s.gathering,
                };
                if let Some(heard) = b.step.filter(|_| was.step.is_none())
                    && near_site(heard, &r.sites)
                {
                    r.counts.step_near += 1;
                }
                if let (Some(planted), Some((origin, _)), None) = (r.plant, r.bomb, r.first_in)
                    && sd_dist(b.at, origin) < SD_FIRST_IN
                {
                    r.first_in = Some(tick - planted);
                }
            }
            r.slots.insert(b.slot, s);
        }
        if let Some((origin, aim)) = r.bomb
            && self.bomb_line
            && tick.is_multiple_of(SD_LINE_EVERY)
        {
            r.line[0] += 1;
            r.line[1] += u32::from(bodies.iter().any(|b| {
                b.alive
                    && b.team == att
                    && sd_dist(b.at, origin) >= SD_LINE_FAR
                    && line_to(b.slot, aim)
            }));
        }
    }

    /// The steps (source, where, the source's quiet-stretch terms) enemy
    /// bots heard this tick (`test_heard_steps`), after [`Self::step`]: an
    /// attacker's within [`SD_SITE_NEAR`] of a site before the plant counts,
    /// the last stretch `QUIET` keeps silent, split by [`StepSrcs`].
    fn heard(&mut self, steps: &[(usize, [f32; 3], StepSrc)]) {
        let r = &mut self.round;
        let Some(att) = r.attackers.filter(|_| r.plant.is_none()) else {
            return;
        };
        for (s, at, src) in steps {
            if r.slots.get(s).is_some_and(|s| s.alive && s.team == att)
                && r.sites.iter().any(|p| sd_dist(*at, *p) < SD_SITE_NEAR)
            {
                r.heard_steps += 1;
                r.counts.src.add(*src);
            }
        }
    }

    /// A `K;` line's victim, before this tick's [`Self::step`]: read
    /// against the last tick's holds and labels.
    fn died(&mut self, slot: usize) {
        let r = &mut self.round;
        let (Some(s), Some(att)) = (r.slots.get(&slot), r.attackers) else {
            return;
        };
        let held = r.held.contains(&slot);
        if s.team == att {
            if r.plant.is_none() {
                r.deaths_before_plant += 1;
                r.planter_deaths += u32::from(held);
            }
        } else {
            r.defuser_deaths += u32::from(held && r.plant.is_some());
            r.counts.gather_deaths += u32::from(s.gathering);
        }
    }

    /// The bomb was defused.
    fn defused(&mut self) {
        self.round.defused = true;
    }

    /// The round's win line: `team` won it.
    fn won(&mut self, team: &str) {
        self.round.winner = sd_side(team);
    }

    /// A restart or a load: the round under way counts if it was won, or
    /// ended in a draw (`draw`), its lines keyed by `key` of a team; the
    /// next starts.
    fn restart(&mut self, draw: bool, key: impl Fn(&str) -> String) {
        let r = std::mem::take(&mut self.round);
        let Some(att) = r.attackers.filter(|_| draw || r.winner.is_some()) else {
            return;
        };
        let def = sd_other(att);
        let planted = r.plant.is_some();
        let (ak, dk) = (key(att), key(def));
        let a = self.attack.entry(ak.clone()).or_default();
        a.rounds += 1;
        a.won += u32::from(r.winner == Some(att));
        a.plants += u32::from(planted);
        a.planter_deaths += r.planter_deaths;
        a.deaths_before_plant += r.deaths_before_plant;
        a.planted_won += u32::from(planted && r.winner == Some(att));
        a.heard_steps += r.heard_steps;
        a.line[0] += r.line[0];
        a.line[1] += r.line[1];
        let d = self.defend.entry(dk.clone()).or_default();
        d.rounds += 1;
        d.won += u32::from(r.winner == Some(def));
        d.defuses += u32::from(r.defused);
        d.defuser_deaths += r.defuser_deaths;
        d.planted += u32::from(planted);
        d.planted_won += u32::from(planted && r.winner == Some(def));
        if let Some(t) = r.first_in.filter(|_| planted) {
            d.first_in_ms.push(t as u64 * TICK_MS);
        }
        let ac = self.counts.entry(ak).or_default();
        ac.rounds += 1;
        ac.plants += u32::from(planted);
        ac.no_bomb_line += r.counts.no_bomb_line;
        ac.lives += r.counts.lives;
        ac.staged += r.counts.staged;
        ac.step_near += r.counts.step_near;
        ac.src.sum(&r.counts.src);
        let dc = self.counts.entry(dk).or_default();
        dc.gathers += r.counts.gathers;
        dc.gather_deaths += r.counts.gather_deaths;
        dc.frags += r.retake_frags;
        dc.dealt += r.retake_steps[0];
        dc.started += r.retake_steps[1];
        dc.dropped += r.retake_steps[2];
        for (d, r) in dc.why.iter_mut().zip(r.retake_why) {
            *d += r;
        }
        if planted {
            let won = u32::from(r.winner == Some(def));
            let g = &mut dc.go[usize::from(r.retake_go.min(4))];
            g[0] += 1;
            g[1] += won;
            if let Some(w) = r.retake_wait.filter(|_| r.retake_go > 1) {
                dc.wait[0] += w.max(0) as u64;
                dc.wait[1] += 1;
            }
            let a = &mut dc.alive[r.def_alive.unwrap_or(0).min(5)];
            a[0] += 1;
            a[1] += won;
        }
    }

    /// The match's `sd` lines: per key, its attack line and counters, then
    /// its defend line and the retake's.
    fn lines(&self, map: &str, seed: u64) -> Vec<String> {
        let mut out = Vec::new();
        for (k, a) in &self.attack {
            let c = self.counts.get(k).cloned().unwrap_or_default();
            out.push(format!(
                "{map} seed {seed} {k}: sd attack rounds {} won {} plants {} planter-deaths {} deaths-before-plant {} planted-won {} of {} heard-steps {}",
                a.rounds,
                a.won,
                a.plants,
                a.planter_deaths,
                a.deaths_before_plant,
                a.planted_won,
                a.plants,
                a.heard_steps
            ));
            if self.bomb_line {
                out.push(format!(
                    "{map} seed {seed} {k}: sd bomb-line {:.1}% of {}",
                    100.0 * f64::from(a.line[1]) / f64::from(a.line[0].max(1)),
                    a.line[0]
                ));
            }
            let [src, only, free] = c.src.lines();
            for l in [
                c.plant_guard_line(),
                c.push_line(),
                c.step_looks_line(),
                src,
                only,
                free,
            ] {
                out.push(format!("{map} seed {seed} {k}: {l}"));
            }
        }
        for (k, d) in &self.defend {
            let c = self.counts.get(k).cloned().unwrap_or_default();
            let mut ms = d.first_in_ms.clone();
            ms.sort_unstable();
            let first_in = ms
                .get(ms.len() / 2)
                .map_or("-".to_string(), |m| m.to_string());
            out.push(format!(
                "{map} seed {seed} {k}: sd defend rounds {} won {} defuses {} defuser-deaths {} planted-won {} of {} first-in {first_in}",
                d.rounds, d.won, d.defuses, d.defuser_deaths, d.planted_won, d.planted
            ));
            out.push(format!("{map} seed {seed} {k}: {}", c.retake_line()));
            out.push(format!("{map} seed {seed} {k}: {}", c.retake_frag_line()));
            out.push(format!("{map} seed {seed} {k}: {}", c.retake_why_line()));
            out.push(format!("{map} seed {seed} {k}: {}", c.retake_go_line()));
            out.push(format!("{map} seed {seed} {k}: {}", c.planted_alive_line()));
        }
        out
    }
}

/// A means of death a bullet deals: what a hit counts.
fn bullet(mod_: &str) -> bool {
    matches!(
        mod_,
        "MOD_RIFLE_BULLET" | "MOD_PISTOL_BULLET" | "MOD_HEAD_SHOT"
    )
}

impl Tally {
    fn add(&mut self, o: &Tally) {
        self.kills += o.kills;
        self.deaths += o.deaths;
        self.suicides += o.suicides;
        self.falls += o.falls;
        self.team_kills += o.team_kills;
        self.damage += o.damage;
        self.ttk_ms.extend(&o.ttk_ms);
        self.life_ticks += o.life_ticks;
        self.lives += o.lives;
        self.wounds += o.wounds;
        self.wound_deaths += o.wound_deaths;
        self.hurt += o.hurt;
        self.dry += o.dry;
        for (a, b) in self.retreat_ends.iter_mut().zip(o.retreat_ends) {
            *a += b;
        }
        self.retreat_reached += o.retreat_reached;
        self.hold += o.hold;
        self.lean += o.lean;
        self.aim.add(&o.aim);
        self.hits_taken += o.hits_taken;
        self.answered += o.answered;
        self.turned += o.turned;
        self.killed += o.killed;
        self.blindsided += o.blindsided;
        self.mate_ticks += o.mate_ticks;
        self.mate_dist += o.mate_dist;
        self.packed += o.packed;
        self.kit.add(&o.kit);
        self.peeks.add(&o.peeks);
        self.walk_ticks += o.walk_ticks;
        self.walk_turn += o.walk_turn;
        self.snaps += o.snaps;
        self.fights.add(&o.fights);
    }

    /// The walking view's line.
    fn walk(&self) -> String {
        format!(
            "walking ticks {:7} turn mean {:5.2} deg snaps over {SNAP_DEG:.0} deg {:6} ({:5.2}%)",
            self.walk_ticks,
            self.walk_turn / self.walk_ticks.max(1) as f64,
            self.snaps,
            100.0 * self.snaps as f64 / self.walk_ticks.max(1) as f64,
        )
    }

    /// How the retreats ended.
    fn retreat_ends(&self) -> String {
        let all: u32 = self.retreat_ends.iter().sum();
        let mut s = format!(
            "retreats ended {all:5} reached cover {:3.0}%",
            100.0 * self.retreat_reached as f32 / all.max(1) as f32
        );
        for (name, n) in RETREAT_ENDS.iter().zip(self.retreat_ends) {
            s += &format!(" {name} {n}");
        }
        s
    }

    /// The per-bot-tick line under [`Tally::line`].
    fn survive(&self) -> String {
        format!(
            "life {:5.1} s wounds {:4} dead in 5 s {:3.0}% retreats hurt {:4} dry {:4} cover hold {:6} lean {:6} mate {:4.0} packed {:4.1}% turned {:3.0}% answered {:3.0}% of {:5} blindsided {:3.0}% of {:4}",
            self.life_ticks as f32 * TICK_MS as f32 / 1000.0 / self.lives.max(1) as f32,
            self.wounds,
            100.0 * self.wound_deaths as f32 / self.wounds.max(1) as f32,
            self.hurt,
            self.dry,
            self.hold,
            self.lean,
            self.mate_dist / self.mate_ticks.max(1) as f64,
            100.0 * self.packed as f64 / self.mate_ticks.max(1) as f64,
            100.0 * self.turned as f32 / self.hits_taken.max(1) as f32,
            100.0 * self.answered as f32 / self.hits_taken.max(1) as f32,
            self.hits_taken,
            100.0 * self.blindsided as f32 / self.killed.max(1) as f32,
            self.killed,
        )
    }

    fn line(&self) -> String {
        let mut t = self.ttk_ms.clone();
        t.sort_unstable();
        let mean = if t.is_empty() {
            0
        } else {
            t.iter().sum::<u64>() / t.len() as u64
        };
        let median = t.get(t.len() / 2).copied().unwrap_or(0);
        format!(
            "kills {:4} deaths {:4} k/d {:5.2} suicides {:3} falls {:3} teamkills {:3} damage {:6} ttk mean {:5} median {:5} ms",
            self.kills,
            self.deaths,
            self.kills as f32 / self.deaths.max(1) as f32,
            self.suicides,
            self.falls,
            self.team_kills,
            self.damage,
            mean,
            median,
        )
    }
}

/// `TICKSTATS=1` (any game): each tick's wall time and its
/// `vcod_server::tick_profile` phases, printed per match to stderr as
/// `tickstats <map> <gametype> seed <s>: ticks N p50 p90 p99 max` and a
/// line per phase (mean, p50, p99 and max ms a tick, longest mean first). Tick 0,
/// which waits on the nav graph, is left out. Run with `JOBS=1`: matches
/// beside each other share the CPUs. `TICKSTATS=insns` counts each phase's
/// user-space instructions instead (`tick_profile::enable_insns`), printed
/// in the same columns as millions, and a tick as the sum of its top-level
/// phases: the number to compare on a loaded machine. `TICKDUMP=<dir>`
/// also writes every counted tick to `<map>_<gametype>_s<seed>.tsv`
/// there: the tick, its total and each phase, a column each.
#[derive(Default)]
struct TickStats {
    insns: bool,
    /// The tick of each entry of [`Self::ms`].
    ticks: Vec<usize>,
    ms: Vec<f32>,
    /// Each phase's time per counted tick, 0 where it did not run.
    phases: BTreeMap<&'static str, Vec<f32>>,
    /// The slowest tick: ms, tick, its phases.
    worst: (f32, usize, String),
}

impl TickStats {
    fn from_env() -> Option<TickStats> {
        match crate::knob("TICKSTATS").as_deref() {
            Ok("1") => {
                vcod_server::tick_profile::enable();
                Some(TickStats::default())
            }
            Ok("insns") => {
                vcod_server::tick_profile::enable_insns();
                Some(TickStats {
                    insns: true,
                    ..TickStats::default()
                })
            }
            _ => None,
        }
    }

    fn add(&mut self, tick: usize, ms: f32, phases: &[vcod_server::tick_profile::PhaseTime]) {
        if tick == 0 {
            return;
        }
        let ms = if self.insns {
            phases
                .iter()
                .filter(|p| !p.0.contains('/'))
                .map(|p| p.1.as_secs_f32() * 1000.0)
                .sum()
        } else {
            ms
        };
        let n = self.ms.len();
        self.ticks.push(tick);
        self.ms.push(ms);
        for (name, d, _) in phases {
            let v = self.phases.entry(name).or_default();
            v.resize(n, 0.0);
            v.push(d.as_secs_f32() * 1000.0);
        }
        if ms > self.worst.0 {
            self.worst = (ms, tick, vcod_server::tick_profile::format(phases, 1.0));
        }
    }

    fn pct(v: &[f32], p: f32) -> f32 {
        let mut s = v.to_vec();
        s.sort_by(f32::total_cmp);
        s.get(((s.len() as f32 - 1.0) * p).round() as usize)
            .copied()
            .unwrap_or(0.0)
    }

    /// [`Self::print`]'s `TICKDUMP` file.
    fn dump(&self, path: &std::path::Path) {
        use std::io::Write;
        let mut f = std::io::BufWriter::new(std::fs::File::create(path).expect("TICKDUMP"));
        let names: Vec<&str> = self.phases.keys().copied().collect();
        writeln!(f, "tick\ttotal\t{}", names.join("\t")).expect("TICKDUMP");
        for (i, (tick, ms)) in self.ticks.iter().zip(&self.ms).enumerate() {
            let row: Vec<String> = (self.phases.values())
                .map(|v| format!("{:.3}", v.get(i).copied().unwrap_or(0.0)))
                .collect();
            writeln!(f, "{tick}\t{ms:.3}\t{}", row.join("\t")).expect("TICKDUMP");
        }
    }

    /// The match's lines, under one stderr lock: matches beside each other
    /// never interleave them, so a reader can take a block by its header.
    /// `routes` is how the loop took the routes the workers walked ahead
    /// (`bots::ROUTE_PLANS`), all 0 with `VCOD_BOT_THREADS=1`.
    fn print(&self, map: &str, gametype: &str, seed: u64, routes: [u32; 6]) {
        use std::io::Write;
        let n = self.ms.len();
        let mut err = std::io::stderr().lock();
        let routes: Vec<String> = (vcod_server::bots::ROUTE_PLANS.iter().zip(routes))
            .map(|(name, k)| format!("{name} {k}"))
            .collect();
        let _ = writeln!(
            err,
            "tickstats {map} {gametype} seed {seed}: routes walked ahead: {}",
            routes.join(" ")
        );
        if self.insns {
            let _ = writeln!(
                err,
                "tickstats {map} {gametype} seed {seed}: the ms columns are M insns"
            );
        }
        let _ = writeln!(
            err,
            "tickstats {map} {gametype} seed {seed}: ticks {n} p50 {:.2} p90 {:.2} p99 {:.2} max {:.1} ms (tick {}: {})",
            Self::pct(&self.ms, 0.5),
            Self::pct(&self.ms, 0.9),
            Self::pct(&self.ms, 0.99),
            self.worst.0,
            self.worst.1,
            self.worst.2,
        );
        if let Ok(dir) = crate::knob("TICKDUMP") {
            self.dump(&std::path::Path::new(&dir).join(format!("{map}_{gametype}_s{seed}.tsv")));
        }
        let mut rows: Vec<(&str, f32, [f32; 3])> = self
            .phases
            .iter()
            .map(|(k, v)| {
                let mut v = v.clone();
                v.resize(n, 0.0);
                (
                    *k,
                    v.iter().sum::<f32>() / n.max(1) as f32,
                    [0.5, 0.99, 1.0].map(|p| Self::pct(&v, p)),
                )
            })
            .collect();
        rows.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (k, mean, [p50, p99, max]) in rows {
            if mean >= 0.01 || p99 >= 0.1 {
                let _ = writeln!(
                    err,
                    "tickstats   {k:<28} mean {mean:6.3} p50 {p50:6.2} p99 {p99:6.2} max {max:6.1} ms"
                );
            }
        }
    }
}

/// `DIGEST=`: a running FNV-1a 64 over every bot's last run cmd and body,
/// folded after each tick in slot order. `1`
/// prints the match's final value; `N` above 1 also prints it every `N`
/// ticks, so a diff of two runs names the first window that parted.
#[derive(Default, Clone)]
struct Digest {
    /// `digest` or `net`: the lines' first word.
    label: &'static str,
    hash: u64,
    every: usize,
    /// (tick, running hash) every `every` ticks.
    windows: Vec<(usize, u64)>,
}

impl Digest {
    fn from_env() -> Option<Digest> {
        Self::from_var("DIGEST", "digest")
    }

    /// `NETDIGEST=`'s: the datagrams sent.
    fn net_from_env() -> Option<Digest> {
        Self::from_var("NETDIGEST", "net")
    }

    fn from_var(var: &str, label: &'static str) -> Option<Digest> {
        let every: usize = crate::knob(var).ok()?.parse().expect(var);
        (every > 0).then_some(Digest {
            label,
            hash: 0xcbf2_9ce4_8422_2325,
            every,
            windows: Vec::new(),
        })
    }

    fn bytes(&mut self, b: &[u8]) {
        for &x in b {
            self.hash ^= u64::from(x);
            self.hash = self.hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn i32s(&mut self, v: &[i32]) {
        for x in v {
            self.bytes(&x.to_le_bytes());
        }
    }

    /// Floats by their bits: a last-bit change shows.
    fn f32s(&mut self, v: &[f32]) {
        for x in v {
            self.bytes(&x.to_bits().to_le_bytes());
        }
    }

    /// Closes tick `n` (1-based).
    fn end_tick(&mut self, n: usize) {
        if self.every > 1 && n.is_multiple_of(self.every) {
            self.windows.push((n, self.hash));
        }
    }

    fn print(&self, map: &str, gametype: &str, seed: u64, ticks: usize) {
        let label = self.label;
        for (t, h) in &self.windows {
            println!("{label}@{t} {map} {gametype} seed {seed} {h:016x}");
        }
        println!(
            "{label} {map} {gametype} seed {seed} ticks {ticks} {:016x}",
            self.hash
        );
    }

    /// One tick's datagrams, in send order, then the tick closed.
    fn datagrams(&mut self, sent: &[(SocketAddr, Vec<u8>)], tick: usize) {
        for (to, p) in sent {
            self.bytes(to.to_string().as_bytes());
            self.bytes(&(p.len() as u32).to_le_bytes());
            self.bytes(p);
        }
        self.end_tick(tick + 1);
    }

    /// One CoD1 tick: each bot slot, then its last run cmd, origin,
    /// velocity, health and weapon (or a 0 byte with no body).
    fn cod1(&mut self, sv: &vcod_server::Server, tick: usize) {
        for slot in sv.bot_slots() {
            self.bytes(&(slot as u32).to_le_bytes());
            let Some((c, ps, health)) = sv.bot_digest_state(slot) else {
                self.bytes(&[0]);
                continue;
            };
            self.bytes(&[1]);
            self.i32s(&[c.server_time]);
            self.bytes(&[c.buttons, c.wbuttons, c.weapon, c.flags]);
            self.i32s(&c.angles);
            self.bytes(&[c.forward as u8, c.right as u8, c.up as u8]);
            self.f32s(&ps.origin.to_array());
            self.f32s(&ps.velocity.to_array());
            self.i32s(&[health]);
            self.bytes(&[ps.weapon]);
        }
        self.end_tick(tick + 1);
    }

    /// One CoD2 tick, as [`Digest::cod1`] over `slots` sorted: the
    /// player's `oldcmd` (the last cmd that ran) and playerstate.
    fn cod2(&mut self, sv: &vcod_server::cod2::Cod2Server, slots: &[usize], tick: usize) {
        let mut slots = slots.to_vec();
        slots.sort_unstable();
        for slot in slots {
            self.bytes(&(slot as u32).to_le_bytes());
            let level = sv.level();
            let Some(p) = level.and_then(|l| l.players.get(slot)?.as_ref()) else {
                self.bytes(&[0]);
                continue;
            };
            let c = p.oldcmd;
            self.bytes(&[1]);
            self.i32s(&[c.server_time, c.buttons]);
            self.bytes(&[c.weapon, c.off_hand_index]);
            self.i32s(&c.angles);
            self.bytes(&[c.forward_move as u8, c.right_move as u8]);
            self.f32s(&p.ps.origin.to_array());
            self.f32s(&p.ps.velocity.to_array());
            let health = level.map_or(0, |l| l.rt.client_vitals(slot).health);
            self.i32s(&[health]);
            self.bytes(&[p.ws.weapon]);
        }
        self.end_tick(tick + 1);
    }

    /// One CoD4 tick, as [`Digest::cod2`]: the player's `oldcmd` and
    /// playerstate.
    fn cod4(
        &mut self,
        level: &vcod_server::game::cod4::level::Cod4Level,
        slots: &[usize],
        tick: usize,
    ) {
        let mut slots = slots.to_vec();
        slots.sort_unstable();
        for slot in slots {
            self.bytes(&(slot as u32).to_le_bytes());
            let (Some(p), Some(ps)) = (
                level.players.get(slot).and_then(Option::as_ref),
                level.pm_state(slot),
            ) else {
                self.bytes(&[0]);
                continue;
            };
            let c = p.oldcmd;
            self.bytes(&[1]);
            self.i32s(&[c.server_time, c.buttons as i32]);
            self.bytes(&[c.weapon, c.offhand]);
            self.i32s(&c.angles.map(i32::from));
            self.bytes(&[c.forward_move as u8, c.right_move as u8]);
            self.f32s(&ps.origin.to_array());
            self.f32s(&ps.velocity.to_array());
            self.i32s(&[level.rt.client_vitals(slot).health]);
            self.i32s(&[ps.weapon as i32]);
        }
        self.end_tick(tick + 1);
    }
}

/// `NETDIGEST`'s observer: a non-LAN address, so the server paces it on
/// its rate and `snaps` as it would a remote client.
const OBSERVER: SocketAddr = SocketAddr::new(
    std::net::IpAddr::V4(std::net::Ipv4Addr::new(198, 51, 100, 7)),
    28961,
);

/// The two queues between [`Observer`]'s client and the server.
#[derive(Default)]
struct Pipe {
    to_server: VecDeque<Vec<u8>>,
    to_client: VecDeque<Vec<u8>>,
}

struct PipeEnd(Rc<std::cell::RefCell<Pipe>>);

impl vcod_common::net::Transport for PipeEnd {
    fn try_recv(&mut self, buf: &mut [u8]) -> Option<usize> {
        let p = self.0.borrow_mut().to_client.pop_front()?;
        buf[..p.len()].copy_from_slice(&p);
        Some(p.len())
    }
    fn send(&mut self, data: &[u8]) {
        self.0.borrow_mut().to_server.push_back(data.to_vec());
    }
}

/// A CoD1 spectator client that joins and stays in the team menu,
/// acknowledging every snapshot; under [`play_from_env`] it answers the
/// menus and walks instead ([`Play`]).
struct Observer {
    pipe: Rc<std::cell::RefCell<Pipe>>,
    cl: vcod_common::net::NetClient<PipeEnd>,
    addr: SocketAddr,
    play: Option<Play>,
}

/// An `OBSERVERS_PLAY=1` client's menus: `autoassign` on the team menu,
/// the team's bolt rifle on the weapon menu, then a canned walk: forward
/// along a yaw that turns a degree a tick, the attack held every other
/// second, so it fires and respawns.
#[derive(Default)]
struct Play {
    main_menu: String,
    answered: Vec<i32>,
    ticks: i32,
}

/// `OBSERVERS=`' count, 0 without it.
fn observers_from_env() -> usize {
    crate::knob("OBSERVERS").map_or(0, |v| v.parse().expect("OBSERVERS"))
}

/// `OBSERVERS_PLAY=1`: the `OBSERVERS` clients join a team and walk, so the
/// server builds them snapshots in the world.
fn play_from_env() -> bool {
    crate::knob("OBSERVERS_PLAY").as_deref() == Ok("1")
}

/// The `i`th observer's address and qport: [`OBSERVER`] and 4660 for the
/// first, the next host and qport for each after it.
fn observer_addr(i: usize) -> (SocketAddr, u16) {
    let mut a = OBSERVER;
    a.set_ip(std::net::IpAddr::V4(std::net::Ipv4Addr::new(
        198,
        51,
        100,
        7 + i as u8,
    )));
    (a, 4660 + i as u16)
}

impl Observer {
    fn new(proto: &'static vcod_common::net::protocol::Cod1Wire, now: Instant, i: usize) -> Self {
        let (addr, qport) = observer_addr(i);
        let pipe = Rc::new(std::cell::RefCell::new(Pipe::default()));
        let cl = vcod_common::net::NetClient::start_with_protocol(
            PipeEnd(pipe.clone()),
            now,
            qport,
            proto,
        );
        Observer {
            pipe,
            cl,
            addr,
            play: None,
        }
    }

    /// [`Self::new`], a [`Play`] client.
    fn player(
        proto: &'static vcod_common::net::protocol::Cod1Wire,
        now: Instant,
        i: usize,
    ) -> Self {
        Observer {
            play: Some(Play::default()),
            ..Self::new(proto, now, i)
        }
    }

    /// The client's packets since the last tick, into the server.
    fn deliver(&mut self, sv: &mut vcod_server::Server, now: Instant) {
        let pending: Vec<Vec<u8>> = self.pipe.borrow_mut().to_server.drain(..).collect();
        for p in pending {
            sv.handle_packet(self.addr, &p, now);
        }
    }

    /// The tick's datagrams to the client, then its frame.
    fn receive(&mut self, sent: &[(SocketAddr, Vec<u8>)], now: Instant) {
        for (to, p) in sent {
            if *to == self.addr {
                self.pipe.borrow_mut().to_client.push_back(p.clone());
            }
        }
        self.cl.pump_at(now);
        let cmd = match self.play.as_mut() {
            Some(p) => p.step(&mut self.cl),
            None => vcod_common::net::msg::UserCmd::default(),
        };
        self.cl.send_frame(&cmd);
    }
}

impl Play {
    /// The menus' answers, then this tick's cmd.
    fn step(
        &mut self,
        cl: &mut vcod_common::net::NetClient<PipeEnd>,
    ) -> vcod_common::net::msg::UserCmd {
        let first = cl
            .protocol()
            .cs
            .bounds(vcod_common::net::protocol::CsRange::Menu)
            .0;
        for line in cl.take_server_commands() {
            let t: Vec<&str> = line
                .split_whitespace()
                .map(|t| t.trim_matches('"'))
                .collect();
            match t.as_slice() {
                ["v", "g_scriptMainMenu", menu, ..] => self.main_menu = menu.to_string(),
                ["t", idx, ..] => {
                    let Ok(idx) = idx.parse::<i32>() else {
                        continue;
                    };
                    if self.answered.contains(&idx) {
                        continue;
                    }
                    let named = cl.configstring(first + idx.max(0) as usize).to_string();
                    let menu = if named.is_empty() {
                        self.main_menu.clone()
                    } else {
                        named
                    };
                    let reply = if menu.starts_with("serverinfo_") {
                        "close"
                    } else if menu.starts_with("team_") {
                        "autoassign"
                    } else if let Some(nation) = menu.strip_prefix("weapon_") {
                        match nation {
                            n if n.starts_with("german") => "kar98k_mp",
                            n if n.starts_with("british") => "enfield_mp",
                            n if n.starts_with("russian") => "mosin_nagant_mp",
                            _ => "m1garand_mp",
                        }
                    } else {
                        continue;
                    };
                    cl.send_reliable(&format!("mr {} {idx} {reply}", cl.server_id()));
                    self.answered.push(idx);
                }
                _ => {}
            }
        }
        self.ticks += 1;
        vcod_common::net::msg::UserCmd {
            forward: 127,
            angles: [0, (self.ticks * 182) & 0xffff, 0],
            buttons: u8::from(self.ticks % 40 < 20),
            ..Default::default()
        }
    }
}

/// `NETDUMP=<dir>`: this match's datagrams file.
fn net_dump(
    game: &str,
    map: &str,
    gametype: &str,
    seed: u64,
) -> Option<std::io::BufWriter<std::fs::File>> {
    let dir = crate::knob("NETDUMP").ok()?;
    let path = std::path::Path::new(&dir).join(format!("{game}_{map}_{gametype}_s{seed}.net"));
    Some(std::io::BufWriter::new(
        std::fs::File::create(path).expect("NETDUMP"),
    ))
}

/// One tick's datagrams into a [`net_dump`] file.
fn dump_datagrams(
    w: &mut Option<std::io::BufWriter<std::fs::File>>,
    sent: &[(SocketAddr, Vec<u8>)],
    tick: usize,
) {
    use std::io::Write;
    let Some(w) = w.as_mut() else { return };
    for (to, p) in sent {
        let hex: String = p.iter().map(|b| format!("{b:02x}")).collect();
        writeln!(w, "{} {to} {} {hex}", tick + 1, p.len()).expect("NETDUMP");
    }
}

/// `VCOD_TICK_TRACE=<dir>`: this match's step log, on this thread.
fn install_trace(game: &str, map: &str, gametype: &str, seed: u64) {
    if let Ok(dir) = crate::knob("VCOD_TICK_TRACE") {
        let path =
            std::path::Path::new(&dir).join(format!("{game}_{map}_{gametype}_s{seed}.trace"));
        vcod_server::tick_trace::install(&path).expect("VCOD_TICK_TRACE");
    }
}

/// `STILL_BY=1`: print each side's still split by brain state.
fn still_by() -> bool {
    knob("STILL_BY").as_deref() == Ok("1")
}

/// A bot-tick is near its objective within this of the point the
/// objective centres on (`Bot::objective_point`).
const OBJ_NEAR: f32 = 800.0;
/// A body within this of where it stood `STILL_TICKS` before stands still.
const STILL_TICKS: usize = 40;
/// Feet kept per bot: enough to find where an arrival crossed its ring.
const TRAIL_TICKS: usize = 120;
const STILL_RADIUS: f32 = 32.0;
/// An enemy arrives at a point inside this of it (`posts::APPROACH_AT`).
const ARRIVE_AT: f32 = 400.0;
/// An arrival is through a way in when it crossed the ring the ways in lie
/// on (they sit past [`ARRIVE_AT`], by the objective's reach) within this
/// of one.
const WAY_NEAR: f32 = 200.0;
/// Bot-ticks in a minute (50 ms frames).
const TICKS_PER_MIN: f64 = 1200.0;

/// A bot's objective point, exposure, cover hold, guarded point, brain
/// state and the objective's ways in, as [`ObjSample`] takes them.
type ObjInfo = (
    Option<[f32; 3]>,
    Option<[f32; 2]>,
    bool,
    Option<[f32; 3]>,
    &'static str,
    Vec<[f32; 3]>,
);

/// One playing bot's tick for [`ObjSpread`]: slot, team, feet, its
/// objective's point, the share of that objective's ways in that see it,
/// on a held cover spot.
struct ObjSample {
    slot: usize,
    team: String,
    at: [f32; 3],
    point: Option<[f32; 3]>,
    /// Head or chest, and chest alone.
    exposure: Option<[f32; 2]>,
    cover: bool,
    /// The point it guards, a guard only (`Bot::guard_point`).
    guard: Option<[f32; 3]>,
    /// The ways in of its objective (`Server::bot_objective_ways`).
    ways: Vec<[f32; 3]>,
    /// The brain's state (`Server::bot_still_why`), for `STILL_BY`.
    why: &'static str,
}

/// The playing bot-ticks near their objective:
/// with a teammate playing, the sum of the nearest one's distance and
/// those with [`PACK`] or more inside [`PACK_RANGE`]; those standing still
/// ([`STILL_RADIUS`] over [`STILL_TICKS`]); the share of the objective's
/// ways in that see the body (`BotView::exposure`), head or chest and
/// chest alone, over the ticks with a sample; those on a cover spot; the distance walked per minute near the
/// point; the share of enemy arrivals within [`ARRIVE_AT`] of a guarded
/// point that crossed the ring of its ways in near one ([`WAY_NEAR`]), on
/// the guards' side.
#[derive(Default, Clone)]
struct ObjSpread {
    ticks: u64,
    mate_ticks: u64,
    mate: f64,
    packed: u64,
    still: u64,
    exposed_ticks: u64,
    exposure: f64,
    /// The chest-only share's sum over the same ticks.
    body_exposure: f64,
    cover: u64,
    /// Bot-ticks near the objective with a tick before, and the distance
    /// walked in them.
    walk_ticks: u64,
    walked: f64,
    /// Enemy arrivals at a point this side guards, and those through a way in.
    arrivals: u64,
    recalled: u64,
    /// Guards' bot-ticks anywhere and their summed distance from the point
    /// they guard.
    guard_ticks: u64,
    guard_dist: f64,
    /// Cues that pulled guards back, those a guard came back from, and the
    /// summed ms from cue to the first back (`Server::bot_cue_tally`).
    cues: u64,
    backs: u64,
    back_ms: u64,
    /// Per brain state ([`ObjSample::why`]): bot-ticks near the objective
    /// and those of them standing still.
    still_by: BTreeMap<&'static str, [u64; 2]>,
    /// `STILL_BY` on CoD1 and UO ([`ObjSpread::feed_guards`]): guards'
    /// bot-ticks on a reached post, those with a teammate's post node
    /// within [`SHARED`] and within [`CLOSE`], and guards who died off one.
    guards: [u64; 4],
}

/// Two posts' nodes this near are one node: a body cannot stand within
/// `posts::ON_NODE` of both.
const SHARED: f32 = 16.0;
/// Two posts' nodes this near hold bodies that touch.
const CLOSE: f32 = 32.0;

impl ObjSpread {
    fn add(&mut self, o: &ObjSpread) {
        self.ticks += o.ticks;
        self.mate_ticks += o.mate_ticks;
        self.mate += o.mate;
        self.packed += o.packed;
        self.still += o.still;
        self.exposed_ticks += o.exposed_ticks;
        self.exposure += o.exposure;
        self.body_exposure += o.body_exposure;
        self.cover += o.cover;
        self.walk_ticks += o.walk_ticks;
        self.walked += o.walked;
        self.arrivals += o.arrivals;
        self.recalled += o.recalled;
        self.guard_ticks += o.guard_ticks;
        self.guard_dist += o.guard_dist;
        self.cues += o.cues;
        self.backs += o.backs;
        self.back_ms += o.back_ms;
        for (k, v) in &o.still_by {
            let e = self.still_by.entry(k).or_default();
            e[0] += v[0];
            e[1] += v[1];
        }
        for (a, b) in self.guards.iter_mut().zip(o.guards) {
            *a += b;
        }
    }

    /// One tick of the guards' tally into `out` by team: `posts` holds
    /// each playing bot's team and the node of the post it stands on
    /// (`Server::bot_held_post`), `on_post` last tick's guards: one of
    /// them among the `dead` now died off its post.
    fn feed_guards(
        out: &mut BTreeMap<String, ObjSpread>,
        posts: &[(usize, String, Option<[f32; 3]>)],
        dead: &[usize],
        on_post: &mut HashMap<usize, String>,
    ) {
        for (slot, team) in on_post.iter() {
            if dead.contains(slot) {
                out.entry(team.clone()).or_default().guards[3] += 1;
            }
        }
        on_post.clear();
        let dist = |a: [f32; 3], b: [f32; 3]| glam::Vec3::from(a).distance(glam::Vec3::from(b));
        for (slot, team, at) in posts {
            let Some(at) = *at else {
                continue;
            };
            on_post.insert(*slot, team.clone());
            let near = (posts.iter())
                .filter(|(s, t, _)| s != slot && t == team)
                .filter_map(|(_, _, p)| Some(dist((*p)?, at)))
                .reduce(f32::min);
            let g = &mut out.entry(team.clone()).or_default().guards;
            g[0] += 1;
            g[1] += u64::from(near.is_some_and(|d| d < SHARED));
            g[2] += u64::from(near.is_some_and(|d| d < CLOSE));
        }
    }

    /// A match's cue counts for one side, off the driver at its end.
    fn add_cues(out: &mut BTreeMap<String, ObjSpread>, tally: [(u32, u32, u64); 2]) {
        for (team, (cues, back, ms)) in ["axis", "allies"].into_iter().zip(tally) {
            if cues > 0 {
                let o = out.entry(team.to_string()).or_default();
                o.cues += u64::from(cues);
                o.backs += u64::from(back);
                o.back_ms += ms;
            }
        }
    }

    /// One tick of every playing bot into `out` by team; `trail` keeps
    /// each one's feet over the last [`TRAIL_TICKS`].
    fn feed(
        out: &mut BTreeMap<String, ObjSpread>,
        samples: &[ObjSample],
        trail: &mut HashMap<usize, VecDeque<[f32; 3]>>,
    ) {
        trail.retain(|s, _| samples.iter().any(|x| x.slot == *s));
        for x in samples {
            let t = trail.entry(x.slot).or_default();
            t.push_back(x.at);
            if t.len() > TRAIL_TICKS {
                t.pop_front();
            }
        }
        let dist = |a: [f32; 3], b: [f32; 3]| glam::Vec3::from(a).distance(glam::Vec3::from(b));
        // Last tick's feet, when it was playing then too.
        let prev = |s: usize| trail[&s].iter().rev().nth(1).copied();
        // Each enemy arriving inside ARRIVE_AT of a point a side guards: it
        // counts as recalled when it crossed the ring its ways in lie on
        // within WAY_NEAR of one.
        let mut done: Vec<(usize, [u32; 3])> = Vec::new();
        for (g, p) in samples.iter().filter_map(|g| Some((g, g.guard?))) {
            let ways: Vec<[f32; 3]> = samples
                .iter()
                .filter(|d| d.guard == Some(p) && d.team == g.team)
                .flat_map(|d| d.ways.iter().copied())
                .collect();
            if ways.is_empty() {
                continue;
            }
            let ring = ways.iter().map(|w| dist(*w, p)).sum::<f32>() / ways.len() as f32;
            for e in samples.iter().filter(|e| e.team != g.team) {
                let key = (e.slot, p.map(f32::to_bits));
                if dist(e.at, p) >= ARRIVE_AT || done.contains(&key) {
                    continue;
                }
                let t = &trail[&e.slot];
                if t.len() < 2 || dist(t[t.len() - 2], p) < ARRIVE_AT {
                    continue;
                }
                // The latest sample out on the ring; none within the trail
                // (a spawn nearer in) is no arrival from outside.
                let Some(cross) = t.iter().rev().find(|&&f| dist(f, p) >= ring) else {
                    continue;
                };
                done.push(key);
                let o = out.entry(g.team.clone()).or_default();
                o.arrivals += 1;
                o.recalled += u64::from(ways.iter().any(|w| dist(*w, *cross) < WAY_NEAR));
            }
        }
        for x in samples {
            if let Some(g) = x.guard {
                let o = out.entry(x.team.clone()).or_default();
                o.guard_ticks += 1;
                o.guard_dist += f64::from(dist(x.at, g));
            }
            if !x.point.is_some_and(|p| dist(x.at, p) < OBJ_NEAR) {
                continue;
            }
            let o = out.entry(x.team.clone()).or_default();
            o.ticks += 1;
            let d: Vec<f32> = samples
                .iter()
                .filter(|o| o.slot != x.slot && o.team == x.team)
                .map(|o| dist(o.at, x.at))
                .collect();
            if let Some(near) = d.iter().copied().reduce(f32::min) {
                o.mate_ticks += 1;
                o.mate += f64::from(near);
                o.packed += u64::from(d.iter().filter(|&&v| v < PACK_RANGE).count() >= PACK);
            }
            if let Some(from) = prev(x.slot) {
                o.walk_ticks += 1;
                o.walked += f64::from(dist(from, x.at));
            }
            let t = &trail[&x.slot];
            let still =
                t.len() > STILL_TICKS && dist(t[t.len() - 1 - STILL_TICKS], x.at) < STILL_RADIUS;
            o.still += u64::from(still);
            let by = o.still_by.entry(x.why).or_default();
            by[0] += 1;
            by[1] += u64::from(still);
            if let Some([e, body]) = x.exposure {
                o.exposed_ticks += 1;
                o.exposure += f64::from(e);
                o.body_exposure += f64::from(body);
            }
            o.cover += u64::from(x.cover);
        }
    }

    /// Units walked per minute near the objective, per bot.
    fn walked_per_min(&self) -> f64 {
        self.walked / self.walk_ticks.max(1) as f64 * TICKS_PER_MIN
    }

    fn line(&self) -> String {
        let share = |n: u64, of: u64| 100.0 * n as f64 / of.max(1) as f64;
        format!(
            "near objective {:8} bot-ticks mate {:4.0} packed {:4.1}% still {:4.1}% exposed {:4.1}% body exposed {:4.1}% walked {:5.0}/min recall {:4.1}% of {:3} cover hold {:4.1}% guard dist {:4.0} cues {:4} back {:4} in {:4.1} s",
            self.ticks,
            self.mate / self.mate_ticks.max(1) as f64,
            share(self.packed, self.mate_ticks),
            share(self.still, self.ticks),
            100.0 * self.exposure / self.exposed_ticks.max(1) as f64,
            100.0 * self.body_exposure / self.exposed_ticks.max(1) as f64,
            self.walked_per_min(),
            share(self.recalled, self.arrivals),
            self.arrivals,
            share(self.cover, self.ticks),
            self.guard_dist / self.guard_ticks.max(1) as f64,
            self.cues,
            self.backs,
            self.back_ms as f64 / 1000.0 / self.backs.max(1) as f64,
        )
    }

    /// `STILL_BY`'s line: `state ticks/still` per brain state, `;` apart.
    fn still_by_line(&self) -> String {
        let parts: Vec<String> = (self.still_by.iter())
            .map(|(k, v)| format!("{k} {}/{}", v[0], v[1]))
            .collect();
        format!("still by {}", parts.join("; "))
    }

    /// `STILL_BY`'s guard line ([`Self::feed_guards`]).
    fn guards_line(&self) -> String {
        let [on, shared, close, deaths] = self.guards;
        format!("guards on post {on} shared {shared} close {close} deaths {deaths}")
    }
}

/// The `MOD_FALLING` deaths of a match.
#[derive(Default, Clone)]
struct Falls {
    deaths: u32,
    /// The body's last grounded (or on-ladder) position, and whether that
    /// is the start (`false`: the death position).
    spots: Vec<([f32; 3], bool)>,
}

impl Falls {
    fn died(&mut self, start: Option<[f32; 3]>, died: Option<[f32; 3]>) {
        self.deaths += 1;
        self.spots
            .extend(start.or(died).map(|at| (at, start.is_some())));
    }

    /// One line a fall, read by `tmp/mg/measure.py` into `falls.tsv`.
    fn print(&self, map: &str, seed: u64) {
        for ([x, y, z], start) in &self.spots {
            let kind = if *start { "start" } else { "death" };
            println!("{map} seed {seed}: fall {kind} {x:.0} {y:.0} {z:.0}");
        }
    }
}

#[derive(Default, Clone)]
struct Match {
    net: Option<Digest>,
    map: String,
    seed: u64,
    ticks: usize,
    /// Whether the map ended inside `TICKS`: with `LEVELS`, every level.
    ended: bool,
    /// The `exitLevel`s run, and the team scores each zeroed.
    levels: u32,
    banked: [i32; 2],
    /// `W;` lines by winning team (or, in `dm`, player name), and `draw`
    /// for each round a restart ended with none ([`Rounds`]).
    wins: BTreeMap<String, u32>,
    /// The tick of each `W;` line: when each round ended (`bas` logs it
    /// after `scr_bas_endrounddelay`). A draw's is its restart's tick.
    win_ticks: Vec<usize>,
    /// [axis, allies] when the match ended or ran out.
    scores: [i32; 2],
    by_team: BTreeMap<String, Tally>,
    by_skill: BTreeMap<String, Tally>,
    by_arm: BTreeMap<String, Tally>,
    /// Wins and actions by arm, keyed as `wins` and `actions` are.
    arm_wins: BTreeMap<String, u32>,
    arm_actions: BTreeMap<String, u32>,
    actions: BTreeMap<String, u32>,
    /// 12 s stall ticks with no hold, and those holding on purpose.
    stalled: u32,
    held: u32,
    /// 12 s stall ticks by the bot gates' rule: a tick engaged or holding
    /// a hull for crew is left out of the window, not counted as a hold.
    gated: u32,
    /// Bot-ticks with a target in sight behind a teammate in the line, the
    /// bipod up; `blocked_down` the same with it down.
    blocked: u32,
    blocked_down: u32,
    /// Edges the followers gave up on, and those by a body
    /// (`Server::bot_edge_stalls`).
    edges: [u32; 2],
    /// Per round with an objective action, the ticks from the round's
    /// start (the match's, or the last `W;` line) to its first `A;` line.
    to_objective: Vec<usize>,
    /// Near the objective, by team ([`ObjSpread`]).
    obj: BTreeMap<String, ObjSpread>,
    log: Vec<String>,
    falls: Falls,
    /// Each driven hull's contact clock reaching `LEAVE_CONTACT_MS`, where
    /// its riders get out: a tank's (`true`) or a four-wheel's, and the hull's
    /// origin then.
    clocks: Vec<(bool, [f32; 3])>,
    /// Tank drivers' flips between a turn in place and a drive in contact
    /// (`BotBody::edge_flips`), summed over the bots at the match's end.
    edge_flips: u32,
    shells: Shells,
    rockets: Rockets,
    view: View,
    onsets: Onsets,
    lockstep: Lockstep,
    sprint: Sprint,
    /// `sd`'s round measures by role.
    sd: Option<SdRoles>,
    /// The respawn modes' lines.
    respawn: Option<Respawn>,
    dm: bool,
    digest: Option<Digest>,
}

/// Where the shells of a United Offensive match's tanks burst, for those
/// a driver fired at an enemy on foot, against where he stands then.
#[derive(Default, Clone)]
struct Shells {
    /// Shells fired at an enemy on foot, and at anything else.
    foot: u32,
    other: u32,
    /// Of `foot`: those that burst short of him along the line from the
    /// hull by more than the splash's radius, those that burst within the
    /// radius of him, and the rest (past him, wide of him, off the map).
    short: u32,
    near: u32,
    wide: u32,
    /// Those of `near` that struck him or could hurt him, no cover between
    /// ([`vcod_server::Server::test_shell_hurts`]).
    hit: u32,
    /// Those of `foot` that burst within the radius of the tank's middle.
    own: u32,
    /// Enemies the main guns killed, and tanks gone from the level.
    kills: u32,
    wrecks: u32,
    /// By entity number and driver: the enemy on foot it was fired at, the
    /// hull's middle at the launch, and whether its burst has been counted.
    seen: HashMap<(u32, usize), (Option<usize>, glam::Vec3, bool)>,
    /// Each body as it stood when last alive: a shell's burst is seen once
    /// it has killed him.
    foes: HashMap<usize, vcod_server::server::ShellFoe>,
    /// The tanks' middles at the last tick, by entity number.
    tanks: HashMap<u32, glam::Vec3>,
    /// By driver, the ticks on end he has held his tank for the shot with no
    /// shell sent; the longest such hold, and those over ten seconds.
    holds: HashMap<usize, u32>,
    silent: u32,
    long: u32,
}

impl Shells {
    /// One tick, after it ran.
    fn watch(&mut self, sv: &mut vcod_server::Server) {
        let hulls = sv.test_vehicles();
        if hulls.is_empty() && self.tanks.is_empty() && self.seen.is_empty() {
            return;
        }
        for slot in sv.bot_slots() {
            if let Some(foe) = sv.test_shell_foe(slot) {
                self.foes.insert(slot, foe);
            }
        }
        let holds = |s: usize| {
            let tank = |num: u32| hulls.iter().any(|h| h.num == num && h.tank);
            sv.bot_body(s).is_some_and(|b| {
                b.gun_hold && b.seat.is_some_and(|(num, seat)| seat == 1 && tank(num))
            })
        };
        let sent: HashSet<usize> = (sv.test_tank_shells().iter())
            .filter(|s| !self.seen.contains_key(&(s.num, s.driver)))
            .map(|s| s.driver)
            .collect();
        for slot in sv.bot_slots() {
            let held = self.holds.entry(slot).or_default();
            *held = if holds(slot) && !sent.contains(&slot) {
                *held + 1
            } else {
                0
            };
            self.silent = self.silent.max(*held);
            // 200 ticks are ten seconds.
            self.long += u32::from(*held == 201);
        }
        for s in sv.test_tank_shells() {
            let hull = self.tanks.get(&s.vehicle).copied().unwrap_or_default();
            let shell = self.seen.entry((s.num, s.driver)).or_insert_with(|| {
                let foe = sv.bot_body(s.driver).and_then(|b| b.gun_foe);
                (foe, hull, false)
            });
            let (Some(at), Some(foe), false) = (s.burst, shell.0, shell.2) else {
                continue;
            };
            let hurts = (self.foes.get(&foe)).is_some_and(|f| sv.test_shell_hurts(&s, f));
            let Some(foe) = sv.bot_body(foe) else {
                continue;
            };
            shell.2 = true;
            self.hit += u32::from(hurts);
            let (at, foe, hull) = (glam::Vec3::from(at), glam::Vec3::from(foe.origin), shell.1);
            let way = foe - hull;
            let out = (at - hull).dot(way.normalize_or_zero());
            if hurts || at.distance(foe) < s.radius {
                self.near += 1;
            } else if out < way.length() - s.radius {
                self.short += 1;
            }
            self.own += u32::from(at.distance(hull) < s.radius);
        }
        // A shell off the map leaves without a burst.
        let live: HashSet<(u32, usize)> = (sv.test_tank_shells().iter())
            .map(|s| (s.num, s.driver))
            .collect();
        for (_, (foe, ..)) in self.seen.extract_if(|k, _| !live.contains(k)) {
            match foe {
                Some(_) => self.foot += 1,
                None => self.other += 1,
            }
        }
        self.wide = self.foot.saturating_sub(self.short + self.near);
        self.wrecks += (self.tanks.keys())
            .filter(|n| !hulls.iter().any(|h| h.num == **n))
            .count() as u32;
        self.tanks = (hulls.iter().filter(|h| h.tank))
            .map(|h| (h.num, h.centre().into()))
            .collect();
    }

    /// An enemy's `K;` line, by its weapon and means of death.
    fn killed(&mut self, weapon: &str, means: &str) {
        let shell = means.starts_with("MOD_PROJECTILE") || means == "MOD_EXPLOSIVE";
        self.kills += u32::from(weapon.ends_with("_turret_mp") && shell);
    }

    fn line(&self) -> String {
        format!(
            "shells foot {} short {} near {} wide {} hit {} own {} other {} kills {} wrecks {} silent {} long {}",
            self.foot,
            self.short,
            self.near,
            self.wide,
            self.hit,
            self.own,
            self.other,
            self.kills,
            self.wrecks,
            self.silent,
            self.long
        )
    }
}

/// A United Offensive match's rockets, and what the `bas` bases lost.
#[derive(Default, Clone)]
struct Rockets {
    /// Rockets bots on foot fired at a vehicle, summed at the match's end.
    fired: u32,
    /// The times a rocket damaged a vehicle, and those that killed it, with
    /// the level's own count as last read: a new level starts it afresh.
    hits: [u32; 2],
    level: [u32; 2],
    /// Bodies killed by their own rocket, whatever it was fired at.
    own: u32,
    /// Health the `bas` bases lost to rockets and shells, and each base's
    /// as last read, by its place.
    base: f32,
    health: Vec<([f32; 3], f32)>,
}

impl Rockets {
    /// One tick, after it ran.
    fn watch(&mut self, sv: &mut vcod_server::Server, bas: bool) {
        let now = sv.test_rocket_hits();
        for i in 0..2 {
            let from = if now[i] < self.level[i] {
                0
            } else {
                self.level[i]
            };
            self.hits[i] += now[i] - from;
        }
        self.level = now;
        if !bas {
            return;
        }
        let Some(vcod_server::game::script::UoObjectives::Bas(bases)) = sv.bot_uo() else {
            return;
        };
        for b in &bases {
            match self.health.iter_mut().find(|h| h.0 == b.at) {
                Some(h) => {
                    self.base += (h.1 - b.health.max(0.0)).max(0.0);
                    h.1 = b.health.max(0.0);
                }
                None => self.health.push((b.at, b.health.max(0.0))),
            }
        }
    }

    /// The `K;` line of a body that killed itself.
    fn died(&mut self, weapon: &str) {
        let launcher = ["bazooka", "panzerfaust", "panzerschreck"];
        self.own += u32::from(launcher.iter().any(|l| weapon.starts_with(l)));
    }

    fn line(&self) -> String {
        format!(
            "rockets fired {} hits {} wrecks {} own {} base {:.0}",
            self.fired, self.hits[0], self.hits[1], self.own, self.base
        )
    }
}

/// A United Offensive or CoD4 match's sprint share: of the run ticks
/// (`BotBody::sprint_run`), those that held the sprint button on UO, and
/// those whose playerstate sprinted on CoD4, whose key is up mid-sprint.
#[derive(Default, Clone)]
struct Sprint {
    run: u64,
    held: u64,
}

impl Sprint {
    fn add(&mut self, run: Option<bool>) {
        if let Some(held) = run {
            self.run += 1;
            self.held += u64::from(held);
        }
    }

    fn line(&self) -> String {
        let pct = if self.run == 0 {
            0.0
        } else {
            self.held as f64 * 100.0 / self.run as f64
        };
        format!("sprint {pct:.1}% of {} run ticks", self.run)
    }
}

/// Round ends read off the level's restarts. The round-based scripts of
/// CoD1, United Offensive and CoD2 log no `W;` for a draw, so a restart past the map's first
/// with no `W;` since the last ended a round nobody won. The first restart
/// starts the match.
#[derive(Default)]
struct Rounds {
    /// Restarts since the map loaded.
    restarts: u32,
    /// A `W;` since the last restart or load.
    over: bool,
}

impl Rounds {
    /// A new `sv_serverid`: whether it is a restart ending a drawn round. A
    /// restart moves only the low nibble, a load the high one too
    /// (`console::next_restart_id`, `next_map_id`).
    fn new_id(&mut self, old: i32, new: i32) -> bool {
        let draw = if old >> 4 == new >> 4 {
            self.restarts += 1;
            self.restarts > 1 && !self.over
        } else {
            self.restarts = 0;
            false
        };
        self.over = false;
        draw
    }
}

/// A per-team pair's index: axis 0, allies 1.
fn team_index(team: &str) -> Option<usize> {
    match team {
        "axis" => Some(0),
        "allies" => Some(1),
        _ => None,
    }
}

/// [`team_index`] of a script team number.
fn team_number_index(team: i32) -> Option<usize> {
    match team {
        vcod_server::game::script::TEAM_AXIS => Some(0),
        vcod_server::game::script::TEAM_ALLIES => Some(1),
        _ => None,
    }
}

/// One bot's tick for the respawn tallies: its team ([`team_index`]),
/// whether it plays, its brain state (`Bot::why`) and where it stands.
struct RespawnBot {
    slot: usize,
    team: usize,
    playing: bool,
    why: &'static str,
    at: [f32; 3],
}

/// `tdm` and `war`, per team: the playing bot-ticks, those whose brain
/// state reads `roam` (the idle-roam share), and per life with contact
/// the ms from its first playing tick to its first with the state
/// `enemy`.
#[derive(Default, Clone)]
struct RoamTally {
    ticks: [u64; 2],
    roam: [u64; 2],
    contact_ms: [Vec<u32>; 2],
    /// Each playing bot's life: its first tick, `None` once it had contact.
    lives: HashMap<usize, Option<usize>>,
}

impl RoamTally {
    fn step(&mut self, tick: usize, bots: &[RespawnBot]) {
        (self.lives).retain(|s, _| bots.iter().any(|b| b.slot == *s && b.playing));
        for b in bots.iter().filter(|b| b.playing) {
            self.ticks[b.team] += 1;
            self.roam[b.team] += u64::from(b.why == "roam");
            let life = self.lives.entry(b.slot).or_insert(Some(tick));
            if b.why.starts_with("enemy")
                && let Some(from) = life.take()
            {
                self.contact_ms[b.team].push(((tick - from) as u64 * TICK_MS) as u32);
            }
        }
    }

    /// The team's median first contact, ms; `-` with none.
    fn first_contact(&self, team: usize) -> String {
        match self.contact_ms[team].as_slice() {
            [] => "-".into(),
            v => median(v).to_string(),
        }
    }
}

/// CoD4 `sab`'s bomb as one tick holds it: its carrier, the team that
/// planted it ([`team_index`]), and whether its timer ran out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct SabState {
    carrier: Option<usize>,
    planted_by: Option<usize>,
    exploded: bool,
}

impl SabState {
    fn of(g: &vcod_server::game::cod4::bot_feed::BombGame) -> SabState {
        SabState {
            carrier: g.carrier,
            planted_by: g.planted.and_then(|p| team_number_index(p.by)),
            exploded: g.exploded,
        }
    }
}

/// The objective modes' tallies off [`vcod_server::bots::ObjProbe`] (and
/// [`SabState`]) each tick, per team ([`team_index`]).
#[derive(Default, Clone)]
struct ObjHeld {
    /// Ticks stepped.
    ticks: u64,
    /// `dom`, `hq`, `koth`: live-zone ticks, those each team owned; the
    /// playing bot-ticks and those dealt a taker.
    up: u64,
    held: [u64; 2],
    playing: [u64; 2],
    taker: [u64; 2],
    /// `dom`, `hq`, `koth`: each team's zone captures, and the live-zone
    /// ticks each waited from the zone last not being its own; per zone,
    /// each team's wait under way (`None` until seen not its own).
    zone_caps: [u32; 2],
    zone_wait: [u64; 2],
    zone_since: Vec<[Option<u64>; 2]>,
    /// `ctf`: ticks a team's player carries the other flag, ticks its own
    /// flag is home, its captures; and last tick's carries and scores.
    carry: [u64; 2],
    /// `ctf`: [`Self::carry`] ticks with a playing teammate within
    /// [`ESCORTED`] of the carrier.
    carry_near: [u64; 2],
    home: [u64; 2],
    captures: [u32; 2],
    carried: [bool; 2],
    scores: [i32; 2],
    /// `ctf`: each team's carries of the other flag that ended short of a
    /// capture, those it picked up again before the flag went home, and
    /// the ticks the flag lay out before each pickup; the drop under way
    /// (`None` without).
    drops: [u32; 2],
    repicks: [u32; 2],
    repick_wait: [u64; 2],
    dropped: [Option<u64>; 2],
    /// `sab` and `bas`, by the team that did it: plants, those that blew,
    /// defuses, bases breached and killed, and `sab` carriers killed
    /// while carrying (by the carrier's team).
    plants: [u32; 2],
    blown: [u32; 2],
    defuses: [u32; 2],
    breached: [u32; 2],
    killed: [u32; 2],
    carrier_deaths: [u32; 2],
    /// `sab`, by the carrier's team: escort bot-ticks (`taker`) with the
    /// carrier within [`ESCORTED`], ticks it carried the bomb and those
    /// with a playing teammate within [`ESCORTED`], and the ticks from
    /// each plant's pickup to it; the pickup tick under way.
    escort_near: [u64; 2],
    bomb_carry: [u64; 2],
    carry_escorted: [u64; 2],
    to_plant: [u64; 2],
    picked: [Option<u64>; 2],
    /// `bas`, by the team at the charge: ticks a base of the other side
    /// lay breached with no charge on it, the team's playing bot-ticks
    /// within [`IN_ROOM`] of its charge spot, and the ticks with two or
    /// more of them there (the plant covered); then the same for a charge
    /// ticking on one of the team's own bases (the defuse covered).
    bas_open: [u64; 2],
    open_near: [u64; 2],
    open_cover: [u64; 2],
    bas_ticking: [u64; 2],
    ticking_near: [u64; 2],
    ticking_cover: [u64; 2],
    /// Last tick's bomb and bases; a restart clears them.
    sab: Option<SabState>,
    bases: Vec<(i32, bool, bool, bool)>,
}

impl ObjHeld {
    fn step(
        &mut self,
        probe: Option<&vcod_server::bots::ObjProbe>,
        sab: Option<SabState>,
        bots: &[RespawnBot],
        scores: [i32; 2],
    ) {
        self.ticks += 1;
        if let Some(p) = probe {
            self.up += p.zones.len() as u64;
            for z in &p.zones {
                if let Some(t) = team_number_index(*z) {
                    self.held[t] += 1;
                }
            }
            self.step_zones(&p.zones);
            for b in bots.iter().filter(|b| b.playing) {
                self.playing[b.team] += 1;
                self.taker[b.team] += u64::from(p.takers.contains(&b.slot));
            }
            // A capture: the score rose on a tick whose last tick carried.
            for t in 0..2 {
                let (was, flag) = (self.carried[t], p.flags[1 - t]);
                let captured = scores[t] > self.scores[t] && was;
                if captured {
                    self.captures[t] += 1;
                }
                self.carried[t] = flag.0.is_some();
                if was && !self.carried[t] && !captured {
                    self.drops[t] += 1;
                    self.dropped[t] = Some(1);
                } else if let Some(w) = self.dropped[t] {
                    self.dropped[t] = if self.carried[t] {
                        self.repicks[t] += 1;
                        self.repick_wait[t] += w;
                        None
                    } else {
                        (!flag.1).then_some(w + 1)
                    };
                }
                self.carry[t] += u64::from(self.carried[t]);
                if let Some(c) = flag.0.and_then(|c| bots.iter().find(|b| b.slot == c)) {
                    self.carry_near[t] += u64::from(bots.iter().any(|b| {
                        b.slot != c.slot
                            && b.team == c.team
                            && b.playing
                            && glam::Vec3::from(b.at).distance(glam::Vec3::from(c.at)) < ESCORTED
                    }));
                }
                self.home[t] += u64::from(p.flags[t].1);
            }
            self.step_bases(&p.bases);
            self.step_rooms(&p.bases, &p.rooms, bots);
        }
        self.scores = scores;
        if let Some(now) = sab {
            self.step_sab(now, bots, probe.map_or(&[][..], |p| &p.takers));
        }
    }

    /// A zone turning a team's after a wait counts a capture; a zone list
    /// of another length starts every wait afresh.
    fn step_zones(&mut self, zones: &[i32]) {
        if zones.len() != self.zone_since.len() {
            self.zone_since = vec![[None; 2]; zones.len()];
        }
        for (&owner, since) in zones.iter().zip(&mut self.zone_since) {
            let ours = team_number_index(owner);
            for t in 0..2 {
                if ours == Some(t) {
                    if let Some(w) = since[t].take() {
                        self.zone_caps[t] += 1;
                        self.zone_wait[t] += w;
                    }
                } else {
                    since[t] = Some(since[t].unwrap_or(0) + 1);
                }
            }
        }
    }

    /// A base's step counts for the side against it, a defuse for its own.
    fn step_bases(&mut self, now: &[(i32, bool, bool, bool)]) {
        if now.len() == self.bases.len() {
            for (&(team, breached, killed, charge), &(_, was_breached, was_killed, was_charge)) in
                now.iter().zip(&self.bases)
            {
                let Some(own) = team_number_index(team) else {
                    continue;
                };
                let other = 1 - own;
                self.breached[other] += u32::from(breached && !was_breached);
                self.killed[other] += u32::from(killed && !was_killed);
                self.plants[other] += u32::from(charge && !was_charge);
                self.defuses[own] += u32::from(was_charge && !charge && !killed);
            }
        }
        self.bases = now.to_vec();
    }

    /// Each base breached and bare, and each charge ticking, with the
    /// playing bots of the team at it within [`IN_ROOM`] of its charge
    /// spot: the other team's at a bare one, its own team's at a charge.
    fn step_rooms(
        &mut self,
        bases: &[(i32, bool, bool, bool)],
        rooms: &[[f32; 3]],
        bots: &[RespawnBot],
    ) {
        for (&(team, breached, killed, charge), room) in bases.iter().zip(rooms) {
            let Some(own) = team_number_index(team) else {
                continue;
            };
            let (t, ticks, near, cover) = match (killed, charge, breached) {
                (true, _, _) => continue,
                (_, true, _) => (
                    own,
                    &mut self.bas_ticking,
                    &mut self.ticking_near,
                    &mut self.ticking_cover,
                ),
                (_, false, true) => (
                    1 - own,
                    &mut self.bas_open,
                    &mut self.open_near,
                    &mut self.open_cover,
                ),
                _ => continue,
            };
            let n = (bots.iter())
                .filter(|b| {
                    b.team == t
                        && b.playing
                        && glam::Vec3::from(b.at).distance(glam::Vec3::from(*room)) < IN_ROOM
                })
                .count() as u64;
            ticks[t] += 1;
            near[t] += n;
            cover[t] += u64::from(n >= 2);
        }
    }

    fn step_sab(&mut self, now: SabState, bots: &[RespawnBot], takers: &[usize]) {
        let Some(was) = self.sab.replace(now) else {
            return;
        };
        let carrier = now.carrier.and_then(|c| bots.iter().find(|b| b.slot == c));
        if let Some(c) = carrier {
            let t = c.team;
            let near = |b: &RespawnBot| {
                b.slot != c.slot
                    && b.team == t
                    && b.playing
                    && glam::Vec3::from(b.at).distance(glam::Vec3::from(c.at)) < ESCORTED
            };
            if was.carrier != now.carrier {
                self.picked[t] = Some(self.ticks);
            }
            self.bomb_carry[t] += 1;
            self.carry_escorted[t] += u64::from(bots.iter().any(near));
            self.escort_near[t] += bots
                .iter()
                .filter(|b| near(b) && takers.contains(&b.slot))
                .count() as u64;
        }
        match (was.planted_by, now.planted_by) {
            (None, Some(t)) => {
                self.plants[t] += 1;
                if let Some(at) = self.picked[t].take() {
                    self.to_plant[t] += self.ticks - at;
                }
            }
            (Some(t), None) if now.exploded => self.blown[t] += 1,
            (Some(t), None) => self.defuses[1 - t] += 1,
            _ => {}
        }
        // The carrier fell: no longer playing, the bomb not planted.
        if let Some(c) = was.carrier.filter(|&c| now.carrier != Some(c))
            && now.planted_by.is_none()
            && let Some(b) = bots.iter().find(|b| b.slot == c && !b.playing)
        {
            self.carrier_deaths[b.team] += 1;
        }
    }

    /// A new level: the bomb and the bases start afresh, and no carry
    /// spans it.
    fn restart(&mut self) {
        self.sab = None;
        self.picked = [None; 2];
        self.bases.clear();
        self.carried = [false; 2];
        self.dropped = [None; 2];
        self.zone_since.clear();
    }
}

/// The respawn modes' measure lines (`tdm`, `war`, `dom`, `hq`, `koth`,
/// `ctf`, `sab`, `bas`), one per team a match: [`RoamTally`] or
/// [`ObjHeld`], and each team's deaths, suicides counted.
#[derive(Clone)]
struct Respawn {
    gametype: &'static str,
    roam: RoamTally,
    obj: ObjHeld,
    deaths: [u32; 2],
}

impl Respawn {
    /// `None` off the respawn modes.
    fn new(gametype: &str) -> Option<Respawn> {
        let gametype = match gametype {
            "tdm" | "war" => "tdm",
            "dom" | "hq" | "koth" => "zone",
            "ctf" => "ctf",
            "sab" => "sab",
            "bas" => "bas",
            _ => return None,
        };
        Some(Respawn {
            gametype,
            roam: RoamTally::default(),
            obj: ObjHeld::default(),
            deaths: [0; 2],
        })
    }

    /// A new level ([`ObjHeld::restart`]).
    fn restart(&mut self) {
        self.obj.restart();
    }

    /// A `K;` line's victim on `team`, a suicide too.
    fn died(&mut self, team: &str) {
        if let Some(t) = team_index(team) {
            self.deaths[t] += 1;
        }
    }

    fn step(
        &mut self,
        tick: usize,
        bots: &[RespawnBot],
        probe: Option<&vcod_server::bots::ObjProbe>,
        sab: Option<SabState>,
        scores: [i32; 2],
    ) {
        if self.gametype == "tdm" {
            self.roam.step(tick, bots);
        } else {
            self.obj.step(probe, sab, bots, scores);
        }
    }

    /// Each team's line, `key` naming its tally key; the zone modes add
    /// each team's captures after them, `ctf` each team's drops, `sab`
    /// each team's escort and carry, `bas` each team's bodies at a charge.
    fn lines(&self, map: &str, seed: u64, key: impl Fn(&str) -> String) -> Vec<String> {
        let (r, o) = (&self.roam, &self.obj);
        let mut out: Vec<String> = ["axis", "allies"]
            .into_iter()
            .enumerate()
            .map(|(t, team)| {
                let body = match self.gametype {
                    "tdm" => format!(
                        "tdm ticks {} roam {} first-contact {}",
                        r.ticks[t],
                        r.roam[t],
                        r.first_contact(t)
                    ),
                    "zone" => format!(
                        "zone held {} of {} takers {} of {}",
                        o.held[t], o.up, o.taker[t], o.playing[t]
                    ),
                    "ctf" => format!(
                        "ctf carry {} of {} captures {} home {}",
                        o.carry[t], o.ticks, o.captures[t], o.home[t]
                    ),
                    "sab" => format!(
                        "sab plants {} blown {} defuses {} carrier-deaths {}",
                        o.plants[t], o.blown[t], o.defuses[t], o.carrier_deaths[t]
                    ),
                    _ => format!(
                        "bas breached {} killed {} plants {} defuses {}",
                        o.breached[t], o.killed[t], o.plants[t], o.defuses[t]
                    ),
                };
                format!(
                    "{map} seed {seed} {}: {body} deaths {}",
                    key(team),
                    self.deaths[t]
                )
            })
            .collect();
        for (t, team) in ["axis", "allies"].into_iter().enumerate() {
            let body = match self.gametype {
                "zone" => format!("zone captures {} wait {}", o.zone_caps[t], o.zone_wait[t]),
                "ctf" => format!(
                    "ctf drops {} picked {} wait {} escorted {}",
                    o.drops[t], o.repicks[t], o.repick_wait[t], o.carry_near[t]
                ),
                "sab" => format!(
                    "sab escort {} near {} of {} carry {} escorted {} to-plant {}",
                    o.taker[t],
                    o.escort_near[t],
                    o.playing[t],
                    o.bomb_carry[t],
                    o.carry_escorted[t],
                    o.to_plant[t]
                ),
                "bas" => format!(
                    "bas room open {} near {} cover {} ticking {} near {} cover {} takers {} of {}",
                    o.bas_open[t],
                    o.open_near[t],
                    o.open_cover[t],
                    o.bas_ticking[t],
                    o.ticking_near[t],
                    o.ticking_cover[t],
                    o.taker[t],
                    o.playing[t]
                ),
                _ => continue,
            };
            out.push(format!("{map} seed {seed} {}: {body}", key(team)));
        }
        out
    }
}

fn main() {
    // The server's lines at `RUST_LOG`'s level, none without it.
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("off"))
        .try_init();
    print_knobs();
    let env = |k: &str, d: &str| crate::knob(k).unwrap_or_else(|_| d.into());
    // `Lockstep`, `SIGHT_SPLIT` and the `tdm` line ([`RoamTally`]) read
    // the brain's state too.
    let default_gametype = match env("GAME", "cod1").as_str() {
        "cod2" => "dm",
        "cod4" => "war",
        _ => "tdm",
    };
    let tdm = matches!(env("GAMETYPE", default_gametype).as_str(), "tdm" | "war");
    vcod_server::bots::STILL_BY.store(
        still_by() || lockstep() || sight_split() || tdm,
        std::sync::atomic::Ordering::Relaxed,
    );
    if let Some(dir) = crate::knob("NAVCACHE").ok().filter(|d| !d.is_empty()) {
        vcod_server::nav::set_disk_cache_by_sources(dir.into(), vcod_server::nav::TOOLS_BYTES);
    }
    if env("GAME", "cod1") == "cod2" {
        return cod2::main();
    }
    if env("GAME", "cod1") == "cod4" {
        return cod4::main();
    }
    let uo = env("UO", "0") == "1";
    let gametype = env("GAMETYPE", "tdm");
    let mut bots: usize = env("BOTS", "6").parse().expect("BOTS");
    let mut console = Vec::new();
    let side_skill = (crate::knob("AXIS_SKILL"), crate::knob("ALLIES_SKILL"));
    if let Ok(list) = crate::knob("SKILLS") {
        let list: Vec<&str> = list.split(',').collect();
        for s in &list {
            console.push(format!("addbot 1 skill {s}"));
        }
        bots = list.len();
    } else if side_skill.0.is_ok() || side_skill.1.is_ok() {
        let axis = side_skill.0.unwrap_or_else(|_| "1".into());
        let allies = side_skill.1.unwrap_or_else(|_| "1".into());
        console.push(format!("addbot axis {} skill {axis}", bots - bots / 2));
        console.push(format!("addbot allies {} skill {allies}", bots / 2));
    }
    let opts = Opts {
        maps: env("MAPS", &env("MAP", "mp_carentan"))
            .split(',')
            .map(str::to_string)
            .collect(),
        gametype,
        bots,
        ticks: env("TICKS", "12000").parse().expect("TICKS"),
        levels: env("LEVELS", "1").parse::<u32>().expect("LEVELS").max(1),
        uo,
        set: env("SET", "")
            .split(',')
            .filter(|s| !s.is_empty())
            .map(|kv| {
                let (k, v) = kv.split_once('=').expect("SET name=value");
                (k.to_string(), v.to_string())
            })
            // VEHICLES= goes last, so it wins over a SET=vc_bot_vehicles=.
            .chain(crate::knob("VEHICLES").map(|v| ("vc_bot_vehicles".to_string(), v)))
            .collect(),
        console,
        verbose: env("VERBOSE", "0") == "1",
        arms: ARMS.map(Arm::parse),
    };
    let jobs: usize = env("JOBS", "4").parse().expect("JOBS");
    let mut seeds: Vec<u64> = crate::seeds();
    if seeds.is_empty() {
        seeds = (1..=8).collect();
    }
    println!(
        "maps {} gametype {} bots {} ticks {} uo {} set {:?} console {:?} cover/retreat/teamplay/aware/footwork/wary/squad/aim/tactics/converge/lanes {:?}",
        opts.maps.join(","),
        opts.gametype,
        opts.bots,
        opts.ticks,
        opts.uo,
        opts.set,
        opts.console,
        ARMS.map(|k| crate::knob(k).unwrap_or_else(|_| "all".into())),
    );
    let started = Instant::now();
    let jobs_list: Vec<(String, u64)> = opts
        .maps
        .iter()
        .rev()
        .flat_map(|m| seeds.iter().rev().map(move |s| (m.clone(), *s)))
        .collect();
    let side_by_side = jobs.min(jobs_list.len()) > 1;
    let queue = std::sync::Mutex::new(jobs_list);
    let results = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..jobs.max(1) {
            s.spawn(|| {
                loop {
                    let Some((map, seed)) = queue.lock().unwrap().pop() else {
                        break;
                    };
                    let m = bot_threads(side_by_side, || run(&opts, &map, seed));
                    vcod_server::tick_trace::finish().expect("VCOD_TICK_TRACE");
                    // No game fs, or a level the gametype script aborted.
                    let Some(m) = m else {
                        continue;
                    };
                    eprintln!(
                        "{map} seed {seed} done ({:.0} s)",
                        started.elapsed().as_secs_f32()
                    );
                    results.lock().unwrap().push(m);
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    if results.is_empty() {
        eprintln!("no match ran (set COD_DIR, or pick a map that plays the gametype)");
        return;
    }
    results.sort_by(|a, b| (&a.map, a.seed).cmp(&(&b.map, b.seed)));
    for m in &results {
        for l in &m.log {
            println!("  {} seed {} {l}", m.map, m.seed);
        }
        let all = m.by_team.values().fold(Tally::default(), |mut a, t| {
            a.add(t);
            a
        });
        m.falls.print(&m.map, m.seed);
        // The same for the contact clocks, into `clocks.tsv`; the count line
        // marks a binary that counts them.
        println!("{} seed {}: clocks {}", m.map, m.seed, m.clocks.len());
        println!("{} seed {}: edge flips {}", m.map, m.seed, m.edge_flips);
        println!("{} seed {}: {}", m.map, m.seed, m.sprint.line());
        println!("{} seed {}: {}", m.map, m.seed, m.shells.line());
        println!("{} seed {}: {}", m.map, m.seed, m.rockets.line());
        for (tank, at) in &m.clocks {
            println!(
                "{} seed {}: clock {} {:.0} {:.0} {:.0}",
                m.map,
                m.seed,
                if *tank { "tank" } else { "four-wheel" },
                at[0],
                at[1],
                at[2]
            );
        }
        println!(
            "{} seed {}: ticks {} ended {} levels {} wins {:?} at {:?} score axis {} allies {} stalled {} held {} gated {} blocked {} down {} edges {} by a body {} {} actions {:?} to objective {}",
            m.map,
            m.seed,
            m.ticks,
            m.ended,
            m.levels,
            m.wins,
            m.win_ticks,
            m.scores[0] + m.banked[0],
            m.scores[1] + m.banked[1],
            m.stalled,
            m.held,
            m.gated,
            m.blocked,
            m.blocked_down,
            m.edges[0],
            m.edges[1],
            all.line(),
            m.actions,
            to_objective(&m.to_objective),
        );
        for (k, o) in &m.obj {
            println!("{} seed {}: obj {k} {}", m.map, m.seed, o.line());
            if still_by() {
                println!("{} seed {}: obj {k} {}", m.map, m.seed, o.still_by_line());
                println!("{} seed {}: obj {k} {}", m.map, m.seed, o.guards_line());
            }
        }
        println!("{} seed {}: {}", m.map, m.seed, m.view.line());
        m.onsets.print(&m.map, m.seed);
        m.lockstep.print(&m.map, m.seed);
        for l in m.sd.iter().flat_map(|sd| sd.lines(&m.map, m.seed)) {
            println!("{l}");
        }
        if let Some(r) = &m.respawn {
            for l in r.lines(&m.map, m.seed, |t| opts.team_key(t, m.seed)) {
                println!("{l}");
            }
        }
        if m.by_arm.len() > 1 {
            let k: BTreeMap<&str, u32> = m
                .by_arm
                .iter()
                .map(|(k, t)| (k.as_str(), t.kills))
                .collect();
            println!("{} seed {}: arm kills {k:?}", m.map, m.seed);
        }
        if let Some(d) = &m.digest {
            d.print(&m.map, &opts.gametype, m.seed, m.ticks);
        }
        if let Some(d) = &m.net {
            d.print(&m.map, &opts.gametype, m.seed, m.ticks);
        }
    }
    if opts.maps.len() > 1 {
        for map in &opts.maps {
            let of: Vec<&Match> = results.iter().filter(|m| &m.map == map).collect();
            if !of.is_empty() {
                summarize(map, &of);
            }
        }
    }
    summarize("total", &results.iter().collect::<Vec<_>>());
}

/// Totals over `results`: per team, skill and arm, wins, scores, actions.
fn summarize(what: &str, results: &[&Match]) {
    let mut by_team: BTreeMap<String, Tally> = BTreeMap::new();
    let mut by_skill: BTreeMap<String, Tally> = BTreeMap::new();
    let mut by_arm: BTreeMap<String, Tally> = BTreeMap::new();
    let mut actions: BTreeMap<String, u32> = BTreeMap::new();
    let mut wins: BTreeMap<String, u32> = BTreeMap::new();
    let mut arm_wins: BTreeMap<String, u32> = BTreeMap::new();
    let mut arm_actions: BTreeMap<String, u32> = BTreeMap::new();
    let (mut stalled, mut held, mut ended, mut scores) = (0, 0, 0, [0i64; 2]);
    let (mut gated, mut blocked, mut blocked_down) = (0, 0, 0);
    let mut edges = [0u32; 2];
    let mut to_obj: Vec<usize> = Vec::new();
    let mut obj: BTreeMap<String, ObjSpread> = BTreeMap::new();
    for m in results {
        for (k, t) in &m.obj {
            obj.entry(k.clone()).or_default().add(t);
            obj.entry("all".into()).or_default().add(t);
        }
        for (k, t) in &m.by_team {
            by_team.entry(k.clone()).or_default().add(t);
        }
        for (k, t) in &m.by_skill {
            by_skill.entry(k.clone()).or_default().add(t);
        }
        for (k, t) in &m.by_arm {
            by_arm.entry(k.clone()).or_default().add(t);
        }
        for (k, n) in &m.actions {
            *actions.entry(k.clone()).or_default() += n;
        }
        for (k, n) in &m.wins {
            *wins.entry(k.clone()).or_default() += n;
        }
        for (k, n) in &m.arm_wins {
            *arm_wins.entry(k.clone()).or_default() += n;
        }
        for (k, n) in &m.arm_actions {
            *arm_actions.entry(k.clone()).or_default() += n;
        }
        ended += u32::from(m.ended);
        stalled += m.stalled;
        held += m.held;
        gated += m.gated;
        blocked += m.blocked;
        blocked_down += m.blocked_down;
        edges[0] += m.edges[0];
        edges[1] += m.edges[1];
        to_obj.extend(&m.to_objective);
        scores[0] += i64::from(m.scores[0] + m.banked[0]);
        scores[1] += i64::from(m.scores[1] + m.banked[1]);
    }
    println!("{what} over {} matches:", results.len());
    let rows = |kind: &str, map: &BTreeMap<String, Tally>| {
        for (k, t) in map {
            println!("  {kind} {k:<13} {}", t.line());
            println!("  {kind} {k:<13} {}", t.survive());
            println!("  {kind} {k:<13} {}", t.retreat_ends());
            println!("  {kind} {k:<13} {}", t.aim.line());
            println!("  {kind} {k:<13} {}", t.kit.line());
            println!("  {kind} {k:<13} {}", t.peeks.line());
            println!("  {kind} {k:<13} {}", t.walk());
            println!("  {kind} {k:<13} {}", t.fights.line());
        }
    };
    rows("team ", &by_team);
    rows("skill", &by_skill);
    if by_arm.len() > 1 {
        rows("arm  ", &by_arm);
        println!("  arm wins {arm_wins:?}  arm actions {arm_actions:?}");
    }
    for (k, t) in &obj {
        println!("  obj   {k:<13} {}", t.line());
    }
    println!("  ended {ended}  wins {wins:?}");
    println!(
        "  score axis {} allies {}  actions {actions:?}  stalled {stalled} held {held} gated {gated} blocked {blocked} down {blocked_down}  edges {} by a body {}  to objective {}",
        scores[0],
        scores[1],
        edges[0],
        edges[1],
        to_objective(&to_obj)
    );
}

/// The mean seconds to a round's first objective action, and the rounds.
fn to_objective(ticks: &[usize]) -> String {
    let mean = ticks.iter().sum::<usize>() as f64 / ticks.len().max(1) as f64;
    format!(
        "{:.1} s ({} rounds)",
        mean * TICK_MS as f64 / 1000.0,
        ticks.len()
    )
}

/// A bot's path end, whether it is on an unstick heading and its
/// navigation state, one tick of a stall window.
type PlanTick = (Option<[f32; 3]>, bool, Option<vcod_server::bots::BotState>);

/// How near a body stands to a stalled bot's window start to go on its
/// stall line's `bodies`.
const STATE_BODIES: f32 = 300.0;

/// The bodies within [`STATE_BODIES`] of `at` but `slot`'s, from one tick's
/// `(slot, origin, team)`: `mate:x,y,z/foe:x,y,z`, `-` for none.
fn bodies_near(all: &[(usize, [f32; 3], i32)], slot: usize, at: [f32; 3], dm: bool) -> String {
    let team = all.iter().find(|b| b.0 == slot).map(|b| b.2);
    let near: Vec<String> = all
        .iter()
        .filter(|b| {
            b.0 != slot && glam::Vec3::from(b.1).distance(glam::Vec3::from(at)) <= STATE_BODIES
        })
        .map(|b| {
            let side = if !dm && Some(b.2) == team {
                "mate"
            } else {
                "foe"
            };
            format!(
                "{side}:{},{},{}",
                b.1[0].round(),
                b.1[1].round(),
                b.1[2].round()
            )
        })
        .collect();
    if near.is_empty() {
        "-".into()
    } else {
        near.join("/")
    }
}

/// The playing bot nearest `at` but `slot`, for a stall line: where it
/// stands, how far off, and whether it is on `slot`'s team.
fn nearest_bot(
    sv: &mut vcod_server::Server,
    slot: usize,
    at: [f32; 3],
) -> Option<([f32; 3], f32, &'static str)> {
    let team = sv.bot_team(slot);
    let (other, p, d) = sv
        .bot_slots()
        .into_iter()
        .filter(|&s| s != slot)
        .filter_map(|s| {
            let p = sv.bot_body(s).filter(|b| b.playing)?.origin;
            Some((s, p, glam::Vec3::from(p).distance(glam::Vec3::from(at))))
        })
        .min_by(|a, b| a.2.total_cmp(&b.2))?;
    let side = if sv.bot_team(other) == team {
        "mate"
    } else {
        "foe"
    };
    Some((p.map(|x| x.round()), d.round(), side))
}

/// One seeded match; `None` without game data.
fn run(o: &Opts, map: &str, seed: u64) -> Option<Match> {
    let fs = if o.uo {
        vcod_common::testing::uo_fs()
    } else {
        vcod_common::testing::game_fs()
    }?;
    let fs = Rc::new(fs);
    let bsp = vcod_common::mapworld::find(&*fs, map).unwrap();
    let mut now = Instant::now();
    let manual = o.console.is_empty();
    let cfg = vcod_server::ServerConfig {
        map: map.to_string(),
        hostname: "match".into(),
        max_clients: (o.bots + 2 + observers_from_env()).max(8),
        gametype: o.gametype.clone(),
        test_entities: 0,
        trace: false,
        bots: if manual { o.bots } else { 0 },
        bots_shoot: true,
    };
    // `tests/bot_scenarios.rs`'s replay lines build this server again:
    // a change here changes theirs.
    let mut sv = vcod_server::Server::new(cfg, now);
    if o.uo {
        sv.set_protocol(&vcod_common::net::protocol::PROTOCOL_V22);
    }
    // `test_seed_rng` sets the low bit: 2 and 3 would replay one match.
    sv.test_seed_rng(seed * 2 + 1);
    // `REDRAW=1`: the bots' draws come off a differently seeded stream, the control row.
    if crate::knob("REDRAW").as_deref() == Ok("1") {
        sv.test_seed_bots((seed * 2 + 1) ^ 0x2545_f491_4f6c_dd1d);
    }
    for (k, v) in &o.set {
        sv.set_cvar(k, v);
    }
    // `tests/bot_scenarios.rs` replays a `TRIAL=` set's stalls with
    // `trial=<name>@0`.
    for name in crate::knob("TRIAL").iter().flat_map(|v| v.split(',')) {
        sv.test_bot_trial(Trials::named(name).expect("checked"), true);
    }
    let mut world = vcod_server::world::World::from_bsp(&bsp, Some(&*fs));
    // A kept graph is keyed on it (`NAVCACHE=`), as the server's are.
    world
        .collision
        .set_source(fs.map_checksum(map).unwrap_or(0));
    sv.load_world(world);
    sv.load_scripts(fs.clone()).expect("load the scripts");
    if crate::board_write() {
        sv.test_board_always(true);
    }
    if crate::sight_split() {
        sv.test_record_posts(true);
    }
    // A map without the gametype's spawns: its `main` ran `AbortLevel`,
    // which sets `g_gametype` to `dm` and exits the level.
    let gametype = sv.script_cvar("g_gametype").unwrap_or_default();
    if gametype != o.gametype {
        eprintln!(
            "{map} seed {seed}: skipped, the {} script aborted the level (g_gametype now {gametype})",
            o.gametype
        );
        return None;
    }
    for line in &o.console {
        sv.push_console(line);
    }

    let mut m = Match {
        map: map.to_string(),
        seed,
        dm: o.gametype == "dm",
        digest: Digest::from_env(),
        net: Digest::net_from_env(),
        sd: (o.gametype == "sd").then(|| SdRoles::new(sights())),
        respawn: Respawn::new(&o.gametype),
        ..Default::default()
    };
    let game = if o.uo { "uo" } else { "11" };
    install_trace(game, map, &o.gametype, seed);
    let mut observer = m
        .net
        .is_some()
        .then(|| Observer::new(sv.protocol(), now, 0));
    if observer.is_some() {
        sv.test_pin_challenges(seed);
    }
    let mut crowd: Vec<Observer> = (1..=observers_from_env())
        .map(|i| match play_from_env() {
            true => Observer::player(sv.protocol(), now, i),
            false => Observer::new(sv.protocol(), now, i),
        })
        .collect();
    let mut dump = net_dump(game, map, &o.gametype, seed);
    let mut seen = 0;
    let mut level = sv.server_id();
    // The tick the round began and whether it has had an `A;` line yet.
    let (mut round_start, mut acted) = (0, false);
    // (attacker, victim) -> tick of the attacker's first hit this life.
    let mut first_hit: HashMap<(String, String), usize> = HashMap::new();
    // `re` carriers by client num, from their `re_pickup` to their capture,
    // death or the round's end, and the tick of the pickup: a death counts
    // `<team>:re_carrier_down` and a `re_down_<s>` bucket by seconds carried.
    // `re_died_near_goal` counts deaths within `NEAR_GOAL` of a goal,
    // `re_died_near_pickup` within it of where he took it.
    let mut carriers: HashMap<String, (usize, [f32; 3], String)> = HashMap::new();
    let mut ctf = (o.gametype == "ctf").then(|| CtfCarries::new(format!("{map} seed {seed}")));
    // `rounds.over` between a round's `W;` and the restart: a pickup then,
    // after the round, counts as `re_late_pickup` and starts no carry.
    let mut rounds = Rounds::default();
    // Each bot's last 12 s: where it stood and whether it held still on
    // purpose there.
    let mut hist: HashMap<usize, VecDeque<([f32; 3], bool)>> = HashMap::new();
    // `STALLS=1`: the same window's path ends, unstick ticks and states,
    // and each of its ticks' playing bodies.
    let mut plans: HashMap<usize, VecDeque<PlanTick>> = HashMap::new();
    let mut bodies: VecDeque<Vec<(usize, [f32; 3], i32)>> = VecDeque::new();
    // The gates' window: the ticks out of a fight alone.
    let mut gate: HashMap<usize, VecDeque<[f32; 3]>> = HashMap::new();
    let mut trail: HashMap<usize, VecDeque<[f32; 3]>> = HashMap::new();
    let mut on_post: HashMap<usize, String> = HashMap::new();
    // `STALLS=1`: where each stalled window begins, to stderr.
    let stall_log = crate::knob("STALLS").as_deref() == Ok("1");
    let mut stalled_now: HashSet<usize> = HashSet::new();
    let mut bots: HashMap<usize, Life> = HashMap::new();
    // Each bot's last position on the ground or a ladder: where a fall began.
    let mut grounded: HashMap<usize, [f32; 3]> = HashMap::new();
    // Hulls by entity number: those driven at the last tick, and those whose
    // contact clock has already counted this spell.
    let mut driven: HashSet<u32> = HashSet::new();
    let mut clocked: HashSet<u32> = HashSet::new();
    let mut react = React::default();
    let mut stats = TickStats::from_env();
    // `SPIKE_MS=<ms>` and `RESTART=<n>`, as CoD2's.
    let spike_ms: Option<f32> = crate::knob("SPIKE_MS").ok().and_then(|v| v.parse().ok());
    if spike_ms.is_some() {
        vcod_server::tick_profile::enable();
    }
    let restart: usize = crate::knob("RESTART")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    for tick in 0..o.ticks {
        now += Duration::from_millis(TICK_MS);
        if restart > 0 && tick > 0 && tick % restart == 0 {
            sv.core.console.push_back("map_restart".into());
        }
        // A default arm never calls its hook, so an all-on run is the
        // stock game.
        for slot in sv.bot_slots() {
            let team = arm_side(&slot.to_string(), team_name(&mut sv, slot, m.dm), m.dm);
            let [
                cover,
                retreat,
                team_play,
                aware,
                footwork,
                wary,
                squad,
                aim,
                tactics,
                converge,
                lanes,
                far,
                cues,
                travel,
                carry,
                escort,
                route,
                hold,
                sprint,
                watch,
                close,
                nearout,
                posts,
                duck,
                patrol,
                steps,
                eyes,
                follow,
                retake,
                plant,
                push,
                quiet,
                roam,
                domtake,
                bastake,
            ] = o.arms;
            if cover != Arm::All {
                sv.test_bot_cover(slot, cover.on(team, seed));
            }
            if retreat != Arm::All {
                sv.test_bot_retreat(slot, retreat.on(team, seed));
            }
            if team_play != Arm::All {
                sv.test_bot_team_play(slot, team_play.on(team, seed));
            }
            if aware != Arm::All {
                sv.test_bot_aware(slot, aware.on(team, seed));
            }
            if footwork != Arm::All {
                sv.test_bot_footwork(slot, footwork.on(team, seed));
            }
            if wary != Arm::All {
                sv.test_bot_wary(slot, wary.on(team, seed));
            }
            if squad != Arm::All {
                sv.test_bot_squad(slot, squad.on(team, seed));
            }
            if aim != Arm::All {
                sv.test_bot_human_aim(slot, aim.on(team, seed));
            }
            if tactics != Arm::All {
                sv.test_bot_tactics(slot, tactics.on(team, seed));
            }
            if converge != Arm::All {
                sv.test_bot_converge(slot, converge.on(team, seed));
            }
            if lanes != Arm::All {
                sv.test_bot_lanes(slot, lanes.on(team, seed));
            }
            if far != Arm::All {
                sv.test_bot_far(slot, far.on(team, seed));
            }
            if cues != Arm::All {
                sv.test_bot_cues(slot, cues.on(team, seed));
            }
            if travel != Arm::All {
                sv.test_bot_travel(slot, travel.on(team, seed));
            }
            if carry != Arm::All {
                sv.test_bot_ctf_carry(slot, carry.on(team, seed));
            }
            // The escort, route, hold and sprint rules are off by default: set, the
            // arm turns them on where it says.
            let given = |k: &str| crate::knob(k).is_ok();
            if given("ESCORT") {
                sv.test_bot_ctf_escort(slot, escort.on(team, seed));
            }
            if given("ROUTE") {
                sv.test_bot_ctf_route(slot, route.on(team, seed));
            }
            if given("HOLD") {
                sv.test_bot_ctf_hold(slot, hold.on(team, seed));
            }
            if given("SPRINT") {
                sv.test_bot_ctf_sprint(slot, sprint.on(team, seed));
            }
            // And 14.13's.
            if given("WATCH") {
                sv.test_bot_ctf_watch(slot, watch.on(team, seed));
            }
            if given("CLOSE") {
                sv.test_bot_ctf_close(slot, close.on(team, seed));
            }
            if given("NEAROUT") {
                sv.test_bot_ctf_near(slot, nearout.on(team, seed));
            }
            // Spotting by angle, size and motion, on unless set.
            if given("EYES") {
                sv.test_bot_eyes(slot, eyes.on(team, seed));
            }
            // Answering a player's "Follow me", on unless set.
            if given("FOLLOW") {
                sv.test_bot_follow(slot, follow.on(team, seed));
            }
            // Retaking a planted bomb, on unless set.
            if given("RETAKE") {
                sv.test_bot_retake(slot, retake.on(team, seed));
            }
            // Planter cover and post-plant guards, on unless set.
            if given("PLANT") {
                sv.test_bot_plant_watch(slot, plant.on(team, seed));
            }
            // The attackers' push, on unless set; its parts on under it
            // unless 0, set or not.
            let (entry, aim) = push_parts(|k| knob(k).ok());
            if given("PUSH") || (entry, aim) != (true, true) {
                sv.test_bot_push(slot, push.on(team, seed), entry, aim);
            }
            // The quiet last stretch to a site, on unless set.
            if given("QUIET") {
                sv.test_bot_quiet(slot, quiet.on(team, seed));
            }
            // The roam drawn by the board, on unless set to `none`.
            if given("ROAM") {
                sv.test_bot_roam(slot, roam.on(team, seed));
            }
            // The takers' deal in `dom`, on unless set to `none`.
            if given("DOMTAKE") {
                sv.test_bot_dom_take(slot, domtake.on(team, seed));
            }
            // The takers' deal in `bas`, on unless set to `none`.
            if given("BASTAKE") {
                sv.test_bot_bas_take(slot, bastake.on(team, seed));
            }
            // `EYES=`'s parts, each only where given.
            let parts = eyes_parts(|k| knob(k).ok());
            if parts != [None; 6] {
                sv.test_bot_eyes_parts(slot, parts);
            }
            // The cover deal, the near-miss reaction, patrol and hearing
            // steps: on unless set.
            if posts != Arm::All {
                sv.test_bot_posts(slot, posts.on(team, seed));
            }
            if duck != Arm::All {
                sv.test_bot_duck(slot, duck.on(team, seed));
            }
            if patrol != Arm::All {
                sv.test_bot_patrol(slot, patrol.on(team, seed));
            }
            if steps != Arm::All {
                sv.test_bot_steps(slot, steps.on(team, seed));
            }
        }
        if let Some(ob) = observer.as_mut() {
            ob.deliver(&mut sv, now);
        }
        for ob in &mut crowd {
            ob.deliver(&mut sv, now);
        }
        let sched = spike_ms.and_then(|_| vcod_server::tick_profile::sched());
        let t0 = Instant::now();
        sv.tick(now);
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        let phases = vcod_server::tick_profile::take();
        if let Some(st) = stats.as_mut() {
            st.add(tick, ms, &phases);
        }
        if spike_ms.is_some_and(|s| ms > s) {
            eprintln!(
                "spike {} {} seed {seed} tick {tick} {ms:.1} ms ({}): {}",
                map,
                o.gametype,
                vcod_server::tick_profile::split(sched, ms),
                vcod_server::tick_profile::format(&phases, 1.0)
            );
        }
        m.ticks = tick + 1;
        // A clock counts once a spell, when it reaches the riders' exit with
        // a driver in the seat now or a tick ago: the exit may have emptied
        // the seat this tick.
        let contacts = sv.test_vehicle_contacts();
        for c in &contacts {
            let num = c.spot.num;
            if c.contact_ms < vcod_server::bots::LEAVE_CONTACT_MS {
                clocked.remove(&num);
            } else if (c.driven || driven.contains(&num)) && clocked.insert(num) {
                m.clocks.push((c.spot.tank, c.spot.origin));
            }
        }
        driven = contacts
            .iter()
            .filter(|c| c.driven)
            .map(|c| c.spot.num)
            .collect();
        m.shells.watch(&mut sv);
        m.rockets.watch(&mut sv, o.gametype == "bas");
        if let Some(d) = m.digest.as_mut() {
            d.cod1(&sv, tick);
        }
        if let (Some(ob), Some(d)) = (observer.as_mut(), m.net.as_mut()) {
            let sent = sv.take_outgoing();
            d.datagrams(&sent, tick);
            dump_datagrams(&mut dump, &sent, tick);
            ob.receive(&sent, now);
            for ob in &mut crowd {
                ob.receive(&sent, now);
            }
        } else if !crowd.is_empty() {
            let sent = sv.take_outgoing();
            for ob in &mut crowd {
                ob.receive(&sent, now);
            }
        }
        if sv.server_id() != level {
            // A restart (sd's rounds) keeps the log; every body respawns.
            let draw = rounds.new_id(level.into(), sv.server_id().into()) && restart == 0;
            if draw {
                *m.wins.entry("draw".into()).or_default() += 1;
                m.win_ticks.push(tick);
                (round_start, acted) = (tick, false);
            }
            if let Some(sd) = m.sd.as_mut() {
                sd.restart(draw, |t| o.arm(t, seed));
            }
            if let Some(r) = m.respawn.as_mut() {
                r.restart();
            }
            level = sv.server_id();
            if o.verbose {
                m.log.push(format!("t{tick} server id {level}"));
            }
            first_hit.clear();
            carriers.clear();
        }
        seen = seen.min(sv.script_log().len());
        let skill: HashMap<String, String> = sv
            .bot_slots()
            .into_iter()
            .map(|s| (s.to_string(), skill_of(&sv, s)))
            .collect();
        let lines: Vec<String> = sv.script_log().get(seen..).unwrap_or_default().to_vec();
        seen += lines.len();
        react.watch(&mut sv, m.dm, tick, |num, team, f| {
            let t = tally(&mut m, o, num, team, &skill);
            f(t.0);
            f(t.1);
            f(t.2);
        });
        for l in &lines {
            let f: Vec<&str> = l.trim_end().split(';').collect();
            if o.verbose && (f[0] == "A" || f[0] == "W") {
                m.log.push(format!("t{tick} {}", l.trim_end()));
            }
            match f[0] {
                // victim num, team, name, attacker num, team, name, weapon,
                // damage, means of death, hit location; UO adds a guid
                // before each num.
                "D" if f.len() >= 11 => {
                    let g = usize::from(f.len() >= 13);
                    let (vnum, anum, ateam) = (f[1 + g], f[4 + 2 * g], f[5 + 2 * g]);
                    if anum == "-1" {
                        continue;
                    }
                    let att = tally(&mut m, o, anum, ateam, &skill);
                    let dmg: u64 = f[8 + 2 * g].parse().unwrap_or(0);
                    if anum != vnum {
                        let hit = u64::from(bullet(f[9 + 2 * g]));
                        att.0.damage += dmg;
                        att.1.damage += dmg;
                        att.2.damage += dmg;
                        att.0.aim.hits += hit;
                        att.1.aim.hits += hit;
                        att.2.aim.hits += hit;
                        if let Some(ms) = sight_to_hit(&mut bots, anum, vnum, hit) {
                            att.0.aim.first_hit_ms.push(ms);
                            att.1.aim.first_hit_ms.push(ms);
                            att.2.aim.first_hit_ms.push(ms);
                        }
                        first_hit
                            .entry((anum.to_string(), vnum.to_string()))
                            .or_insert(tick);
                        if f[9 + 2 * g] == "MOD_GRENADE_SPLASH" {
                            att.0.kit.grenade_hits += 1;
                            att.1.kit.grenade_hits += 1;
                            att.2.kit.grenade_hits += 1;
                        }
                        let vteam = f[2 + g];
                        if m.dm || ateam.is_empty() || ateam != vteam {
                            react.hit(vnum, anum, tick, |t| {
                                let v = tally(&mut m, o, vnum, vteam, &skill);
                                v.0.hits_taken += t;
                                v.1.hits_taken += t;
                                v.2.hits_taken += t;
                            });
                        }
                    }
                }
                "K" if f.len() >= 11 => {
                    let g = usize::from(f.len() >= 13);
                    let (vnum, vteam) = (f[1 + g], f[2 + g]);
                    let (anum, ateam) = (f[4 + 2 * g], f[5 + 2 * g]);
                    // Stock UO `bas.gsc` logs an enemy kill with the killer's
                    // number in the victim's place, the victim's team and
                    // name kept.
                    let named = (vnum == anum && vteam != ateam)
                        .then(|| bot_named(&sv, f[3 + g]))
                        .flatten();
                    let vnum = named.as_deref().unwrap_or(vnum);
                    if let Some(c) = ctf.as_mut() {
                        c.killed(vnum, anum);
                    }
                    if let (Some(sd), Ok(v)) = (m.sd.as_mut(), vnum.parse()) {
                        sd.died(v);
                    }
                    if o.verbose {
                        m.log.push(format!("t{tick} kill {}", f[1..].join(";")));
                    }
                    if let Some((t, took, _)) = carriers.remove(vnum) {
                        let s = (tick - t) as u64 * TICK_MS / 1000;
                        let at = vnum
                            .parse()
                            .ok()
                            .and_then(|n| sv.bot_body(n))
                            .map(|b| b.origin);
                        let near = |p: [f32; 3]| {
                            at.is_some_and(|a| glam::Vec3::from(a).distance(p.into()) < NEAR_GOAL)
                        };
                        let place = if sv.re_goals().into_iter().any(near) {
                            Some("goal")
                        } else if near(took) {
                            Some("pickup")
                        } else {
                            None
                        };
                        if let Some(place) = place {
                            *m.actions
                                .entry(format!("{vteam}:re_died_near_{place}"))
                                .or_default() += 1;
                        }
                        let bucket = match s {
                            0..5 => "0-5s",
                            5..15 => "5-15s",
                            15..30 => "15-30s",
                            _ => "30s+",
                        };
                        *m.actions
                            .entry(format!("{vteam}:re_carrier_down"))
                            .or_default() += 1;
                        *m.actions
                            .entry(format!("{vteam}:re_down_{bucket}"))
                            .or_default() += 1;
                    }
                    if let Some(r) = m.respawn.as_mut() {
                        r.died(vteam);
                    }
                    let v = tally(&mut m, o, vnum, vteam, &skill);
                    v.0.deaths += 1;
                    v.1.deaths += 1;
                    v.2.deaths += 1;
                    // The lethal hit logs `K` alone: a one-hit kill takes 0.
                    let ttk = first_hit
                        .remove(&(anum.to_string(), vnum.to_string()))
                        .map_or(0, |t| (tick - t) as u64 * TICK_MS);
                    let dmg: u64 = f[8 + 2 * g].parse().unwrap_or(0);
                    first_hit.retain(|(_, victim), _| victim != vnum);
                    if anum == vnum || anum == "-1" {
                        m.rockets.died(f[7 + 2 * g]);
                        if f[9 + 2 * g] == "MOD_FALLING" {
                            let slot = vnum.parse::<usize>().ok();
                            let start = slot.and_then(|n| grounded.get(&n).copied());
                            let died = slot.and_then(|n| sv.bot_body(n)).map(|b| b.origin);
                            m.falls.died(start, died);
                        }
                        let v = tally(&mut m, o, vnum, vteam, &skill);
                        v.0.suicides += 1;
                        v.1.suicides += 1;
                        v.2.suicides += 1;
                        if f[9 + 2 * g] == "MOD_FALLING" {
                            v.0.falls += 1;
                            v.1.falls += 1;
                            v.2.falls += 1;
                        }
                        if anum == vnum && f[9 + 2 * g] == "MOD_GRENADE_SPLASH" {
                            v.0.kit.own_frags += 1;
                            v.1.kit.own_frags += 1;
                            v.2.kit.own_frags += 1;
                        }
                        continue;
                    }
                    let a = tally(&mut m, o, anum, ateam, &skill);
                    let hit = u64::from(bullet(f[9 + 2 * g]));
                    a.0.aim.hits += hit;
                    a.1.aim.hits += hit;
                    a.2.aim.hits += hit;
                    if let Some(ms) = sight_to_hit(&mut bots, anum, vnum, hit) {
                        a.0.aim.first_hit_ms.push(ms);
                        a.1.aim.first_hit_ms.push(ms);
                        a.2.aim.first_hit_ms.push(ms);
                    }
                    if !ateam.is_empty() && ateam == vteam && o.gametype != "dm" {
                        a.0.team_kills += 1;
                        a.1.team_kills += 1;
                        a.2.team_kills += 1;
                        if f[9 + 2 * g] == "MOD_GRENADE_SPLASH" {
                            a.0.kit.team_frags += 1;
                            a.1.kit.team_frags += 1;
                            a.2.kit.team_frags += 1;
                        }
                    } else {
                        m.shells.killed(f[7 + 2 * g], f[9 + 2 * g]);
                        let blind = react.killed(vnum, anum);
                        if let Some(blind) = blind {
                            let v = tally(&mut m, o, vnum, vteam, &skill);
                            for t in [v.0, v.1, v.2] {
                                t.killed += 1;
                                t.blindsided += u32::from(blind);
                            }
                        }
                        let a = tally(&mut m, o, anum, ateam, &skill);
                        a.0.kills += 1;
                        a.1.kills += 1;
                        a.2.kills += 1;
                        a.0.damage += dmg;
                        a.1.damage += dmg;
                        a.2.damage += dmg;
                        a.0.ttk_ms.push(ttk);
                        a.1.ttk_ms.push(ttk);
                        a.2.ttk_ms.push(ttk);
                        if f[9 + 2 * g] == "MOD_GRENADE_SPLASH" {
                            a.0.kit.grenade_hits += 1;
                            a.1.kit.grenade_hits += 1;
                            a.2.kit.grenade_hits += 1;
                            a.0.kit.grenade_kills += 1;
                            a.1.kit.grenade_kills += 1;
                            a.2.kit.grenade_kills += 1;
                        }
                    }
                }
                // [guid,] num, team, name, action
                "A" if f.len() >= 5 => {
                    let n = f.len();
                    if !std::mem::replace(&mut acted, true) {
                        m.to_objective.push(tick - round_start);
                    }
                    match f[n - 1] {
                        "re_pickup" if rounds.over => {
                            *m.actions
                                .entry(format!("{}:re_late_pickup", f[n - 3]))
                                .or_default() += 1;
                        }
                        "re_pickup" => {
                            let at = f[n - 4]
                                .parse()
                                .ok()
                                .and_then(|n| sv.bot_body(n))
                                .map_or([0.0; 3], |b| b.origin);
                            carriers.insert(f[n - 4].to_string(), (tick, at, f[n - 3].to_string()));
                        }
                        "re_capture" => {
                            carriers.remove(f[n - 4]);
                        }
                        "bomb_defuse" => {
                            if let Some(sd) = m.sd.as_mut() {
                                sd.defused();
                            }
                        }
                        _ => {}
                    }
                    *m.actions
                        .entry(format!("{}:{}", f[n - 3], f[n - 1]))
                        .or_default() += 1;
                    let arm = o.arm(f[n - 3], seed);
                    *m.arm_actions
                        .entry(format!("{arm}:{}", f[n - 1]))
                        .or_default() += 1;
                }
                "W" => {
                    rounds.over = true;
                    // Carries the round ended: `re_carry_at_end`, and
                    // `re_end_near_goal` those within `NEAR_GOAL` of one.
                    let goals = if carriers.is_empty() {
                        Vec::new()
                    } else {
                        sv.re_goals()
                    };
                    for (num, (_, _, team)) in carriers.drain() {
                        let at = num.parse().ok().and_then(|n| sv.bot_body(n));
                        *m.actions
                            .entry(format!("{team}:re_carry_at_end"))
                            .or_default() += 1;
                        if at.is_some_and(|b| {
                            goals.iter().any(|g| {
                                glam::Vec3::from(b.origin).distance((*g).into()) < NEAR_GOAL
                            })
                        }) {
                            *m.actions
                                .entry(format!("{team}:re_end_near_goal"))
                                .or_default() += 1;
                        }
                    }
                    let who = match f.get(1) {
                        Some(t) if !t.is_empty() => t.to_string(),
                        _ => f.last().unwrap_or(&"").to_string(),
                    };
                    if let Some(sd) = m.sd.as_mut() {
                        sd.won(&who);
                    }
                    *m.arm_wins.entry(o.arm(&who, seed)).or_default() += 1;
                    *m.wins.entry(who).or_default() += 1;
                    m.win_ticks.push(tick);
                    (round_start, acted) = (tick, false);
                }
                // `exitLevel`'s own line; it has zeroed the team scores.
                // Under `LEVELS` the script's `map_rotate` loads the next
                // level (the same map with no `sv_mapRotation`).
                "ExitLevel: executed" => {
                    m.levels += 1;
                    if m.levels >= o.levels {
                        m.ended = true;
                    } else {
                        for (b, s) in m.banked.iter_mut().zip(m.scores) {
                            *b += s;
                        }
                        m.scores = [0; 2];
                    }
                }
                _ => {}
            }
        }
        if m.ended {
            break;
        }
        m.scores = sv.team_scores();
        if let Some(c) = ctf.as_mut()
            && let Some(vcod_server::game::script::UoObjectives::Ctf(flags)) = sv.bot_uo()
        {
            let bodies: Vec<(usize, i32, [f32; 3])> = sv
                .bot_slots()
                .into_iter()
                .filter_map(|n| {
                    let b = sv.bot_body(n).filter(|b| b.playing && !b.dead)?;
                    Some((n, sv.bot_team(n), b.origin))
                })
                .collect();
            c.step(
                tick,
                &flags,
                |n| sv.bot_body(n).map(|b| b.origin),
                &bodies,
                m.scores,
                &mut m.actions,
            );
        }
        if m.respawn.is_some() {
            let probe = sv.test_obj_state();
            let bots: Vec<RespawnBot> = (sv.bot_slots().into_iter())
                .filter_map(|s| {
                    let b = sv.bot_body(s)?;
                    Some(RespawnBot {
                        slot: s,
                        team: team_index(team_name(&mut sv, s, m.dm))?,
                        playing: b.playing && !b.dead,
                        why: sv.bot_still_why(s),
                        at: b.origin,
                    })
                })
                .collect();
            let scores = m.scores;
            if let Some(r) = m.respawn.as_mut() {
                r.step(tick, &bots, probe.as_ref(), None, scores);
            }
        }
        // Bots dead or off the field this tick: a fight on one ends with
        // its target down.
        let down: HashSet<usize> = sv
            .bot_slots()
            .into_iter()
            .filter(|&s| sv.bot_body(s).is_none_or(|b| !b.playing || b.dead))
            .collect();
        let mut sight: Vec<SightBot> = Vec::new();
        for slot in sv.bot_slots() {
            let team = team_name(&mut sv, slot, m.dm);
            // Still picking a team.
            if team == "none" && !m.dm {
                continue;
            }
            let num = slot.to_string();
            let body = sv.bot_body(slot);
            if let Some(b) = body.as_ref().filter(|b| b.playing && !b.dead) {
                m.sprint.add(b.sprint_run);
            }
            match body.as_ref() {
                Some(b) if b.playing && !b.dead && (b.on_ground || b.on_ladder) => {
                    grounded.insert(slot, b.origin);
                }
                Some(b) if b.dead => {
                    grounded.remove(&slot);
                }
                _ => {}
            }
            let cover = sv.bot_cover_state(slot);
            let tactics = sv.bot_tactics(slot);
            let life = bots.entry(slot).or_default();
            let t = tally(&mut m, o, &num, team, &skill);
            life.step(body.as_ref(), cover, tactics, tick, &down, t);
            let live = body.as_ref().filter(|b| b.playing);
            let view = live.and_then(|b| {
                Some(ViewTick {
                    angles: sv.test_bot_view(slot)?,
                    at: b.origin,
                    engaged: b.engaged,
                    ladder: b.on_ladder,
                    path: b.path_view,
                })
            });
            m.view.step(slot, view);
            if sights()
                && let Some(b) = live.filter(|b| !b.dead)
                && let Some(view) = sv.test_bot_view(slot)
                && let Some([eye, chest]) = sv.test_sight_pose(slot)
            {
                sight.push(SightBot {
                    slot,
                    team: team.to_string(),
                    key: o.arm(arm_side(&num, team, m.dm), m.seed),
                    origin: b.origin,
                    eye,
                    chest,
                    view,
                    near_obj: near_objective(b.origin, b.objective),
                    reach: step_reach(sv.test_bot_hearing(slot).unwrap_or(1.0)),
                    target: b.target,
                    recall: sv.test_bot_recall(slot),
                    aimed: sv.test_bot_aimed(slot),
                    why: sv.bot_still_why(slot),
                    cues: sight_split().then(|| SightCues {
                        target: b.target.and_then(|t| Some(sv.test_sight_pose(t)?[1])),
                        board: (sv.test_board_read(slot).into_iter())
                            .map(|(at, _, age)| (at, age))
                            .collect(),
                        enemy_from: sv.test_enemy_from(slot),
                        watched: sv.test_post_watched(slot),
                    }),
                });
            }
        }
        if sights() {
            m.onsets.step(tick, &sight, |a, b| sv.test_sight_line(a, b));
        }
        if m.sd.is_some() {
            let probe = sv.test_sd_state();
            let bodies: Vec<SdBody> = (sv.bot_slots().into_iter())
                .filter_map(|s| {
                    let b = sv.bot_body(s)?;
                    Some(SdBody {
                        slot: s,
                        team: sd_side(team_name(&mut sv, s, m.dm))?,
                        alive: b.playing && !b.dead,
                        at: b.origin,
                        why: sv.bot_still_why(s),
                        step: sv.test_step_look(s),
                        went: sv.test_retake_went(s),
                    })
                })
                .collect();
            if let Some(sd) = m.sd.as_mut() {
                sd.step(tick, probe.as_ref(), &bodies, |s, p| sv.test_line_to(s, p));
                sd.heard(&sv.test_heard_steps());
            }
        }
        // Each playing bot's distance to its nearest playing teammate, and
        // how many stand inside PACK_RANGE.
        let playing: Vec<(usize, [f32; 3])> = sv
            .bot_slots()
            .into_iter()
            .filter_map(|s| Some((s, sv.bot_body(s).filter(|b| b.playing && !b.dead)?.origin)))
            .collect();
        let playing: Vec<(usize, &'static str, [f32; 3])> = playing
            .into_iter()
            .map(|(s, p)| (s, team_name(&mut sv, s, m.dm), p))
            .filter(|(_, t, _)| *t != "none")
            .collect();
        for &(slot, team, at) in &playing {
            let d: Vec<f32> = playing
                .iter()
                .filter(|(s, t, _)| *s != slot && *t == team)
                .map(|(_, _, p)| (0..3).map(|i| (p[i] - at[i]).powi(2)).sum::<f32>().sqrt())
                .collect();
            let Some(near) = d.iter().copied().reduce(f32::min) else {
                continue;
            };
            let close = d.iter().filter(|&&x| x < PACK_RANGE).count();
            let t = tally(&mut m, o, &slot.to_string(), team, &skill);
            for t in [t.0, t.1, t.2] {
                t.mate_ticks += 1;
                t.mate_dist += f64::from(near);
                t.packed += u64::from(close >= PACK);
            }
        }
        let samples: Vec<ObjSample> = sv
            .bot_slots()
            .into_iter()
            .filter_map(|s| {
                let b = sv.bot_body(s).filter(|b| b.playing && !b.dead)?;
                let team = team_name(&mut sv, s, m.dm);
                (team != "none").then(|| ObjSample {
                    slot: s,
                    team: team.to_string(),
                    at: b.origin,
                    point: b.objective,
                    exposure: b.exposure,
                    cover: b.holds_cover,
                    guard: b.guard,
                    ways: sv.bot_objective_ways(s),
                    why: sv.bot_still_why(s),
                })
            })
            .collect();
        ObjSpread::feed(&mut m.obj, &samples, &mut trail);
        if lockstep() {
            let escorts = sv.bot_ctf_escorts();
            let locks: Vec<LockBot> = (samples.iter())
                .map(|x| LockBot {
                    slot: x.slot,
                    team: x.team.clone(),
                    key: o.arm(arm_side(&x.slot.to_string(), &x.team, m.dm), m.seed),
                    why: x.why,
                    escort: escorts.contains(&x.slot),
                })
                .collect();
            m.lockstep.step(tick, &locks);
        }
        if still_by() {
            let posts: Vec<(usize, String, Option<[f32; 3]>)> = (samples.iter())
                .map(|x| (x.slot, x.team.clone(), sv.bot_held_post(x.slot)))
                .collect();
            let dead: Vec<usize> = (sv.bot_slots().into_iter())
                .filter(|&s| sv.bot_body(s).is_some_and(|b| b.dead))
                .collect();
            ObjSpread::feed_guards(&mut m.obj, &posts, &dead, &mut on_post);
        }
        if stall_log {
            let all = sv
                .bot_slots()
                .into_iter()
                .filter_map(|s| {
                    let at = sv.bot_body(s).filter(|b| b.playing && !b.dead)?.origin;
                    Some((s, at, sv.bot_team(s)))
                })
                .collect();
            bodies.push_back(all);
            if bodies.len() > WINDOW {
                bodies.pop_front();
            }
        }
        for slot in sv.bot_slots() {
            m.blocked_down += u32::from(
                sv.bot_body(slot)
                    .is_some_and(|b| b.playing && b.deployed && b.line_blocked),
            );
            let Some(b) = sv.bot_body(slot).filter(|b| b.playing && !b.deployed) else {
                hist.remove(&slot);
                plans.remove(&slot);
                gate.remove(&slot);
                continue;
            };
            m.blocked += u32::from(b.line_blocked);
            if stall_log {
                let p = plans.entry(slot).or_default();
                p.push_back((sv.bot_path_end(slot), b.unsticking, sv.test_bot_state(slot)));
                if p.len() > WINDOW {
                    p.pop_front();
                }
            }
            if !(b.engaged || b.crew_wait) {
                let g = gate.entry(slot).or_default();
                g.push_back(b.origin);
                if g.len() > WINDOW {
                    g.pop_front();
                }
                let first = g[0];
                if g.len() == WINDOW
                    && g.iter().all(|p| {
                        (0..3).map(|i| (p[i] - first[i]).powi(2)).sum::<f32>() < RADIUS * RADIUS
                    })
                {
                    m.gated += 1;
                    if stall_log && m.gated % 20 == 1 {
                        eprintln!(
                            "{map} seed {seed} t{tick} bot {slot} gated at {:?} (12 s at {:?})",
                            b.origin.map(|x| x.round()),
                            first.map(|x| x.round()),
                        );
                    }
                }
            }
            let h = hist.entry(slot).or_default();
            h.push_back((b.origin, b.holds()));
            if h.len() > WINDOW {
                h.pop_front();
            }
            let first = h[0].0;
            if h.len() == WINDOW
                && h.iter().all(|(p, _)| {
                    (0..3).map(|i| (p[i] - first[i]).powi(2)).sum::<f32>() < RADIUS * RADIUS
                })
            {
                // A window a hold left behind is the hold's: a fight's
                // spot is still within 150 units for up to 12 s after it.
                if h.iter().any(|(_, held)| *held) {
                    m.held += 1;
                    stalled_now.remove(&slot);
                } else {
                    m.stalled += 1;
                    if stall_log && stalled_now.insert(slot) {
                        let (wp, next) = sv.bot_waypoints(slot);
                        let end = sv.bot_path_end(slot);
                        let near = nearest_bot(&mut sv, slot, b.origin);
                        let p = &plans[&slot];
                        // Each path end the window went to, from its tick in the window.
                        let mut goals: Vec<(usize, [f32; 3])> = Vec::new();
                        for (i, e) in p.iter().enumerate() {
                            if let Some(e) = e.0.map(|e| e.map(|x| x.round()))
                                && goals.last().is_none_or(|g| g.1 != e)
                            {
                                goals.push((i, e));
                            }
                        }
                        let unstuck = p.iter().filter(|e| e.1).count();
                        // The window's start: its state and the bodies near.
                        let state = p[0].2.as_ref().map_or("-".into(), |s| s.to_string());
                        let near_start =
                            bodies_near(&bodies[bodies.len() - WINDOW], slot, first, m.dm);
                        eprintln!(
                            "{map} seed {seed} t{tick} bot {slot} stalled at {:?} (12 s at {:?}) lad {} wp {:?} next {:?} end {:?} near {:?} unstuck {unstuck} goals {goals:?} state {state} bodies {near_start}",
                            b.origin.map(|x| x.round()),
                            first.map(|x| x.round()),
                            b.on_ladder as u8,
                            wp.map(|p| p.map(|x| x.round())),
                            next.map(|p| p.map(|x| x.round())),
                            end.map(|p| p.map(|x| x.round())),
                            near,
                        );
                    }
                }
            } else {
                stalled_now.remove(&slot);
            }
        }
    }
    if let Some(c) = &ctf {
        c.end(&mut m.actions);
    }
    if let Some(sd) = m.sd.as_mut() {
        sd.restart(false, |t| o.arm(t, seed));
    }
    m.edges = sv.bot_edge_stalls();
    m.edge_flips = (sv.bot_slots().into_iter())
        .filter_map(|s| sv.bot_body(s))
        .map(|b| b.edge_flips)
        .sum();
    m.rockets.fired = (sv.bot_slots().into_iter())
        .filter_map(|s| sv.bot_body(s))
        .map(|b| b.rockets_at_armor)
        .sum();
    ObjSpread::add_cues(&mut m.obj, sv.bot_cue_tally());
    if let Some(st) = &stats {
        st.print(map, &o.gametype, seed, sv.test_route_plans());
    }
    if !crowd.is_empty() {
        // `pm_type` 0: a body in the world, as its own last snapshot holds it.
        let playing = crowd
            .iter()
            .filter(|ob| {
                ob.cl
                    .snapshots()
                    .newest()
                    .is_some_and(|s| s.ps.field_i32(sv.protocol(), "pm_type") == 0)
            })
            .count();
        eprintln!(
            "{map} seed {seed}: observers {} playing {playing}",
            crowd.len()
        );
    }
    Some(m)
}

/// The tallies a client's line lands in: its team's, its skill's and its
/// arm's.
fn tally<'a>(
    m: &'a mut Match,
    o: &Opts,
    num: &str,
    team: &str,
    skill: &HashMap<String, String>,
) -> (&'a mut Tally, &'a mut Tally, &'a mut Tally) {
    // `dm`'s `D;` lines carry the menu's team, its `K;` lines none.
    let team = if team.is_empty() || m.dm {
        "none"
    } else {
        team
    };
    let skill = skill.get(num).cloned().unwrap_or_else(|| "-".into());
    let arm = o.arm(arm_side(num, team, m.dm), m.seed);
    (
        m.by_team.entry(team.to_string()).or_default(),
        m.by_skill.entry(skill).or_default(),
        m.by_arm.entry(arm).or_default(),
    )
}

/// A bot's team as the log names it ("none" in `dm` or off a team).
fn team_name(sv: &mut vcod_server::Server, slot: usize, dm: bool) -> &'static str {
    match sv.bot_team(slot) {
        _ if dm => "none",
        1 => "axis",
        2 => "allies",
        _ => "none",
    }
}

/// The client number of the bot that joined as `name`.
fn bot_named(sv: &vcod_server::Server, name: &str) -> Option<String> {
    sv.bot_slots()
        .into_iter()
        .find(|&s| sv.bot_name(s) == Some(name))
        .map(|s| s.to_string())
}

/// How a retreat ends, as [`Life::step`] counts it: by
/// `BotBody::retreat_end`'s code (1 to 6), cut off with the bot alive
/// (0), or with the bot dead before or after it reached the cover.
const RETREAT_ENDS: [&str; 9] = [
    "cut",
    "held",
    "loaded",
    "empty",
    "nocover",
    "duty",
    "timeout",
    "died-on-way",
    "died-at-cover",
];

/// One bot's running life, wound and retreat state between ticks.
#[derive(Default)]
struct Life {
    alive: u64,
    /// Ticks since this life's wound, if any.
    wound: Option<u64>,
    retreating: u8,
    /// The retreat under way reached its cover.
    reached: bool,
    /// The held bullet gun and its clip last tick.
    gun: Option<(u8, i16)>,
    /// The target acquired with none tracked, and the ticks since, until
    /// its first round.
    acquired: Option<(usize, Option<u64>)>,
    /// The same, until its first bullet hit lands (read off the log).
    hit_wait: Option<(usize, u64)>,
    /// [`Kit::step`]'s last throw counts and tracking.
    throws: u32,
    room_throws: u32,
    engaged: bool,
    peeks: PeekLife,
    /// The view's yaw last tick when the bot walked then.
    walk_yaw: Option<f32>,
    fight: FightLife,
}

impl Life {
    /// Adds one tick of `body` (and its cover hold and lean) to `t`.
    fn step(
        &mut self,
        body: Option<&vcod_server::bots::BotBody>,
        cover: Option<(bool, f32)>,
        tactics: Option<[u32; 3]>,
        tick: usize,
        down: &HashSet<usize>,
        t: (&mut Tally, &mut Tally, &mut Tally),
    ) {
        let (mut d, playing, dead) = (
            Tally::default(),
            body.is_some_and(|b| b.playing),
            body.is_some_and(|b| b.dead),
        );
        let r = body.map_or(0, |b| b.retreating);
        match (self.retreating, r) {
            (0, 1) => d.hurt += 1,
            (0, 2) => d.dry += 1,
            (1.., 0) => {
                let end = match body.map_or(0, |b| b.retreat_end) {
                    _ if dead && self.reached => 8,
                    _ if dead => 7,
                    e => e.min(6) as usize,
                };
                d.retreat_ends[end] += 1;
                d.retreat_reached += u32::from(self.reached);
                self.reached = false;
            }
            _ => {}
        }
        self.reached |= r == 3;
        self.retreating = r;
        let fired = match (body.filter(|b| b.playing && b.gun), self.gun) {
            (Some(b), Some((w, clip))) if b.weapon == w && b.clip < clip => (clip - b.clip) as u64,
            _ => 0,
        };
        d.aim.shots += fired;
        self.gun = body
            .filter(|b| b.playing && b.gun)
            .map(|b| (b.weapon, b.clip));
        let target = body.filter(|b| b.playing).and_then(|b| b.target);
        let fresh = target.filter(|_| self.acquired.is_none());
        // Ticks since the fresh target came, `None` once it was fired on.
        self.acquired = match (target, self.acquired) {
            (Some(t), Some((a, pending))) if t == a => Some((
                a,
                pending.and_then(|n| {
                    if fired > 0 {
                        d.aim.first_shot_ms.push(n * TICK_MS);
                        None
                    } else {
                        Some(n + 1)
                    }
                }),
            )),
            // A switch from one target to another is not a fresh sight.
            (Some(t), Some(_)) => Some((t, None)),
            (Some(t), None) => {
                d.aim.acquired += 1;
                if fired > 0 {
                    d.aim.first_shot_ms.push(0);
                    Some((t, None))
                } else {
                    Some((t, Some(1)))
                }
            }
            (None, _) => None,
        };
        self.hit_wait = match (fresh, target, self.hit_wait) {
            (Some(t), _, _) => Some((t, 1)),
            (None, Some(t), Some((a, n))) if t == a => Some((a, n + 1)),
            _ => None,
        };
        d.kit = Kit::step(self, body);
        d.peeks = Peeks::step(&mut self.peeks, tactics, dead);
        d.fights = Fights::step(&mut self.fight, body, tick, down);
        let walking = body.filter(|b| b.playing && b.walking);
        if let (Some(b), Some(y)) = (walking, self.walk_yaw) {
            let turn = (b.yaw - y + 180.0).rem_euclid(360.0) - 180.0;
            d.walk_ticks += 1;
            d.walk_turn += f64::from(turn.abs());
            d.snaps += u64::from(turn.abs() > SNAP_DEG);
        }
        self.walk_yaw = walking.map(|b| b.yaw);
        if let Some(b) = body.filter(|b| b.playing) {
            if self.wound.is_none() && b.engaged && b.health < 50 {
                self.wound = Some(0);
                d.wounds += 1;
            } else if let Some(w) = self.wound.as_mut() {
                *w += 1;
            }
        } else if dead {
            if self.wound.is_some_and(|w| w < 5000 / TICK_MS) {
                d.wound_deaths += 1;
            }
            self.wound = None;
        }
        if playing {
            self.alive += 1;
            if let Some((hold, lean)) = cover {
                d.hold += u64::from(hold);
                d.lean += u64::from(lean != 0.0);
            }
        } else if self.alive > 0 {
            d.life_ticks += self.alive;
            d.lives += 1;
            self.alive = 0;
        }
        t.0.add(&d);
        t.1.add(&d);
        t.2.add(&d);
    }
}

/// A bullet hit (`hit` 1) by bot `anum` on `vnum`: the ms since it
/// acquired `vnum`, if this is the first since.
fn sight_to_hit(bots: &mut HashMap<usize, Life>, anum: &str, vnum: &str, hit: u64) -> Option<u64> {
    let (a, v) = (anum.parse::<usize>().ok()?, vnum.parse::<usize>().ok()?);
    let life = bots.get_mut(&a).filter(|_| hit > 0)?;
    let (_, n) = life.hit_wait.filter(|w| w.0 == v)?;
    life.hit_wait = None;
    Some(n * TICK_MS)
}

/// The per-bot `vc_bot_skill` levels the `SKILLS=` / `AXIS_SKILL=` /
/// `ALLIES_SKILL=` knobs ask for on CoD2 and CoD4, for `n` bots in join
/// order: `SKILLS` cycles; else by team (`add_bots` alternates allies and
/// axis; `dm` has none); `None` leaves `vc_bot_skill`'s.
fn skill_plan(n: usize, gametype: &str) -> Vec<Option<f32>> {
    let level = |k: &str| {
        crate::knob(k)
            .ok()
            .and_then(|v| vcod_server::bots::parse_level(&v))
    };
    let list: Vec<f32> = crate::knob("SKILLS")
        .map(|l| {
            l.split(',')
                .filter_map(vcod_server::bots::parse_level)
                .collect()
        })
        .unwrap_or_default();
    let (axis, allies) = (level("AXIS_SKILL"), level("ALLIES_SKILL"));
    (0..n)
        .map(|i| {
            if !list.is_empty() {
                Some(list[i % list.len()])
            } else if gametype == "dm" {
                None
            } else if i % 2 == 0 {
                allies
            } else {
                axis
            }
        })
        .collect()
}

/// The `vc_bot_skill` level a bot plays at, as text.
fn skill_of(sv: &vcod_server::Server, slot: usize) -> String {
    sv.bot_skill(slot).map_or("-".into(), |l| l.to_string())
}

/// Ticks a hit's answer is waited for: 1 s.
const ANSWER_TICKS: usize = (1000 / TICK_MS) as usize;

/// How bots answer hits and whom they had in their sights when killed
/// (`turned`, `answered`, `blindsided`).
#[derive(Default)]
struct React {
    /// (victim, attacker) -> tick of the hit still waiting on an answer,
    /// and whether the victim has targeted the attacker since.
    pending: HashMap<(usize, usize), (usize, bool)>,
    /// Per bot: the slots it targeted this life, and whether it played
    /// last tick.
    targeted: HashMap<usize, (std::collections::HashSet<usize>, bool)>,
}

impl React {
    /// One tick's bodies, read before its log lines: on a tick after the
    /// hit's, the attacker as target turns, the trigger down besides
    /// answers. `add` credits a slot's tallies.
    fn watch(
        &mut self,
        sv: &mut vcod_server::Server,
        dm: bool,
        tick: usize,
        mut add: impl FnMut(&str, &str, &mut dyn FnMut(&mut Tally)),
    ) {
        for slot in sv.bot_slots() {
            let Some(b) = sv.bot_body(slot) else {
                continue;
            };
            let (seen, was) = self.targeted.entry(slot).or_default();
            if b.playing && !*was {
                seen.clear();
            }
            *was = b.playing;
            if !b.playing {
                continue;
            }
            seen.extend(b.target);
            let team = team_name(sv, slot, dm);
            let num = slot.to_string();
            self.pending.retain(|(v, a), (t, turned)| {
                if *v != slot || *t >= tick || b.target != Some(*a) {
                    return true;
                }
                if !*turned {
                    *turned = true;
                    add(&num, team, &mut |t| t.turned += 1);
                }
                if b.firing {
                    add(&num, team, &mut |t| t.answered += 1);
                }
                !b.firing
            });
        }
        self.pending.retain(|_, (t, _)| tick - *t < ANSWER_TICKS);
    }

    /// A hit on `victim` by `attacker` at `tick`; `count(1)` when it opens
    /// a window (the victim is a bot with none open on that attacker).
    fn hit(&mut self, victim: &str, attacker: &str, tick: usize, count: impl FnOnce(u32)) {
        let (Ok(v), Ok(a)) = (victim.parse(), attacker.parse()) else {
            return;
        };
        if !self.targeted.contains_key(&v) || self.pending.contains_key(&(v, a)) {
            return;
        }
        self.pending.insert((v, a), (tick, false));
        count(1);
    }

    /// A bot `victim` killed by enemy `killer`: whether it never targeted
    /// him this life; `None` when the victim is no bot.
    fn killed(&mut self, victim: &str, killer: &str) -> Option<bool> {
        let (Ok(v), Ok(k)) = (victim.parse::<usize>(), killer.parse::<usize>()) else {
            return None;
        };
        self.pending.retain(|(pv, _), _| *pv != v);
        let (seen, _) = self.targeted.get(&v)?;
        Some(!seen.contains(&k))
    }
}

/// Ticks a death counts against the peek or hunt arrival before it: 2 s.
const EXPOSED_TICKS: u64 = 2000 / TICK_MS;

/// Peeks from cover and hunt arrivals (`Bot::tactics`) and the deaths
/// within [`EXPOSED_TICKS`] of each: of any peek, of a re-peek (the spot
/// and pose of the peek before), of a hunt reaching the lost enemy's spot
/// or its vantage.
#[derive(Default, Clone)]
struct Peeks {
    peeks: u32,
    peek_deaths: u32,
    repeeks: u32,
    repeek_deaths: u32,
    hunts: u32,
    hunt_deaths: u32,
}

/// One bot's last counts and the ticks since its last peek, re-peek and
/// hunt arrival this life.
#[derive(Default)]
struct PeekLife {
    last: [u32; 3],
    since: [Option<u64>; 3],
    dead: bool,
}

impl Peeks {
    fn add(&mut self, o: &Peeks) {
        self.peeks += o.peeks;
        self.peek_deaths += o.peek_deaths;
        self.repeeks += o.repeeks;
        self.repeek_deaths += o.repeek_deaths;
        self.hunts += o.hunts;
        self.hunt_deaths += o.hunt_deaths;
    }

    fn line(&self) -> String {
        let pct = |d: u32, n: u32| 100.0 * d as f32 / n.max(1) as f32;
        format!(
            "peeks {:6} dead in 2 s {:4.1}% re-peeks {:6} dead in 2 s {:4.1}% hunts {:5} dead in 2 s {:4.1}%",
            self.peeks,
            pct(self.peek_deaths, self.peeks),
            self.repeeks,
            pct(self.repeek_deaths, self.repeeks),
            self.hunts,
            pct(self.hunt_deaths, self.hunts),
        )
    }

    /// One bot-tick: the counts' rise since the last, and on the tick the
    /// body dies, a death against each still inside its window.
    fn step(life: &mut PeekLife, tactics: Option<[u32; 3]>, dead: bool) -> Peeks {
        let mut p = Peeks::default();
        let now = tactics.unwrap_or(life.last);
        let rose: [u32; 3] = std::array::from_fn(|i| now[i].saturating_sub(life.last[i]));
        [p.peeks, p.repeeks, p.hunts] = rose;
        for (since, rose) in life.since.iter_mut().zip(rose) {
            *since = if rose > 0 {
                Some(0)
            } else {
                since.map(|t| t + 1)
            };
        }
        life.last = now;
        if dead && !life.dead {
            let inside = |s: Option<u64>| u32::from(s.is_some_and(|t| t < EXPOSED_TICKS));
            p.peek_deaths = inside(life.since[0]);
            p.repeek_deaths = inside(life.since[1]);
            p.hunt_deaths = inside(life.since[2]);
            life.since = [None; 3];
        }
        life.dead = dead;
        p
    }
}

/// Gap in a fight's tracking that ends it: 1 s.
const FIGHT_GAP: usize = (1000 / TICK_MS) as usize;
/// A fight on the same target this soon after one broken off is a
/// re-engagement: 10 s.
const REENGAGE_TICKS: usize = (10_000 / TICK_MS) as usize;
/// A fight this long or longer is long: 10 s.
const LONG_FIGHT: usize = (10_000 / TICK_MS) as usize;

/// Fights: a bot's ticks with `BotBody::target`
/// on one slot, gaps under [`FIGHT_GAP`] (another target in between
/// included). Each ends with the target down (dead or off the field), the
/// bot down, or broken off (the gap) with both alive. A re-engagement is a
/// fight on the target of one broken off within [`REENGAGE_TICKS`].
#[derive(Default, Clone)]
struct Fights {
    fights: u32,
    downed: u32,
    died: u32,
    broken: u32,
    long: u32,
    reengaged: u32,
}

/// One bot's fights under way by target (first and last tracked tick),
/// and its fights broken off by target (last tracked tick).
#[derive(Default)]
struct FightLife {
    on: HashMap<usize, (usize, usize)>,
    broke: HashMap<usize, usize>,
}

impl Fights {
    fn add(&mut self, o: &Fights) {
        self.fights += o.fights;
        self.downed += o.downed;
        self.died += o.died;
        self.broken += o.broken;
        self.long += o.long;
        self.reengaged += o.reengaged;
    }

    fn line(&self) -> String {
        let pct = |d: u32| 100.0 * d as f32 / self.fights.max(1) as f32;
        format!(
            "fights {:6} target down {:4.1}% bot down {:4.1}% broken {:4.1}% over 10 s {:4} re-engaged in 10 s {:5} ({:4.1}% of broken)",
            self.fights,
            pct(self.downed),
            pct(self.died),
            pct(self.broken),
            self.long,
            self.reengaged,
            100.0 * self.reengaged as f32 / self.broken.max(1) as f32,
        )
    }

    /// One bot-tick: the fights that ended or started on it.
    fn step(
        life: &mut FightLife,
        body: Option<&vcod_server::bots::BotBody>,
        tick: usize,
        down: &HashSet<usize>,
    ) -> Fights {
        let mut f = Fights::default();
        let alive = body.is_some_and(|b| b.playing && !b.dead);
        let target = body.filter(|_| alive).and_then(|b| b.target);
        life.broke
            .retain(|t, end| !down.contains(t) && tick - *end <= REENGAGE_TICKS);
        let ended = |f: &mut Fights, (start, last): (usize, usize)| {
            f.fights += 1;
            f.long += u32::from(last - start >= LONG_FIGHT);
        };
        for (t, (start, last)) in std::mem::take(&mut life.on) {
            if !alive {
                f.died += 1;
            } else if down.contains(&t) {
                f.downed += 1;
            } else if target != Some(t) && tick - last >= FIGHT_GAP {
                f.broken += 1;
                life.broke.insert(t, last);
            } else {
                let last = if target == Some(t) { tick } else { last };
                life.on.insert(t, (start, last));
                continue;
            }
            ended(&mut f, (start, last));
        }
        if !alive {
            life.broke.clear();
        }
        if let Some(t) = target.filter(|t| !down.contains(t))
            && !life.on.contains_key(&t)
        {
            f.reengaged += u32::from(life.broke.remove(&t).is_some());
            life.on.insert(t, (tick, tick));
        }
        f
    }
}

/// `GAME=cod2`: CoD2 matches through `vcod_server::cod2::Cod2Server`.
mod cod2 {
    use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use vcod_server::cod2::{Cod2Config, Cod2Server};

    use super::{Digest, RADIUS, TICK_MS, WINDOW, install_trace};

    /// `NETDIGEST`'s CoD2 observer ([`super::Observer`]): challenge,
    /// connect, then a packet a tick, its `cp` once the gamestate is in.
    #[derive(Default)]
    enum Observer2 {
        #[default]
        Start,
        Challenging,
        Connecting(i32),
        Joined {
            cl: Box<vcod_cod2::net::Client>,
            out: Vec<Vec<u8>>,
        },
    }

    /// An [`Observer2`] at the `i`th observer's address
    /// ([`super::observer_addr`]).
    struct Spectator2 {
        state: Observer2,
        addr: std::net::SocketAddr,
        qport: u16,
    }

    impl Spectator2 {
        fn new(i: usize) -> Self {
            let (addr, qport) = super::observer_addr(i);
            Spectator2 {
                state: Observer2::Start,
                addr,
                qport,
            }
        }

        fn deliver(&mut self, sv: &mut Cod2Server, now: Instant) {
            for p in self.state.packets(self.qport) {
                sv.handle_packet(self.addr, &p, now);
            }
        }

        fn receive(
            &mut self,
            sent: &[(std::net::SocketAddr, Vec<u8>)],
            map: &str,
            fs: &vcod_common::pk3::Pk3Fs,
        ) {
            self.state.receive(sent, self.addr, self.qport, map, fs);
        }
    }

    impl Observer2 {
        /// The packets due to the server.
        fn packets(&mut self, qport: u16) -> Vec<Vec<u8>> {
            use vcod_cod2::net::oob;
            match self {
                Observer2::Start => {
                    *self = Observer2::Challenging;
                    vec![oob::getchallenge(None)]
                }
                Observer2::Challenging => Vec::new(),
                Observer2::Connecting(c) => {
                    let ui = "\\name\\observer\\rate\\25000\\snaps\\20\\cl_punkbuster\\0";
                    vec![oob::connect(ui, *c, qport)]
                }
                Observer2::Joined { out, .. } => std::mem::take(out),
            }
        }

        fn receive(
            &mut self,
            sent: &[(std::net::SocketAddr, Vec<u8>)],
            addr: std::net::SocketAddr,
            qport: u16,
            map: &str,
            fs: &vcod_common::pk3::Pk3Fs,
        ) {
            use vcod_cod2::net::oob::{self, Reply};
            for (to, p) in sent {
                if *to != addr {
                    continue;
                }
                if let Some(payload) = oob::payload(p) {
                    match (oob::parse_reply(payload), &*self) {
                        (Reply::Challenge(c), Observer2::Challenging) => {
                            *self = Observer2::Connecting(c);
                        }
                        (Reply::Connect, Observer2::Connecting(c)) => {
                            let cl = vcod_cod2::net::Client::new(qport, *c);
                            *self = Observer2::Joined {
                                cl: Box::new(cl),
                                out: Vec::new(),
                            };
                        }
                        _ => {}
                    }
                    continue;
                }
                let Observer2::Joined { cl, .. } = self else {
                    continue;
                };
                if let Ok(Some(parsed)) = cl.receive(p)
                    && parsed.gamestate
                {
                    let gs = cl.parser.gamestate.as_ref().unwrap();
                    let si = gs.configstring(1).to_string();
                    let feed = gs.checksum_feed;
                    fs.clear_references();
                    fs.touch(&format!("maps/mp/{map}.d3dbsp"));
                    let cp = vcod_cod2::net::pure::pure_command(fs, feed, &si);
                    cl.add_reliable(&cp);
                }
            }
            if let Observer2::Joined { cl, out } = self {
                let pkt = if cl.parser.gamestate.is_some() {
                    let base = cl.parser.snapshot().map_or(0, |s| s.server_time.raw());
                    let cmd = cl.idle_cmd(base + super::TICK_MS as i32);
                    cl.build_packet(&[cmd])
                } else {
                    cl.build_packet(&[])
                };
                out.extend(pkt.ok());
            }
        }
    }

    #[derive(Default)]
    struct Cod2Match {
        net: Option<Digest>,
        map: String,
        seed: u64,
        ticks: usize,
        /// By the killer's team (`dm`: "none"), kills of another player.
        kills: BTreeMap<String, u32>,
        deaths: u32,
        /// Deaths with no other player the killer: suicides and falls.
        suicides: u32,
        falls: super::Falls,
        hits: u32,
        rounds: u32,
        playing: u64,
        stalled: u64,
        held: u64,
        ladder: u64,
        /// Units walked by every bot, over every tick it played.
        travelled: f64,
        /// The script's `A;` actions (`bomb_plant`, `bomb_defuse`).
        actions: BTreeMap<String, u32>,
        /// `W;` lines by winning team (`dm`: the player's name), and `draw`
        /// for each `sd` round a restart ended with none ([`super::Rounds`]).
        wins: BTreeMap<String, u32>,
        /// The team scores at the end, [axis, allies].
        scores: [i32; 2],
        /// Offhand grenades the bots threw.
        throws: u32,
        /// Mantles the bots started.
        mantles: u32,
        /// Mounts of a gun, the ticks spent on one, and kills off one.
        mounts: u32,
        gun_ticks: u64,
        gun_kills: u32,
        /// Bot-ticks playing on a held cover spot, and with `leanf` off 0.
        cover: u64,
        lean: u64,
        /// Retreats started (`Bot::retreating` from 0 to 1 or 2).
        retreats: u32,
        /// Smoke grenades the bots threw.
        smokes: u32,
        /// Hits on a bot by an enemy (one per attacker until answered or
        /// 1 s passes), and those the bot fired back at him within 1 s.
        hurt: u32,
        answered: u32,
        /// By weapon class ([`class_of`]) and by skill level.
        classes: BTreeMap<&'static str, Arms>,
        skills: BTreeMap<String, Arms>,
        /// By weapon name.
        weapons: BTreeMap<String, Arms>,
        /// Each bot's spawn kit chosen, by primary name.
        picks: BTreeMap<String, u32>,
        /// Weapons a living bot came to hold that it did not spawn with.
        pickups: u32,
        /// Near the objective, by team ([`super::ObjSpread`]).
        obj: BTreeMap<String, super::ObjSpread>,
        view: super::View,
        onsets: super::Onsets,
        lockstep: super::Lockstep,
        /// `sd`'s round measures by role.
        sd: Option<super::SdRoles>,
        /// The respawn modes' lines.
        respawn: Option<super::Respawn>,
        log: Vec<String>,
        digest: Option<Digest>,
    }

    /// One row of the weapon class or skill split: kills, deaths, hits,
    /// rounds fired and those fired with the sight fully up, and each
    /// kill's time from the killer's first hit on the victim, ms.
    #[derive(Default, Clone)]
    struct Arms {
        kills: u32,
        deaths: u32,
        hits: u32,
        rounds: u32,
        sighted: u32,
        ttk_ms: Vec<u64>,
    }

    impl Arms {
        fn add(&mut self, o: &Arms) {
            self.kills += o.kills;
            self.deaths += o.deaths;
            self.hits += o.hits;
            self.rounds += o.rounds;
            self.sighted += o.sighted;
            self.ttk_ms.extend(&o.ttk_ms);
        }

        fn line(&self) -> String {
            let mut t = self.ttk_ms.clone();
            t.sort_unstable();
            let mean = t.iter().sum::<u64>() / (t.len().max(1) as u64);
            let median = t.get(t.len() / 2).copied().unwrap_or(0);
            format!(
                "kills {:4} deaths {:4} hits {:5} rounds {:6} acc {:.3} sighted {:3.0}% ttk mean {:5} median {:5} ms",
                self.kills,
                self.deaths,
                self.hits,
                self.rounds,
                f64::from(self.hits) / f64::from(self.rounds.max(1)),
                100.0 * f64::from(self.sighted) / f64::from(self.rounds.max(1)),
                mean,
                median
            )
        }
    }

    /// The class a weapon's kills and rounds count under: CoD2's
    /// `weaponClass`, its rifles split into bolt, semi-automatic and scoped.
    fn class_of(d: Option<&vcod_cod2::pmove::weapon::WeaponParams>) -> &'static str {
        let Some(d) = d else {
            return "other";
        };
        match d.weap_class {
            0 if d.name.contains("sniper") || d.name.contains("scope") => "sniper",
            0 if d.bolt_action => "bolt",
            0 if d.semi_auto => "semi",
            0 => "auto rifle",
            1 => "mg",
            2 => "smg",
            3 => "shotgun",
            4 => "pistol",
            5 => "grenade",
            _ => "other",
        }
    }

    pub(super) fn main() {
        let env = |k: &str, d: &str| crate::knob(k).unwrap_or_else(|_| d.into());
        let maps: Vec<String> = env("MAPS", &env("MAP", "mp_toujane"))
            .split(',')
            .map(str::to_string)
            .collect();
        let gametype = env("GAMETYPE", "dm");
        let bots: usize = env("BOTS", "6").parse().expect("BOTS");
        let ticks: usize = env("TICKS", "6000").parse().expect("TICKS");
        let jobs: usize = env("JOBS", "4").parse().expect("JOBS");
        let verbose = env("VERBOSE", "0") == "1";
        let sets: Vec<(String, String)> = env("SET", "")
            .split(',')
            .filter_map(|p| p.split_once('='))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let mut seeds: Vec<u64> = crate::seeds();
        if seeds.is_empty() {
            seeds = (1..=4).collect();
        }
        println!(
            "cod2 maps {} gametype {gametype} bots {bots} ticks {ticks}",
            maps.join(",")
        );
        let started = Instant::now();
        let queue = std::sync::Mutex::new(
            maps.iter()
                .rev()
                .flat_map(|m| seeds.iter().rev().map(move |s| (m.clone(), *s)))
                .collect::<Vec<_>>(),
        );
        let results = std::sync::Mutex::new(Vec::new());
        let side_by_side = jobs.min(maps.len() * seeds.len()) > 1;
        std::thread::scope(|s| {
            for _ in 0..jobs.max(1) {
                s.spawn(|| {
                    // Not `while let`: its guard would live through the body,
                    // and the matches would run one at a time.
                    loop {
                        let Some((map, seed)) = queue.lock().unwrap().pop() else {
                            break;
                        };
                        let m = crate::bot_threads(side_by_side, || {
                            run(&map, &gametype, bots, ticks, seed, verbose, &sets)
                        });
                        vcod_server::tick_trace::finish().expect("VCOD_TICK_TRACE");
                        let Some(m) = m else {
                            return;
                        };
                        eprintln!(
                            "{map} seed {seed} done ({:.0} s)",
                            started.elapsed().as_secs_f32()
                        );
                        results.lock().unwrap().push(m);
                    }
                });
            }
        });
        let mut results = results.into_inner().unwrap();
        if results.is_empty() {
            eprintln!("no CoD2 fs (set COD2_DIR)");
            return;
        }
        results.sort_by(|a, b| (&a.map, a.seed).cmp(&(&b.map, b.seed)));
        let arms = crate::MatchArms::read(|k| crate::knob(k).ok());
        let line = |m: &Cod2Match| {
            let kills: u32 = m.kills.values().sum();
            format!(
                "kills {kills} {:?} deaths {} suicides {} falls {} hits {} rounds {} acc {:.2} stalled {} held {} of {} ({:.1}%) ladder {} walked {:.0} u/bot-s actions {:?} score axis {} allies {} throws {} mantles {} cover {} lean {} retreats {} smokes {} answered {} of {} ({:.0}%) mounts {} gun-s {:.0} gun kills {} wins {:?}",
                m.kills,
                m.deaths,
                m.suicides,
                m.falls.deaths,
                m.hits,
                m.rounds,
                f64::from(m.hits) / f64::from(m.rounds.max(1)),
                m.stalled,
                m.held,
                m.playing,
                100.0 * m.stalled as f64 / m.playing.max(1) as f64,
                m.ladder,
                m.travelled / (m.playing.max(1) as f64 * TICK_MS as f64 / 1000.0),
                m.actions,
                m.scores[0],
                m.scores[1],
                m.throws,
                m.mantles,
                m.cover,
                m.lean,
                m.retreats,
                m.smokes,
                m.answered,
                m.hurt,
                100.0 * f64::from(m.answered) / f64::from(m.hurt.max(1)),
                m.mounts,
                m.gun_ticks as f64 * TICK_MS as f64 / 1000.0,
                m.gun_kills,
                m.wins,
            )
        };
        for m in &results {
            for l in &m.log {
                println!("  {} seed {} {l}", m.map, m.seed);
            }
            println!("{} seed {}: ticks {} {}", m.map, m.seed, m.ticks, line(m));
            m.falls.print(&m.map, m.seed);
            for (k, t) in &m.obj {
                println!("{} seed {}: obj {k} {}", m.map, m.seed, t.line());
                if super::still_by() {
                    println!("{} seed {}: obj {k} {}", m.map, m.seed, t.still_by_line());
                }
            }
            println!("{} seed {}: {}", m.map, m.seed, m.view.line());
            m.onsets.print(&m.map, m.seed);
            m.lockstep.print(&m.map, m.seed);
            for l in m.sd.iter().flat_map(|sd| sd.lines(&m.map, m.seed)) {
                println!("{l}");
            }
            if let Some(r) = &m.respawn {
                for l in r.lines(&m.map, m.seed, |t| arms.key(0, t, false, m.seed)) {
                    println!("{l}");
                }
            }
            if let Some(d) = &m.digest {
                d.print(&m.map, &gametype, m.seed, m.ticks);
            }
            if let Some(d) = &m.net {
                d.print(&m.map, &gametype, m.seed, m.ticks);
            }
        }
        let mut classes: BTreeMap<&str, Arms> = BTreeMap::new();
        let mut skills: BTreeMap<String, Arms> = BTreeMap::new();
        let mut pickups = 0;
        let mut weapons: BTreeMap<&str, Arms> = BTreeMap::new();
        let mut picks: BTreeMap<&str, u32> = BTreeMap::new();
        for m in &results {
            for (k, a) in &m.weapons {
                weapons.entry(k).or_default().add(a);
            }
            for (k, n) in &m.picks {
                *picks.entry(k).or_default() += n;
            }
            for (k, a) in &m.classes {
                classes.entry(k).or_default().add(a);
            }
            for (k, a) in &m.skills {
                skills.entry(k.clone()).or_default().add(a);
            }
            pickups += m.pickups;
        }
        for (k, a) in &classes {
            println!("class {k:8} {}", a.line());
        }
        for (k, a) in &weapons {
            println!("weapon {k:22} {}", a.line());
        }
        for (k, a) in &skills {
            println!("skill {k}        {}", a.line());
        }
        println!("spawn picks {picks:?}");
        println!("pickups {pickups}");
        let mut all_obj: BTreeMap<String, super::ObjSpread> = BTreeMap::new();
        for map in &maps {
            let mut t = Cod2Match {
                map: map.clone(),
                ..Default::default()
            };
            for m in results.iter().filter(|m| &m.map == map) {
                for (k, v) in &m.kills {
                    *t.kills.entry(k.clone()).or_default() += v;
                }
                t.deaths += m.deaths;
                t.suicides += m.suicides;
                t.falls.deaths += m.falls.deaths;
                t.hits += m.hits;
                t.rounds += m.rounds;
                t.playing += m.playing;
                t.stalled += m.stalled;
                t.held += m.held;
                t.ladder += m.ladder;
                t.travelled += m.travelled;
                for (k, v) in &m.actions {
                    *t.actions.entry(k.clone()).or_default() += v;
                }
                for (k, v) in &m.wins {
                    *t.wins.entry(k.clone()).or_default() += v;
                }
                t.scores[0] += m.scores[0];
                t.scores[1] += m.scores[1];
                t.throws += m.throws;
                t.mantles += m.mantles;
                t.mounts += m.mounts;
                t.gun_ticks += m.gun_ticks;
                t.gun_kills += m.gun_kills;
                t.cover += m.cover;
                t.lean += m.lean;
                t.retreats += m.retreats;
                t.smokes += m.smokes;
                t.hurt += m.hurt;
                t.answered += m.answered;
                for (k, o) in &m.obj {
                    t.obj.entry(k.clone()).or_default().add(o);
                    all_obj.entry(k.clone()).or_default().add(o);
                }
            }
            println!("{map} total: {}", line(&t));
            for (k, o) in &t.obj {
                println!("{map} total: obj {k} {}", o.line());
            }
        }
        for (k, o) in &all_obj {
            println!("all maps: obj {k} {}", o.line());
        }
    }

    fn run(
        map: &str,
        gametype: &str,
        bots: usize,
        ticks: usize,
        seed: u64,
        verbose: bool,
        sets: &[(String, String)],
    ) -> Option<Cod2Match> {
        let fs = Rc::new(vcod_common::testing::cod2_fs()?);
        let mut now = Instant::now();
        let mut sv = Cod2Server::new(
            Cod2Config {
                map: map.to_string(),
                gametype: gametype.to_string(),
                hostname: "match".into(),
                max_clients: (bots + 2 + super::observers_from_env()).max(8),
                gametype_script: None,
            },
            seed * 2 + 1,
            now,
        );
        for (k, v) in sets {
            sv.set_cvar(k, v);
        }
        sv.load(Some(fs.clone())).expect("load the level");
        let slots = sv.add_bots(bots, true);
        // `SKILLS=a,b,...` one level a bot in join order, else
        // `AXIS_SKILL=` / `ALLIES_SKILL=` by team, else `vc_bot_skill`'s.
        let plan = super::skill_plan(slots.len(), gametype);
        let mut level_of: HashMap<usize, String> = HashMap::new();
        if let Some(b) = sv.bots_mut() {
            b.wait_for_graph();
            b.own.man_guns = crate::knob("GUNS").map_or(true, |v| v != "0");
            for (&slot, l) in slots.iter().zip(plan) {
                if let Some(l) = l {
                    b.admin.skills.insert(slot, l);
                    if let Some(bot) = b.bots_mut().get_mut(&slot) {
                        bot.skill = vcod_server::bots::Skill::at(
                            l,
                            vcod_server::bots::dither_seed(slot, &bot.name),
                        );
                    }
                }
                let l = b.bots().get(&slot).map_or(1.0, |bot| bot.skill.level);
                level_of.insert(slot, vcod_server::bots::format_level(l));
            }
        }
        let mut first_hit: HashMap<(usize, usize), usize> = HashMap::new();
        let mut kit: HashMap<usize, u64> = HashMap::new();
        let mut lives: HashMap<usize, u32> = HashMap::new();
        let mut m = Cod2Match {
            map: map.to_string(),
            seed,
            digest: Digest::from_env(),
            net: Digest::net_from_env(),
            sd: (gametype == "sd").then(|| super::SdRoles::new(super::sights())),
            respawn: super::Respawn::new(gametype),
            ..Default::default()
        };
        install_trace("cod2", map, gametype, seed);
        let arms = crate::MatchArms::read(|k| crate::knob(k).ok());
        let mut observer = m.net.is_some().then(|| Spectator2::new(0));
        let mut crowd: Vec<Spectator2> = (1..=super::observers_from_env())
            .map(Spectator2::new)
            .collect();
        let mut dump = super::net_dump("cod2", map, gametype, seed);
        if observer.is_some() {
            sv.test_frame_clock();
            sv.test_pin_challenges(seed);
        }
        // `STALLS=1`: every 20th tick of a stalled sample to stderr.
        let stall_log = crate::knob("STALLS").as_deref() == Ok("1");
        let mut seen = 0;
        let mut grounded: HashMap<usize, [f32; 3]> = HashMap::new();
        let mut hist: HashMap<usize, VecDeque<([f32; 3], bool)>> = HashMap::new();
        let mut trail: HashMap<usize, VecDeque<[f32; 3]>> = HashMap::new();
        let mut last: HashMap<usize, ([f32; 3], u8, i32)> = HashMap::new();
        let mut mantling: HashMap<usize, bool> = HashMap::new();
        let mut gunning: HashMap<usize, bool> = HashMap::new();
        let mut retreating: HashMap<usize, u8> = HashMap::new();
        // (victim, attacker) -> the tick of the hit still to answer.
        let mut pending: HashMap<(usize, usize), usize> = HashMap::new();
        let mut stats = super::TickStats::from_env();
        // `SPIKE_MS=<ms>`: each tick past it to stderr with its phases.
        let spike_ms: Option<f32> = crate::knob("SPIKE_MS").ok().and_then(|v| v.parse().ok());
        if spike_ms.is_some() {
            vcod_server::tick_profile::enable();
        }
        // `RESTART=<n>`: a console `map_restart` every `n` ticks, each a
        // spawn wave of every bot at once.
        let restart: usize = crate::knob("RESTART")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let mut ctf =
            (gametype == "ctf").then(|| super::CtfCarries::new(format!("{map} seed {seed}")));
        let mut level_id = sv.server_id();
        let mut rounds = super::Rounds::default();
        for tick in 0..ticks {
            now += Duration::from_millis(TICK_MS);
            // `TACTICS=0` (or `none`): every bot guards from the first spot in reach
            // (`Bot::tactics`); `CONVERGE=0`: no S&D defender leaves its
            // site for one under attack (`Bot::converge`); `LANES=0`: every
            // bot walks straight to its objective (`Bot::lanes`); `FAR=0`,
            // `CUES=0`, `TRAVEL=0` turn off the far, cues and travel rules,
            // `CARRY=0` the carry rule; `ESCORT=1`, `ROUTE=1`, `HOLD=1`,
            // `SPRINT=1` turn on the escort rules, `WATCH=1`, `CLOSE=1`,
            // `NEAROUT=1` the watch rules, off by default.
            if let Some(b) = sv.bots_mut() {
                let off = |k: &str| matches!(crate::knob(k).as_deref(), Ok("0" | "none"));
                let arms = [
                    !off("TACTICS"),
                    !off("CONVERGE"),
                    !off("LANES"),
                    !off("FAR"),
                    !off("CUES"),
                    !off("TRAVEL"),
                    !off("CARRY"),
                ];
                let on = |k: &str| matches!(crate::knob(k).as_deref(), Ok("1" | "all"));
                let tried = [
                    on("ESCORT"),
                    on("ROUTE"),
                    on("HOLD"),
                    on("WATCH"),
                    on("CLOSE"),
                    on("NEAROUT"),
                ];
                for bot in b.bots_mut().values_mut() {
                    bot.tactics &= arms[0];
                    bot.converge &= arms[1];
                    bot.lanes &= arms[2];
                    bot.far &= arms[3];
                    bot.cues &= arms[4];
                    bot.travel &= arms[5];
                    bot.ctf_carry &= arms[6];
                    bot.ctf_escort = tried[0];
                    bot.ctf_route = tried[1];
                    bot.ctf_hold = tried[2];
                    bot.ctf_watch = tried[3];
                    bot.ctf_close = tried[4];
                    bot.ctf_near = tried[5];
                }
            }
            // `POSTS=`: the cover deal, on unless set; an arm as on CoD1,
            // read per bot off its team (in `dm` its slot).
            if let (Ok(v), Some(b)) = (crate::knob("POSTS"), sv.bots_mut()) {
                let arm = match v.as_str() {
                    "1" => crate::Arm::All,
                    "0" => crate::Arm::None,
                    _ => crate::Arm::parse("POSTS"),
                };
                for (slot, bot) in b.bots_mut().iter_mut() {
                    let side = crate::arm_side(&slot.to_string(), bot.team(), gametype == "dm");
                    bot.posts = arm.on(side, seed);
                }
            }
            // `PATROL=`: patrol, on unless set; an arm as `POSTS=`.
            if let (Ok(v), Some(b)) = (crate::knob("PATROL"), sv.bots_mut()) {
                let arm = match v.as_str() {
                    "1" => crate::Arm::All,
                    "0" => crate::Arm::None,
                    _ => crate::Arm::parse("PATROL"),
                };
                for (slot, bot) in b.bots_mut().iter_mut() {
                    let side = crate::arm_side(&slot.to_string(), bot.team(), gametype == "dm");
                    bot.patrol = arm.on(side, seed);
                }
            }
            // `DUCK=`: the near-miss reaction, on unless set; an arm as `POSTS=`.
            if let (Ok(v), Some(b)) = (crate::knob("DUCK"), sv.bots_mut()) {
                let arm = match v.as_str() {
                    "1" => crate::Arm::All,
                    "0" => crate::Arm::None,
                    _ => crate::Arm::parse("DUCK"),
                };
                for (slot, bot) in b.bots_mut().iter_mut() {
                    let side = crate::arm_side(&slot.to_string(), bot.team(), gametype == "dm");
                    bot.duck = arm.on(side, seed);
                }
            }
            // `STEPS=`: the heard step's look, on unless set; an arm as
            // `POSTS=`.
            if let (Ok(v), Some(b)) = (crate::knob("STEPS"), sv.bots_mut()) {
                let arm = match v.as_str() {
                    "1" => crate::Arm::All,
                    "0" => crate::Arm::None,
                    _ => crate::Arm::parse("STEPS"),
                };
                for (slot, bot) in b.bots_mut().iter_mut() {
                    let side = crate::arm_side(&slot.to_string(), bot.team(), gametype == "dm");
                    bot.steps = arm.on(side, seed);
                }
            }
            // `EYES=`, `FOLLOW=`, `RETAKE=`, `PLANT=`, `PUSH=`, `QUIET=`,
            // `ROAM=`, `DOMTAKE=` and `BASTAKE=`, set only when given; arms
            // as `POSTS=`.
            if let Some(b) = sv.bots_mut() {
                arms.apply(b.bots_mut().iter_mut(), gametype == "dm", seed);
            }
            if crate::board_write() {
                sv.test_board_always(true);
            }
            if crate::sight_split() {
                sv.test_record_posts(true);
            }
            if restart > 0 && tick > 0 && tick % restart == 0 {
                sv.core.console.push_back("map_restart".into());
            }
            // The script's `map_restart` and `exitLevel` run off the
            // console, as `main.rs`'s loop drains it ahead of the frame.
            if let Some(ob) = observer.as_mut() {
                ob.deliver(&mut sv, now);
            }
            for ob in &mut crowd {
                ob.deliver(&mut sv, now);
            }
            let sched = spike_ms.and_then(|_| vcod_server::tick_profile::sched());
            let t0 = Instant::now();
            sv.drain_console(now);
            sv.tick_frames(now, 1);
            let tick_ms = t0.elapsed().as_secs_f32() * 1000.0;
            let phases = vcod_server::tick_profile::take();
            if let Some(st) = stats.as_mut() {
                st.add(tick, tick_ms, &phases);
            }
            if spike_ms.is_some_and(|s| tick_ms > s) {
                eprintln!(
                    "spike {map} {gametype} seed {seed} tick {tick} {tick_ms:.1} ms ({}): {}",
                    vcod_server::tick_profile::split(sched, tick_ms),
                    vcod_server::tick_profile::format(&phases, 1.0)
                );
            }
            m.ticks = tick + 1;
            if sv.server_id() != level_id {
                // A restart or a load starts a new level and its own log.
                let draw = rounds.new_id(level_id, sv.server_id()) && restart == 0;
                if draw {
                    *m.wins.entry("draw".into()).or_default() += 1;
                }
                if let Some(sd) = m.sd.as_mut() {
                    sd.restart(draw, |t| arms.key(0, t, false, seed));
                }
                if let Some(r) = m.respawn.as_mut() {
                    r.restart();
                }
                level_id = sv.server_id();
                seen = 0;
                if verbose {
                    m.log.push(format!("tick {tick} server id {level_id}"));
                }
            }
            if let Some(d) = m.digest.as_mut() {
                d.cod2(&sv, &slots, tick);
            }
            if let (Some(ob), Some(d)) = (observer.as_mut(), m.net.as_mut()) {
                let sent = sv.take_outgoing();
                d.datagrams(&sent, tick);
                super::dump_datagrams(&mut dump, &sent, tick);
                ob.receive(&sent, map, &fs);
                for ob in &mut crowd {
                    ob.receive(&sent, map, &fs);
                }
            } else if !crowd.is_empty() {
                let sent = sv.take_outgoing();
                for ob in &mut crowd {
                    ob.receive(&sent, map, &fs);
                }
            }
            if tick == 0
                && let Some(g) = sv.bots_mut().and_then(|b| b.graph())
            {
                eprintln!(
                    "{map} seed {seed}: graph {} nodes, {} edges, {} mantles",
                    g.len(),
                    g.edge_count(),
                    g.edges_where(|k| k.mantle).count()
                );
            }
            // Per bot: holding still on purpose (`BotBody::holds` less the
            // seats and bipods CoD2 has none of), on a cover spot, its
            // retreat, and the target it fired at this tick.
            let state: HashMap<usize, (bool, bool, u8, Option<usize>)> = sv
                .bots_mut()
                .map(|b| {
                    b.bots()
                        .iter()
                        .map(|(s, b)| {
                            let holds = b.engaged()
                                || b.holds_cover()
                                || b.retreating() != 0
                                || b.on_objective();
                            let fired = b.target_slot().filter(|_| b.fired());
                            (*s, (holds, b.holds_cover(), b.retreating(), fired))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let teams: HashMap<usize, String> = sv
                .bots_mut()
                .map(|b| {
                    b.bots()
                        .iter()
                        .map(|(s, b)| (*s, b.team().to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let engaged: HashSet<usize> = sv
                .bots_mut()
                .map(|b| {
                    b.bots()
                        .iter()
                        .filter(|(_, b)| b.engaged())
                        .map(|(s, _)| *s)
                        .collect()
                })
                .unwrap_or_default();
            // Each bot's target, seen recall and hearing.
            let focus: HashMap<usize, (Option<usize>, Option<usize>, f32)> = sv
                .bots_mut()
                .map(|g| {
                    g.bots()
                        .iter()
                        .map(|(s, b)| (*s, (b.target_slot(), b.recall_slot(), b.skill.hearing)))
                        .collect()
                })
                .unwrap_or_default();
            let path_view: HashSet<usize> = sv
                .bots_mut()
                .map(|b| {
                    b.bots()
                        .iter()
                        .filter(|(_, b)| b.path_view())
                        .map(|(s, _)| *s)
                        .collect()
                })
                .unwrap_or_default();
            pending.retain(|(victim, attacker), at| {
                if state.get(victim).and_then(|s| s.3) == Some(*attacker) {
                    m.answered += 1;
                    return false;
                }
                tick - *at < 20
            });
            // Per bot: its objective's point, the share of its ways in that see it, on
            // a cover spot (`ObjSpread`).
            let escorts = sv.bots_mut().map(|g| g.ctf_escorts()).unwrap_or_default();
            let objinfo: HashMap<usize, super::ObjInfo> = sv
                .bots_mut()
                .map(|g| {
                    g.bots()
                        .iter()
                        .map(|(s, b)| {
                            let info = (
                                b.objective_point(),
                                b.exposure(),
                                b.holds_cover(),
                                b.guard_point(),
                                g.still_why(*s),
                                g.objective_ways(*s),
                            );
                            (*s, info)
                        })
                        .collect()
                })
                .unwrap_or_default();
            let sd_probe = m.sd.as_ref().and_then(|_| sv.test_sd_state());
            // The respawn lines' objectives and team scores [axis, allies].
            let obj_probe = m.respawn.as_ref().and_then(|_| sv.test_obj_state());
            let obj_scores =
                (sv.level_mut()).map_or([0, 0], |l| l.rt.with_host(|h, _| h.team_scores));
            let level = sv.level()?;
            let samples: Vec<super::ObjSample> = slots
                .iter()
                .filter_map(|&s| {
                    let p = level.players.get(s)?.as_ref()?;
                    let (point, exposure, cover, guard, why, ways) = objinfo.get(&s)?.clone();
                    let team = teams.get(&s)?.clone();
                    (level.playing(s) && p.ps.pm_type == 0 && (team == "axis" || team == "allies"))
                        .then(|| super::ObjSample {
                            slot: s,
                            team,
                            at: p.ps.origin.into(),
                            point,
                            exposure,
                            cover,
                            guard,
                            ways,
                            why,
                        })
                })
                .collect();
            super::ObjSpread::feed(&mut m.obj, &samples, &mut trail);
            if super::lockstep() {
                let locks: Vec<super::LockBot> = (samples.iter())
                    .map(|x| super::LockBot {
                        slot: x.slot,
                        team: x.team.clone(),
                        key: arms.key(x.slot, &x.team, gametype == "dm", seed),
                        why: x.why,
                        escort: escorts.contains(&x.slot),
                    })
                    .collect();
                m.lockstep.step(tick, &locks);
            }
            if super::sights() {
                let sight: Vec<super::SightBot> = slots
                    .iter()
                    .filter_map(|&s| {
                        let p = level.players.get(s)?.as_ref()?;
                        if !level.playing(s) || p.ps.pm_type != 0 {
                            return None;
                        }
                        let [eye, chest] = sv.test_sight_pose(s)?;
                        let (target, recall, hearing) = *focus.get(&s)?;
                        Some(super::SightBot {
                            slot: s,
                            team: super::sight_team(teams.get(&s)?).into(),
                            key: arms.key(s, teams.get(&s)?, gametype == "dm", seed),
                            origin: p.ps.origin.into(),
                            eye,
                            chest,
                            view: sv.test_bot_view(s)?,
                            near_obj: super::near_objective(p.ps.origin.into(), objinfo.get(&s)?.0),
                            reach: super::step_reach(hearing),
                            target,
                            recall,
                            aimed: sv.test_bot_aimed(s),
                            why: objinfo.get(&s)?.4,
                            cues: super::sight_split().then(|| super::SightCues {
                                target: target.and_then(|t| Some(sv.test_sight_pose(t)?[1])),
                                board: (sv.test_board_read(s).into_iter())
                                    .map(|(at, _, age)| (at, age))
                                    .collect(),
                                enemy_from: sv.test_enemy_from(s),
                                watched: sv.test_post_watched(s),
                            }),
                        })
                    })
                    .collect();
                m.onsets.step(tick, &sight, |a, b| sv.test_sight_line(a, b));
            }
            for &slot in &slots {
                let Some(p) = level.players.get(slot).and_then(Option::as_ref) else {
                    continue;
                };
                let playing = level.playing(slot) && p.ps.pm_type == 0;
                let at: [f32; 3] = p.ps.origin.into();
                let held_w = level
                    .combat
                    .weapons
                    .get(usize::from(p.ws.weapon))
                    .and_then(Option::as_ref);
                let clip = held_w.map_or(0, |d| p.ws.clip[d.clip_index]);
                if let Some((was, w, c)) = last.get(&slot)
                    && playing
                {
                    if *w == p.ws.weapon && clip < *c && held_w.is_some_and(|d| d.weap_type == 0) {
                        let n = (c - clip) as u32;
                        m.rounds += n;
                        let sighted = if p.ws.pos_frac >= 1.0 { n } else { 0 };
                        let name = held_w.map_or("?", |d| d.name.as_str()).to_string();
                        for a in [
                            m.classes.entry(class_of(held_w)).or_default(),
                            m.skills.entry(level_of[&slot].clone()).or_default(),
                            m.weapons.entry(name).or_default(),
                        ] {
                            a.rounds += n;
                            a.sighted += sighted;
                        }
                    }
                    let d = (glam::Vec3::from(at) - glam::Vec3::from(*was))
                        .truncate()
                        .length();
                    if d < 200.0 {
                        m.travelled += f64::from(d);
                    }
                }
                last.insert(slot, (at, p.ws.weapon, clip));
                let ladder = p.ps.pm_flags & vcod_cod2::pmove::pmf::LADDER != 0;
                if playing && (ladder || p.ps.on_ground()) {
                    grounded.insert(slot, at);
                }
                let view = sv.test_bot_view(slot).filter(|_| playing);
                m.view.step(
                    slot,
                    view.map(|angles| super::ViewTick {
                        angles,
                        at,
                        engaged: engaged.contains(&slot),
                        ladder,
                        path: path_view.contains(&slot),
                    }),
                );
                let h = hist.entry(slot).or_default();
                if !playing {
                    h.clear();
                    kit.remove(&slot);
                    lives.remove(&slot);
                    continue;
                }
                let life = lives.entry(slot).or_default();
                *life += 1;
                // A gun come to hand past the spawn's kit.
                let guns = (1..64u32)
                    .filter(|&w| p.ws.held >> w & 1 == 1)
                    .filter(|&w| {
                        level
                            .combat
                            .weapons
                            .get(w as usize)
                            .and_then(Option::as_ref)
                            .is_some_and(|d| d.offhand_class == 0 && d.weap_type == 0)
                    })
                    .fold(0u64, |m, w| m | 1 << w);
                // The spawn's kit is what it holds over its first second;
                // a gun past that was picked up.
                let had = kit.get(&slot).copied().unwrap_or(0);
                if *life > 20 {
                    m.pickups += (guns & !had).count_ones();
                } else if *life == 20 {
                    let first = (1..64u32).find(|&w| {
                        guns >> w & 1 == 1
                            && level
                                .combat
                                .weapons
                                .get(w as usize)
                                .and_then(Option::as_ref)
                                .is_some_and(|d| d.weap_class != 4)
                    });
                    if let Some(d) = first.and_then(|w| {
                        level
                            .combat
                            .weapons
                            .get(w as usize)
                            .and_then(Option::as_ref)
                    }) {
                        *m.picks.entry(d.name.clone()).or_default() += 1;
                    }
                }
                kit.insert(slot, had | guns);
                m.playing += 1;
                let (holds, cover, retreat, _) = state.get(&slot).copied().unwrap_or_default();
                m.cover += u64::from(cover);
                m.lean += u64::from(p.ps.leanf != 0.0);
                if retreat != 0 && retreating.get(&slot).copied().unwrap_or(0) == 0 {
                    m.retreats += 1;
                }
                retreating.insert(slot, retreat);
                let mantle = p.ps.pm_flags & vcod_cod2::pmove::pmf::MANTLE != 0;
                if mantle && !mantling.get(&slot).copied().unwrap_or(false) {
                    m.mantles += 1;
                }
                mantling.insert(slot, mantle);
                let on_gun = p.ps.e_flags & vcod_cod2::pmove::ef::TURRET != 0;
                if on_gun && !gunning.get(&slot).copied().unwrap_or(false) {
                    m.mounts += 1;
                }
                gunning.insert(slot, on_gun);
                if on_gun {
                    m.gun_ticks += 1;
                }
                if p.ps.pm_flags & vcod_cod2::pmove::pmf::LADDER != 0 {
                    m.ladder += 1;
                }
                // A body the script froze (`freezeControls`, a round's end)
                // holds still by the rules, not by a stall; so does a gunner
                // on a mounted gun, as CoD1's deployed body does.
                let frozen = p.ps.pm_flags & vcod_cod2::pmove::pmf::FROZEN != 0;
                h.push_back((at, holds || frozen || on_gun));
                if h.len() > WINDOW {
                    h.pop_front();
                }
                if h.len() == WINDOW {
                    let here = glam::Vec3::from(at);
                    let still = h
                        .iter()
                        .all(|(o, _)| glam::Vec3::from(*o).distance(here) < RADIUS);
                    if still {
                        if h.iter().any(|(_, e)| *e) {
                            m.held += 1;
                        } else {
                            m.stalled += 1;
                            if stall_log && tick % 20 == 0 {
                                // The nearest teammate: where it stands and
                                // how fast (a queue behind a still one).
                                let team = teams.get(&slot);
                                let mate = slots
                                    .iter()
                                    .filter(|&&o| o != slot && teams.get(&o) == team)
                                    .filter_map(|&o| {
                                        let q = level.players.get(o)?.as_ref()?;
                                        level.playing(o).then_some((o, q))
                                    })
                                    .map(|(o, q)| {
                                        let o_at = glam::Vec3::from(<[f32; 3]>::from(q.ps.origin));
                                        let v = glam::Vec3::from(<[f32; 3]>::from(q.ps.velocity));
                                        (o, o_at.distance(here), o_at, v.length())
                                    })
                                    .min_by(|a, b| a.1.total_cmp(&b.1));
                                eprintln!(
                                    "STALL {map} seed {seed} tick {tick} slot {slot} team {} at {:.0?} pmf {:#x} gnd {} vel {:.0?} mate {:.0?}",
                                    team.map_or("?", String::as_str),
                                    at,
                                    p.ps.pm_flags,
                                    p.ps.ground_entity_num,
                                    <[f32; 3]>::from(p.ps.velocity),
                                    mate
                                );
                            }
                        }
                    }
                }
            }
            let log = level.rt.script_log();
            for l in log.get(seen..).unwrap_or_default() {
                let f: Vec<&str> = l.trim_end().split(';').collect();
                // guid, num, team, name for the victim and the attacker,
                // then weapon, damage, means of death, location.
                if f[0] == "A" && f.len() >= 6 {
                    *m.actions.entry(f[5].to_string()).or_default() += 1;
                    if let Some(sd) = m.sd.as_mut().filter(|_| f[5] == "bomb_defuse") {
                        sd.defused();
                    }
                    if verbose {
                        m.log.push(format!("tick {tick} {}", l.trim_end()));
                    }
                    continue;
                }
                if f[0] == "W" && f.len() >= 2 {
                    rounds.over = true;
                    let who = match f[1] {
                        "" => f.last().unwrap_or(&""),
                        t => t,
                    };
                    *m.wins.entry(who.to_string()).or_default() += 1;
                    if let Some(sd) = m.sd.as_mut() {
                        sd.won(who);
                    }
                    if verbose {
                        m.log.push(format!("tick {tick} {}", l.trim_end()));
                    }
                    continue;
                }
                if f.len() < 13 {
                    continue;
                }
                let (vnum, anum, ateam) = (f[2], f[6], f[7]);
                if let Some(c) = ctf.as_mut()
                    && f[0] == "K"
                {
                    c.killed(vnum, anum);
                }
                if let (Some(sd), "K", Ok(v)) = (m.sd.as_mut(), f[0], vnum.parse()) {
                    sd.died(v);
                }
                let def = level
                    .combat
                    .weapons
                    .iter()
                    .flatten()
                    .find(|d| d.name == f[9]);
                let class = if f[11] == "MOD_MELEE" {
                    "melee"
                } else {
                    class_of(def)
                };
                let num = |s: &str| s.parse::<usize>().ok();
                let attacker = num(anum).filter(|a| Some(*a) != num(vnum));
                let alevel = attacker.and_then(|a| level_of.get(&a).cloned());
                match f[0] {
                    "D" if anum != "-1" && anum != vnum => {
                        m.hits += 1;
                        m.classes.entry(class).or_default().hits += 1;
                        m.weapons.entry(f[9].to_string()).or_default().hits += 1;
                        if let Some(l) = alevel {
                            m.skills.entry(l).or_default().hits += 1;
                        }
                        if let (Some(v), Some(a)) = (num(vnum), attacker) {
                            first_hit.entry((a, v)).or_insert(tick);
                        }
                        let (Ok(v), Ok(a)) = (vnum.parse::<usize>(), anum.parse::<usize>()) else {
                            continue;
                        };
                        let enemy = gametype == "dm" || f[3] != ateam;
                        if enemy && slots.contains(&v) && !pending.contains_key(&(v, a)) {
                            m.hurt += 1;
                            pending.insert((v, a), tick);
                        }
                    }
                    "K" => {
                        m.deaths += 1;
                        if let Some(r) = m.respawn.as_mut() {
                            r.died(f[3]);
                        }
                        let v = num(vnum);
                        if let Some(l) = v.and_then(|v| level_of.get(&v)) {
                            m.skills.entry(l.clone()).or_default().deaths += 1;
                        }
                        if let (Some(v), Some(a)) = (v, attacker) {
                            let ttk = first_hit
                                .remove(&(a, v))
                                .map_or(0, |t| (tick - t) as u64 * TICK_MS);
                            // The lethal hit logs `K` alone.
                            for c in [
                                m.classes.entry(class).or_default(),
                                m.weapons.entry(f[9].to_string()).or_default(),
                            ] {
                                c.kills += 1;
                                c.hits += 1;
                                c.ttk_ms.push(ttk);
                            }
                            if let Some(l) = alevel {
                                let s = m.skills.entry(l).or_default();
                                s.kills += 1;
                                s.hits += 1;
                                s.ttk_ms.push(ttk);
                            }
                        }
                        if let Some(v) = v {
                            first_hit.retain(|(_, victim), _| *victim != v);
                        }
                        if anum == "-1" || anum == vnum {
                            m.suicides += 1;
                            if f[11] == "MOD_FALLING" {
                                let start = v.and_then(|v| grounded.remove(&v));
                                let body = v.and_then(|v| level.players.get(v)?.as_ref());
                                m.falls.died(start, body.map(|p| p.ps.origin.into()));
                            }
                        } else {
                            let team = if ateam.is_empty() { "none" } else { ateam };
                            *m.kills.entry(team.to_string()).or_default() += 1;
                            if f[9].starts_with("mg42_bipod") || f[9].starts_with("30cal") {
                                m.gun_kills += 1;
                            }
                        }
                        if verbose {
                            m.log.push(format!("tick {tick} {}", l.trim_end()));
                        }
                    }
                    _ => {}
                }
            }
            seen = log.len();
            if let Some(r) = m.respawn.as_mut() {
                let bots: Vec<super::RespawnBot> = (slots.iter())
                    .filter_map(|&s| {
                        let p = level.players.get(s)?.as_ref()?;
                        Some(super::RespawnBot {
                            slot: s,
                            team: super::team_index(teams.get(&s)?)?,
                            playing: level.playing(s) && p.ps.pm_type == 0,
                            why: objinfo.get(&s).map_or("none", |i| i.4),
                            at: p.ps.origin.into(),
                        })
                    })
                    .collect();
                r.step(tick, &bots, obj_probe.as_ref(), None, obj_scores);
            }
            if let Some(sd) = m.sd.as_mut() {
                let bodies: Vec<super::SdBody> = (slots.iter())
                    .filter_map(|&s| {
                        let p = level.players.get(s)?.as_ref()?;
                        Some(super::SdBody {
                            slot: s,
                            team: super::sd_side(teams.get(&s)?)?,
                            alive: level.playing(s)
                                && p.ps.pm_type <= vcod_cod2::pmove::pm_type::NORMAL_LINKED,
                            at: p.ps.origin.into(),
                            why: objinfo.get(&s).map_or("none", |i| i.4),
                            step: sv.test_step_look(s),
                            went: sv.test_retake_went(s),
                        })
                    })
                    .collect();
                sd.step(tick, sd_probe.as_ref(), &bodies, |s, p| {
                    sv.test_line_to(s, p)
                });
                sd.heard(&sv.test_heard_steps());
            }
            if let Some(c) = ctf.as_mut()
                && let Some(l) = sv.level_mut()
            {
                let scores = l.rt.with_host(|h, _| h.team_scores);
                if let Some(vcod_server::game::script::UoObjectives::Ctf(flags)) =
                    l.rt.cod2_ctf_objectives(l.players.len())
                {
                    let origin = |n: usize| -> Option<[f32; 3]> {
                        Some(l.players.get(n)?.as_ref()?.ps.origin.into())
                    };
                    let live: Vec<usize> = (0..l.players.len()).filter(|&n| l.playing(n)).collect();
                    let mut bodies: Vec<(usize, i32, [f32; 3])> = Vec::new();
                    for n in live {
                        let team = l.rt.client_team(n);
                        if let Some(p) = l.players.get(n).and_then(Option::as_ref)
                            && p.ps.pm_type == 0
                        {
                            bodies.push((n, team, p.ps.origin.into()));
                        }
                    }
                    c.step(tick, &flags, origin, &bodies, scores, &mut m.actions);
                }
            }
        }
        if let Some(c) = &ctf {
            c.end(&mut m.actions);
        }
        if verbose && let Some(l) = sv.level() {
            for e in l.rt.aborts() {
                m.log.push(format!("script error: {e}"));
            }
        }
        m.scores = sv
            .level_mut()
            .map_or([0, 0], |l| l.rt.with_host(|h, _| h.team_scores));
        m.throws = sv
            .bots_mut()
            .map_or(0, |b| b.bots().values().map(|b| b.throws()).sum());
        m.smokes = sv.bots_mut().map_or(0, |b| b.smokes());
        if let Some(b) = sv.bots_mut() {
            super::ObjSpread::add_cues(&mut m.obj, b.cue_tally());
        }
        if let Some(st) = &stats {
            st.print(map, gametype, seed, sv.test_route_plans());
        }
        Some(m)
    }
}

/// `GAME=cod4`: CoD4 1.7 matches through `vcod_server::cod4::Cod4Server`.
mod cod4 {
    use std::collections::{BTreeMap, HashMap, VecDeque};
    use std::time::{Duration, Instant};
    use vcod_common::net::Msec;

    use vcod_server::cod4::{Cod4Config, Cod4Server};
    use vcod_server::engine::GameModule;
    use vcod_server::game::cod4::bot_feed::Cod4Objectives;

    use super::{Digest, RADIUS, TICK_MS, WINDOW, install_trace};

    /// `OBSERVERS`' CoD4 client: the join `vcod_cod4::net::conn` makes
    /// (challenge, connect, the seven stats packets, `cp` per gamestate),
    /// over the server's own calls instead of a socket, then a message a
    /// tick acknowledging what came. With `play` it answers the team and
    /// class menus (`war`'s indices) and walks a canned circle.
    struct Spectator4 {
        addr: std::net::SocketAddr,
        qport: u16,
        challenge: i32,
        chan: vcod_common::net::netchan::Netchan,
        parser: vcod_cod4::net::parse::Client,
        seq: u32,
        ack: i32,
        commands: Vec<Vec<u8>>,
        commands_acked: i32,
        last_cmd: vcod_cod4::net::clmsg::UserCmd,
        cp_feed: Option<i32>,
        stats_due: bool,
        play: bool,
        /// The menu answers sent since the last gamestate.
        answered: usize,
        first_snap: Option<i32>,
        ticks: i32,
    }

    impl Spectator4 {
        fn new(i: usize, play: bool) -> Self {
            let (addr, qport) = super::observer_addr(i);
            Spectator4 {
                addr,
                qport,
                challenge: 0,
                chan: vcod_common::net::netchan::Netchan::with_params(
                    0,
                    0,
                    vcod_common::net::netchan::NetchanParams::COD2,
                ),
                parser: vcod_cod4::net::parse::Client::new(),
                seq: 1,
                ack: 0,
                commands: Vec::new(),
                commands_acked: 0,
                last_cmd: Default::default(),
                cp_feed: None,
                stats_due: false,
                play,
                answered: 0,
                first_snap: None,
                ticks: 0,
            }
        }

        fn oob(&self, sv: &mut Cod4Server, text: &[u8], now: Instant) -> Vec<Vec<u8>> {
            let mut d = vec![0xff; 4];
            d.extend_from_slice(text);
            sv.handle_packet(self.addr, &d, now);
            sv.take_outgoing()
                .into_iter()
                .filter(|(to, _)| *to == self.addr)
                .map(|(_, p)| p)
                .collect()
        }

        fn send_stats(&self, sv: &mut Cod4Server, now: Instant) {
            let stats = vcod_cod4::net::stats::Stats::fresh();
            for idx in 0..vcod_cod4::net::stats::STAT_PACKETS {
                let mut p = b"stats\0".to_vec();
                p.extend_from_slice(&self.qport.to_le_bytes());
                p.push(idx as u8);
                p.extend_from_slice(stats.packet(idx));
                self.oob(sv, &p, now);
            }
        }

        /// Challenge, connect and the stats, on an otherwise quiet server.
        fn join(&mut self, sv: &mut Cod4Server, now: Instant) {
            let hash = vcod_cod4::net::conn::KEY_HASH;
            let reply = self.oob(sv, format!("getchallenge 0 \"{hash}\"").as_bytes(), now);
            let text = String::from_utf8_lossy(&reply[0][4..]).into_owned();
            self.challenge = text.split_whitespace().nth(1).unwrap().parse().unwrap();
            let ui = format!(
                "\\cg_predictItems\\1\\cl_punkbuster\\0\\cl_anonymous\\0\\snaps\\20\\rate\\25000\\name\\observer{}\\protocol\\6\\challenge\\{}\\qport\\{}",
                self.qport, self.challenge, self.qport
            );
            self.oob(sv, format!("connect \"{ui}\"").as_bytes(), now);
            self.send_stats(sv, now);
            self.chan = vcod_common::net::netchan::Netchan::with_params(
                self.qport,
                self.challenge,
                vcod_common::net::netchan::NetchanParams::COD2,
            );
        }

        /// This tick's message: the unacked commands and a cmd once the
        /// gamestate is in.
        fn deliver(&mut self, sv: &mut Cod4Server, now: Instant) {
            use vcod_cod4::net::clmsg::{self, ClOp, CmdWire, UserCmd};
            if std::mem::take(&mut self.stats_due) {
                self.send_stats(sv, now);
            }
            let mut pkt = self.seq.to_le_bytes().to_vec();
            self.seq += 1;
            pkt.extend_from_slice(&self.qport.to_le_bytes());
            let Some(gs) = &self.parser.gamestate else {
                pkt.push(0);
                pkt.extend_from_slice(&self.ack.to_le_bytes());
                pkt.extend_from_slice(&0i32.to_le_bytes());
                sv.handle_packet(self.addr, &pkt, now);
                return;
            };
            let server_id: i32 = gs
                .systeminfo("sv_serverid")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let last = self.parser.last_server_command().to_vec();
            let key = clmsg::usercmd_key(gs.checksum_feed, self.ack, &last);
            let mut ops: Vec<ClOp> = (self.commands_acked as usize..self.commands.len())
                .map(|i| ClOp::Command {
                    sequence: i as i32 + 1,
                    text: self.commands[i].clone(),
                })
                .collect();
            let snap = self.parser.snapshots.last().map(|s| s.server_time);
            self.ticks += 1;
            let walk = self.play && self.answered >= 2;
            let cmd = UserCmd {
                server_time: snap
                    .map_or(sv.core.sv_time_ms, |t| (t + 10).raw())
                    .max(self.last_cmd.server_time + 1),
                forwardmove: if walk { 127 } else { 0 },
                angles: [0, if walk { (self.ticks * 182) as u16 } else { 0 }, 0],
                buttons: u32::from(walk && self.ticks % 40 < 20),
                ..self.last_cmd
            };
            self.last_cmd = cmd;
            // A 1.7 client predicting nothing: the newest snapshot's
            // origin at the cmd's time, filed in its archive, which a
            // still one's playerstates go out without
            // (cod4-netfields.md 13).
            let (origin, origin_time) = match self.parser.snapshots.last() {
                Some(s) => {
                    let row = vcod_cod4::net::demo::Archive::unpredicted(
                        &s.ps,
                        Some(cmd.angles),
                        cmd.server_time,
                    );
                    self.parser.archive.add(row);
                    (row.origin.map(f32::to_bits), row.server_time)
                }
                None => ([1.0e6f32.to_bits(); 3], 0),
            };
            ops.push(ClOp::Move {
                delta: snap.is_some(),
                cmds: vec![(cmd, CmdWire::full(&UserCmd::default(), &cmd))],
                origin,
                origin_time,
            });
            ops.push(ClOp::Eof);
            let mut comp = clmsg::compress_ops(&self.parser.huff, &ops, key, &UserCmd::default());
            let seed = self.challenge as u32 ^ server_id as u32 ^ self.ack as u32;
            vcod_common::net::netchan::scramble_client_ops(seed as u8, &last, &mut comp);
            pkt.push(server_id as u8);
            pkt.extend_from_slice(&self.ack.to_le_bytes());
            pkt.extend_from_slice(&self.parser.server_command_sequence.to_le_bytes());
            pkt.extend_from_slice(&comp);
            sv.handle_packet(self.addr, &pkt, now);
        }

        /// The tick's datagrams to it: the netchan, the parse, a `cp` per
        /// gamestate and the menu answers.
        fn receive(&mut self, sent: &[(std::net::SocketAddr, Vec<u8>)]) {
            use vcod_cod4::net::parse::Op;
            for (to, d) in sent {
                if *to != self.addr || d.len() < 4 {
                    continue;
                }
                if d[..4] == [0xff; 4] {
                    self.stats_due |= d[4..].starts_with(b"requeststats");
                    continue;
                }
                let Ok(Some((s, mut msg))) = self.chan.frame(d) else {
                    continue;
                };
                if msg.len() < 4 {
                    continue;
                }
                let rack = i32::from_le_bytes(msg[..4].try_into().unwrap());
                let key = match rack {
                    1.. => self
                        .commands
                        .get(rack as usize - 1)
                        .cloned()
                        .unwrap_or_default(),
                    _ => Vec::new(),
                };
                self.chan.decode(s, &key, &mut msg);
                self.commands_acked = self.commands_acked.max(rack);
                let Ok(parsed) = self.parser.parse(s, &msg[4..]) else {
                    continue;
                };
                self.ack = s as i32;
                if parsed.ops.iter().any(|o| matches!(o, Op::Gamestate)) {
                    let feed = self.parser.gamestate.as_ref().map(|g| g.checksum_feed);
                    if self.cp_feed != feed {
                        self.cp_feed = feed;
                        let cp = vcod_cod4::net::pure::cp_command(&[], feed.unwrap_or(0));
                        self.commands.push(cp.into_bytes());
                        (self.answered, self.first_snap) = (0, None);
                    }
                }
            }
            self.parser.shed(0);
            let newest = self.parser.snapshots.last().map(|s| s.server_time);
            let first = *self
                .first_snap
                .get_or_insert_with(|| newest.unwrap_or(Msec::MAX).raw());
            let sid = self
                .parser
                .gamestate
                .as_ref()
                .and_then(|g| g.systeminfo("sv_serverid"));
            // `war`'s team menu, then its class menu, as `wire_ab`'s probes
            // answer them.
            let answers = ["mr {sid} 8 autoassign", "mr {sid} 15 assault_mp,0"];
            if let (true, Some(newest), Some(sid)) = (self.play, newest, sid)
                && self.answered < answers.len()
                && newest >= Msec::from_raw(first + 1000 + 1500 * self.answered as i32)
            {
                let text = answers[self.answered].replace("{sid}", &sid);
                self.commands.push(text.into_bytes());
                self.answered += 1;
            }
        }
    }

    #[derive(Default)]
    struct Cod4Match {
        map: String,
        seed: u64,
        ticks: usize,
        /// By the killer's team (`dm`: "none"), kills of another player.
        kills: BTreeMap<String, u32>,
        deaths: u32,
        /// Deaths with no other player the killer: suicides and falls.
        suicides: u32,
        /// Of the suicides, the deaths to `MOD_FALLING`; and every suicide's
        /// means of death.
        falls: super::Falls,
        suicide_means: BTreeMap<String, u32>,
        hits: u32,
        /// Bullet rounds fired: a held bullet gun's clip drops.
        rounds: u32,
        playing: u64,
        stalled: u64,
        held: u64,
        ladder: u64,
        travelled: f64,
        /// Frag throws let go, mantles started.
        throws: u32,
        mantles: u32,
        /// `frag_grenade_mp`'s `D;` and `K;` lines on another player (a
        /// teammate too under `scr_team_fftype` 1 or 3), and its `K;` lines
        /// alone. A frag thrown back counts here but not in `throws`.
        frag_hits: u32,
        frag_kills: u32,
        /// Guns manned and live frags thrown back (`GUNS=0` and
        /// `THROWBACK=0` keep the bots off both).
        mounts: u32,
        throw_backs: u32,
        /// Levels run past the first: `fast_restart`s (a round's end, the
        /// low nibble of `sv_serverid` stepped) and spawns (a map loaded:
        /// the match ended and rotated), and the maps in run order.
        restarts: u32,
        spawns: u32,
        maps: Vec<String>,
        /// The script's `A;` actions; on CoD4, whose `logString` writes
        /// nothing, the objectives' changes read off the scripts each tick
        /// ([`objective_actions`]).
        actions: BTreeMap<String, u32>,
        /// Rounds won by team, and `draw`s, read off the team scores
        /// ([`round_winner`]): the stock scripts log no `W;`.
        wins: BTreeMap<String, u32>,
        /// `sd` rounds won by the attackers and by the defenders:
        /// `game["attackers"]` at the round's end, as `sd.gsc` swaps the
        /// sides every `scr_sd_roundswitch` rounds.
        sd_wins: [u32; 2],
        /// Every distinct script error (`ScriptRuntime::aborts`) and how
        /// often it came.
        errors: BTreeMap<String, u32>,
        /// Levels whose `game["state"]` reached `postgame` (`endGame`).
        ended: u32,
        /// A line per level run: how it began, its ticks, the bot-ticks
        /// playing, the kills, whether its match ended.
        levels: Vec<String>,
        /// Near the objective, by team ([`super::ObjSpread`]).
        obj: BTreeMap<String, super::ObjSpread>,
        view: super::View,
        onsets: super::Onsets,
        lockstep: super::Lockstep,
        /// `sd`'s round measures by role.
        sd: Option<super::SdRoles>,
        /// The respawn modes' lines.
        respawn: Option<super::Respawn>,
        log: Vec<String>,
        digest: Option<Digest>,
        net: Option<Digest>,
        sprint: super::Sprint,
    }

    /// The frag the bots throw, by its `D;` and `K;` lines' weapon.
    const FRAG: &str = "frag_grenade_mp";

    impl Cod4Match {
        /// A death no other player dealt, by `means`: a `MOD_FALLING` one is
        /// also a fall, spotted at `start` (the victim's last footing), else
        /// where it `died`.
        fn suicide(&mut self, means: &str, start: Option<[f32; 3]>, died: Option<[f32; 3]>) {
            self.suicides += 1;
            *self.suicide_means.entry(means.to_string()).or_default() += 1;
            if means == "MOD_FALLING" {
                self.falls.died(start, died);
            }
        }
    }

    pub(super) fn main() {
        let env = |k: &str, d: &str| crate::knob(k).unwrap_or_else(|_| d.into());
        let maps: Vec<String> = env("MAPS", &env("MAP", "mp_crash"))
            .split(',')
            .map(str::to_string)
            .collect();
        let gametype = env("GAMETYPE", "war");
        let bots: usize = env("BOTS", "6").parse().expect("BOTS");
        let ticks: usize = env("TICKS", "6000").parse().expect("TICKS");
        let jobs: usize = env("JOBS", "4").parse().expect("JOBS");
        let verbose = env("VERBOSE", "0") == "1";
        let sets: Vec<(String, String)> = env("SET", "")
            .split(',')
            .filter_map(|p| p.split_once('='))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let mut seeds: Vec<u64> = crate::seeds();
        if seeds.is_empty() {
            seeds = (1..=4).collect();
        }
        println!(
            "cod4 maps {} gametype {gametype} bots {bots} ticks {ticks}",
            maps.join(",")
        );
        let started = Instant::now();
        let queue = std::sync::Mutex::new(
            maps.iter()
                .rev()
                .flat_map(|m| seeds.iter().rev().map(move |s| (m.clone(), *s)))
                .collect::<Vec<_>>(),
        );
        let results = std::sync::Mutex::new(Vec::new());
        let side_by_side = jobs.min(maps.len() * seeds.len()) > 1;
        std::thread::scope(|s| {
            for _ in 0..jobs.max(1) {
                s.spawn(|| {
                    // Not `while let`: its guard would live through the body,
                    // and the matches would run one at a time.
                    loop {
                        let Some((map, seed)) = queue.lock().unwrap().pop() else {
                            break;
                        };
                        let m = crate::bot_threads(side_by_side, || {
                            run(&map, &gametype, bots, ticks, seed, verbose, &sets)
                        });
                        vcod_server::tick_trace::finish().expect("VCOD_TICK_TRACE");
                        let Some(m) = m else {
                            return;
                        };
                        eprintln!(
                            "{map} seed {seed} done ({:.0} s)",
                            started.elapsed().as_secs_f32()
                        );
                        results.lock().unwrap().push(m);
                    }
                });
            }
        });
        let mut results = results.into_inner().unwrap();
        if results.is_empty() {
            eprintln!("no CoD4 install (set COD4_DIR)");
            return;
        }
        results.sort_by(|a, b| (&a.map, a.seed).cmp(&(&b.map, b.seed)));
        let arms = crate::MatchArms::read(|k| crate::knob(k).ok());
        let line = |m: &Cod4Match| {
            let kills: u32 = m.kills.values().sum();
            let errors: u32 = m.errors.values().sum();
            format!(
                "kills {kills} {:?} deaths {} suicides {} falls {} hits {} rounds {} acc {:.2} stalled {} held {} of {} ({:.1}%) ladder {} walked {:.0} u/bot-s throws {} mantles {} mounts {} throwbacks {} restarts {} spawns {} ended {} actions {:?} wins {:?} script errors {errors} ({} distinct)",
                m.kills,
                m.deaths,
                m.suicides,
                m.falls.deaths,
                m.hits,
                m.rounds,
                f64::from(m.hits) / f64::from(m.rounds.max(1)),
                m.stalled,
                m.held,
                m.playing,
                100.0 * m.stalled as f64 / m.playing.max(1) as f64,
                m.ladder,
                m.travelled / (m.playing.max(1) as f64 * TICK_MS as f64 / 1000.0),
                m.throws,
                m.mantles,
                m.mounts,
                m.throw_backs,
                m.restarts,
                m.spawns,
                m.ended,
                m.actions,
                m.wins,
                m.errors.len(),
            )
        };
        let mut errors: BTreeMap<&str, u32> = BTreeMap::new();
        let mut all_obj: BTreeMap<String, super::ObjSpread> = BTreeMap::new();
        for m in &results {
            for (k, o) in &m.obj {
                println!("{} seed {}: obj {k} {}", m.map, m.seed, o.line());
                if super::still_by() {
                    println!("{} seed {}: obj {k} {}", m.map, m.seed, o.still_by_line());
                }
                all_obj.entry(k.clone()).or_default().add(o);
            }
            for l in m.log.iter().chain(&m.levels) {
                println!("  {} seed {} {l}", m.map, m.seed);
            }
            println!(
                "{} seed {}: suicide means {:?}",
                m.map, m.seed, m.suicide_means
            );
            if gametype == "sd" {
                let [att, def] = m.sd_wins;
                println!(
                    "{} seed {}: sd rounds attackers {att} defenders {def}",
                    m.map, m.seed
                );
            }
            m.falls.print(&m.map, m.seed);
            println!(
                "{} seed {}: ticks {} maps {} {}",
                m.map,
                m.seed,
                m.ticks,
                m.maps.join(">"),
                line(m)
            );
            println!("{} seed {}: {}", m.map, m.seed, m.view.line());
            println!(
                "{} seed {}: frags thrown {} hits {} kills {}",
                m.map, m.seed, m.throws, m.frag_hits, m.frag_kills
            );
            m.onsets.print(&m.map, m.seed);
            m.lockstep.print(&m.map, m.seed);
            for l in m.sd.iter().flat_map(|sd| sd.lines(&m.map, m.seed)) {
                println!("{l}");
            }
            if let Some(r) = &m.respawn {
                for l in r.lines(&m.map, m.seed, |t| arms.key(0, t, false, m.seed)) {
                    println!("{l}");
                }
            }
            println!("{} seed {}: {}", m.map, m.seed, m.sprint.line());
            if let Some(d) = &m.digest {
                d.print(&m.map, &gametype, m.seed, m.ticks);
            }
            if let Some(d) = &m.net {
                d.print(&m.map, &gametype, m.seed, m.ticks);
            }
            for (e, n) in &m.errors {
                *errors.entry(e).or_default() += n;
            }
        }
        for (k, o) in &all_obj {
            println!("all runs: obj {k} {}", o.line());
        }
        let sum = |f: fn(&Cod4Match) -> u32| results.iter().map(f).sum::<u32>();
        println!(
            "all runs: frags thrown {} hits {} kills {}",
            sum(|m| m.throws),
            sum(|m| m.frag_hits),
            sum(|m| m.frag_kills)
        );
        println!("{gametype} script errors: {} distinct", errors.len());
        for (e, n) in &errors {
            println!("  {n:6} {e}");
        }
    }

    /// A round's winner off the team scores, [axis, allies], when it ended
    /// against those it started on: the side whose score rose more
    /// (`sd_endGame` adds the round's 1), `draw` when neither rose more.
    pub(super) fn round_winner(base: [i32; 2], end: [i32; 2]) -> &'static str {
        let [axis, allies] = [end[0] - base[0], end[1] - base[1]];
        match axis.cmp(&allies) {
            std::cmp::Ordering::Greater => "axis",
            std::cmp::Ordering::Less => "allies",
            std::cmp::Ordering::Equal => "draw",
        }
    }

    /// What changed between two ticks' objective states, counted into
    /// `actions`: a bomb taken (`pickup`), planted, defused or blown up
    /// (`explode`, the bomb's timer run out), a zone taken by a team
    /// (`capture`).
    fn objective_actions(
        was: Option<&Cod4Objectives>,
        now: Option<&Cod4Objectives>,
        actions: &mut BTreeMap<String, u32>,
    ) {
        let mut count = |k: &str| *actions.entry(k.to_string()).or_default() += 1;
        match (was, now) {
            (Some(Cod4Objectives::Bomb(a)), Some(Cod4Objectives::Bomb(b))) => {
                if a.carrier.is_none() && b.carrier.is_some() && b.planted.is_none() {
                    count("pickup");
                }
                match (a.planted.is_some(), b.planted.is_some()) {
                    (false, true) => count("plant"),
                    (true, false) if b.exploded => count("explode"),
                    (true, false) => count("defuse"),
                    _ => {}
                }
            }
            (Some(Cod4Objectives::Zones(a)), Some(Cod4Objectives::Zones(b))) => {
                for z in b {
                    let before = a.iter().find(|y| y.bounds == z.bounds);
                    if z.team != 0 && before.is_some_and(|y| y.team != z.team) {
                        count("capture");
                    }
                }
            }
            _ => {}
        }
    }

    /// The weapon in hand, its clip, and whether it fires bullets.
    fn clip_of(
        level: &vcod_server::game::cod4::level::Cod4Level,
        slot: usize,
    ) -> Option<(u32, i32, bool)> {
        let ps = level.pm_state(slot)?;
        let d = level.weapon_defs().get(ps.weapon as usize)?;
        Some((
            ps.weapon,
            ps.ammoclip.get(d.clip_index).copied().unwrap_or(0),
            d.weap_type == 0 && d.offhand_class == 0,
        ))
    }

    fn run(
        map: &str,
        gametype: &str,
        bots: usize,
        ticks: usize,
        seed: u64,
        verbose: bool,
        sets: &[(String, String)],
    ) -> Option<Cod4Match> {
        let install = vcod_cod4::testing::cod4_install()?;
        let leave: Vec<usize> = crate::knob("LEAVE")
            .unwrap_or_default()
            .split(',')
            .filter_map(|t| t.trim().parse().ok())
            .collect();
        let mut now = Instant::now();
        let mut sv = Cod4Server::new(
            Cod4Config {
                map: map.to_string(),
                gametype: gametype.to_string(),
                hostname: "match".into(),
                max_clients: (bots + 2 + super::observers_from_env()).max(8),
            },
            seed * 2 + 1,
        );
        for (k, v) in sets {
            sv.set_cvar(k, v);
        }
        sv.load(Some(&install)).expect("load the level");
        let net = Digest::net_from_env();
        // `NETDIGEST`'s observer: CoD4's challenge comes off the frame
        // clock and the level's `rand()`, so only the mask needs pinning.
        let mut observer = net.is_some().then(|| Spectator4::new(0, false));
        if observer.is_some() {
            sv.test_pin_challenges(seed);
        }
        let mut crowd: Vec<Spectator4> = (1..=super::observers_from_env())
            .map(|i| Spectator4::new(i, super::play_from_env()))
            .collect();
        for ob in observer.iter_mut().chain(&mut crowd) {
            ob.join(&mut sv, now);
        }
        let slots = sv.add_bots(bots, true);
        if let Some(b) = sv.bots_mut() {
            b.wait_for_graph();
            b.own.objectives = crate::knob("OBJ").as_deref() != Ok("0");
            b.own.man_guns = crate::knob("GUNS").as_deref() != Ok("0");
            b.own.throw_back = crate::knob("THROWBACK").as_deref() != Ok("0");
            for (&slot, l) in slots.iter().zip(super::skill_plan(slots.len(), gametype)) {
                let Some(l) = l else { continue };
                b.admin.skills.insert(slot, l);
                if let Some(bot) = b.bots_mut().get_mut(&slot) {
                    bot.skill = vcod_server::bots::Skill::at(
                        l,
                        vcod_server::bots::dither_seed(slot, &bot.name),
                    );
                }
            }
        }
        let mut last_obj = None;
        // `STALLS=1`: every 20th tick of a stalled sample to stderr.
        let stall_log = crate::knob("STALLS").as_deref() == Ok("1");
        let mut m = Cod4Match {
            map: map.to_string(),
            seed,
            digest: Digest::from_env(),
            net,
            maps: vec![map.to_string()],
            sd: (gametype == "sd").then(|| super::SdRoles::new(super::sights())),
            respawn: super::Respawn::new(gametype),
            ..Default::default()
        };
        install_trace("cod4", map, gametype, seed);
        let arms = crate::MatchArms::read(|k| crate::knob(k).ok());
        let mut dump = super::net_dump("cod4", map, gametype, seed);
        // `SPIKE_MS=<ms>`: each tick past it to stderr with its phases
        // (`vcod_server::tick_profile`).
        let spike_ms: Option<f32> = crate::knob("SPIKE_MS").ok().and_then(|v| v.parse().ok());
        if spike_ms.is_some() {
            vcod_server::tick_profile::enable();
        }
        let mut stats = super::TickStats::from_env();
        let mut seen = 0;
        let mut errors_seen = 0;
        let mut level_id = sv.server_id();
        let mut hist: HashMap<usize, VecDeque<([f32; 3], bool)>> = HashMap::new();
        let mut trail: HashMap<usize, VecDeque<[f32; 3]>> = HashMap::new();
        let mut last: HashMap<usize, ([f32; 3], u32, i32)> = HashMap::new();
        let mut mantling: HashMap<usize, bool> = HashMap::new();
        // Each live bot's last origin on the ground or a ladder: a lethal
        // fall's start.
        let mut grounded: HashMap<usize, [f32; 3]> = HashMap::new();
        // The level under way: how it began, its first tick, its playing
        // bot-ticks and kills, whether its match ended.
        let mut lv = ("start", 0usize, 0u64, 0u32, None::<usize>);
        // The team scores the level under way started on (`game[]` carries
        // them over a round's `fast_restart`), and those it showed once it
        // reached `postgame`.
        let mut round_base = [0i32; 2];
        let mut round_end: Option<[i32; 2]> = None;
        // `sd`: the round's attackers, read with its end.
        let mut round_attackers = String::new();
        let count_round = |m: &mut Cod4Match, base: [i32; 2], end: Option<[i32; 2]>, att: &str| {
            if let Some(end) = end
                && gametype != "dm"
            {
                let won = round_winner(base, end);
                *m.wins.entry(won.into()).or_default() += 1;
                if gametype == "sd" && won != "draw" {
                    m.sd_wins[usize::from(won != att)] += 1;
                }
            }
        };
        // `sd`'s measures count a level that reached postgame, as `count_round`.
        let sd_round = |m: &mut Cod4Match, base: [i32; 2], end: Option<[i32; 2]>| {
            if let Some(sd) = m.sd.as_mut() {
                if let Some(end) = end {
                    sd.won(round_winner(base, end));
                }
                sd.restart(end.is_some(), |t| arms.key(0, t, false, seed));
            }
        };
        let close = |m: &mut Cod4Match, lv: (&str, usize, u64, u32, Option<usize>), tick: usize| {
            m.ended += u32::from(lv.4.is_some());
            m.levels.push(format!(
                "level {} {} ({}) ticks {}..{tick}: bot-ticks playing {} kills {} match ended {}",
                m.levels.len(),
                m.maps.last().map_or("", String::as_str),
                lv.0,
                lv.1,
                lv.2,
                lv.3,
                lv.4.map_or("no".to_string(), |t| format!("at tick {t}")),
            ));
        };
        for tick in 0..ticks {
            now += Duration::from_millis(TICK_MS);
            // `TACTICS=0` (or `none`): every bot guards from the first spot in reach
            // (`Bot::tactics`); `CONVERGE=0`: no S&D defender leaves its
            // site for one under attack (`Bot::converge`); `LANES=0`: every
            // bot walks straight to its objective (`Bot::lanes`); `FAR=0`,
            // `CUES=0`, `TRAVEL=0` turn off the far, cues and travel rules,
            // `CARRY=0` the carry rule; `ESCORT=1`, `ROUTE=1`, `HOLD=1`,
            // `SPRINT=1` turn on the escort rules, `WATCH=1`, `CLOSE=1`,
            // `NEAROUT=1` the watch rules, off by default.
            if let Some(b) = sv.bots_mut() {
                let off = |k: &str| matches!(crate::knob(k).as_deref(), Ok("0" | "none"));
                let arms = [
                    !off("TACTICS"),
                    !off("CONVERGE"),
                    !off("LANES"),
                    !off("FAR"),
                    !off("CUES"),
                    !off("TRAVEL"),
                    !off("CARRY"),
                ];
                let on = |k: &str| matches!(crate::knob(k).as_deref(), Ok("1" | "all"));
                let tried = [
                    on("ESCORT"),
                    on("ROUTE"),
                    on("HOLD"),
                    on("WATCH"),
                    on("CLOSE"),
                    on("NEAROUT"),
                ];
                for bot in b.bots_mut().values_mut() {
                    bot.tactics &= arms[0];
                    bot.converge &= arms[1];
                    bot.lanes &= arms[2];
                    bot.far &= arms[3];
                    bot.cues &= arms[4];
                    bot.travel &= arms[5];
                    bot.ctf_carry &= arms[6];
                    bot.ctf_escort = tried[0];
                    bot.ctf_route = tried[1];
                    bot.ctf_hold = tried[2];
                    bot.ctf_watch = tried[3];
                    bot.ctf_close = tried[4];
                    bot.ctf_near = tried[5];
                }
            }
            // `POSTS=`: the cover deal, on unless set; an arm as on CoD1,
            // read per bot off its team (in `dm` its slot).
            if let (Ok(v), Some(b)) = (crate::knob("POSTS"), sv.bots_mut()) {
                let arm = match v.as_str() {
                    "1" => crate::Arm::All,
                    "0" => crate::Arm::None,
                    _ => crate::Arm::parse("POSTS"),
                };
                for (slot, bot) in b.bots_mut().iter_mut() {
                    let side = crate::arm_side(&slot.to_string(), bot.team(), gametype == "dm");
                    bot.posts = arm.on(side, seed);
                }
            }
            // `PATROL=`: patrol, on unless set; an arm as `POSTS=`.
            if let (Ok(v), Some(b)) = (crate::knob("PATROL"), sv.bots_mut()) {
                let arm = match v.as_str() {
                    "1" => crate::Arm::All,
                    "0" => crate::Arm::None,
                    _ => crate::Arm::parse("PATROL"),
                };
                for (slot, bot) in b.bots_mut().iter_mut() {
                    let side = crate::arm_side(&slot.to_string(), bot.team(), gametype == "dm");
                    bot.patrol = arm.on(side, seed);
                }
            }
            // `DUCK=`: the near-miss reaction, on unless set; an arm as `POSTS=`.
            if let (Ok(v), Some(b)) = (crate::knob("DUCK"), sv.bots_mut()) {
                let arm = match v.as_str() {
                    "1" => crate::Arm::All,
                    "0" => crate::Arm::None,
                    _ => crate::Arm::parse("DUCK"),
                };
                for (slot, bot) in b.bots_mut().iter_mut() {
                    let side = crate::arm_side(&slot.to_string(), bot.team(), gametype == "dm");
                    bot.duck = arm.on(side, seed);
                }
            }
            // `STEPS=`: the heard step's look, on unless set; an arm as
            // `POSTS=`.
            if let (Ok(v), Some(b)) = (crate::knob("STEPS"), sv.bots_mut()) {
                let arm = match v.as_str() {
                    "1" => crate::Arm::All,
                    "0" => crate::Arm::None,
                    _ => crate::Arm::parse("STEPS"),
                };
                for (slot, bot) in b.bots_mut().iter_mut() {
                    let side = crate::arm_side(&slot.to_string(), bot.team(), gametype == "dm");
                    bot.steps = arm.on(side, seed);
                }
            }
            // `EYES=`, `FOLLOW=`, `RETAKE=`, `PLANT=`, `PUSH=`, `QUIET=`,
            // `ROAM=`, `DOMTAKE=` and `BASTAKE=`, set only when given; arms
            // as `POSTS=`.
            if let Some(b) = sv.bots_mut() {
                arms.apply(b.bots_mut().iter_mut(), gametype == "dm", seed);
            }
            if crate::board_write() {
                sv.test_board_always(true);
            }
            if crate::sight_split() {
                sv.test_record_posts(true);
            }
            // The script's `map_restart` and `exitLevel` run off the
            // console, as `main.rs`'s loop drains it ahead of the frame.
            if leave.contains(&tick) {
                sv.core.console.push_back("removebot 1".into());
            }
            for ob in observer.iter_mut().chain(&mut crowd) {
                ob.deliver(&mut sv, now);
            }
            let sched = spike_ms.and_then(|_| vcod_server::tick_profile::sched());
            let t0 = Instant::now();
            <vcod_server::cod4::Cod4Game as GameModule>::drain_console(&mut sv, now);
            sv.tick_frames(now, 1);
            let tick_ms = t0.elapsed().as_secs_f32() * 1000.0;
            let phases = vcod_server::tick_profile::take();
            if let Some(st) = stats.as_mut() {
                st.add(tick, tick_ms, &phases);
            }
            if spike_ms.is_some_and(|s| tick_ms > s) {
                eprintln!(
                    "spike {map} {gametype} seed {seed} tick {tick} {tick_ms:.1} ms ({}): {}",
                    vcod_server::tick_profile::split(sched, tick_ms),
                    vcod_server::tick_profile::format(&phases, 1.0)
                );
            }
            let sent = sv.take_outgoing();
            if let Some(d) = m.net.as_mut() {
                d.datagrams(&sent, tick);
                super::dump_datagrams(&mut dump, &sent, tick);
            }
            for ob in observer.iter_mut().chain(&mut crowd) {
                ob.receive(&sent);
            }
            m.ticks = tick + 1;
            if tick == 0
                && let Some(g) = sv.bots_mut().and_then(|b| b.graph())
            {
                eprintln!(
                    "{map} seed {seed}: graph {} nodes, {} edges, {} mantles",
                    g.len(),
                    g.edge_count(),
                    g.edges_where(|k| k.mantle).count()
                );
            }
            let id = sv.server_id();
            if id != level_id {
                close(&mut m, lv, tick);
                let end = round_end.take();
                sd_round(&mut m, round_base, end);
                count_round(&mut m, round_base, end, &round_attackers);
                // A restart keeps the high nibble (`restart_server_id`).
                if id & 0xf0 == level_id & 0xf0 {
                    m.restarts += 1;
                    lv = ("fast_restart", tick, 0, 0, None);
                } else {
                    m.spawns += 1;
                    m.maps.push(sv.cvar("mapname").to_string());
                    lv = ("map loaded", tick, 0, 0, None);
                }
                level_id = id;
                round_base = sv.level_mut()?.rt.with_host(|h, _| h.team_scores);
                seen = 0;
                errors_seen = 0;
                last.clear();
                hist.clear();
                last_obj = None;
                if let Some(r) = m.respawn.as_mut() {
                    r.restart();
                }
            }
            let obj = sv.level_mut()?.objectives();
            let defuses = m.actions.get("defuse").copied();
            objective_actions(last_obj.as_ref(), obj.as_ref(), &mut m.actions);
            if let Some(sd) = m.sd.as_mut()
                && m.actions.get("defuse").copied() > defuses
            {
                sd.defused();
            }
            last_obj = obj;
            // Per bot: holding still on purpose (a fight, cover, a retreat,
            // its objective, as CoD2's), and the team it asked for (the
            // `K;` lines leave the teams empty, `_globallogic.gsc`).
            // Per bot: its objective's point, the share of its ways in that see it, on
            // a cover spot (`ObjSpread`).
            let escorts = sv.bots_mut().map(|g| g.ctf_escorts()).unwrap_or_default();
            let objinfo: HashMap<usize, super::ObjInfo> = sv
                .bots_mut()
                .map(|g| {
                    g.bots()
                        .iter()
                        .map(|(s, b)| {
                            let info = (
                                b.objective_point(),
                                b.exposure(),
                                b.holds_cover(),
                                b.guard_point(),
                                g.still_why(*s),
                                g.objective_ways(*s),
                            );
                            (*s, info)
                        })
                        .collect()
                })
                .unwrap_or_default();
            let state: HashMap<usize, (bool, String, bool, bool)> = sv
                .bots_mut()
                .map(|b| {
                    b.bots()
                        .iter()
                        .map(|(s, b)| {
                            let holds = b.engaged()
                                || b.holds_cover()
                                || b.retreating() != 0
                                || b.on_objective();
                            let team = match b.team() {
                                "allies" | "axis" if gametype != "dm" => b.team(),
                                _ => "none",
                            };
                            (*s, (holds, team.to_string(), b.engaged(), b.path_view()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            // Each bot's target, seen recall and hearing.
            let focus: HashMap<usize, (Option<usize>, Option<usize>, f32)> = sv
                .bots_mut()
                .map(|g| {
                    g.bots()
                        .iter()
                        .map(|(s, b)| (*s, (b.target_slot(), b.recall_slot(), b.skill.hearing)))
                        .collect()
                })
                .unwrap_or_default();
            if (tick % 20 == 19 || tick + 1 == ticks)
                && sv.level_mut()?.game_value("state") == "postgame"
            {
                lv.4.get_or_insert(tick);
                round_end = Some(sv.level_mut()?.rt.with_host(|h, _| h.team_scores));
                round_attackers = sv.level_mut()?.game_value("attackers");
            }
            // Each bot's run tick off its last think ([`super::Sprint`]).
            let runs: HashMap<usize, bool> = sv
                .bots_mut()
                .map(|b| {
                    (b.bots().iter())
                        .filter_map(|(&s, bot)| Some((s, bot.sprint_run()?)))
                        .collect()
                })
                .unwrap_or_default();
            let sd_probe = m.sd.as_ref().and_then(|_| sv.test_sd_state());
            // The respawn lines' objectives and team scores [axis, allies].
            let obj_probe = m.respawn.as_ref().and_then(|_| sv.test_obj_state());
            let obj_scores =
                (sv.level_mut()).map_or([0, 0], |l| l.rt.with_host(|h, _| h.team_scores));
            let sab = match last_obj.as_ref() {
                Some(Cod4Objectives::Bomb(g)) if gametype == "sab" => Some(super::SabState::of(g)),
                _ => None,
            };
            let level = sv.level()?;
            if tick % 20 == 19 || tick + 1 == ticks {
                let errs = level.rt.aborts();
                for e in errs.get(errors_seen..).unwrap_or_default() {
                    // The thread's own numbers vary; the place does not.
                    *m.errors.entry(e.clone()).or_default() += 1;
                }
                errors_seen = errs.len().max(errors_seen);
            }
            let samples: Vec<super::ObjSample> = slots
                .iter()
                .filter_map(|&s| {
                    let ps = level.pm_state(s)?;
                    let (point, exposure, cover, guard, why, ways) = objinfo.get(&s)?.clone();
                    let team = state.get(&s)?.1.clone();
                    (ps.pm_type == 0
                        && ps.other_flags & vcod_cod4::pmove::POF_PLAYER != 0
                        && !level.rt.client_vitals(s).dead
                        && team != "none")
                        .then(|| super::ObjSample {
                            slot: s,
                            team,
                            at: ps.origin.into(),
                            point,
                            exposure,
                            cover,
                            guard,
                            ways,
                            why,
                        })
                })
                .collect();
            super::ObjSpread::feed(&mut m.obj, &samples, &mut trail);
            if super::lockstep() {
                let locks: Vec<super::LockBot> = (samples.iter())
                    .map(|x| super::LockBot {
                        slot: x.slot,
                        team: x.team.clone(),
                        key: arms.key(x.slot, &x.team, gametype == "dm", seed),
                        why: x.why,
                        escort: escorts.contains(&x.slot),
                    })
                    .collect();
                m.lockstep.step(tick, &locks);
            }
            if super::sights() {
                let sight: Vec<super::SightBot> = slots
                    .iter()
                    .filter_map(|&s| {
                        let ps = level.pm_state(s)?;
                        if ps.pm_type != 0
                            || ps.other_flags & vcod_cod4::pmove::POF_PLAYER == 0
                            || level.rt.client_vitals(s).dead
                        {
                            return None;
                        }
                        let team = &state.get(&s)?.1;
                        let [eye, chest] = sv.test_sight_pose(s)?;
                        let (target, recall, hearing) = *focus.get(&s)?;
                        Some(super::SightBot {
                            slot: s,
                            team: super::sight_team(team).into(),
                            key: arms.key(s, team, gametype == "dm", seed),
                            origin: ps.origin.into(),
                            eye,
                            chest,
                            view: ps.view_angles,
                            near_obj: super::near_objective(ps.origin.into(), objinfo.get(&s)?.0),
                            reach: super::step_reach(hearing),
                            target,
                            recall,
                            aimed: sv.test_bot_aimed(s),
                            why: objinfo.get(&s)?.4,
                            cues: super::sight_split().then(|| super::SightCues {
                                target: target.and_then(|t| Some(sv.test_sight_pose(t)?[1])),
                                board: (sv.test_board_read(s).into_iter())
                                    .map(|(at, _, age)| (at, age))
                                    .collect(),
                                enemy_from: sv.test_enemy_from(s),
                                watched: sv.test_post_watched(s),
                            }),
                        })
                    })
                    .collect();
                m.onsets.step(tick, &sight, |a, b| sv.test_sight_line(a, b));
            }
            for &slot in &slots {
                let Some(ps) = level.pm_state(slot) else {
                    continue;
                };
                // A follower is sent the followed client's playerstate.
                let playing = ps.pm_type == 0
                    && ps.other_flags & vcod_cod4::pmove::POF_PLAYER != 0
                    && !level.rt.client_vitals(slot).dead;
                let at: [f32; 3] = ps.origin.into();
                let clip = clip_of(level, slot);
                if let (Some((was, w, c)), Some((w2, c2, bullet))) = (last.get(&slot), clip)
                    && playing
                {
                    if *w == w2 && c2 < *c && bullet {
                        m.rounds += (c - c2) as u32;
                    }
                    let d = (glam::Vec3::from(at) - glam::Vec3::from(*was))
                        .truncate()
                        .length();
                    if d < 200.0 {
                        m.travelled += f64::from(d);
                    }
                }
                if let Some((w, c, _)) = clip {
                    last.insert(slot, (at, w, c));
                }
                let ladder = ps.pm_flags & vcod_cod4::pmove::pmf::LADDER != 0;
                let engaged = state.get(&slot).is_some_and(|s| s.2);
                let path = state.get(&slot).is_some_and(|s| s.3);
                let view = sv.test_bot_view(slot).filter(|_| playing);
                m.view.step(
                    slot,
                    view.map(|angles| super::ViewTick {
                        angles,
                        at,
                        engaged,
                        ladder,
                        path,
                    }),
                );
                let footing = ps.ground_entity_num != vcod_cod4::pmove::ENTITYNUM_NONE
                    || ps.pm_flags & vcod_cod4::pmove::pmf::LADDER != 0;
                if playing && footing {
                    grounded.insert(slot, at);
                }
                let h = hist.entry(slot).or_default();
                if !playing {
                    h.clear();
                    continue;
                }
                m.playing += 1;
                lv.2 += 1;
                // 1.7's key starts a sprint and is up while it runs: the
                // playerstate says whether the run tick sprinted.
                let sprinting = ps.pm_flags & vcod_cod4::pmove::pmf::SPRINTING != 0;
                m.sprint.add(runs.get(&slot).map(|_| sprinting));
                let mantle = ps.pm_flags & vcod_cod4::pmove::pmf::MANTLE != 0;
                if mantle && !mantling.get(&slot).copied().unwrap_or(false) {
                    m.mantles += 1;
                }
                mantling.insert(slot, mantle);
                if ps.pm_flags & vcod_cod4::pmove::pmf::LADDER != 0 {
                    m.ladder += 1;
                }
                // A body the script froze (`freezeControls`, a round's end)
                // holds still by the rules, not by a stall.
                let frozen = ps.pm_flags & vcod_cod4::pmove::pmf::FROZEN != 0;
                h.push_back((at, frozen || state.get(&slot).is_some_and(|s| s.0)));
                if h.len() > WINDOW {
                    h.pop_front();
                }
                if h.len() == WINDOW {
                    let here = glam::Vec3::from(at);
                    let still = h
                        .iter()
                        .all(|(o, _)| glam::Vec3::from(*o).distance(here) < RADIUS);
                    if still {
                        if h.iter().any(|(_, e)| *e) {
                            m.held += 1;
                        } else {
                            m.stalled += 1;
                            if stall_log && tick % 20 == 0 {
                                // The nearest teammate: where it stands, how
                                // far and how fast (a queue behind a guard).
                                let team = state.get(&slot).map(|s| s.1.clone());
                                let mate = slots
                                    .iter()
                                    .filter(|&&o| {
                                        o != slot && state.get(&o).map(|s| &s.1) == team.as_ref()
                                    })
                                    .filter_map(|&o| Some((o, level.pm_state(o)?)))
                                    .map(|(o, p)| {
                                        (
                                            o,
                                            p.origin.distance(ps.origin),
                                            p.origin,
                                            p.velocity.length(),
                                        )
                                    })
                                    .min_by(|a, b| a.1.total_cmp(&b.1));
                                eprintln!(
                                    "STALL {map} seed {seed} tick {tick} slot {slot} team {} at {:.0?} pmf {:#x} gnd {} vel {:.0?} mantle {:?} mate {:.0?}",
                                    team.as_deref().unwrap_or("?"),
                                    at,
                                    ps.pm_flags,
                                    ps.ground_entity_num,
                                    ps.velocity,
                                    ps.mantle,
                                    mate
                                );
                            }
                        }
                    }
                }
            }
            if let Some(d) = m.digest.as_mut() {
                d.cod4(level, &slots, tick);
            }
            let log = level.rt.script_log();
            for l in log.get(seen..).unwrap_or_default() {
                let f: Vec<&str> = l.trim_end().split(';').collect();
                match f[0] {
                    "A" if f.len() >= 6 => {
                        *m.actions.entry(f[5].to_string()).or_default() += 1;
                    }
                    "D" if f.len() >= 13 && f[6] != "-1" && f[6] != f[2] => {
                        m.hits += 1;
                        m.frag_hits += u32::from(f[9] == FRAG);
                    }
                    "K" if f.len() >= 13 => {
                        m.deaths += 1;
                        if let (Some(sd), Ok(v)) = (m.sd.as_mut(), f[2].parse()) {
                            sd.died(v);
                        }
                        // The `K;` lines leave the teams empty: the bot's own.
                        if let (Some(r), Some(s)) = (
                            m.respawn.as_mut(),
                            f[2].parse::<usize>().ok().and_then(|v| state.get(&v)),
                        ) {
                            r.died(&s.1);
                        }
                        if f[6] == "-1" || f[6] == f[2] {
                            let slot = f[2].parse::<usize>().ok();
                            let start = slot.and_then(|n| grounded.remove(&n));
                            let died = slot
                                .and_then(|n| level.pm_state(n))
                                .map(|ps| ps.origin.into());
                            m.suicide(f[11], start, died);
                        } else {
                            let team = f[6]
                                .parse::<usize>()
                                .ok()
                                .and_then(|a| state.get(&a))
                                .map_or("none", |s| s.1.as_str());
                            *m.kills.entry(team.to_string()).or_default() += 1;
                            m.hits += 1;
                            m.frag_hits += u32::from(f[9] == FRAG);
                            m.frag_kills += u32::from(f[9] == FRAG);
                            lv.3 += 1;
                        }
                        if verbose {
                            m.log.push(format!("tick {tick} {}", l.trim_end()));
                        }
                    }
                    _ => {}
                }
            }
            seen = log.len();
            if let Some(r) = m.respawn.as_mut() {
                let bots: Vec<super::RespawnBot> = (slots.iter())
                    .filter_map(|&s| {
                        let ps = level.pm_state(s)?;
                        Some(super::RespawnBot {
                            slot: s,
                            team: super::team_index(&state.get(&s)?.1)?,
                            playing: ps.pm_type == 0
                                && ps.other_flags & vcod_cod4::pmove::POF_PLAYER != 0
                                && !level.rt.client_vitals(s).dead,
                            why: objinfo.get(&s).map_or("none", |i| i.4),
                            at: ps.origin.into(),
                        })
                    })
                    .collect();
                r.step(tick, &bots, obj_probe.as_ref(), sab, obj_scores);
            }
            if let Some(sd) = m.sd.as_mut() {
                let bodies: Vec<super::SdBody> = (slots.iter())
                    .filter_map(|&s| {
                        let ps = level.pm_state(s)?;
                        Some(super::SdBody {
                            slot: s,
                            team: super::sd_side(&state.get(&s)?.1)?,
                            alive: ps.pm_type <= vcod_cod4::pmove::pm_type::NORMAL_LINKED
                                && ps.other_flags & vcod_cod4::pmove::POF_PLAYER != 0
                                && !level.rt.client_vitals(s).dead,
                            at: ps.origin.into(),
                            why: objinfo.get(&s).map_or("none", |i| i.4),
                            step: sv.test_step_look(s),
                            went: sv.test_retake_went(s),
                        })
                    })
                    .collect();
                sd.step(tick, sd_probe.as_ref(), &bodies, |s, p| {
                    sv.test_line_to(s, p)
                });
                sd.heard(&sv.test_heard_steps());
            }
        }
        close(&mut m, lv, ticks);
        sd_round(&mut m, round_base, round_end);
        count_round(&mut m, round_base, round_end, &round_attackers);
        m.throws = sv
            .bots_mut()
            .map_or(0, |b| b.bots().values().map(|b| b.throws()).sum());
        (m.mounts, m.throw_backs) = sv.bots_mut().map_or((0, 0), |b| b.gun_counts());
        if let Some(b) = sv.bots_mut() {
            super::ObjSpread::add_cues(&mut m.obj, b.cue_tally());
        }
        if let Some(st) = &stats {
            st.print(map, gametype, seed, sv.test_route_plans());
        }
        if !crowd.is_empty() {
            let playing = crowd
                .iter()
                .filter(|ob| {
                    ob.parser
                        .snapshots
                        .last()
                        .is_some_and(|s| s.ps.get("pm_type") == Some(0))
                })
                .count();
            eprintln!(
                "{map} seed {seed}: observers {} playing {playing}",
                crowd.len()
            );
        }
        Some(m)
    }

    #[cfg(test)]
    mod tests {
        /// A `MOD_FALLING` death counts as a suicide and a fall, spotted at
        /// the last footing or else where the body lies; any other means
        /// is a suicide alone. Each is tallied by its means.
        #[test]
        fn a_cod4_fall_counts_as_a_fall_with_its_spot() {
            let mut m = super::Cod4Match::default();
            m.suicide(
                "MOD_FALLING",
                Some([1.0, 2.0, 3.0]),
                Some([1.0, 2.0, -500.0]),
            );
            m.suicide("MOD_FALLING", None, Some([4.0, 5.0, 6.0]));
            m.suicide("MOD_SUICIDE", None, Some([7.0, 8.0, 9.0]));
            assert_eq!((m.suicides, m.falls.deaths), (3, 2));
            assert_eq!(
                m.falls.spots,
                vec![([1.0, 2.0, 3.0], true), ([4.0, 5.0, 6.0], false)]
            );
            assert_eq!(m.suicide_means["MOD_FALLING"], 2);
            assert_eq!(m.suicide_means["MOD_SUICIDE"], 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ObjSample, ObjSpread, parse_args};
    use std::collections::{BTreeMap, HashMap, VecDeque};

    fn parse(args: &[&str]) -> Result<super::Args, String> {
        parse_args(args.iter().map(|s| s.to_string()))
    }

    /// A turn over 30 degrees of yaw or 20 of pitch in a live tick is a
    /// snap, across the wrap too; a respawn or a teleport starts afresh, and a low look
    /// counts only with no target and off a ladder.
    #[test]
    fn snaps_count_a_30_degree_tick() {
        let mut v = super::View::default();
        let live = |angles, at, engaged, ladder, path| {
            Some(super::ViewTick {
                angles,
                at,
                engaged,
                ladder,
                path,
            })
        };
        let tick =
            |v: &mut super::View, a: [f32; 3]| v.step(3, live(a, [0.0; 3], false, false, false));
        tick(&mut v, [0.0, 170.0, 0.0]);
        tick(&mut v, [0.0, 199.0, 0.0]);
        assert_eq!(v.snaps, 0, "29 degrees is a turn");
        tick(&mut v, [0.0, -129.0, 0.0]);
        assert_eq!(v.snaps, 1, "32 degrees across the wrap");
        tick(&mut v, [350.0, -129.0, 0.0]);
        tick(&mut v, [11.0, -129.0, 0.0]);
        assert_eq!(v.snaps, 2, "pitch 350 to 11 is 21 degrees");
        v.step(3, None);
        tick(&mut v, [0.0, 90.0, 0.0]);
        assert_eq!(v.snaps, 2, "a respawn's first tick");
        v.step(3, live([45.0, 90.0, 0.0], [0.0; 3], true, false, false));
        v.step(3, live([45.0, 90.0, 0.0], [0.0; 3], false, true, false));
        assert_eq!(v.low, 0, "a target or a ladder");
        tick(&mut v, [45.0, 90.0, 0.0]);
        assert_eq!((v.snaps, v.low, v.ticks), (3, 1, 9));
        v.step(
            3,
            live([45.0, 0.0, 0.0], [200.0, 0.0, 0.0], false, false, false),
        );
        assert_eq!(
            v.snaps, 3,
            "a round's restart puts the bot back at its spawn"
        );
        v.step(
            3,
            live([45.0, 60.0, 0.0], [200.0, 0.0, 0.0], false, false, true),
        );
        assert_eq!((v.snaps, v.path_snaps), (4, 1), "a snap on the path's view");
        // 4 snaps in 11 ticks of 50 ms, 1 of them the path's.
        assert_eq!(
            v.line(),
            "view snaps 436.36 per bot-minute low-look 27.27% path 109.09 other 327.27"
        );
    }

    #[test]
    fn an_unknown_key_stops_the_run_with_the_table() {
        let e = parse(&["1", "TICK=2000"]).err().expect("TICK is no knob");
        assert!(e.starts_with("unknown key TICK"), "{e}");
        assert!(e.contains("TICKS"), "{e}");
    }

    #[test]
    fn a_bad_value_stops_the_run() {
        for bad in [
            "TICKS=abc",
            "GAME=cod3",
            "SPIKE_MS=abc",
            "RESTART=x",
            "COVER=some",
        ] {
            assert!(parse(&[bad]).is_err(), "{bad}");
        }
    }

    /// The share counts only run ticks: a held sprint off one (a flight
    /// with an enemy in view) and a tick that is no run add nothing.
    #[test]
    fn sprint_counts_held_ticks_of_run_ticks() {
        let mut s = super::Sprint::default();
        for x in [Some(true), Some(false), Some(true), None, Some(false)] {
            s.add(x);
        }
        assert_eq!((s.held, s.run), (2, 4));
        assert_eq!(s.line(), "sprint 50.0% of 4 run ticks");
        assert_eq!(
            super::Sprint::default().line(),
            "sprint 0.0% of 0 run ticks"
        );
    }

    #[test]
    fn skill_knobs_take_decimal_levels() {
        assert!(parse(&["AXIS_SKILL=1.25", "ALLIES_SKILL=2.75", "SKILLS=0.5,2.75,3"]).is_ok());
        for bad in [
            "AXIS_SKILL=3.5",
            "AXIS_SKILL=-1",
            "AXIS_SKILL=abc",
            "SKILLS=1,3.5",
            "SKILLS=0.5,abc",
        ] {
            let e = parse(&[bad])
                .err()
                .unwrap_or_else(|| panic!("{bad} parsed"));
            assert!(
                e.starts_with(bad.split_once(',').map_or(bad, |_| "SKILLS")),
                "{e}"
            );
            assert!(e.contains(bad.split_once('=').unwrap().1), "{e}");
        }
    }

    #[test]
    fn a_decimal_level_keys_its_own_total() {
        use vcod_server::bots::{format_level, parse_level};
        let mut totals: BTreeMap<String, u32> = BTreeMap::new();
        for l in ["1.5", "1", "1.0", "1.5"] {
            *totals
                .entry(format_level(parse_level(l).unwrap()))
                .or_default() += 1;
        }
        assert_eq!(totals, BTreeMap::from([("1".into(), 2), ("1.5".into(), 2)]));
    }

    #[test]
    fn a_restart_with_no_win_since_the_last_ends_a_drawn_round() {
        let mut r = super::Rounds::default();
        assert!(!r.new_id(0x10, 0x11), "the match's start");
        assert!(r.new_id(0x11, 0x12), "a round with no W;");
        r.over = true;
        assert!(!r.new_id(0x12, 0x13), "a round won");
        assert!(!r.new_id(0x13, 0x21), "a map load");
        assert!(!r.new_id(0x21, 0x22), "the next map's match start");
        assert!(r.new_id(0x22, 0x23), "its first round drawn");
    }

    #[test]
    fn a_cod4_round_goes_to_the_side_whose_score_rose_more() {
        use super::cod4::round_winner;
        assert_eq!(round_winner([0, 0], [1, 0]), "axis");
        assert_eq!(round_winner([2, 1], [2, 2]), "allies");
        assert_eq!(round_winner([2, 2], [2, 2]), "draw");
        assert_eq!(round_winner([0, 0], [40, 40]), "draw", "a tied war");
    }

    /// `STEPS=`, `EYES=`, `FOLLOW=` and `QUIET=` are on unless set (a new
    /// brain hears steps, spots by angle, size and motion, follows and walks
    /// in quietly). Given, CoD2's and CoD4's
    /// bots take `EYES=` and `FOLLOW=` by side: `alt` takes axis on an odd
    /// seed, and an even slot is allies' in `dm`.
    #[test]
    fn steps_eyes_and_follow_turn_their_arms_on() {
        use super::{ARMS, Arm, FEATURES, KNOBS, MatchArms};
        use std::collections::BTreeMap;
        use vcod_server::bots::Bot;
        for (k, f, default) in [
            ("STEPS", "steps", "all"),
            ("EYES", "eyes", "all"),
            ("FOLLOW", "follow", "all"),
        ] {
            let i = ARMS.iter().position(|a| *a == k).unwrap();
            assert_eq!(FEATURES[i], f);
            assert!(KNOBS.iter().any(|n| n.0 == k && n.1 == default));
            assert!(parse(&[&format!("{k}=all")]).is_ok() && parse(&[&format!("{k}=alt")]).is_ok());
        }
        assert!(Bot::new("axis", true, 1).steps, "steps on by default");
        assert!(Bot::new("axis", true, 1).eyes, "eyes on by default");
        assert!(Bot::new("axis", true, 1).follow, "follow on by default");
        assert!(Bot::new("axis", true, 1).quiet, "quiet on by default");
        // CoD1: the arm `Opts::arms` holds, applied once given.
        let all = Arm::given(Some("all")).unwrap();
        assert!(["axis", "allies", "none"].iter().all(|t| all.on(t, 1)));
        assert!(Arm::given(None).is_none(), "unset: no bot is touched");
        // CoD2 and CoD4: the same map of brains under either server.
        let bots = || -> BTreeMap<usize, Bot> {
            BTreeMap::from([
                (1, Bot::new("axis", true, 1)),
                (2, Bot::new("allies", true, 2)),
            ])
        };
        let arms = |kv: &'static [(&str, &str)]| {
            MatchArms::read(move |k| kv.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string()))
        };
        let flags = |b: &BTreeMap<usize, Bot>| b.values().map(|b| b.eyes).collect::<Vec<_>>();
        let mut b = bots();
        arms(&[]).apply(b.iter_mut(), false, 1);
        assert_eq!(flags(&b), [true; 2], "on unless set");
        arms(&[("EYES", "none")]).apply(b.iter_mut(), false, 1);
        assert_eq!(flags(&b), [false; 2]);
        arms(&[("EYES", "1")]).apply(b.iter_mut(), false, 1);
        assert_eq!(flags(&b), [true; 2]);
        let mut b = bots();
        arms(&[("STEPS", "none"), ("EYES", "alt")]).apply(b.iter_mut(), false, 3);
        assert_eq!(flags(&b), [true, false], "axis on an odd seed");
        assert!(b.values().all(|b| b.steps), "`STEPS=` is not an off arm");
        let mut b = bots();
        arms(&[("EYES", "allies")]).apply(b.iter_mut(), true, 3);
        assert_eq!(flags(&b), [false, true], "dm: an even slot is allies'");
        let follows = |b: &BTreeMap<usize, Bot>| b.values().map(|b| b.follow).collect::<Vec<_>>();
        let mut b = bots();
        arms(&[]).apply(b.iter_mut(), false, 1);
        assert_eq!(follows(&b), [true; 2], "`FOLLOW=` on unless set");
        arms(&[("FOLLOW", "none")]).apply(b.iter_mut(), false, 1);
        assert_eq!(follows(&b), [false; 2]);
    }

    /// CoD2's and CoD4's `sight` keys equal CoD1's arm keys (`Opts::arm`
    /// over its arms read as `Arm::parse` reads them) with `STEPS=`, `EYES=` or
    /// both one-sided, and with another arm one-sided beside them; with
    /// none one-sided they are the team.
    #[test]
    fn every_engine_keys_sight_lines_alike() {
        use super::{ARMS, Arm, FEATURES, MatchArms, arm_key, arm_side};
        let cases: [&[(&str, &str)]; 5] = [
            &[("STEPS", "alt")],
            &[("EYES", "axis")],
            &[("STEPS", "alt"), ("EYES", "alt")],
            &[("STEPS", "allies"), ("EYES", "axis")],
            &[("WATCH", "alt"), ("EYES", "alt")],
        ];
        for kv in cases {
            let value = |k: &str| kv.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
            let cod1 = ARMS.map(|k| Arm::read(k, value(k).as_deref()));
            let keys = MatchArms::read(value);
            for (slot, team, dm) in [
                (1, "axis", false),
                (2, "allies", false),
                (3, "x", true),
                (4, "x", true),
            ] {
                for seed in [1, 2] {
                    let side = arm_side(&slot.to_string(), team, dm);
                    assert_eq!(
                        keys.key(slot, team, dm, seed),
                        arm_key(FEATURES.into_iter().zip(cod1), side, seed),
                        "{kv:?} slot {slot} seed {seed}"
                    );
                }
            }
        }
        let keys = MatchArms::read(|k| (k == "STEPS").then(|| "all".into()));
        assert_eq!(keys.key(1, "axis", false, 1), "axis");
        assert_eq!(keys.key(1, "x", true, 1), "dm");
        // The strings the alt runs read.
        let alt = MatchArms::read(|k| ["STEPS", "EYES"].contains(&k).then(|| "alt".into()));
        assert_eq!(alt.key(1, "axis", false, 1), "steps+eyes");
        assert_eq!(alt.key(2, "allies", false, 1), "control");
    }

    #[test]
    fn seeds_and_knobs_split() {
        let a = parse(&["3", "TICKS=600", "5", "COVER=alt"]).unwrap();
        assert_eq!(a.seeds, [3, 5]);
        assert_eq!(a.given["TICKS"], "600");
        assert!(parse(&["x"]).is_err());
    }

    fn sample(slot: usize, team: &str, at: [f32; 3]) -> ObjSample {
        ObjSample {
            slot,
            team: team.to_string(),
            at,
            point: None,
            exposure: None,
            cover: false,
            guard: None,
            ways: Vec::new(),
            why: "",
        }
    }

    /// Two axis guards 8 apart share a node, a third 24 off is close to
    /// them; one of them dead the tick after died off its post.
    #[test]
    fn guards_count_shared_posts_and_deaths() {
        let (mut out, mut on_post) = (BTreeMap::new(), HashMap::new());
        let post = |s: usize, at: Option<[f32; 3]>| (s, "axis".to_string(), at);
        let posts = [
            post(1, Some([0.0; 3])),
            post(2, Some([8.0, 0.0, 0.0])),
            post(3, Some([0.0, 24.0, 0.0])),
            post(4, None),
        ];
        ObjSpread::feed_guards(&mut out, &posts, &[], &mut on_post);
        assert_eq!(out["axis"].guards, [3, 2, 3, 0]);
        ObjSpread::feed_guards(&mut out, &posts[1..], &[1, 4], &mut on_post);
        assert_eq!(out["axis"].guards, [5, 2, 5, 1]);
    }

    #[test]
    fn walked_counts_distance_near_the_objective_per_minute() {
        // One bot near its point moves 10 units a tick for 20 ticks (1 s at 20 Hz).
        let mut out = BTreeMap::new();
        let mut trail: HashMap<usize, VecDeque<[f32; 3]>> = HashMap::new();
        for i in 0..=20 {
            let mut x = sample(1, "axis", [10.0 * i as f32, 0.0, 0.0]);
            x.point = Some([0.0, 0.0, 0.0]);
            ObjSpread::feed(&mut out, &[x], &mut trail);
        }
        assert!((out["axis"].walked_per_min() - 12000.0).abs() < 1.0);
    }

    /// One tick of a defender on the origin with a way in 700 out on -x, and
    /// an enemy at `at`.
    fn tick(
        out: &mut BTreeMap<String, ObjSpread>,
        trail: &mut HashMap<usize, VecDeque<[f32; 3]>>,
        at: [f32; 3],
    ) {
        let mut d = sample(1, "axis", [0.0; 3]);
        d.point = Some([0.0; 3]);
        d.guard = Some([0.0; 3]);
        d.ways = vec![[-700.0, 0.0, 0.0]];
        ObjSpread::feed(out, &[d, sample(2, "allies", at)], trail);
    }

    /// An enemy walking in along -x..0 at height `y`, 30 units a tick.
    fn walk_in(y: f32) -> (u64, u64) {
        let (mut out, mut trail) = (BTreeMap::new(), HashMap::new());
        for i in 0..30 {
            tick(&mut out, &mut trail, [-800.0 + 30.0 * i as f32, y, 0.0]);
        }
        let o = &out["axis"];
        (o.arrivals, o.recalled)
    }

    #[test]
    fn an_arrival_through_a_way_in_counts_for_recall() {
        // Crosses the 700 ring at (-710, 150): 150 from the way in.
        assert_eq!(walk_in(150.0), (1, 1));
    }

    #[test]
    fn an_arrival_off_the_ways_in_misses_recall() {
        // Crosses the ring at (-680, 250): 250 from the way in.
        assert_eq!(walk_in(250.0), (1, 0));
    }
    /// A bot of `team` and tally `key` on the floor at `at`, eye and chest
    /// 60 up, facing +x, with no target.
    fn sighted(slot: usize, team: &str, key: &str, at: [f32; 3]) -> super::SightBot {
        super::SightBot {
            slot,
            team: team.into(),
            key: key.into(),
            origin: at,
            eye: [at[0], at[1], at[2] + 60.0],
            chest: [at[0], at[1], at[2] + 60.0],
            view: [0.0; 3],
            near_obj: false,
            reach: super::step_reach(1.0),
            target: None,
            recall: None,
            aimed: false,
            why: "",
            cues: None,
        }
    }

    /// Ticks of a pair, `from` to `to`: `a` stands at the origin, `b` at
    /// `at(tick)`, the line `open(tick)`; `edit` sets each bot's state.
    fn pair_run(
        o: &mut super::Onsets,
        ticks: std::ops::Range<usize>,
        at: impl Fn(usize) -> [f32; 3],
        open: impl Fn(usize) -> bool,
        edit: impl Fn(usize, &mut super::SightBot, &mut super::SightBot),
    ) {
        for t in ticks {
            let mut a = sighted(0, "axis", "k", [0.0; 3]);
            let mut b = sighted(1, "allies", "k", at(t));
            edit(t, &mut a, &mut b);
            o.step(t, &[a, b], |_, _| open(t));
        }
    }

    fn still_at(x: f32) -> impl Fn(usize) -> [f32; 3] {
        move |_| [x, 0.0, 0.0]
    }

    /// `b` walking along y, 10 units a tick (200 a second), at 300 out.
    fn walking(t: usize) -> [f32; 3] {
        [300.0, 10.0 * t as f32, 0.0]
    }

    #[test]
    fn an_onset_needs_60_ticks_of_closed_line() {
        let mut o = super::Onsets::default();
        pair_run(&mut o, 0..80, still_at(300.0), |t| t >= 40, |_, _, _| {});
        assert_eq!(o.lines["k"].looks, 0, "closed 40 ticks");
        let mut o = super::Onsets::default();
        pair_run(&mut o, 0..80, still_at(300.0), |t| t >= 60, |_, _, _| {});
        assert_eq!(o.lines["k"].looks, 2, "closed 60 ticks: both look");
    }

    #[test]
    fn a_repeek_on_a_held_target_is_no_onset() {
        for hold in [0, 1] {
            let mut o = super::Onsets::default();
            let edit = |_: usize, a: &mut super::SightBot, _: &mut super::SightBot| match hold {
                0 => a.target = Some(1),
                _ => a.recall = Some(1),
            };
            pair_run(&mut o, 0..80, still_at(300.0), |t| t >= 60, edit);
            assert_eq!(
                o.lines["k"].looks, 0,
                "held as target (0) or recall (1): {hold}"
            );
        }
    }

    #[test]
    fn entering_range_with_an_open_line_is_an_onset() {
        // The line is open throughout; `b` walks in 20 a tick from `from`.
        let looks = |from: usize| {
            let mut o = super::Onsets::default();
            let at = |t: usize| [2000.0 - 20.0 * t.saturating_sub(from) as f32, 0.0, 0.0];
            pair_run(&mut o, 0..120, at, |_| true, |_, _, _| {});
            o.lines["k"].looks
        };
        assert_eq!(looks(60), 2, "out of range 85 ticks");
        assert_eq!(looks(20), 0, "out of range 45 ticks");
    }

    #[test]
    fn pre_aimed_counts_onsets_within_20_degrees() {
        let looks = |yaw: f32| {
            let mut o = super::Onsets::default();
            let edit = |_: usize, a: &mut super::SightBot, _: &mut super::SightBot| {
                a.view = [0.0, yaw, 0.0];
                a.near_obj = true;
            };
            pair_run(&mut o, 0..80, still_at(300.0), |t| t >= 60, edit);
            o.lines["k"].clone()
        };
        let near = looks(15.0);
        // `b` faces +x, away from `a`: only `a` can be pre-aimed.
        assert_eq!((near.looks, near.pre), (2, 1));
        assert_eq!((near.near_looks, near.near_pre), (1, 1));
        assert_eq!(looks(25.0).pre, 0);
    }

    #[test]
    fn near_onsets_split_by_hearing_range() {
        let run = |x: f32| {
            let mut o = super::Onsets::default();
            let edit = |_: usize, a: &mut super::SightBot, b: &mut super::SightBot| {
                a.near_obj = true;
                b.near_obj = true;
                b.reach = super::step_reach(1.5);
            };
            pair_run(&mut o, 0..80, still_at(x), |t| t >= 60, edit);
            o.lines["k"].clone()
        };
        // `a` hears to 450 and looks at `b`; `b` hears to 675 and looks away.
        for (x, inside) in [(300.0, 2), (500.0, 1), (700.0, 0)] {
            let l = run(x);
            assert_eq!((l.near_looks, l.in_looks), (2, inside), "at {x}");
        }
        assert_eq!(
            run(500.0).range_line(),
            "sight near in range pre-aimed 0.0% of 1 out of range 100.0% of 1"
        );
    }

    #[test]
    fn first_sight_credits_the_stiller_side() {
        let spot = |after: usize| {
            let mut o = super::Onsets::default();
            let edit = move |t: usize, a: &mut super::SightBot, _: &mut super::SightBot| {
                if t >= 60 + after {
                    a.target = Some(1);
                }
            };
            pair_run(&mut o, 0..90, walking, |t| t >= 60, edit);
            let l = &o.lines["k"];
            (l.spots, l.stiller_first, l.ties)
        };
        assert_eq!(spot(4), (1, 1, 0), "the standing bot spots first");
        // The mover spots first instead.
        let mut o = super::Onsets::default();
        let edit = |t: usize, _: &mut super::SightBot, b: &mut super::SightBot| {
            if t >= 64 {
                b.target = Some(0);
            }
        };
        pair_run(&mut o, 0..90, walking, |t| t >= 60, edit);
        let l = &o.lines["k"];
        assert_eq!((l.spots, l.stiller_first), (1, 0));
        // Speeds 100 and 110 a second: no stiller, no count.
        let mut o = super::Onsets::default();
        let slow = |_: usize| [300.0, 0.0, 0.0];
        for t in 0..90 {
            let mut a = sighted(0, "axis", "k", [0.0, 5.5 * t as f32, 0.0]);
            let b = sighted(1, "allies", "k", [slow(t)[0], 5.0 * t as f32, 0.0]);
            if t >= 64 {
                a.target = Some(1);
            }
            o.step(t, &[a, b], |_, _| t >= 60);
        }
        let l = &o.lines["k"];
        assert_eq!((l.looks, l.spots, l.ties), (2, 0, 0));
    }

    #[test]
    fn a_same_tick_spot_is_a_tie() {
        let mut o = super::Onsets::default();
        let edit = |t: usize, a: &mut super::SightBot, b: &mut super::SightBot| {
            if t >= 64 {
                a.target = Some(1);
                b.target = Some(0);
            }
        };
        pair_run(&mut o, 0..90, walking, |t| t >= 60, edit);
        let l = &o.lines["k"];
        assert_eq!((l.spots, l.stiller_first, l.ties), (0, 0, 1));
    }

    #[test]
    fn the_aim_delay_runs_from_the_onset_to_each_first_aimed_tick() {
        let mut o = super::Onsets::default();
        let edit = |t: usize, a: &mut super::SightBot, b: &mut super::SightBot| {
            // An aim with no target on the other does not count.
            (a.target, a.aimed) = (Some(1).filter(|_| t >= 66), t >= 62);
            (b.target, b.aimed) = (Some(0).filter(|_| t >= 62), t >= 70);
        };
        pair_run(&mut o, 0..90, walking, |t| t >= 60, edit);
        let l = &o.lines["k"];
        assert_eq!((&l.delay_stiller, &l.delay_mover), (&vec![6], &vec![10]));
    }

    #[test]
    fn a_missed_sight_counts_after_40_open_ticks() {
        let run = |edit: fn(usize, &mut super::SightBot, &mut super::SightBot),
                   open: fn(usize) -> bool,
                   at: f32| {
            let mut o = super::Onsets::default();
            pair_run(&mut o, 0..120, still_at(at), open, edit);
            let l = &o.lines["k"];
            (l.close, l.missed)
        };
        let open = |t: usize| t >= 60;
        assert_eq!(run(|_, _, _| {}, open, 300.0), (2, 2), "nobody looks");
        assert_eq!(run(|_, _, _| {}, open, 700.0), (0, 0), "past 600");
        let spotted = |t: usize, a: &mut super::SightBot, _: &mut super::SightBot| {
            a.target = (t >= 80).then_some(1);
        };
        assert_eq!(run(spotted, open, 300.0), (2, 0), "a target 20 ticks in");
        let late = |t: usize, a: &mut super::SightBot, _: &mut super::SightBot| {
            a.target = (t >= 104).then_some(1);
        };
        assert_eq!(run(late, open, 300.0), (2, 2), "a target after the 40");
        assert_eq!(
            run(|_, _, _| {}, |t| (60..90).contains(&t), 300.0),
            (2, 0),
            "the line shuts at 30"
        );
    }

    #[test]
    fn lines_split_by_arm_key() {
        let mut o = super::Onsets::default();
        for t in 0..80 {
            let mut a = sighted(0, "axis", "STEPS", [0.0; 3]);
            a.view = [0.0, 0.0, 0.0];
            let b = sighted(1, "allies", "control", [300.0, 0.0, 0.0]);
            o.step(t, &[a, b], |_, _| t >= 60);
        }
        assert_eq!(o.lines.len(), 2);
        // Each looker counts to its own arm; `a` looks along +x at `b`.
        assert_eq!((o.lines["STEPS"].looks, o.lines["STEPS"].pre), (1, 1));
        assert_eq!((o.lines["control"].looks, o.lines["control"].pre), (1, 0));
        assert_eq!(
            o.lines["control"].line(),
            "sight pre-aimed 0.0% of 1 near 0.0% of 0 first-sight stiller 0.0% of 0 ties 0 aim-delay stiller 0 mover 0 missed 0.0% of 1"
        );
    }

    #[test]
    fn a_pair_on_one_team_or_a_dead_bot_is_no_pair() {
        let mut o = super::Onsets::default();
        for t in 0..80 {
            let a = sighted(0, "axis", "k", [0.0; 3]);
            let b = sighted(1, "axis", "k", [300.0, 0.0, 0.0]);
            o.step(t, &[a, b], |_, _| t >= 60);
        }
        assert_eq!(o.lines["k"].looks, 0);
        // Everyone is a foe in a free-for-all.
        let mut o = super::Onsets::default();
        for t in 0..80 {
            let a = sighted(0, "none", "k", [0.0; 3]);
            let b = sighted(1, "none", "k", [300.0, 0.0, 0.0]);
            o.step(t, &[a, b], |_, _| t >= 60);
        }
        assert_eq!(o.lines["k"].looks, 2);
        // A bot gone for a tick (dead) is back as a fresh life: no onset for 60 ticks.
        let mut o = super::Onsets::default();
        for t in 0..100 {
            let a = sighted(0, "axis", "k", [0.0; 3]);
            let b = sighted(1, "allies", "k", [300.0, 0.0, 0.0]);
            let bots = if t == 50 { vec![a] } else { vec![a, b] };
            o.step(t, &bots, |_, _| t >= 40 && t != 50);
        }
        assert_eq!(o.lines["k"].looks, 0);
    }
    #[test]
    fn a_first_target_after_60_ticks_counts_in_no_first_sight() {
        let spot = |at: usize| {
            let mut o = super::Onsets::default();
            let edit = move |t: usize, a: &mut super::SightBot, _: &mut super::SightBot| {
                a.target = (t >= at).then_some(1);
            };
            pair_run(&mut o, 0..140, walking, |t| t >= 60, edit);
            let l = &o.lines["k"];
            (l.spots, l.stiller_first, l.ties)
        };
        assert_eq!(spot(120), (1, 1, 0), "60 ticks after the onset");
        assert_eq!(spot(122), (0, 0, 0), "62 ticks after it");
        // A same-tick spot that late is no tie either.
        let mut o = super::Onsets::default();
        let edit = |t: usize, a: &mut super::SightBot, b: &mut super::SightBot| {
            if t >= 122 {
                a.target = Some(1);
                b.target = Some(0);
            }
        };
        pair_run(&mut o, 0..140, walking, |t| t >= 60, edit);
        assert_eq!(o.lines["k"].ties, 0);
    }

    #[test]
    fn a_tie_goes_to_the_stiller_side_s_key() {
        let mut o = super::Onsets::default();
        for t in 0..90 {
            // Slot 0 walks along y, slot 1 stands: the stiller is the higher slot.
            let mut a = sighted(0, "axis", "walker", walking(t));
            let mut b = sighted(1, "allies", "stander", [0.0; 3]);
            if t >= 64 {
                a.target = Some(1);
                b.target = Some(0);
            }
            o.step(t, &[a, b], |_, _| t >= 60);
        }
        assert_eq!(o.lines["stander"].ties, 1);
        assert_eq!(o.lines["walker"].ties, 0);
    }

    #[test]
    fn pre_aimed_reads_the_pitch_sign_down_positive() {
        // `to`'s chest is 100 below `me`'s eye at 300 out: 18 degrees down.
        let me = |pitch: f32| {
            let mut m = sighted(0, "axis", "k", [0.0; 3]);
            m.view = [pitch, 0.0, 0.0];
            m
        };
        let mut to = sighted(1, "allies", "k", [300.0, 0.0, 0.0]);
        to.chest = [300.0, 0.0, -40.0];
        assert!(super::pre_aimed(&me(10.0), &to), "looking down 10");
        assert!(!super::pre_aimed(&me(-10.0), &to), "looking up 10");
    }

    /// Ticks 0..140 of `axis` bots in `slots`, each labelled `roam` until
    /// `at(slot)`'s tick and `to` from it; a slot in `late` appears at its tick.
    fn lock_run(
        slots: &[usize],
        late: &[(usize, usize)],
        escorts: &[usize],
        switch: impl Fn(usize) -> (usize, &'static str, &'static str),
    ) -> super::Lockstep {
        let mut l = super::Lockstep::default();
        for t in 0..140 {
            let bots: Vec<super::LockBot> = slots
                .iter()
                .filter(|s| late.iter().all(|(l, at)| l != *s || t >= *at))
                .map(|&slot| {
                    let (at, from, to) = switch(slot);
                    super::LockBot {
                        slot,
                        team: "axis".into(),
                        key: "k".into(),
                        why: if t >= at { to } else { from },
                        escort: escorts.contains(&slot),
                    }
                })
                .collect();
            l.step(t, &bots);
        }
        l
    }

    #[test]
    fn three_teammates_switching_together_is_lockstep() {
        let at = |s: usize| match s {
            1 => 100,
            3 => 104,
            _ => 109,
        };
        let l = lock_run(&[1, 3, 5], &[], &[], |s| (at(s), "roam", "patrol"));
        assert_eq!(l.counts()["k"], [3, 3]);
        let at = |s: usize| match s {
            1 => 100,
            3 => 104,
            _ => 115,
        };
        let l = lock_run(&[1, 3, 5], &[], &[], |s| (at(s), "roam", "patrol"));
        assert_eq!(l.counts()["k"], [3, 0]);
    }

    #[test]
    fn an_escort_neither_changes_in_lockstep_nor_makes_a_partner() {
        let l = lock_run(&[1, 3, 5], &[], &[5], |s| (100 + s, "roam", "patrol"));
        assert_eq!(l.counts()["k"], [2, 0]);
        assert!(l.changes.iter().all(|c| c.slot != 5));
    }

    #[test]
    fn lockstep_is_tallied_per_team_under_one_key() {
        let mut l = super::Lockstep::default();
        for t in 0..200 {
            let bots: Vec<super::LockBot> = [
                (1, "axis"),
                (3, "axis"),
                (5, "axis"),
                (2, "allies"),
                (4, "allies"),
                (6, "allies"),
            ]
            .into_iter()
            .map(|(slot, team)| super::LockBot {
                slot,
                team: team.into(),
                key: "control".into(),
                // axis switch together, allies 30 ticks apart or more
                why: if t >= 100 + if team == "axis" { 0 } else { slot * 15 } {
                    "patrol"
                } else {
                    "roam"
                },
                escort: false,
            })
            .collect();
            l.step(t, &bots);
        }
        assert_eq!(l.counts()["control"], [6, 3]);
        assert_eq!(l.team_counts()["axis"], [3, 3]);
        assert_eq!(l.team_counts()["allies"], [3, 0]);
    }

    #[test]
    fn a_change_after_spawn_is_not_counted() {
        let l = lock_run(&[1, 3, 5], &[(5, 80)], &[], |_| (100, "roam", "patrol"));
        assert_eq!(l.counts()["k"], [2, 0]);
        let born: Vec<usize> = l.changes.iter().map(|c| c.slot).collect();
        assert!(!born.contains(&5));
    }

    #[test]
    fn reactions_and_corner_peeks_are_not_changes() {
        let l = lock_run(&[1, 3, 5], &[], &[], |s| {
            let (at, to) = (100 + s, if s == 1 { "post a corner" } else { "enemy" });
            (at, if s == 1 { "corner out" } else { "roam" }, to)
        });
        assert!(l.counts().is_empty());
    }
}

#[cfg(test)]
mod sd_roles {
    use super::{SdBody, SdCounts, SdRoles, StepSrc};
    use vcod_server::bots::SdProbe;

    const AXIS: i32 = 1;
    const ALLIES: i32 = 2;
    const SITE: [f32; 3] = [0.0, 0.0, 0.0];

    /// An `sd` frame with axis attacking, the site at the origin and the
    /// bomb, if down, at `bomb`.
    fn probe(attackers: i32, bomb: Option<[f32; 3]>, held: &[usize]) -> SdProbe {
        SdProbe {
            attackers,
            bomb: bomb.map(|b| (b, [b[0], b[1], b[2] + 8.0])),
            held: held.to_vec(),
            sites: if bomb.is_some() { vec![] } else { vec![SITE] },
            ..Default::default()
        }
    }

    fn body(slot: usize, team: &'static str, at: [f32; 3]) -> SdBody {
        SdBody {
            slot,
            team,
            alive: true,
            at,
            why: "none",
            step: None,
            went: false,
        }
    }

    /// Slots 1 and 2 axis, 3 and 4 allies, all far from the site.
    fn bodies() -> Vec<SdBody> {
        vec![
            body(1, "axis", [2000.0, 0.0, 0.0]),
            body(2, "axis", [2000.0, 100.0, 0.0]),
            body(3, "allies", [-2000.0, 0.0, 0.0]),
            body(4, "allies", [-2000.0, 100.0, 0.0]),
        ]
    }

    fn team_key(t: &str) -> String {
        t.to_string()
    }

    fn no_line(_: usize, _: [f32; 3]) -> bool {
        false
    }

    /// The match's lines whose key and role match.
    fn line(r: &SdRoles, key: &str, what: &str) -> String {
        let lines = r.lines("mp_x", 1);
        let head = format!("mp_x seed 1 {key}: sd {what} ");
        (lines.iter().find(|l| l.starts_with(&head)))
            .unwrap_or_else(|| panic!("no {head:?} in {lines:#?}"))
            .clone()
    }

    #[test]
    fn deaths_before_the_plant_stop_at_the_plant() {
        let mut r = SdRoles::new(false);
        let b = bodies();
        r.step(0, Some(&probe(AXIS, None, &[])), &b, no_line);
        r.died(1);
        r.step(10, Some(&probe(AXIS, None, &[])), &b, no_line);
        r.died(2);
        r.step(20, Some(&probe(AXIS, Some([0.0; 3]), &[])), &b, no_line);
        r.died(1);
        r.step(30, Some(&probe(AXIS, Some([0.0; 3]), &[])), &b, no_line);
        r.won("axis");
        r.restart(false, team_key);
        assert_eq!(
            line(&r, "axis", "attack"),
            "mp_x seed 1 axis: sd attack rounds 1 won 1 plants 1 planter-deaths 0 deaths-before-plant 2 planted-won 1 of 1 heard-steps 0"
        );
    }

    #[test]
    fn a_round_with_no_plant_counts_every_attacker_death() {
        let mut r = SdRoles::new(false);
        let b = bodies();
        for (t, slot) in [(0, 1), (40, 2), (80, 3)] {
            r.step(t, Some(&probe(AXIS, None, &[])), &b, no_line);
            r.died(slot);
        }
        r.won("allies");
        r.restart(false, team_key);
        assert!(
            line(&r, "axis", "attack").contains(
                " won 0 plants 0 planter-deaths 0 deaths-before-plant 2 planted-won 0 of 0"
            )
        );
        assert!(
            line(&r, "allies", "defend")
                .starts_with("mp_x seed 1 allies: sd defend rounds 1 won 1 ")
        );
    }

    #[test]
    fn a_planter_killed_while_held_is_a_planter_death() {
        let mut r = SdRoles::new(false);
        let mut b = bodies();
        b[0].at = SITE;
        b[1].at = [100.0, 0.0, 0.0];
        // Slot 1 is held planting; slot 2 walks in.
        r.step(0, Some(&probe(AXIS, None, &[1])), &b, no_line);
        r.died(1);
        r.died(2);
        r.won("allies");
        r.restart(false, team_key);
        assert!(line(&r, "axis", "attack").contains(" planter-deaths 1 deaths-before-plant 2 "));
        // A defender held at the bomb is a defuser.
        let mut r = SdRoles::new(false);
        r.step(0, Some(&probe(AXIS, Some(SITE), &[3])), &b, no_line);
        r.died(3);
        r.died(4);
        r.won("axis");
        r.restart(false, team_key);
        assert!(line(&r, "allies", "defend").contains(" defuses 0 defuser-deaths 1 "));
    }

    #[test]
    fn planted_won_counts_only_planted_rounds() {
        let mut r = SdRoles::new(false);
        let b = bodies();
        // Planted, defused; planted, blown; no plant, the defenders win.
        for (bomb, defused, winner) in [
            (true, true, "allies"),
            (true, false, "axis"),
            (false, false, "allies"),
        ] {
            r.step(0, Some(&probe(AXIS, None, &[])), &b, no_line);
            if bomb {
                r.step(10, Some(&probe(AXIS, Some(SITE), &[])), &b, no_line);
            }
            if defused {
                r.defused();
            }
            r.won(winner);
            r.restart(false, team_key);
        }
        assert_eq!(
            line(&r, "axis", "attack"),
            "mp_x seed 1 axis: sd attack rounds 3 won 1 plants 2 planter-deaths 0 deaths-before-plant 0 planted-won 1 of 2 heard-steps 0"
        );
        assert_eq!(
            line(&r, "allies", "defend"),
            "mp_x seed 1 allies: sd defend rounds 3 won 2 defuses 1 defuser-deaths 0 planted-won 1 of 2 first-in -"
        );
    }

    #[test]
    fn first_in_is_the_median_ms_to_300_units() {
        let mut r = SdRoles::new(false);
        // A defender 299 units off the bomb 0, 20 and 60 ticks after the plant.
        for wait in [0, 20, 60] {
            let mut b = bodies();
            r.step(0, Some(&probe(AXIS, Some(SITE), &[])), &b, no_line);
            b[2].at = [301.0, 0.0, 0.0];
            r.step(wait, Some(&probe(AXIS, Some(SITE), &[])), &b, no_line);
            b[2].at = [299.0, 0.0, 0.0];
            r.step(wait + 1, Some(&probe(AXIS, Some(SITE), &[])), &b, no_line);
            r.won("axis");
            r.restart(false, team_key);
        }
        assert!(line(&r, "allies", "defend").ends_with(" first-in 1050"));
    }

    #[test]
    fn roles_follow_the_attackers_at_round_end() {
        let mut r = SdRoles::new(false);
        let b = bodies();
        r.step(0, Some(&probe(AXIS, None, &[])), &b, no_line);
        r.won("axis");
        r.restart(false, team_key);
        // CoD4 switches sides: the round is allies' attack whatever it began as.
        r.step(0, Some(&probe(AXIS, None, &[])), &b, no_line);
        r.step(10, Some(&probe(ALLIES, None, &[])), &b, no_line);
        r.died(3);
        r.won("allies");
        r.restart(false, team_key);
        assert!(line(&r, "axis", "attack").contains("rounds 1 won 1 "));
        assert!(
            line(&r, "allies", "attack")
                .contains("rounds 1 won 1 plants 0 planter-deaths 0 deaths-before-plant 1 ")
        );
        assert!(line(&r, "axis", "defend").contains("rounds 1 won 0 "));
        assert!(line(&r, "allies", "defend").contains("rounds 1 won 0 "));
        // A restart with no win line and no draw is the pre-match: no round.
        let mut r = SdRoles::new(false);
        r.step(0, Some(&probe(AXIS, None, &[])), &b, no_line);
        r.restart(false, team_key);
        assert!(r.lines("mp_x", 1).is_empty());
    }

    #[test]
    fn bomb_line_needs_400_units_and_a_line() {
        let run = |at: [f32; 3], line: bool, sights: bool| {
            let mut r = SdRoles::new(sights);
            let mut b = bodies();
            b[0].at = at;
            b[1].alive = false;
            for t in [0, 5, 10] {
                r.step(t, Some(&probe(AXIS, Some(SITE), &[])), &b, |s, aim| {
                    assert_eq!((s, aim), (1, [0.0, 0.0, 8.0]));
                    line
                });
            }
            r.won("axis");
            r.restart(false, team_key);
            (r.lines("mp_x", 1).into_iter())
                .find(|l| l.contains(": sd bomb-line "))
                .map(|l| l.rsplit_once(": ").unwrap().1.to_string())
        };
        assert_eq!(
            run([400.0, 0.0, 0.0], true, true).as_deref(),
            Some("sd bomb-line 100.0% of 2")
        );
        assert_eq!(
            run([399.0, 0.0, 0.0], true, true).as_deref(),
            Some("sd bomb-line 0.0% of 2")
        );
        assert_eq!(
            run([400.0, 0.0, 0.0], false, true).as_deref(),
            Some("sd bomb-line 0.0% of 2")
        );
        assert_eq!(run([400.0, 0.0, 0.0], true, false), None, "SIGHTS=0");
    }

    /// The S&D arms parse as arms. `RETAKE=`, `PLANT=` and `PUSH=` are on
    /// unless set (a new brain retakes, covers a plant and pushes), as is
    /// `QUIET=`; `none` turns an on arm off on CoD2 and CoD4, and a
    /// `PUSH=` part's `0` its part with `PUSH=` unset.
    #[test]
    fn the_sd_arms_parse_and_take_their_defaults() {
        use super::{ARMS, FEATURES, KNOBS, MatchArms, parse_args};
        use vcod_server::bots::Bot;
        let parse = |a: &str| parse_args(std::iter::once(a.to_string()));
        for (k, default) in [
            ("RETAKE", "all"),
            ("PLANT", "all"),
            ("PUSH", "all"),
            ("QUIET", "all"),
        ] {
            let i = ARMS.iter().position(|a| *a == k).unwrap();
            assert_eq!(FEATURES[i], k.to_lowercase());
            assert!(KNOBS.iter().any(|n| n.0 == k && n.1 == default), "{k}");
            for v in ["all", "none", "axis", "allies", "alt", "0", "1"] {
                assert!(parse(&format!("{k}={v}")).is_ok(), "{k}={v}");
            }
            assert!(parse(&format!("{k}=on")).is_err());
        }
        for k in ["PUSH_ENTRY", "PUSH_AIM"] {
            assert!(KNOBS.iter().any(|n| n.0 == k), "{k}");
            assert!(parse(&format!("{k}=0")).is_ok() && parse(&format!("{k}=1")).is_ok());
            assert!(!ARMS.contains(&k));
        }
        // On both sides, an arm keys no line.
        let arms = MatchArms::read(|k| (k == "RETAKE").then(|| "all".into()));
        assert_eq!(arms.key(1, "axis", false, 1), "axis");
        let flags = |b: &Bot| (b.retake, b.plant_watch, b.push, b.push_aim);
        let mut b = std::collections::BTreeMap::from([(1, Bot::new("axis", true, 1))]);
        assert_eq!(flags(&b[&1]), (true, true, true, true), "on by default");
        MatchArms::read(|_| None).apply(b.iter_mut(), false, 1);
        assert_eq!(flags(&b[&1]), (true, true, true, true), "on unless set");
        let aim_off = MatchArms::read(|k| (k == "PUSH_AIM").then(|| "0".into()));
        aim_off.apply(b.iter_mut(), false, 1);
        assert_eq!(flags(&b[&1]), (true, true, true, false), "a part alone");
        let none = |ks: &[&str]| MatchArms::read(|k| ks.contains(&k).then(|| "none".into()));
        none(&["RETAKE", "PLANT", "PUSH"]).apply(b.iter_mut(), false, 1);
        assert_eq!(flags(&b[&1]), (false, false, false, true));
    }

    /// A planted round whose deal found no bomb-line post counts once.
    #[test]
    fn no_bomb_line_counts_once_a_planted_round() {
        let mut r = SdRoles::new(false);
        let b = bodies();
        let lined = |bomb_line| SdProbe {
            bomb_line,
            ..probe(AXIS, Some(SITE), &[])
        };
        // A planted round whose deal found none counts once.
        r.step(0, Some(&probe(AXIS, None, &[])), &b, no_line);
        for t in 1..4 {
            r.step(t, Some(&lined(Some(false))), &b, no_line);
        }
        r.won("axis");
        r.restart(false, team_key);
        // A round with no plant counts no stale search from the last one.
        let stale = SdProbe {
            bomb_line: Some(false),
            ..probe(AXIS, None, &[])
        };
        r.step(10, Some(&stale), &b, no_line);
        r.won("axis");
        r.restart(false, team_key);
        r.step(20, Some(&lined(Some(true))), &b, no_line);
        r.won("axis");
        r.restart(false, team_key);
        assert_eq!(
            line(&r, "axis", "plant-guard"),
            "mp_x seed 1 axis: sd plant-guard plants 2 no-bomb-line 1"
        );
    }

    #[test]
    fn gather_and_retake_are_not_goals() {
        assert!(!super::is_goal("gather") && !super::is_goal("retake"));
        assert!(super::is_goal("objective"));
    }

    #[test]
    fn the_counter_lines_keep_their_format() {
        let c = SdCounts {
            rounds: 7,
            plants: 3,
            no_bomb_line: 1,
            lives: 12,
            staged: 4,
            step_near: 9,
            gathers: 5,
            gather_deaths: 2,
            frags: 6,
            dealt: 8,
            started: 7,
            dropped: 1,
            why: std::array::from_fn(|i| i as u32 + 1),
            go: [[1, 0], [2, 1], [3, 2], [4, 3], [0, 0]],
            wait: [5000, 2],
            alive: [[0, 0], [1, 0], [2, 1], [3, 2], [0, 0], [0, 0]],
            src: Default::default(),
        };
        assert_eq!(
            c.retake_line(),
            "sd retake gathers 5 gather-deaths 2 frags 6"
        );
        assert_eq!(
            c.retake_frag_line(),
            "sd retake-frag dealt 8 started 7 dropped 1"
        );
        assert_eq!(
            c.plant_guard_line(),
            "sd plant-guard plants 3 no-bomb-line 1"
        );
        assert_eq!(c.push_line(), "sd push lives 12 staged 4");
        assert_eq!(c.step_looks_line(), "sd step-looks near 9 rounds 7");
        assert_eq!(
            c.retake_why_line(),
            "sd retake-why died 1 dropped 2 go 3 far 4 lead 5 other 6 objective 7 \
             away 8 fight 9 range 10 busy 11 rest 12 lob 13 starts 14 no-point 15 left 16"
        );
        assert_eq!(
            c.retake_go_line(),
            "sd retake-go none 1 0 once 2 1 all 3 2 capped 4 3 late 0 0 wait 5000 of 2"
        );
        assert_eq!(
            c.planted_alive_line(),
            "sd planted-alive 0 0 0 1 1 0 2 2 1 3 3 2 4 0 0 5 0 0"
        );
    }

    /// One round of `b`'s frames, axis attacking, the bomb down from
    /// `plant` on; axis wins it.
    fn round(r: &mut SdRoles, frames: &[Vec<SdBody>], plant: Option<usize>) {
        for (t, b) in frames.iter().enumerate() {
            let bomb = plant.filter(|p| t >= *p).map(|_| SITE);
            r.step(t, Some(&probe(AXIS, bomb, &[])), b, no_line);
        }
        r.won("axis");
        r.restart(false, team_key);
    }

    /// `bodies()` with slot `slot` changed by `f`.
    fn with(slot: usize, f: impl Fn(&mut SdBody)) -> Vec<SdBody> {
        let mut b = bodies();
        b.iter_mut().filter(|b| b.slot == slot).for_each(f);
        b
    }

    fn counts(r: &SdRoles, key: &str, what: &str) -> String {
        line(r, key, what).rsplit_once(": ").unwrap().1.to_string()
    }

    #[test]
    fn an_attacker_life_near_a_site_counts_once_and_staged_in_either_order() {
        let near = |b: &mut SdBody| b.at = [599.0, 0.0, 0.0];
        let wait = |b: &mut SdBody| b.why = "entry wait";
        let both = |b: &mut SdBody| {
            near(b);
            wait(b);
        };
        let dead = |b: &mut SdBody| b.alive = false;
        let mut r = SdRoles::new(false);
        // Near, then staged; the same life near again counts no new life.
        round(
            &mut r,
            &[bodies(), with(1, near), with(1, both), with(1, near)],
            None,
        );
        assert_eq!(counts(&r, "axis", "push"), "sd push lives 1 staged 1");
        // Staged far off, then near: staged once.
        round(&mut r, &[with(1, wait), with(1, both)], None);
        assert_eq!(counts(&r, "axis", "push"), "sd push lives 2 staged 2");
        // 600 units is not near; a defender near is no attacker life.
        round(
            &mut r,
            &[with(1, |b| b.at = [600.0, 0.0, 0.0]), with(3, near)],
            None,
        );
        assert_eq!(counts(&r, "axis", "push"), "sd push lives 2 staged 2");
        // Dead and alive again is a new life: near counts again, staged
        // starts over.
        round(&mut r, &[with(1, both), with(1, dead), with(1, near)], None);
        assert_eq!(counts(&r, "axis", "push"), "sd push lives 4 staged 3");
    }

    #[test]
    fn a_step_look_counts_when_it_starts_near_a_site() {
        let look = |at: [f32; 3]| move |b: &mut SdBody| b.step = Some(at);
        let mut r = SdRoles::new(false);
        // A look held over two frames starts once; one 600 units off is far.
        let held = with(3, look([500.0, 0.0, 0.0]));
        round(&mut r, &[bodies(), held.clone(), held], None);
        round(&mut r, &[with(3, look([600.0, 0.0, 0.0]))], None);
        // An attacker's look is no defender's.
        round(&mut r, &[with(1, look(SITE))], None);
        assert_eq!(
            counts(&r, "axis", "step-looks"),
            "sd step-looks near 1 rounds 3"
        );
        // After the plant the probe's sites are empty: the round keeps the
        // last list, so a look at the site still counts.
        round(&mut r, &[bodies(), bodies(), with(4, look(SITE))], Some(1));
        assert_eq!(
            counts(&r, "axis", "step-looks"),
            "sd step-looks near 2 rounds 4"
        );
    }

    #[test]
    fn a_gather_counts_once_a_life_and_its_death_while_gathering() {
        let gather = |b: &mut SdBody| b.why = "gather";
        let mut r = SdRoles::new(false);
        let frames = [bodies(), with(3, gather), with(3, gather)];
        for (t, b) in frames.iter().enumerate() {
            r.step(t, Some(&probe(AXIS, None, &[])), b, no_line);
        }
        r.died(3);
        r.died(4);
        let back = with(3, |b| b.alive = false);
        r.step(3, Some(&probe(AXIS, None, &[])), &back, no_line);
        r.step(4, Some(&probe(AXIS, None, &[])), &with(3, gather), no_line);
        r.won("axis");
        r.restart(false, team_key);
        assert_eq!(
            counts(&r, "allies", "retake"),
            "sd retake gathers 2 gather-deaths 1 frags 0"
        );
    }

    #[test]
    fn a_gather_death_counts_under_a_fight_label_until_the_go() {
        let why = |w: &'static str| move |b: &mut SdBody| b.why = w;
        let went = |b: &mut SdBody| (b.why, b.went) = ("enemy", true);
        let mut r = SdRoles::new(false);
        let p = probe(AXIS, None, &[]);
        // Slot 3 gathers, then fights: its death still counts.
        r.step(0, Some(&p), &with(3, why("gather")), no_line);
        r.step(1, Some(&p), &with(3, why("enemy")), no_line);
        r.died(3);
        // Slot 4 gathers, then its side goes: its death does not count, nor
        // one after its `retake` label.
        r.step(2, Some(&p), &with(4, why("gather")), no_line);
        r.step(3, Some(&p), &with(4, went), no_line);
        r.died(4);
        r.step(4, Some(&p), &with(4, |b| b.alive = false), no_line);
        r.step(5, Some(&p), &with(4, why("gather")), no_line);
        r.step(6, Some(&p), &with(4, why("retake")), no_line);
        r.died(4);
        r.won("axis");
        r.restart(false, team_key);
        assert_eq!(
            counts(&r, "allies", "retake"),
            "sd retake gathers 3 gather-deaths 1 frags 0"
        );
    }

    #[test]
    fn heard_steps_count_attackers_near_a_site_before_the_plant() {
        let mut r = SdRoles::new(false);
        let b = bodies();
        r.step(0, Some(&probe(AXIS, None, &[])), &b, no_line);
        // An attacker 599 units off the site, one at 600, a defender at it.
        let n = StepSrc::default();
        r.heard(&[
            (1, [599.0, 0.0, 0.0], n),
            (2, [600.0, 0.0, 0.0], n),
            (3, SITE, n),
        ]);
        r.heard(&[(2, [0.0, 10.0, 0.0], n)]);
        r.step(1, Some(&probe(AXIS, Some(SITE), &[])), &b, no_line);
        r.heard(&[(1, SITE, n)]);
        r.won("axis");
        r.restart(false, team_key);
        assert!(line(&r, "axis", "attack").ends_with(" heard-steps 2"));
    }

    /// A heard step is classed by the first term that held its source's
    /// quiet stretch shut, counted alone when no other did, or as open by
    /// its crouch.
    #[test]
    fn heard_steps_split_by_what_held_the_quiet_stretch_shut() {
        let mut r = SdRoles::new(false);
        r.step(0, Some(&probe(AXIS, None, &[])), &bodies(), no_line);
        let src = |shut: u16, crouched: bool, heard: bool| StepSrc {
            attacker: true,
            shut,
            crouched,
            heard,
        };
        let (fight, after, loud) = (1 << 2, 1 << 3, 1 << 4);
        r.heard(&[
            (1, SITE, src(fight | loud, false, false)),
            (1, SITE, src(after, false, false)),
            (2, SITE, src(0, false, true)),
            (2, SITE, src(0, true, false)),
            (2, SITE, StepSrc::default()),
        ]);
        r.won("axis");
        r.restart(false, team_key);
        assert_eq!(
            counts(&r, "axis", "step-src"),
            "sd step-src far 0 objective 0 fight 1 after-fight 1 loud 0 deaf 0 open-stand 1 open-crouch 1 none 1 heard-recall 1 heard-open 1"
        );
        assert_eq!(
            counts(&r, "axis", "step-only"),
            "sd step-only far 0 objective 0 fight 0 after-fight 1 loud 0 deaf 0"
        );
        assert_eq!(
            counts(&r, "axis", "step-free"),
            "sd step-free fight 1 no-fight 1"
        );
    }
}

#[cfg(test)]
mod sight_split {
    use super::{MatchArms, SightBot, SightCues, SplitCue, cue_angle, eyes_parts, parse_args};
    use std::collections::BTreeMap;
    use vcod_server::bots::Bot;

    #[test]
    fn the_eyes_part_knobs_parse_and_default_on() {
        let parse = |a: &str| parse_args(std::iter::once(a.to_string()));
        for k in super::EYES_PARTS {
            assert!(parse(&format!("{k}=0")).is_ok() && parse(&format!("{k}=1")).is_ok());
            assert!(parse(&format!("{k}=all")).is_err(), "{k}");
        }
        assert!(parse("BOARD_WRITE=1").is_ok());
        let given = eyes_parts(|k| (k == "EYES_LOOK").then(|| "0".into()));
        assert_eq!(given, [None, None, None, None, Some(false), None]);
        let p = Bot::new("axis", true, 1).eyes_parts.with(given);
        assert!(!p.look);
        assert!(p.spot && p.roll && p.sides && p.guard && p.switch);
        assert_eq!(eyes_parts(|_| None), [None; 6]);
    }

    /// With only `EYES_LOOK=0`, no off arm: the look goes off and every
    /// other part keeps the bot's own, as does the arm.
    #[test]
    fn the_eyes_parts_apply_only_where_given() {
        let mut own = Bot::new("axis", true, 1);
        (own.eyes_parts.spot, own.eyes_parts.guard) = (false, false);
        let mut bots = BTreeMap::from([(1, own)]);
        MatchArms::read(|k| (k == "EYES_LOOK").then(|| "0".into())).apply(
            bots.iter_mut(),
            false,
            1,
        );
        let p = bots[&1].eyes_parts;
        assert!(!p.look && !p.spot && !p.guard);
        assert!(p.roll && p.sides && p.switch);
        assert!(bots[&1].eyes, "no arm given: the bot's own, on");
    }

    fn bot(slot: usize, at: [f32; 3], target: Option<usize>, cues: Option<SightCues>) -> SightBot {
        SightBot {
            slot,
            team: "axis".into(),
            key: "k".into(),
            origin: at,
            eye: [at[0], at[1], at[2] + 60.0],
            chest: [at[0], at[1], at[2] + 40.0],
            view: [0.0; 3],
            near_obj: false,
            reach: 0.0,
            target,
            recall: None,
            aimed: false,
            why: "",
            cues,
        }
    }

    /// A point `r` out from the origin at the yaw `deg`, `z` up.
    fn polar(deg: f32, r: f32, z: f32) -> [f32; 3] {
        let (s, c) = deg.to_radians().sin_cos();
        [r * c, r * s, z]
    }

    #[test]
    fn the_split_cue_line_keeps_its_format() {
        let cues = SightCues {
            target: Some([800.0, 0.0, 60.0]),
            board: vec![
                (polar(10.0, 900.0, 0.0), 900),
                (polar(90.0, 500.0, 0.0), 100),
            ],
            enemy_from: None,
            watched: Some(polar(-45.0, 300.0, 30.0)),
        };
        let st = bot(1, [0.0; 3], Some(5), Some(cues));
        let mv = bot(2, [1000.0, 0.0, 0.0], None, None);
        assert_eq!(
            SplitCue::of(&st, &mv).line(),
            "split-cue fight 1 target-range 800 target-central 1 board-fresh 90 board-best 10 from - way 45"
        );
        let idle = bot(1, [0.0; 3], None, Some(SightCues::default()));
        assert_eq!(
            SplitCue::of(&idle, &mv).line(),
            "split-cue fight 0 target-range - target-central - board-fresh - board-best - from - way -"
        );
    }

    #[test]
    fn cue_angles_are_flat_and_folded() {
        let mover = polar(0.0, 1000.0, 0.0);
        let round = cue_angle([0.0; 3], mover, polar(200.0, 400.0, 900.0)).unwrap();
        assert!((round - 160.0).abs() < 1e-3, "{round}");
        let a = cue_angle([0.0; 3], polar(350.0, 10.0, 0.0), polar(20.0, 10.0, -50.0)).unwrap();
        assert!((a - 30.0).abs() < 1e-3, "{a}");
        assert_eq!(cue_angle([0.0; 3], mover, [0.0, 0.0, 300.0]), None);
    }
}

#[cfg(test)]
mod respawn {
    use super::{ObjHeld, Respawn, RespawnBot, RoamTally, SabState};
    use vcod_server::bots::ObjProbe;

    const AXIS: i32 = 1;
    const ALLIES: i32 = 2;

    fn bot(slot: usize, team: usize, playing: bool, why: &'static str) -> RespawnBot {
        RespawnBot {
            slot,
            team,
            playing,
            why,
            at: [0.0; 3],
        }
    }

    /// Respawn's lines keyed by team.
    fn lines(r: &Respawn) -> Vec<String> {
        r.lines("mp_x", 3, |t| t.to_string())
    }

    #[test]
    fn roam_share_counts_only_playing_ticks() {
        let mut r = RoamTally::default();
        for t in 0..10 {
            // Axis slot 1 roams while it plays, dead 4 ticks; allies slot 2
            // roams 3 ticks, then holds a post.
            r.step(
                t,
                &[
                    bot(
                        1,
                        0,
                        !(3..7).contains(&t),
                        if (3..7).contains(&t) { "stage" } else { "roam" },
                    ),
                    bot(2, 1, true, if t < 3 { "roam" } else { "post inner" }),
                ],
            );
        }
        assert_eq!((r.ticks, r.roam), ([6, 10], [6, 3]));
    }

    #[test]
    fn first_contact_is_the_median_from_spawn_to_enemy() {
        let mut r = RoamTally::default();
        // Slot 1's lives: contact 2 ticks in, then 6, then 4; a life with
        // none counts nothing. A second enemy tick in a life counts nothing.
        let mut tick = 0;
        for until in [Some(2), Some(6), None, Some(4)] {
            for i in 0..8 {
                let why = match until {
                    Some(u) if i >= u => "enemy",
                    _ => "roam",
                };
                r.step(tick, &[bot(1, 0, true, why)]);
                tick += 1;
            }
            r.step(tick, &[bot(1, 0, false, "stage")]);
            tick += 1;
        }
        assert_eq!(r.contact_ms[0], vec![100, 300, 200]);
        assert_eq!(r.first_contact(0), "200");
        assert_eq!(r.first_contact(1), "-");
    }

    #[test]
    fn zone_held_sums_over_live_zones() {
        // Two flags, one held 100 ticks by axis, one never live.
        let mut h = ObjHeld::default();
        let p = ObjProbe {
            zones: vec![AXIS],
            ..Default::default()
        };
        let bots = [bot(1, 0, true, "roam"), bot(2, 1, true, "roam")];
        for _ in 0..100 {
            h.step(Some(&p), None, &bots, [0, 0]);
        }
        assert_eq!((h.held, h.up), ([100, 0], 100));
        // A taker's ticks, of its side's playing ones.
        let p = ObjProbe {
            zones: vec![ALLIES, 0],
            takers: vec![2],
            ..Default::default()
        };
        h.step(Some(&p), None, &bots, [0, 0]);
        assert_eq!((h.held, h.up), ([100, 1], 102));
        assert_eq!((h.taker, h.playing), ([0, 1], [101, 101]));
    }

    #[test]
    fn a_zone_capture_counts_the_ticks_since_it_was_not_ours() {
        let mut h = ObjHeld::default();
        let zone = |owner: i32| ObjProbe {
            zones: vec![owner],
            ..Default::default()
        };
        let bots = [bot(1, 0, true, "roam"), bot(2, 1, true, "roam")];
        let mut run = |h: &mut ObjHeld, owner: i32, n: usize| {
            for _ in 0..n {
                h.step(Some(&zone(owner)), None, &bots, [0, 0]);
            }
        };
        // Neutral 30 ticks, axis takes it, holds 50, allies take it 20
        // ticks later.
        run(&mut h, 0, 30);
        run(&mut h, AXIS, 50);
        run(&mut h, 0, 20);
        run(&mut h, ALLIES, 10);
        assert_eq!((h.zone_caps, h.zone_wait), ([1, 1], [30, 100]));
        // A new level drops the waits under way, and a zone first seen
        // held counts no capture.
        run(&mut h, 0, 5);
        h.restart();
        run(&mut h, AXIS, 1);
        assert_eq!((h.zone_caps, h.zone_wait), ([1, 1], [30, 100]));
        run(&mut h, 0, 4);
        run(&mut h, AXIS, 1);
        assert_eq!((h.zone_caps, h.zone_wait), ([2, 1], [34, 100]));
        // So does a zone gone off the probe and back.
        h.step(Some(&ObjProbe::default()), None, &bots, [0, 0]);
        run(&mut h, ALLIES, 1);
        run(&mut h, AXIS, 1);
        assert_eq!((h.zone_caps, h.zone_wait), ([3, 1], [35, 100]));
    }

    #[test]
    fn a_capture_needs_the_carry_the_tick_before() {
        let mut h = ObjHeld::default();
        let flags = |axis_flag: (Option<usize>, bool), allies_flag| ObjProbe {
            flags: [axis_flag, allies_flag],
            ..Default::default()
        };
        // Axis slot 1 carries the allied flag two ticks, then scores: the
        // flag is home again on the capture's tick.
        h.step(Some(&flags((None, true), (None, true))), None, &[], [0, 0]);
        h.step(
            Some(&flags((None, true), (Some(1), false))),
            None,
            &[],
            [0, 0],
        );
        h.step(
            Some(&flags((None, true), (Some(1), false))),
            None,
            &[],
            [0, 0],
        );
        h.step(Some(&flags((None, true), (None, true))), None, &[], [1, 0]);
        // Allies' score rises with no carry before it: no capture.
        h.step(Some(&flags((None, true), (None, true))), None, &[], [1, 1]);
        assert_eq!(h.captures, [1, 0]);
        assert_eq!((h.carry, h.home, h.ticks), ([2, 0], [5, 3], 5));
        assert_eq!(h.drops, [0, 0]);
    }

    #[test]
    fn a_dropped_flag_picked_up_again_counts_its_wait() {
        let mut h = ObjHeld::default();
        let allied_flag = |f: (Option<usize>, bool)| ObjProbe {
            flags: [(None, true), f],
            ..Default::default()
        };
        let mut run = |h: &mut ObjHeld, f, n: usize| {
            for _ in 0..n {
                h.step(Some(&allied_flag(f)), None, &[], [0, 0]);
            }
        };
        // Axis slot 1 carries and falls; slot 2 picks it up 3 ticks later.
        run(&mut h, (Some(1), false), 2);
        run(&mut h, (None, false), 3);
        run(&mut h, (Some(2), false), 1);
        assert_eq!(
            (h.drops, h.repicks, h.repick_wait),
            ([1, 0], [1, 0], [3, 0])
        );
        // Dropped again and returned home: a drop with no pickup, and the
        // carry from home after it is no pickup either.
        run(&mut h, (None, false), 4);
        run(&mut h, (None, true), 2);
        run(&mut h, (Some(1), false), 1);
        assert_eq!(
            (h.drops, h.repicks, h.repick_wait),
            ([2, 0], [1, 0], [3, 0])
        );
        // A new level drops the wait under way.
        run(&mut h, (None, false), 1);
        h.restart();
        run(&mut h, (Some(1), false), 1);
        assert_eq!((h.drops, h.repicks), ([3, 0], [1, 0]));
    }

    #[test]
    fn sab_and_bas_counts_follow_the_planting_team() {
        let mut h = ObjHeld::default();
        let sab = |carrier, planted_by, exploded| SabState {
            carrier,
            planted_by,
            exploded,
        };
        let alive = [bot(1, 0, true, "roam"), bot(2, 1, true, "roam")];
        let one_dead = [bot(1, 0, false, "stage"), bot(2, 1, true, "roam")];
        // Axis slot 1 carries, plants, the bomb blows; then carries again
        // and dies with it; allies plant and axis defuses.
        for (s, bots) in [
            (sab(None, None, false), &alive),
            (sab(Some(1), None, false), &alive),
            (sab(None, Some(0), false), &alive),
            (sab(None, None, true), &alive),
            (sab(Some(1), None, false), &alive),
            (sab(None, None, false), &one_dead),
            (sab(Some(2), None, false), &alive),
            (sab(None, Some(1), false), &alive),
            (sab(None, None, false), &alive),
        ] {
            h.step(None, Some(s), bots, [0, 0]);
        }
        assert_eq!((h.plants, h.blown, h.defuses), ([1, 1], [1, 0], [1, 0]));
        assert_eq!(h.carrier_deaths, [1, 0]);

        // `bas`: allies breach and plant on an axis base, which blows;
        // axis plant on an allied one, which allies defuse.
        let mut h = ObjHeld::default();
        let bases = |b: [(i32, bool, bool, bool); 2]| ObjProbe {
            bases: b.to_vec(),
            ..Default::default()
        };
        for b in [
            [(AXIS, false, false, false), (ALLIES, false, false, false)],
            [(AXIS, true, false, false), (ALLIES, true, false, false)],
            [(AXIS, true, false, true), (ALLIES, true, false, true)],
            [(AXIS, true, true, false), (ALLIES, true, false, false)],
        ] {
            h.step(Some(&bases(b)), None, &alive, [0, 0]);
        }
        assert_eq!((h.breached, h.killed), ([1, 1], [0, 1]));
        assert_eq!((h.plants, h.defuses), ([1, 1], [0, 1]));
        // A round's restart rebuilds the bases: nothing counts.
        h.restart();
        h.step(
            Some(&bases([(AXIS, false, false, false); 2])),
            None,
            &alive,
            [0, 0],
        );
        assert_eq!((h.killed, h.defuses), ([0, 1], [0, 1]));
    }

    #[test]
    fn a_bas_room_counts_the_team_at_a_bare_base_and_at_its_own_charge() {
        let mut h = ObjHeld::default();
        let at = |slot, team, x, playing| RespawnBot {
            at: [x, 0.0, 0.0],
            ..bot(slot, team, playing, "roam")
        };
        // An axis base breached and bare at 0, an allied one with a charge
        // ticking at 5000; then the axis base killed.
        let probe = |killed| ObjProbe {
            bases: vec![(AXIS, true, killed, false), (ALLIES, true, false, true)],
            rooms: vec![[0.0; 3], [5000.0, 0.0, 0.0]],
            ..Default::default()
        };
        let bots = [
            // Allies: two in the bare axis base's room, one out of it, one
            // dead in it; one at its own charge.
            at(1, 1, 100.0, true),
            at(2, 1, -300.0, true),
            at(3, 1, 900.0, true),
            at(4, 1, 0.0, false),
            at(5, 1, 5100.0, true),
            // Axis: in its own bare base's room, which does not count.
            at(6, 0, 50.0, true),
        ];
        h.step(Some(&probe(false)), None, &bots, [0, 0]);
        h.step(Some(&probe(true)), None, &bots, [0, 0]);
        assert_eq!(
            (h.bas_open, h.open_near, h.open_cover),
            ([0, 1], [0, 2], [0, 1])
        );
        assert_eq!(
            (h.bas_ticking, h.ticking_near, h.ticking_cover),
            ([0, 2], [0, 2], [0, 0])
        );
    }

    #[test]
    fn deaths_count_suicides() {
        let mut r = Respawn::new("dom").unwrap();
        // A kill, a suicide and a fall of axis, one of allies; a spectator's
        // death counts nowhere.
        for t in ["axis", "axis", "axis", "allies", "spectator"] {
            r.died(t);
        }
        assert_eq!(r.deaths, [3, 1]);
    }

    /// The plan's arms parse as any arm; `DOMTAKE=`, `ROAM=` and `BASTAKE=`
    /// are on unless set to `none`.
    #[test]
    fn the_new_arms_parse_and_take_their_defaults() {
        use super::{ARMS, FEATURES, KNOBS, parse_args};
        let parse = |a: &str| parse_args(std::iter::once(a.to_string()));
        for k in ["ROAM", "DOMTAKE", "BASTAKE"] {
            let i = ARMS.iter().position(|a| *a == k).unwrap();
            assert_eq!(FEATURES[i], k.to_lowercase());
            assert!(KNOBS.iter().any(|n| n.0 == k && n.1 == "all"), "{k}");
            for v in ["all", "none", "axis", "allies", "alt", "0", "1"] {
                assert!(parse(&format!("{k}={v}")).is_ok(), "{k}={v}");
            }
            assert!(parse(&format!("{k}=on")).is_err());
        }
        // One-sided, an arm keys its side's lines; on both, the team does.
        let arms = super::MatchArms::read(|k| (k == "ROAM").then(|| "alt".into()));
        assert_eq!(arms.key(1, "axis", false, 1), "roam");
        assert_eq!(arms.key(1, "allies", false, 1), "control");
        let arms = super::MatchArms::read(|k| (k == "DOMTAKE").then(|| "all".into()));
        assert_eq!(arms.key(1, "axis", false, 1), "axis");
        // `DOMTAKE=`, `ROAM=` and `BASTAKE=` on unless set; `none` turns
        // each off.
        use vcod_server::bots::Bot;
        let mut b = std::collections::BTreeMap::from([(1, Bot::new("axis", true, 1))]);
        assert!(
            b[&1].dom_take && b[&1].roam_board && b[&1].bas_take,
            "on by default"
        );
        super::MatchArms::read(|_| None).apply(b.iter_mut(), false, 1);
        assert!(b[&1].roam_board && b[&1].bas_take, "on unless set");
        let none = super::MatchArms::read(|k| (k == "DOMTAKE").then(|| "none".into()));
        none.apply(b.iter_mut(), false, 1);
        assert!(!b[&1].dom_take);
        let none = super::MatchArms::read(|k| (k == "ROAM").then(|| "none".into()));
        none.apply(b.iter_mut(), false, 1);
        assert!(!b[&1].roam_board);
        let none = super::MatchArms::read(|k| (k == "BASTAKE").then(|| "none".into()));
        none.apply(b.iter_mut(), false, 1);
        assert!(!b[&1].bas_take);
    }

    #[test]
    fn the_respawn_lines_keep_their_format() {
        let mut r = Respawn::new("war").unwrap();
        r.roam.ticks = [1200, 1100];
        r.roam.roam = [300, 0];
        r.roam.contact_ms = [vec![4500], vec![]];
        r.deaths = [7, 9];
        assert_eq!(
            lines(&r),
            [
                "mp_x seed 3 axis: tdm ticks 1200 roam 300 first-contact 4500 deaths 7",
                "mp_x seed 3 allies: tdm ticks 1100 roam 0 first-contact - deaths 9",
            ]
        );
        let mut r = Respawn::new("koth").unwrap();
        r.obj.held = [40, 20];
        r.obj.up = 100;
        r.obj.taker = [5, 0];
        r.obj.playing = [500, 480];
        r.deaths = [2, 3];
        r.obj.zone_caps = [2, 0];
        r.obj.zone_wait = [70, 0];
        assert_eq!(
            lines(&r),
            [
                "mp_x seed 3 axis: zone held 40 of 100 takers 5 of 500 deaths 2",
                "mp_x seed 3 allies: zone held 20 of 100 takers 0 of 480 deaths 3",
                "mp_x seed 3 axis: zone captures 2 wait 70",
                "mp_x seed 3 allies: zone captures 0 wait 0",
            ]
        );
        let mut r = Respawn::new("ctf").unwrap();
        r.obj.carry = [30, 10];
        r.obj.ticks = 600;
        r.obj.captures = [1, 0];
        r.obj.home = [550, 400];
        r.obj.drops = [3, 0];
        r.obj.repicks = [2, 0];
        r.obj.repick_wait = [45, 0];
        r.obj.carry_near = [22, 4];
        assert_eq!(
            lines(&r)[1..],
            [
                "mp_x seed 3 allies: ctf carry 10 of 600 captures 0 home 400 deaths 0",
                "mp_x seed 3 axis: ctf drops 3 picked 2 wait 45 escorted 22",
                "mp_x seed 3 allies: ctf drops 0 picked 0 wait 0 escorted 4",
            ]
        );
        let mut r = Respawn::new("sab").unwrap();
        r.obj.plants = [2, 1];
        r.obj.blown = [1, 0];
        r.obj.defuses = [1, 1];
        r.obj.carrier_deaths = [3, 4];
        assert_eq!(
            lines(&r)[0],
            "mp_x seed 3 axis: sab plants 2 blown 1 defuses 1 carrier-deaths 3 deaths 0"
        );
        let mut r = Respawn::new("bas").unwrap();
        r.obj.breached = [2, 1];
        r.obj.killed = [1, 0];
        r.obj.plants = [2, 0];
        r.obj.defuses = [0, 1];
        assert_eq!(
            lines(&r)[0],
            "mp_x seed 3 axis: bas breached 2 killed 1 plants 2 defuses 0 deaths 0"
        );
        r.obj.bas_open = [300, 0];
        r.obj.open_near = [450, 0];
        r.obj.open_cover = [120, 0];
        r.obj.bas_ticking = [0, 200];
        r.obj.ticking_near = [0, 310];
        r.obj.ticking_cover = [0, 90];
        r.obj.taker = [40, 20];
        r.obj.playing = [500, 480];
        assert_eq!(
            lines(&r)[2..],
            [
                "mp_x seed 3 axis: bas room open 300 near 450 cover 120 ticking 0 near 0 cover 0 takers 40 of 500",
                "mp_x seed 3 allies: bas room open 0 near 0 cover 0 ticking 200 near 310 cover 90 takers 20 of 480",
            ]
        );
        let mut r = Respawn::new("sab").unwrap();
        r.obj.taker = [40, 0];
        r.obj.escort_near = [30, 0];
        r.obj.playing = [500, 480];
        r.obj.bomb_carry = [60, 5];
        r.obj.carry_escorted = [45, 1];
        r.obj.to_plant = [55, 0];
        assert_eq!(
            lines(&r)[2..],
            [
                "mp_x seed 3 axis: sab escort 40 near 30 of 500 carry 60 escorted 45 to-plant 55",
                "mp_x seed 3 allies: sab escort 0 near 0 of 480 carry 5 escorted 1 to-plant 0",
            ]
        );
        assert!(Respawn::new("sd").is_none() && Respawn::new("dm").is_none());
    }

    #[test]
    fn a_sab_escort_counts_by_the_carrier_and_a_plant_its_wait_from_the_pickup() {
        let mut h = ObjHeld::default();
        let sab = |carrier, planted_by| SabState {
            carrier,
            planted_by,
            exploded: false,
        };
        let at = |slot, team, x| RespawnBot {
            at: [x, 0.0, 0.0],
            ..bot(slot, team, true, "roam")
        };
        let escort = ObjProbe {
            takers: vec![3],
            ..Default::default()
        };
        // Axis slot 1 picks the bomb up on the second tick with slot 3 its
        // escort beside him, walks on with the escort fallen behind, and
        // plants on the fourth; allied slot 2 stands by the carrier.
        for (s, escort_x, probe) in [
            (sab(None, None), 300.0, None),
            (sab(Some(1), None), 300.0, Some(&escort)),
            (sab(Some(1), None), 900.0, Some(&escort)),
            (sab(None, Some(0)), 300.0, None),
        ] {
            let bots = [at(1, 0, 0.0), at(2, 1, 100.0), at(3, 0, escort_x)];
            h.step(probe, Some(s), &bots, [0, 0]);
        }
        assert_eq!((h.taker, h.escort_near), ([2, 0], [1, 0]));
        assert_eq!((h.bomb_carry, h.carry_escorted), ([2, 0], [1, 0]));
        assert_eq!((h.plants, h.to_plant), ([1, 0], [2, 0]));
        // A new level drops the pickup: the next plant waits from its own.
        h.step(None, Some(sab(Some(1), None)), &[at(1, 0, 0.0)], [0, 0]);
        h.restart();
        h.step(None, Some(sab(None, None)), &[at(1, 0, 0.0)], [0, 0]);
        h.step(None, Some(sab(None, Some(0))), &[at(1, 0, 0.0)], [0, 0]);
        assert_eq!((h.plants, h.to_plant), ([2, 0], [2, 0]));
    }

    #[test]
    fn a_ctf_carry_tick_is_escorted_by_a_playing_teammate_near_the_carrier() {
        let mut h = ObjHeld::default();
        let at = |slot, team, x| RespawnBot {
            at: [x, 0.0, 0.0],
            ..bot(slot, team, true, "roam")
        };
        // Axis slot 1 carries the allied flag; axis slot 3 walks off, allied
        // slot 2 stands beside him.
        let probe = ObjProbe {
            flags: [(None, true), (Some(1), false)],
            ..Default::default()
        };
        for far in [300.0, 900.0] {
            let bots = [at(1, 0, 0.0), at(2, 1, 100.0), at(3, 0, far)];
            h.step(Some(&probe), None, &bots, [0, 0]);
        }
        assert_eq!((h.carry, h.carry_near), ([2, 0], [1, 0]));
    }
}
