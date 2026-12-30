# CoD4 1.7 map x gametype sweep

What the sweep and the soak run, and the rules vcod keeps because of what
they found.

## 1. The tool

`COD4_DIR=... cargo run -p vcod --features testing --example client_tools --
cod4_map_sweep` (`crates/client/src/tools/cod4_sweep.rs`, its header lists the
knobs). Per map, vcod-server loads it with six shooting bots and
`sv_mapRotation` naming the map once for each of war, dm, sd, sab, dom and
koth; one client joins through the stock menus and plays through the app's
frame as the soak's does (5), a frame a second drawn, which needs an adapter.
Each level lasts half a minute and runs to `postgame` and the server's own
`map_rotate`. `soak.md` has the soak's table and a second one: the level
loaded, its match ended, it rotated on its own, the client spawned, the
script errors, the bots' stalled share of playing time, the client's and the
server's warnings, and a panic. mp_crash peaks at 4.75 GB.

Two lines are no finding. mp_crash_snow `war` logs `loopSound alias
"emt_christmas_heli_radio" is not in the alias table`, which no stock zone
holds (cod4-sound.md 1). mp_strike `sab` logs one spawn point in solid,
which 1.7 prints for the same spawn (cod4-collision.md 5).

## 5. The soak

The sweep checks that every level loads, ends and rotates; the soak plays long
enough to show what a player would hit on the way. `tools/cod4_soak.sh <outdir> [map...]`
runs one map a process. The client plays through `main`'s whole CoD4 frame:
it walks the bots' nav graph, jumps, fires, throws a frag, opens the
scoreboard and the Esc menu, and answers the team and class menus after each
death and level change. `soak.md` counts per pair what 1 names, plus
wgpu errors, debug lines that name a problem, audio cues with no alias,
client frames and server ticks past 100 ms with the part that took longest,
and the resident set at the level's ends. A tick that was long because the
client shares the process counts apart (cod4-server-frame.md 9). Lavapipe's
raster is not counted: it says nothing about a GPU.

- A live session drops old snapshots (`Client::shed`) before a step reads
  the queue: the frame's HUD looks a kill's snapshot up by its time, and the
  step after a stall can read 256 datagrams. With every one kept the client
  grew 100 to 250 MB a three-minute level. Retail's client holds
  `cl.snapshots[PACKET_BACKUP]`, a ring of 32. INFERRED (the Q3 lineage;
  not read out of iw3mp.exe).
- The images and mark materials of the level's effects build with the load
  (`Renderer::prewarm_marks`, `prewarm_fx`). Built at their first use they
  held a frame for 45 to 250 ms at the first shot into each surface and the
  first explosion.

## 6. A level's time budget

- A level is forced on 150 s past its time limit: `sab`'s overtime runs 90 s
  of unplanted time and stands still while a bomb is planted (cod4-gsc.md
  8).
- `serve` hands out its address once the bots' graph has landed. The frame
  that asks for the graph waits for it, up to 30 s, and reads no packet
  meanwhile, which is as long as a client resends `getchallenge`.

## 7. The first cmd of a new level

- A gamestate clears the client's clock, and until the level's first
  snapshot the clock, the cmd stamp's cap (5000 ms past the newest snapshot,
  cod4-netfields.md 14) and `spawn()` read nothing older than it, as
  retail's clears `cl` (cod4-netfields.md 14.3.2). A client that kept the
  old level's clock stood at the cap, made no cmd, was held at `CS_PRIMED`
  and never spawned.
- A client makes a cmd every frame, its stamp behind the last one's or not
  (cod4-netfields.md 14.3.3). While it makes none the server's delta base
  stands still, and on a map of 90 or more entities the snapshots push that
  base out of the client's parse ring of 0x780 entities after 14 to 20
  messages, inside the 28 the server deltas across. The client then refuses
  them (cod4-netfields.md 14.4).
- A level load holds the server's frame for seconds, so `loadingnewmap` has
  to go out before the load (`Cod4Server::set_net_now`), in the harness as
  in the binary.
