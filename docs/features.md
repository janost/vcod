# What vcod does, and what it doesn't

One client (`vcod`), one dedicated server (`vcod-server`), four Call of
Duty multiplayer games. Each game has its own page: what works, what's
still missing against retail, and what vcod adds that retail never had.

| Game | Patch | Protocol | Client | Server | Bots | Page |
|---|---|---|---|---|---|---|
| Call of Duty | 1.1, 1.5 | 1, 6 | Plays | Hosts | Yes | [features/cod1.md](features/cod1.md) |
| United Offensive | 1.51 | 22 | Plays, vehicles included | Hosts, vehicles included | Yes | [features/uo.md](features/uo.md) |
| Call of Duty 2 | 1.3 | 118 | Plays | Hosts | Yes | [features/cod2.md](features/cod2.md) |
| Call of Duty 4 | 1.7 | 6 | Plays (stock 1.7 servers, CoD4x ones without client authentication) | Hosts | Yes | [features/cod4.md](features/cod4.md) |

## What every game shares

### Picking the game

- Both binaries pick the game from the install: CoD2 by `main/iw_*.iwd`
  or `CoD2MP_s.exe`, CoD4 by `zone/` or `iw3mp.exe`, otherwise CoD1.
  `--game cod1|cod2|cod4` overrides it. United Offensive is CoD1 with
  `--mod-dir uo`.
- The client speaks the install's protocol and refuses another game's
  server. CoD1 1.1 and 1.5 switch to each other when refused.
- `COD_DIR` or `--game-dir` points at the install when the binaries don't
  sit beside the game's executable ([usage.md](usage.md)).

### Client

- Bare `vcod` opens the game's own main menu and server browser, drawn
  from its menu files. Start New Server spawns `vcod-server` beside
  `vcod`; there is no listen server.
- The browser's Internet source is `master.cod.pm`, one protocol per
  query, at most one query a second, on each game's master port
  ([usage.md](usage.md#master-server)). Local and Favorites work as
  retail's.
- Joins retail servers and vcod-server alike, downloads missing paks or
  iwds (UDP or an HTTP redirect), plays or spectates through the server's
  script menus, and predicts its own movement through the same pmove the
  server runs.
- CD key authorization as each retail client does it, off the LAN only,
  with the key from `VCOD_CDKEY` ([usage.md](usage.md#cd-keys)).
- `record`, `demo`, `timedemo` and `stoprecord` in each game's own demo
  format ([cod11-demos.md](research/cod11-demos.md),
  [cod2-demos.md](research/cod2-demos.md),
  [cod4-demos.md](research/cod4-demos.md)).
- Retail's drop-down console, binds and cvars, saved to `vcod_mp.cfg`. The
  first start takes your keys, name and mouse settings from the retail config.
- F3 shows frame, draw, vis, audio, clock, net and prediction counters;
  `cycle_cull` freezes or disables culling.
- Hor+ widescreen and ultrawide. CoD1, UO and CoD2 take `vc_widescreen`
  ([features/cod1.md](features/cod1.md#beyond-retail); on CoD2 it widens
  the view's fov only); CoD4 has its own
  `r_aspectRatio` and `vc_windowAspect`
  ([features/cod4.md](features/cod4.md)).
- Graphics extras retail never had (`vc_ssao`, `vc_shadows`, `vc_bloom`,
  `vc_hdr` and more, all off by default; `--rtx-on` turns them all on)
  are listed in [features/cod1.md](features/cod1.md#beyond-retail).
- A per-frame CPU and GPU profile by stage
  ([usage.md](usage.md#environment-variables)), which `tools/cod4_perf.sh`
  drives for every game (`GAME=cod1|uo|cod2`).

### Server

- One engine core runs every game's tick in retail's `SV_Frame` order:
  packets, frames, timeouts, the one snapshot pump, the heartbeat. Each
  game plugs its own module into it.
- Runs Activision's own gametype and map scripts on `vcod-gsc`, a `.gsc`
  compiler and VM in this repo, with each game's builtins and dialect.
  Menus, spawns, scoring, rounds and limits come from the stock scripts.
- The map cycle as each retail server runs it: `map`, `map_restart`,
  `map_rotate` over `sv_mapRotation`, and votes.
- Admin: rcon (refused until `--set rconPassword=...`), bans in `ban.txt`
  (`--ban-file`), `g_log`.
- The link as retail keeps it: pings, rate and `snaps` pacing, zombies,
  downloads, `getinfo` and `getstatus`.
- `dedicated` defaults to 1 (no heartbeat); `--set dedicated=2` opts in.
- A stdin console as on the retail Linux servers: each line runs as a
  server command, with CoD1's line editor (history, tab completion) on a
  terminal (`--no-console` turns it off).
- No authorize server, no anti-cheat.

### Bots

`vcod-server --bots N [--bots-peaceful]` and rcon's `addbot`, `removebot`
and `listbots` work in all four games. One driver runs them over a nav
graph built from each game's own pmove; they join through the stock
menus, play the objectives, patrol covered posts round them, fight, and
hear running enemies and turn toward them. They spot an enemy at the
edge of their view by his motion, stance and range, glance into side
streets, face where their side last met the enemy, and in a fight turn
on an enemy who walks into view at about its target's range or
nearer; S&D attackers often crouch
the last stretch to a site so defenders hear no steps. In `dom` a few
bots take each open flag, two guard each held one, and the rest play
the flags as before. In UO's `bas` one bot plants while up to two
teammates hold the room, and one defuses while others guard it. In
team deathmatch a bot with nothing to do heads toward where its side
last saw or heard the enemy. In S&D the
attackers enter a site a few seconds apart and check the defenders'
spots, cover a planter and the planted bomb, and the defenders retake it
together. They answer a player's "Follow me" with one or two escorts,
and yell the stock quick messages ("Follow me!", "Enemy spotted!").
Their routes, cover
and probes are worked out on up to four threads beside the server's own,
moving every bot as one thread would. Retail has no
bots, so they have no retail reference ([bots.md](bots.md)).

### Measuring against retail

Retail's servers are the oracle. A headless probe client
(`vcod --net-probe`) records what a retail server sends, the captures are
committed as fixtures, and the A/B tests replay their inputs on
vcod-server and diff the result. `.gsc` probes run on retail and on vcod's
VM and the suite compares their output. [docs/dev/retail.md](dev/retail.md)
has the details.
