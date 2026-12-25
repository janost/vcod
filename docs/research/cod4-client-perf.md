# CoD4 client frame time

How the vcod CoD4 client spends a frame in live play, measured with
`tools/cod4_perf.sh`, and what was cut. A measurement log of vcod's own
code: where a section names a retail fact it carries its iw3mp.exe
address and label; everything else is ours. Most numbers are from a
lavapipe (llvmpipe) adapter, whose GPU columns are CPU rasterization:
they rank GPU work, they are not a real card's milliseconds. Real-card
numbers say so.

Superseded rounds are kept as one line each with their headline delta;
the current state of each piece is in the latest section that touches
it, the last one listed here:

| Piece | Sections |
|---|---|
| Feather and distortion | 13, 14, 30, 32, 35 |
| Shadows | 9, 10, 11, 28, 38, 45 |
| Bodies, events, net | 16, 31, 36, 38 |
| Cull and gather | 6, 31, 36, 40, 45 |
| Depth prepass | 12, 19, 35, 37, 40 |
| Effects | 6, 20, 32, 33 |
| Draws, materials, shaders | 21, 22, 24, 26, 27, 29 |
| HUD | 33 |
| Load and first frame | 17, 34 |
| Resident set | 23 |
| Dynamic entities | 41, 42, 41.1 |
| Renderer refactors on a card | 43 |

Current real-card reference points (1920 x 1080, one sample):

| Where | vcod | Retail 1.7, same PC | Section |
|---|---|---|---|
| mp_crossfire dm fight, 12 bots, following a bot | 280 fps, wall 3.57 ms, `gpu.total` 3.07 | 190-230 fps | 38 |
| mp_crash sedan spot, standing (`-279 1396 293 -15 28`) | 187 fps base, 314 `zfeather0`, 329 `fxdraw0` (before 37's fixes) | 220-260 fps | 37 |

## 1. The tool

`VCOD_FRAME_PROFILE=<path>` on `vcod` (`crates/client/src/frame_prof.rs`)
writes per drawn frame:

- CPU ms of each stage (exclusive; nested spans pause their outer one):
  `pace` (the `com_maxfps` sleep), `net` (the session's step: packets,
  snapshots, prediction, menus), `scene`, `bodies` (player bodies posed
  and skinned), `pose` (other models and brush models), `vm`, `events`,
  `fx` (the session's effect starts), `fxstep`, `sound`, `fxdraw` (quads,
  clouds, marks, lights handed over), `hud`, `ui`, `cull` (the vis walk),
  `gather` (visible indices gathered, ordered and uploaded, dlights),
  `build`, `acquire`, `encode`, `finish` (wgpu's `CommandEncoder::finish`,
  section 31), `submit`. VERIFIED (ours, `frame_prof::Stage`).
- Counts: draws in the merged list, model instances, particles, world
  triangles, visible soups, and later additions: `entdraws` (7),
  `feathered` (19), `pipelines`, `bindgroups` (21), `bundled`,
  `rebundled` (31), `calls`, `shadowdraws`, `huddraws` (38), `entcalls`,
  `entbundled`, `prebundled` (40), `skippeddraws`, `multidraws` (53).
  Since the entity runs became multi-draws (53) the four bundle counts
  are gone; older profiles keep their columns, which `cod4_perf.py`
  reads by the header. VERIFIED (ours, `frame_prof::Count` and
  `cod4_perf.py`).
- A few frames late, GPU ms per pass group off timestamps between passes
  (needs `TIMESTAMP_QUERY_INSIDE_ENCODERS`): `vcshadow` (vc_shadows),
  `cookies`, `sunshadow`, the main scene as `opaque` (main pass up to the
  split), `split` (shadow mask, SSAO, depth and scene copies), `blend`
  (main pass after the split), `post` (post passes and HUD), and `gamma`
  (gamma and present blit). `cod4_perf.py` sums the four scene groups as
  `gpu.scene` and prints the counts of the GPU-slowest 5% of frames beside
  the mean's. VERIFIED (ours, `frame_prof.rs`'s `GPU_NAMES` and
  `cod4_perf.py`). The finer in-pass groups are section 25's.
- `VCOD_FRAG_STATS` (or the profile) adds a `p <frame> world ents gun
  marks fx fxsoft dlight` line: the main pass's fragment shader
  invocations by draw kind (a pipeline statistics query per run of one
  kind, `frame_prof::FragStats`). A fragment is a pixel's worth whatever
  the MSAA, so a count over the screen's pixels is its overdraw (20).
  VERIFIED (ours, `frame_prof::FragStats`).

`tools/cod4_perf.sh <outdir> <map> <secs>` runs vcod-server `--game cod4`
with 12 shooting bots and a windowed client joined as a spectator, both in
a loopback-only `unshare -rn`, the client in a nested `kwin_wayland
--virtual`, and prints `tools/cod4_perf.py`'s summary (mean, p50, p95, p99
per stage; `cod4_perf.py <outdir>` reads its `profile.txt`). VERIFIED
(ours, the scripts).

- On `dm` (the default) the spectator follows a bot, so two runs differ;
  on `war` it stands still at the spectator spot, repeatable run to run
  (two mp_crossfire runs: GPU scene 1072 and 1019 ms). VERIFIED
  (lavapipe, ours). Use `war` for a GPU A/B, `dm` for play.
- Extra arguments go to `vcod`; `--exec-in-game "set <cvar> <v>"` toggles
  a setting for an A/B. `SERVER_ARGS` goes to vcod-server (`--set
  sv_cheats=1` for `setviewpos` and the cheat dvars). `BOTS=`,
  `GAMETYPE=`, `TURN=` (36), `SIZE=` and `SWEEP=1` (25). VERIFIED
  (ours, `cod4_perf.sh`'s header).
- `SESSION=1` runs both in the current desktop session: the client a
  window on the desktop's own display and GPU (no namespace, no nested
  kwin, whose private dbus session tripped over a desktop's portals), the
  server on 127.0.0.1:`PORT`. VERIFIED (ours, `cod4_perf.sh`; the portal
  trouble from the runs).

The held view used throughout: mp_crossfire war, `SERVER_ARGS="--set
sv_cheats=1"`, `--exec-in-game "setviewpos 5232 -888 180 225 0"`, the
main street from the east end, among `cull_census`' heaviest views.
VERIFIED (`cull_census`, ours).

## 2. Every stock map (dm, 12 bots, 640x372, 4x MSAA, 25 s, the first 5 s after the join dropped)

The first-pass baseline over all 21 maps, measured before the cuts of
section 6 on. CPU ms is the sum of the CPU stages less `pace` and
`submit` (on lavapipe `submit` waits on the rasterizer). mp_cargoship's
row is from after the probe fix (section 4).

| Map | Frames | CPU ms | net | bodies | pose | events | fx (all) | cull | hud+ui | GPU sun shadow | GPU scene | draws | world tris | particles |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| mp_backlot | 68 | 6.42 | 0.76 | 1.56 | 0.43 | 0.45 | 1.59 | 0.63 | 0.26 | 43 | 343 | 2015 | 101752 | 1493 |
| mp_bloc | 67 | 8.73 | 0.67 | 1.72 | 0.08 | 0.79 | 3.88 | 0.61 | 0.29 | 58 | 421 | 951 | 168481 | 572 |
| mp_bog | 82 | 7.82 | 0.54 | 1.71 | 0.22 | 0.95 | 2.88 | 0.49 | 0.26 | 69 | 429 | 1021 | 185180 | 610 |
| mp_broadcast | 68 | 6.47 | 0.47 | 1.58 | 0.25 | 0.68 | 1.92 | 0.52 | 0.28 | 62 | 449 | 1568 | 198133 | 1459 |
| mp_carentan | 84 | 5.04 | 0.47 | 1.30 | 0.27 | 0.41 | 1.18 | 0.57 | 0.22 | 68 | 313 | 1575 | 121435 | 1468 |
| mp_cargoship | 56 | 6.75 | 0.88 | 1.45 | 0.22 | 0.85 | 1.57 | 0.57 | 0.24 | 43 | 807 | 1186 | 160041 | 2019 |
| mp_citystreets | 65 | 6.34 | 0.50 | 1.46 | 0.70 | 0.40 | 1.73 | 0.42 | 0.21 | 44 | 329 | 3125 | 105193 | 1709 |
| mp_convoy | 44 | 7.24 | 0.53 | 1.41 | 0.39 | 0.86 | 1.92 | 1.09 | 0.24 | 49 | 544 | 1560 | 304766 | 669 |
| mp_countdown | 67 | 4.67 | 0.42 | 1.32 | 0.12 | 0.49 | 0.97 | 0.52 | 0.22 | 36 | 352 | 1105 | 223576 | 1133 |
| mp_crash | 71 | 6.06 | 0.50 | 1.57 | 0.31 | 0.76 | 1.40 | 0.66 | 0.22 | 49 | 488 | 1702 | 170495 | 1219 |
| mp_crash_snow | 85 | 5.14 | 0.39 | 1.38 | 0.28 | 0.47 | 1.18 | 0.58 | 0.23 | 39 | 353 | 1544 | 136216 | 1086 |
| mp_creek | 33 | 8.88 | 0.64 | 1.42 | 0.09 | 1.87 | 1.79 | 2.23 | 0.23 | 60 | 745 | 870 | 792127 | 1922 |
| mp_crossfire | 33 | 8.66 | 0.81 | 1.46 | 0.41 | 1.02 | 2.29 | 1.54 | 0.24 | 48 | 917 | 2951 | 337912 | 1481 |
| mp_farm | 61 | 6.00 | 0.67 | 1.53 | 0.09 | 0.99 | 1.33 | 0.59 | 0.27 | 76 | 533 | 690 | 128926 | 1517 |
| mp_killhouse | 86 | 3.92 | 0.33 | 1.32 | 0.06 | 0.46 | 0.86 | 0.24 | 0.23 | 36 | 291 | 551 | 103038 | 870 |
| mp_overgrown | 62 | 8.41 | 0.68 | 1.54 | 0.08 | 1.23 | 2.32 | 1.69 | 0.24 | 89 | 563 | 929 | 419127 | 561 |
| mp_pipeline | 86 | 6.37 | 0.45 | 1.54 | 0.20 | 0.79 | 1.74 | 0.71 | 0.27 | 54 | 389 | 1411 | 203067 | 1417 |
| mp_shipment | 114 | 3.76 | 0.31 | 1.36 | 0.07 | 0.38 | 0.74 | 0.19 | 0.29 | 35 | 218 | 663 | 92060 | 996 |
| mp_showdown | 99 | 4.22 | 0.35 | 1.54 | 0.06 | 0.34 | 0.93 | 0.23 | 0.24 | 41 | 229 | 849 | 72082 | 1025 |
| mp_strike | 91 | 5.39 | 0.37 | 1.38 | 0.23 | 0.50 | 1.45 | 0.62 | 0.21 | 39 | 370 | 1783 | 185679 | 1500 |
| mp_vacant | 75 | 4.99 | 0.45 | 1.50 | 0.32 | 0.44 | 0.93 | 0.30 | 0.40 | 35 | 299 | 1527 | 94737 | 1072 |

CPU frame 3.8 to 8.9 ms on every map (110 to 260 fps CPU-bound on a real
card). Heaviest CPU: mp_creek, mp_bloc, mp_crossfire, mp_overgrown
(8.4-8.9 ms); heaviest GPU (lavapipe): mp_crossfire, mp_cargoship,
mp_creek, mp_overgrown.

## 3. What the GPU time follows (mp_crossfire, war spectator, fixed view)

First pass, before section 6, on lavapipe: `r_zFeather`, glow and depth of
field cost nothing measurable, the scene followed world triangles, and the
sun shadow took 40 to 90 ms a frame. VERIFIED (measured). Superseded by 6,
10 and 21.

## 4. Fixes

- mp_cargoship crashed the client at load: its 47 reflection probes take
  282 layers in the entity probe cube array, past wgpu's default 256
  `max_texture_array_layers`. The device asks for the adapter's layers
  (cod4-world.md 9.7).
- `--exec-in-game` never ran in a CoD4 game (it waited on CoD1's and
  CoD2's frame clock); it now runs once a CoD4 view draws
  (`Session::cod4_in_game`).

## 5. What to cut next, ranked

The first pass's ranked list, every item since taken: world triangles (6,
21), the sun shadow (10, 11), `bodies` (7, 16, 31, 36, 38), effects (6, 32,
33), `gather` and `cull` (6, 31, 36), `events` and `net` (16), first-use
upload spikes (17).

## 6. The cuts from section 5's items 1, 4 and 5

War spectator spot, 640x372, lavapipe. Triangle counts are the signal;
CPU and GPU means moved 20-40% run to run under a shared box.

| Change | Map | world tris | GPU scene ms | stage ms (p50) |
|---|---|---|---|---|
| base | mp_crossfire | 427247 | 634 632 782 | |
| cell walk by portals alone (cod4-world.md 9.9) | mp_crossfire | 263289 | 667 556 501 | |
| static model LODs and `cullDist` (cod4-world.md 9.10) | mp_crossfire | 133671 | 636 613 502 | |
| both | mp_creek | 388888 -> 161428 | 248 -> 161 | |
| both | mp_overgrown | 517223 -> 231932 | 290 -> 270 | |
| both | mp_killhouse | 100811 -> 52087 | 256 -> 473 (one run each) | |
| effect shader names shared (`Arc<str>`) | mp_crossfire | | | fxdraw 0.71 -> 0.61 |
| gather skipped when the visible set holds still | mp_crossfire | | | gather 0.38 -> 0.10 |

- Below ~250k triangles lavapipe's GPU time stops following them: at 134k
  the war spot still drew in 500-650 ms (fill, MSAA, blended effects,
  post passes).
- Every LOD of every placement is baked, so the vertex buffer grows
  (mp_creek 8.9M vertices, 393 MB; mp_killhouse 6.9M, 303 MB); the device
  asks for the adapter's `max_buffer_size`.
- `cull` was unchanged (0.4-1.3 ms): the walk, not the gather (cut in 36).

## 7. A real-GPU profile: what each stage was (2026-10-27)

Real card, `SESSION=1`, mp_crossfire, 1920x1080, 4 bots, 66 fps: wall
15.1 ms (p95 29.3), bodies 3.6, submit 3.0, acquire 2.3 (p95 15.1),
gpu.scene 12.4 (p95 27.5), 2208 draws. Cuts measured on lavapipe at
480x272 (war, 4 bots, 134873 triangles both runs): fps 1.8 -> 2.3, wall
544 -> 426 ms, `bodies` 4.73 -> 2.64 (p50 3.90 -> 0.31), entity draws 1135
-> 224, GPU opaque 485 -> 376.

1. `bodies`: 96% of a pose was the 1.5/UO engine records' walk
   (`PoseBuffer::blend_tree`'s `walk_records`), which only the 1.5 and UO
   servers' stored-arithmetic bone trace reads. A drawn body poses without
   it (`PoseBuffer::drawn`, `playerpose::pose_player_drawn`,
   `PlayerBody::pose`), bit for bit the same
   (`skeleton::tests::a_drawn_pose_matches_the_recorded_one`). Bone lookup
   is a name map, `bone_world` walks one chain, `posed` composes the
   worlds once for all the rig's models: 124 us a body -> 10.
2. Entity draws: a run of one instance's consecutive surfaces on one
   one-stage skin draws as one `draw_indexed` over its joined index range
   (`renderer::ent_run`; indices rebased onto the shared vertex buffer,
   one bind group per distinct skin, `upload_vm_model`), never across the
   split, the feather copy or the dlights. Same triangles, same order.
3. `gpu.scene` on lavapipe is all opaque pass (split 0.01 ms, blend 0.04,
   post 0.6). Its heavy frames are big outdoor views: the GPU-slowest 5%
   gather 142583 triangles over 5421 soups against a mean of 72691 over
   2590.
4. `acquire`: `r_swapInterval 0` (what `cod4_perf.sh` sets) is
   `AutoNoVsync` with `desired_maximum_frame_latency` 2, so an acquire
   blocks only while two frames are queued; its spikes are the GPU behind
   (acquire p95 15 plus the ~12 ms CPU frame is gpu.scene's p95 27.5).
   Nothing waits at the wrong point.

What a ragdoll costs: section 36.

## 8. Close to a car on mp_crash (playtest 2026-10-26)

Superseded by sections 15, 20, 32, 35 and 37. The playtest's F3 by the
damaged sedan (-279 1396 293, yaw -15, pitch -28) read 10.9 fps, GPU scene
89 ms. VERIFIED (the screenshot). All four of the car's glass layers drew;
retail hides one pair by `hidePart`, and vcod now does (15,
cod4-client-view.md 15).

## 9. The spot light shadow tiles (mp_crash's tiled room)

Real-card playtest: 66 fps with `sm_enable` 0, 54 with 1 under spot light
3 (60 -684 255). A spot tile now draws its static casters into a depth
cache of its own only when its light, casters,
`r_spotLightSModelShadows` or polygon offset change; each frame copies it
into the atlas and draws the entities its light's frustum reaches
(`cod4_sunshadow::SpotStatic`, cod4-world.md 3.5). Lavapipe (war, 4 bots,
1280x772, 4x MSAA, `setviewpos 60 -684 225 67 40`): the held spots' cost
over the sun alone 10-12 ms -> 2.4 ms; `gpu.total` 129-133 -> 115.

## 10. The sun shadow's partitions (mp_crash's tiled room)

A partition's origin snaps to its texels (`sunshadow::setup`), so a still
view keeps its matrix, viewport and cull planes bit for bit. Each
partition draws its static casters into a depth cache of its own only
when one of those or the casters change (`cod4_sunshadow::SunStatic`),
then each frame copies the cache in and draws the entities its planes
keep. The atlas is the same bit for bit (the sun shadow gate encodes a
still view twice). Same setup as 9: `gpu.sunshadow` 39-44 -> 6-7 ms,
`gpu.total` 110-123 -> 75-83 (the held view now costs what `sm_enable` 0
did, 74.1). `gpu.sunshadow` times the atlas passes only; a cache redraw
runs ahead of them. Moving view (dm following a bot): `gpu.sunshadow`
36.9 -> 25.0, `gpu.total` 335 -> 274.

## 11. The shadow casters' static model LODs

The casters keep every LOD and pick each frame at the camera's distance,
as retail's sun and spot passes do (cod4-world.md 3.6). Static model
caster triangles inside the partitions from the spawn views: mp_crash 70k
-> 36k, mp_bog 78k -> 29k. A held view redraws nothing either way; the
moving-view runs could not separate the change from their views' spread,
and CPU `encode` rose 0.27-0.41 -> 0.60-0.65 ms (a draw per picked run).

## 12. The opaque depth prepass (`r_vc_depthprepass`)

vcod's own dvar, default 1, not archived (so a config's 0 is dropped,
cod2-client-perf.md 12); nothing in retail. With it on the frame opens
with a depth-only pass (no colour target) over the opaque lit world draws
(`cod2_world.wgsl`'s lightmapped, static model and model volume entries;
water left out) and the first stage of every entity surface whose stage
is unblended, depth written and LessEqual. The scene pass loads that
depth, and those draws take a pipeline that tests EQUAL and writes no
depth; every other draw, the gun and the dlights keep their state. Draws
that alpha test, carry a polygon offset or blend never take it.
`vs_main`'s position is `@invariant` in both shaders, so the two passes'
depths are the same bits. Under a feather CoD4 runs it as the `floatZ`
prepass (35); CoD2 keeps entities out.

- Pixels: `cod4_live_depth_prepass_draws_the_same_pixels` draws
  mp_crossfire's long view (5232 -888 240, yaw 225: 149759 triangles) and
  mp_crash's sunny spot with the MP5 and a body (124100), 640 x 384, 4x
  MSAA, sun shadow on, off and on: byte-identical frames (719 and 451
  prepass draws). `pipeline_check`'s CoD4 frame draws it single-sampled
  without a validation error. VERIFIED (lavapipe, ours).
- Lavapipe loses 10-40% (held war view: `gpu.total` 309 -> 427): it
  rasterizes on the CPU and already rejects hidden fragments early within
  a mostly front-to-back draw order, so the second pass adds vertex and
  binning work and saves little shading. INFERRED.
- Real card (2026-10-27, mp_crossfire, 1920x1080, 4x MSAA, sun shadows
  on, one run each). VERIFIED (real-card runs, ours):

| run | frames | fps | prepass draws | gpu.opaque mean / p50 / p95 / p99 | gpu.total mean / p99 |
|---|---|---|---|---|---|
| off | 3712 | 85.4 | 0 | 9.92 / 8.78 / 20.93 / 35.39 | 11.27 / 36.88 |
| on | 4073 | 93.0 | 1010 | 7.98 / 7.23 / 13.61 / 41.91 | 9.61 / 43.39 |

  The opaque pass drops 1.9 ms mean (19%) and 7.3 ms p95; the p99 rise is
  one run each, noise until repeated. Default 1 since. At one sample the
  trade may differ (21). INFERRED.

## 13. The world fx: feathered beams and distortion glass

A visible `zfeather` world or static model stage, or distortion glass,
splits the frame for its copies (`renderer::cod4_worldfx`, cod4-world.md
9.5). Lavapipe at mp_crash's lens flare (304 -701 199, yaw 125, pitch 20)
and mp_overgrown's glass bricks (-406 -95 -108, yaw 163, pitch -53):
the glass's copy is `gpu.split`'s 4 ms (the MSAA resolve into the scene
copy), the frame inside the noise; the flare's 15 ms was the bots' noise
(section 14).

## 14. The feather's cost again, without bots

Same flare view, `BOTS=0`, interleaved runs: `r_zFeather` 1 read 183-192
ms, 0 read 175-192, a forced split with nothing feathered 179. The split
and the per-fragment depth fetch are inside lavapipe's 5-10 ms run spread;
nothing cut. A shader that skipped the depth fetch on fragments adding
nothing showed no gain and was not kept.

## 15. Close to a car again, at 1920 x 1080

Real-card playtest by the damaged sedan: 100+ fps elsewhere, about 20 by
its window with `r_distortion` 0 and Soften Smoke Edges off, 11 with both
on. Lavapipe (war, no bots, 1920 x 1080, 4x MSAA, `setviewpos -279 1396
233 -15 28` beside the red sedan at -235 1394 230), the car damaged
through vcod-server's `--script-dir` (a copy of `maps/mp/mp_crash.gsc`
that notifies the nearest car `damage` 2 s in: 45 to each window, 260 to
the body for its smoke, 560 through fire to the explosion). Cracked car
with smoke: `gpu.total` 163.8 -> 153.5 ms, draws 1145 -> 605, entdraws 88
-> 55, particles 946 -> 278. Exploded: 224.3 -> 206.6 (177.6 at `fx_draw`
0).

- "parts": the surfaces of parts `hidePart` hid are not drawn
  (cod4-client-view.md 15): the four glass layers were two too many (33
  more entity surfaces).
- "cull": each effect element's spawn is culled by its `spawnRange` from
  the camera (cod4-effects.md 5). Without a camera the fx system had
  spawned every element, an effect's far LOD on top of its near one. The
  car's own smoke is a few particles (`smoke/car_damage_whitesmoke`: one
  sprite each 0.4 s, 5 s long, about 12 at once); the rest is mp_crash's
  createfx dust, mist and smoke.
- Overdraw at the exploded car (fx quads' screen area summed): 55 screens
  without the cull, 30 with it (`gfx_smk_white_atlas` 43 and 14); turned
  away 8 and 2. Each layer is a feathered, depth-reading sprite at 4
  samples: fill a real card pays and lavapipe's per-pixel cost hides.
- `fx_draw` is 1.7's cheat dvar (registered at iw3mp.exe 0x49943a,
  "Toggles drawing of effects after processing"; VERIFIED); vcod reads
  it: 0 runs the effects and draws none.

## 16. `bodies`, `events` and `net`: per-frame clones and lookups (P3)

Live harness (dm, 12 bots, a `Cod4Client::pump`ed spectator, lavapipe
320x200) and a pose bench (60348 poses). CPU ms mean: mp_crossfire `net`
0.06 -> 0.03, `events` 0.07 -> 0.02, `bodies` 0.62 -> 0.45; pose 9.43 ->
7.34 us a body, the skin matrix and tag digest unchanged.

- `net`: `live_frame` no longer clones the gamestate every frame (the
  script menus borrow it), builds the demo archive row only when a packet
  goes, and a default `PlayerState` only without a snapshot.
- `events`: configstring 7's weapon list is split once per thread, keyed
  by its bytes, handed out as one `Arc<[String]>`; the HUD keeps its ammo
  slots while that `Arc` is the same.
- `bodies`: each body keeps its rig and its `tag_flash`/`tag_brass` bones
  while its models and held weapon stay, and the rig keeps its clips'
  bindings (`skeleton::BindCache`, by clip). CoD2's (`cod2_players`) and
  CoD1/UO's drawn bodies (`entities`, through `Assembly`) take the same
  cache; the servers' traces bind afresh (`PoseInputs::binds` `None`).
- `bodies`' mean and p95 are the ragdolls' (a running ragdoll's step was
  0.26-0.69 ms a frame against 13 us for a live body's pose).
- Left: the blend itself (8 us a body, `node_sums`' three per-bone
  vectors a node) and `scene`'s `ent_u32`, a field looked up by name about
  1500 times a frame (0.05 ms).

## 17. The first frame after the join

The soak (cod4-map-sweep.md 5) found one 600-1300 ms frame on
the first draw after every join. Frame 0 on mp_crossfire, mp_bloc,
mp_killhouse: 763/738/728 ms -> 2-3 ms; frame 1: 436-569 ms -> 0. The
causes: the level's HUD and script menu zones loaded on `pump`'s first
call (610-650 ms), the unused CoD1 Huffman tree built on the first move
(30-42 ms), the level's effects taken (90 ms), and each entity model's
first upload (3-280 ms a model).

`Cod4Client::prewarm` (from `App::cod4_join_frame`, `App::cod4_level`,
after a renderer rebuild, and the soak's `rig`) runs the HUD zones and
menus (`load_hud`), the effects (`take_level_effects`) and uploads every
model of the level's entity model set before the first frame; `pump`
still calls the first two, no-ops once done. The Huffman tree is built
with the gamestate (`Conn::new_gamestate`) and `clmsg` reads `parse`'s.
The prewarm takes about 1.7 s on mp_crossfire (HUD 0.62, effects 0.09, 37
models 1.0), behind the connect screen. Retail registers the level's
models in `CG_Init`, before its first frame. INFERRED (the Q3 lineage's
`CL_InitCGame`; not read out of iw3mp.exe).

Gate: `play::cod4_sweep::cod4_live_join_builds_its_models_with_the_load`
(a live client beside two bots on mp_crash: once prewarmed, nothing but a
part-hidden model or the stand-in box uploads in three seconds of play).
CoD2 and CoD1/UO upload bodies on first use through their own paths
(section 34 batches those).

## 18. A shot car's first damaged draw

Trap: each hidden-part state (`hidePart`, cod4-client-view.md 15) was
built as its own model, keyed `<name>#<partBits>`, with its own buffers,
textures, bind groups and entity materials, uploaded on its first draw in
play. mp_crash's sedans start with ten later-state tags hidden (`[0x242a,
0x92480000, 0, 0]`, `retail_sedans_draw_with_their_hidden_parts`), so
even an intact car uploaded in play.

`Renderer::dynamic_model_hiding` now makes a handle whose LOD 0
`DynModel` shares the prewarmed model's buffers, bind groups and
`EntSkin`s (each `VmSurface` keeps its source index, `src`) and lists only
the kept surfaces; its bone boxes come from the kept surfaces' vertices.
Nothing goes to the GPU; drawn surfaces, order, materials and index
ranges match the old upload's. `pump`'s CPU in a new state's first frame:
2.4-2.6 ms -> 0.3-0.6. Gate:
`play::cod4_sweep::cod4_live_shot_car_uploads_nothing_in_play` (fires 150
ms bursts at a sedan 160 units off until it shows four states; no dynamic
model LOD uploads past the prewarm's count, `Renderer::dynamic_uploads`).

## 19. mp_crossfire's prepass draws fell from 1010 to 333 (P4)

A real-card run (bundle 0bcbf7dc, dm, 12 bots, 1920 x 1080) read 78.0 fps,
`gpu.opaque` 11.00 (p95 29.49), `acquire` 5.47 (p95 21.5), 1587 draws,
238 entity draws, 333 prepass draws, against section 12's 93.0 fps and
1010. Not a regression: with `r_zFeather` 1 and mp_crossfire's ambient
smoke in nearly every view, the entities stayed out of the prepass on
feathered frames (about 650 of its draws), and the two runs differed in
length, view and feather state. In the range b4e4e170..0bcbf7dc only
4bf35188 moved the counts (part bits, section 18, and the `spawnRange`
cull: draws 1860 -> 1260, particles 593 -> 284). Section 20 since keeps a
CoD4 frame's entities in the prepass under a feather; `feathered` counts
CoD2 frames only.

What makes vcod's opaque pass dearer than retail's, ranked then:

1. MSAA. `r_aaSamples` is registered at iw3mp.exe 0x62b1cb with default
   and minimum 1 (`ebx` 1 from 0x629df3), maximum 16. VERIFIED (the
   disassembly). vcod's default on CoD4 is now 1
   (`Shell::register_aa_samples`); `vcod_mp.cfg` archives `r_aaSamples`,
   and an unstamped config's 4 loads as 1 (cod11-console.md 8).
2. The feather keeping entities out of the prepass: fixed in 20 and 35.
   Retail has its own `r_depthPrepass` ("Enable depth prepass (usually
   improves performance)", registered at 0x62b9b3, a bool, default 0).
   VERIFIED.
3. Draw count: sections 21, 33, 38, 40.
4. The big outdoor views the cull lets through (7 item 3). INFERRED.

Already as retail: the sun shadow's four point taps, anisotropy at
`r_texFilterAnisoMin` 1 (`TextureFilter::cod4_aniso`), BC textures
uploaded compressed, no per-sample shading. INFERRED (the code).

## 20. Soft smoke by the intact sedan, and `sv_cheats` on the client

Real-card playtest at `setviewpos -279 1396 233 -15 28` by mp_crash's
intact red sedan: 15.5 fps by default, 30 with Soften Smoke Edges and
`r_distortion` off, 45 once the car is destroyed; retail 1.7 on the same
PC draws the spot at 220-260 fps, with no smoke or fire on the intact car
(VERIFIED, a screenshot).

- No damage effect plays on an intact car in vcod. The fx quads there
  (a scratch dump through `cod4_worldfx_live`) are mp_crash's createfx
  ambience: `gfx_smk_white_atlas`, `gfx_mist`, the fog wisps, lens
  flares, `gfx_fire_roar_pm`, their centres 390-1290 units off, 0 to 0.67
  screens. The nearest placement is `dust_wind_slow` 274 units off, the
  nearest smoke (`hallway_smoke_light`) 566. VERIFIED (ours).
- Fill on lavapipe (war, no bots, 1920 x 1052, 4x MSAA, `--team
  allies`): 1.5 screens of world (3118026 fragments, constant), under half
  a screen of effects, no feathered sprite. The fill is far too small to
  explain 15 fps, so the playtest's cost is not fill at this view.
  INFERRED. Fx fragments 820993 -> 481619 with this section's change.
- A CoD4 feather copied its depth before the first model, as CoD2's
  `floatZ` (cod2-materials.md 9.5). That split the pass a second time and
  left entities out of the prepass. It now copies at the split, after the
  opaque entities and the gun, and keeps entities in the prepass: 1.7's
  `floatZ` is drawn by the depth prepass over the lit and decal lists
  (`R_DepthPrepassCallback`, `TECHNIQUE_BUILD_FLOAT_Z`, INFERRED), so it
  holds the models too. The copy is one full-screen pass (sample 0 of the
  MSAA depth into an R32F target, `soft_particles.wgsl`). Section 35 then
  replaced it at one sample.
- Trap: the CoD4 client never applied configstring 1, so its `sv_cheats`
  stayed 0 and every cheat dvar (`fx_draw`, `r_glow`) stayed locked;
  `setviewpos` worked only because the server checks it.
  `Cod4Session::take_systeminfo` hands out configstring 1 whenever it
  differs from the last taken (the gamestate, or a later `d 1`), and the
  frame runs it through `Shell::apply_systeminfo`, as
  `CL_SystemInfoChanged` (iw3mp.exe 0x473ab0) does: `sv_cheats` 0 puts
  every cheat dvar back, then every key is force-set; a demo sets none.
  INFERRED (CoD1's `CL_SystemInfoChanged`; 1.7's at that address not
  re-read). Gate:
  `play::cod4::tests::live_play::cod4_live_cheat_dvars_follow_the_servers_sv_cheats`.
  VERIFIED (ours).

## 21. Draws, binds and the lit pixel on mp_crossfire (P5)

`renderer::cod4_draws_live::cod4_live_crossfire_draw_census`: vcod-server's
war on mp_crossfire, the session's renderer at 1920 x 1080, one sample,
prepass on, the eye at three views, each frame drawn with
`Renderer::draw_joins` off and on and held byte for byte. `PassCensus`
counts every draw call of the prepass and the main pass by kind and every
`set_pipeline` and `set_bind_group`. The first two views are
`cull_census`' heaviest (151k and 146k triangles against a mean of 34k
and a median of 25k over 5880 spawn views). VERIFIED (lavapipe, ours):

| view | tris | joins | draws | world | ents | fx | prepass world | prepass ents | pipelines | bind groups |
|---|---|---|---|---|---|---|---|---|---|---|
| 5232 -888 240, yaw 225 | 128090 | off | 2174 | 887 | 115 | 86 | 620 | 460 | 78 | 4273 |
| | | on | 1104 | 887 | 65 | 86 | 34 | 26 | 73 | 1423 |
| same, yaw 270 | 135516 | off | 2173 | 896 | 115 | 92 | 604 | 460 | 87 | 4269 |
| | | on | 1121 | 896 | 65 | 92 | 36 | 26 | 81 | 1463 |
| 3990 -1110 60, yaw 180 (median) | 26010 | off | 967 | 171 | 115 | 93 | 122 | 460 | 41 | 1848 |
| | | on | 305 | 171 | 10 | 93 | 21 | 4 | 37 | 402 |

Six sky draws each. Lavapipe's frame time does not move (104-141 ms):
fill, not calls. Behind `draw_joins` (on by default):

1. Prepass world draws join: depth-only LessEqual does not depend on
   order, so per set (world or a moved brush model), sidedness and flag
   wave (`M_FLAG`, the one switch `vs_main`'s position reads) the
   gathered ranges that touch draw as one.
2. Prepass entity surfaces join: an instance's rigid surfaces
   (`EntStageDraw::rigid`: no deform, no flag) whose indices follow on draw
   as one, whatever their skins, while what the draw reads of its first
   surface matches (`renderer::prepass_reads`): the first stage's cull
   bit, and in the `floatZ` prepass an alpha-tested stage's row and
   image. VERIFIED (ours, the code). Over the 1966 xmodels of
   `common_mp` and the 21 MP zones, 3 of 3578 touching pairs the depth-only prepass takes differ in cull, and
   104 of 901 pairs the `floatZ` prepass takes differ in cull and 47 more
   in an alpha-tested stage (tree trunks against two-sided leaves, the
   UAZ's tires). VERIFIED (a one-off census over the zones, ours).
3. World draws rebind groups 1 and 2 only when the draw needs other ones
   (`WorldGroups`, cleared at each pipeline set).
4. An entity whose posed box misses the frustum is skipped
   (`instance_seen`): the box over every LOD's vertices, posed by the
   bones, grown by a unit and a hundredth of its reach for weights that
   sum short of 1. A deforming or waving instance always draws; shadow
   casters keep every instance.

The main pass's world draws are one a batch, keyed by material,
lightmap, probe and primary light (mean 239 batches over 87 materials
across the spawn views). One draw per material would need texture arrays
for group 2 and would change coplanar pixels under LessEqual and EQUAL.
1.7's surface key carries the same four fields (cod4-world.md 12.1), so
its lit list splits where vcod's does. Static models are baked into the
world batches (6), drawn merged where 1.7 instances them. INFERRED.

Techsets' share of the drawn triangles over those views (`vcod-cod4`'s
`cull_techsets`, `CULL_TECHSETS=mp_crossfire`): `mc_l_sm_r0c0n0s0` 25.7%,
`wc_l_sm_r0c0n0s0` 23.8%, `mc_l_t0c0n0s0` 9.9%, `mc_l_sm_t0c0n0s0` 9.1%,
`mc_l_sm_r0c0n0` 7.4%, `wc_unlit_multiply` 7.2%. VERIFIED (ours).

The lit pixel: retail's technique 9 reads seven maps on the world
(`lm_sm_sun_r0c0n0s0_sm3.hlsl`: normal, specular, probe `texldl`,
primary, secondary twice, colour; 19 fetches and 112 other instructions in
the bytecode) and five on a static model (`lp_sm_sun_r0c0n0s0_sm3.hlsl`:
normal, colour, specular, the lighting volume, probe; 17 and 99), plus
four shadow taps, eight in the partition fade band, none where the
primary reads 0. VERIFIED (bytecode, `--example techset_shaders`,
`tools/re/d3d9dis.py`). vcod's `cod4_lit` had read nine (the detail map
whatever `M_DETAIL`, and CoD2's `t_dyn_shadow`, which no CoD4 map draws);
each shader now reads a map only under the switch that uses it, as retail.
VERIFIED (the WGSL; the 14 `cod4_live` frames byte for byte). The model
volume fetch went from two to one in 27.

Retail registers `r_depthPrepass` default 0 (19); its `zprepass`
technique (0) is `transform_only.hlsl` with `null.hlsl`. VERIFIED
(bytecode names).

Pending, real card: `r_aaSamples` 1 against 4 at the held view (each after
`vid_restart`); `r_vc_depthprepass` 0 against 1 at one sample; and a GPU
capture of one held frame (per-draw time of the main pass: fill, vertex
work or idle gaps between small draws; the 887 world draws average 145
triangles). Section 25's sweep runs the first two.

## 22. World draws per material against 1.7's (P6)

1.7 issues about four times as many world calls as vcod at the held view,
so joining vcod's batches further is not where the gap is. VERIFIED for
the dvar; INFERRED for the draw path (control flow):

- `r_pretess` ("Batch surfaces to reduce primitive count", name at
  iw3mp.exe 0x704a18, description 0x7049ec) registers at 0x62a245 as a
  bool with default `bl` = 1 (set at 0x629df3), handle `[0xd5697ec]`.
  VERIFIED (the disassembly).
- The camera walk (0x63c4d0) visits the lit surfaces in `sortedSurfIndex`
  order and starts a draw surface on each change of draw-surf key or every
  128 surfaces (`cmp eax,0x80` at 0x63c5ad). INFERRED.
- With `r_pretess` on (`[0xd5697ec]+0xc` read at 0x63c448), 0x63c220
  copies the run's indices into the pretess buffer and writes an entry per
  change of `firstVertex` (`GfxSurface`+4), lightmap (+0x14) or probe
  (+0x15); surfaces are 0x30 bytes (`lea *3; shl 4` at 0x63c25b).
  INFERRED.
- The lit pretess draw (0x655384 loop) sets the probe (0x6324a0) and
  lightmap (0x631eb0) on a change and the stream at `firstVertex * 0x2c`
  (0x6554b2) for every entry, one indexed draw each. INFERRED.

So 1.7 joins only neighbours in `sortedSurfIndex` sharing a key and a
vertex base; vcod's `build_batches` puts every soup of a key into one
contiguous range at load (absolute u32 indices). `vcod-cod4`'s
`cull_draws` (`CULL_DRAWS=mp_crossfire`, `CULL_DRAWS_VIEWS=...`) over the
soups vcod's walk keeps. VERIFIED (ours; the 1.7 columns run the model
above, so INFERRED for retail):

| view | ours world | ours, 1.7's lightmap key | 1.7 world (r_pretess 1) | 1.7, r_pretess 0 | ours static models |
|---|---|---|---|---|---|
| 5232 -888 240, yaw 225 | 818 | 699 | 3327 | 3389 | 215 |
| same, yaw 270 | 796 | 681 | 3493 | 3540 | 205 |
| 3990 -1110 60, yaw 180 (median) | 130 | 112 | 354 | 358 | 56 |
| mean of 5880 spawn views | 188 | 164 | 575 | 587 | 51 |

- mp_crossfire has 8646 surfaces behind 14920 `sortedSurfIndex` entries;
  3848 sorted neighbours share a `firstVertex`, and no run of one key
  changes vertex base, so with `r_pretess` 1.7 makes one draw per draw
  surface. VERIFIED (the census).
- Not done: vcod splits mp_crossfire's 2 lightmaps into 3 tiles
  (`mapworld::to_mapworld`), adding 119 batches at the held view (818
  against 699). Joining them needs array textures for the pages and a
  layer per vertex in a shader CoD2 shares, for about 15% of world calls.
  INFERRED.
- The live frame's 887 world calls (21) against this table's 818 are its
  fx stages and moved brush models; the difference was not chased.

## 23. The resident set level by level, and the player rigs

Method: the soak (`tools/cod4_soak.sh`, one-minute levels,
`VCOD_SWEEP_GAMETYPES=war,dm,sd,koth,sab` round twice and once more, 12
levels a map, lavapipe), its `soak rss:` line at each load, and a
jemalloc heap profile at each load (`LD_PRELOAD` jemalloc,
`MALLOC_CONF=prof:true,lg_prof_sample:17`; the soak calls `prof.dump`
through `mallctl` when the process has one, `cod4_sweep::jemalloc_dump`),
read with `jeprof --base` level 2 against level 12.

When this was measured, a rotation to another gametype on one map kept the
map loaded, so `Cod4Players` and its rigs lived over every level of one
map. Now a gametype that names models of its own loads the map again
(`Cod4Session::take_map_change`), and a load starts them over
(`Cod4Client::new_map`): the rig rows below bound a longer life than play
gives them.

mp_crash, live heap at a load (MB, jemalloc's sampled profile):

| | level 2 | level 7 | level 12 | growth 2 to 12 |
|---|---|---|---|---|
| everything, before | 1719 | | 1852 | 133 |
| everything, after | 1672 | 1736 | 1767 | 95.5 |
| player rigs, before | 16.5 | 21.3 | 21.3 | 4.8 |
| player rigs, after | 4.5 | 4.8 | 4.9 | 0.4 |
| test-only row log, before | 4.1 | 36.4 | 71.9 | 68 |
| test-only row log, after | | | 0.1 | 0 |
| sound bank (`SoundBank::get`) | 42 / 36.5 | 67 / 60 | 68.5 / 68.5 | 26 / 32 |

- Rigs keyed by (character, held weapon) each baked their own body and
  head (21 MB once every pair was seen, then flat). `Cod4Players` takes
  its parts from one `RigParts` kept as long as its rigs
  (`PlayerRig::assemble_with`, CoD2's fix, `cod2-client-perf.md` 5.3): a
  new pair costs its skeleton and gun. Gate:
  `a_body_under_two_weapons_shares_its_meshes` (two rigs share every part
  but the gun, and the second rig's pose equals one built in a session
  that never saw the first).
- Trap: the growth was a test-binary artifact. The audio system's `rows`
  (`#[cfg(test)]`, each started voice's row for `AudioSystem::mix`) kept
  every voice ever started, about 7 MB a level; it now follows the live
  voices as `resumable` does. The shipped client never had it.
- Left: the sound bank keeps every decoded file, bounded by the install,
  as on CoD2. The snapshot list (`net::parse::Client::snapshots`, shed at
  twice `KEEP_SNAPSHOTS`) reaches capacity by level 5 and holds (49 MB of
  `Vec` growth inside the first five levels).
- malloc's live bytes on mp_backlot from level 2 to 12: +301 MB before,
  +58 MB after, inside a 100 MB band from level 3 on. Resident set (glibc)
  4.4-4.7 GB with lavapipe holding about 3 GB outside the heap; its drops
  to about 2.6 GB were the run's 10 GB memory cap swapping lavapipe's
  pages. Under jemalloc it wanders 4.8-5.3 GB either way.
- The server's hit-pose rigs (`game::cod4::combat`) key on the character
  without a weapon (one rig per body and head pair) and stay on
  `assemble`.

## 24. The frame's passes and targets against 1.7's (P9)

The passes are not where the real card's gap went: vcod's frame wrote
about 16 MB more than 1.7's, a few hundredths of a millisecond at desktop
bandwidth; the gap was inside the opaque pass (`gpu.opaque` 11.0 of
12.45 ms then).

vcod's frame at the held view (5232 -888 240, yaw 225), 1920 x 1080, one
sample, CoD4's defaults, counted by
`renderer::cod4_passes_live::cod4_live_crossfire_frame_writes` (each
attachment once whatever its overdraw; `FrameWrite`, tests only).
VERIFIED (lavapipe, ours):

| write | target | bytes |
|---|---|---|
| sun shadow atlas: cached static layer blitted into each 1024 partition, entities over it | Depth32Float 1536 x 2048 | 8388608 |
| spot shadow tiles, the same per tile | 512 x 512 Depth32Float a tile | 4194304 |
| depth prepass | Depth32Float 1920 x 1080 | 8294400 |
| scene pass, first half: sky, opaque, decals | Rgba8Unorm + Depth32Float | 16588800 |
| feather depth copy at the split (gone at one sample, 35) | R32Float | 8294400 |
| scene pass, second half: blends, fx, gun, flare | Rgba8Unorm + Depth32Float | 16588800 |
| post pass (film) into the gamma scene, then the 2D (now into the swapchain, 30) | Rgba8Unorm | 8294400 |
| gamma pass into the swapchain (now skipped, 30) | surface sRGB format | 8294400 |
| uploads: camera, entity lights, instances and bones | | 25328 |
| total | | 78963440 |

The median view drew 74769136 bytes (no spot tiles). Neither static
layer redrew on the held frames, and the gathered indices uploaded
nothing. No glow, no depth of field, no distortion copy at these views;
every scene target is 8 bits a channel (`vc_hdr` 1, Rgba16Float, is
vcod's own and off).

1.7's frame:

- The scene is the back buffer. `R_InitFrameBufferRenderTarget`
  (0x630650) asks for `D3DFMT_A8R8G8B8` (0x15 pushed at 0x63066d for
  "Requested frame buffer to be %s", 0x707b3c), shares target 1 into
  target 2 (0x630660..0x630668: `R_RENDERTARGET_FRAME_BUFFER` into
  `R_RENDERTARGET_SCENE`), then makes one full-screen target in the
  device's returned format (image type 9, 0x63070a: the resolved scene).
  VERIFIED (the constants); what the calls do is INFERRED.
- `R_InitRenderTargets` (0x630740) makes a full-screen `D3DFMT_R32F`
  target (0x72 pushed at 0x63078f) under the dvar at `[0xd5695c4]`
  (`r_floatz`, name 0x706320, registered at 0x62b92f), shares the
  resolved scene into two more ids (0x6307bb, 0x6307c8), and makes the
  saved screen in the frame buffer's format, the sun's shadow map (1024,
  two partitions, 0x630822) and the spot's (512, four tiles, 0x630838).
  VERIFIED (the constants); the ids' meanings INFERRED. No floating-point
  colour target besides `floatZ`.
- No gamma pass: `r_gamma` goes to the device's gamma ramp. INFERRED
  (`R_SetColorMappings`).
- With a feathered effect in view (`needsFloatZ`) 1.7 runs the depth
  prepass whatever `r_depthPrepass`, drawing the lit and decal lists into
  `floatZ` and the depth buffer; at one sample the scene then clears only
  its colour. INFERRED (`RB_Draw3DInternal`, `R_DepthPrepassCallback`;
  the addresses are in 35).
- Film and depth of field run as a resolve and one full-screen pass back,
  the glow at a quarter size each way (`RB_ProcessPostEffects`,
  INFERRED): the same two full-screen writes as vcod's post pass.
- `r_vsync` is registered at 0x62b20e (name 0x705a3c), a bool with flags
  0x21 and default `bl` = 1 from 0x629df3. VERIFIED (the disassembly).
  vcod's `r_swapInterval` defaults to 1 (wgpu's `AutoVsync`), as retail.
  One back buffer, `PresentationInterval` 1 or immediate by `r_vsync`
  (`R_SetD3DPresentParameters`, INFERRED); vcod asks for frame latency 2.

1.7 at the held view: 8.4 MB sun map, 4.2 spot tiles, 8.3 depth, 8.3
`floatZ`, 8.3 colour, 8.3 resolve, 8.3 film, about 54 MB plus the shadow
casters' overdraw (1.7 redraws every caster every frame; vcod blits a
cached layer). vcod's extra was the gamma pass and the split's second
store of colour and depth. INFERRED.

Changed, no pixel moves: a single-sampled renderer no longer allocates a
multisampled colour target (`create_msaa_view` makes one texel; 8.3 MB of
video memory at 1080p, 16.6 under `vc_hdr`); the post-process passes keep
their bind groups (`DofPass` until a resize, `Cod2Glow` by source and sky
views, `SceneCopy`'s single-sample blit, `PostPass::bind_glow`).
VERIFIED (36 frames byte for byte; the 19 that differ are live-session
frames, section 39).

## 25. One-command sweep: a setting a pass at one view (P7)

Measures what each optional piece of the frame costs, in one client
session at one held view.

### 25.1 The command

After `cargo build --release -p vcod -p vcod-server`:

```
SWEEP=1 SESSION=1 COD4_DIR=<install> SIZE=1920x1080 \
  tools/cod4_perf.sh <out> mp_crossfire 10
```

`BOTS=12` adds the fight (12 shooting bots on war; the held view stays
put). It prints one tab-separated row a pass and writes `<out>/sweep.tsv`;
`tools/cod4_perf.py --sweep <out>` prints it again from `profile.txt`.
`base` and `base2` bound the run-to-run drift. `PASSES="..."` picks the
passes, `VIEW="x y z yaw pitch"` another view (only mp_crossfire has a
default), `SETTLE` the wait before measuring (default 3 s).

`SIZE` is the client's window (`vcod --window`, no cvar written): the
nested display is SIZE plus 64 each way and the window opens at SIZE in
both modes; the profile's `# size` line names the size drawn. Before
2026-10-29 it sized only the nested display, so a `SESSION=1` run took the
saved mode and a nested run drew SIZE less kwin's 28-row title bar
(1280x772 at the default).

### 25.2 What it does

- vcod-server on `war`, no bots, `sv_cheats 1` (for `fx_draw`, `r_glow`,
  `r_fog` and `setviewpos`, which the client honours off the systeminfo,
  section 20); the client joins as a spectator held by `setviewpos 5232
  -888 180 225 0`.
- At the join the client sets every swept dvar to its default and
  `r_aaSamples` to 1 (retail's default; a config may hold 4), then
  `vid_restart`s. Each pass sets its dvar, waits `SETTLE` s, measures
  `<secs>` s, sets it back. `aa4` sets the view again after its
  `vid_restart`.
- The queue is `vcod --exec-after "SECS LINE"`, each line run SECS after
  the last one ran (a `vid_restart`'s rebuild included); every line lands
  in the profile as `# exec <frame> <line>`, and `echo sweep <pass>
  measure|end` lines bound a pass's frames.
- Setting an archived dvar rewrites `vcod_mp.cfg`; the script copies every
  `vcod_mp.cfg` under the install aside first and restores them at exit.

| pass | sets | dvar |
|---|---|---|
| base, base2 | nothing | |
| aa4 | `r_aaSamples 4`, `vid_restart` | retail's (section 19) |
| prepass0 | `r_vc_depthprepass 0` | vcod's (section 12) |
| sunshadow0 | `sm_enable 0` | retail's |
| zfeather0 | `r_zFeather 0` | retail's |
| distortion0 | `r_distortion 0` | retail's |
| fxdraw0 | `fx_draw 0` | retail's, cheat |
| specular0 | `r_specular 0` | retail's |
| normalmap0 | `r_vc_normalMaps 0` | vcod's |
| fog0 | `r_fog 0` | retail's, cheat |
| glow0 | `r_glow 0` | retail's, cheat |
| dof0 | `r_dof_enable 0` | retail's |
| film0 | `r_vc_film 0` | vcod's |

The vcod-side switches, each 1 (the normal path) by default:

- `r_fog`: 1.7 registers it at 0x62a50c (`Dvar_RegisterNew` 0x56c350,
  name at 0x704cb8, flags 0x80, `DVAR_CHEAT`). VERIFIED (iw3mp.exe). Its
  default 1 and that 0 draws no fog are INFERRED (`R_RegisterDvars`).
  vcod's 0 writes fog mode 0 into the camera block, so no world, model or
  effect shader fogs; the clear colour and the cull keep the fog's.
- `r_vc_normalMaps`: 0 clears `M_NORMAL` in every CoD4 lit material's
  uniform (`Cod2World::set_normal_maps`), so a set lights by its vertex
  normal and reads no normal map. 1.7 has its own `r_normalMap` (name
  at 0x7050e4, pushed at 0x62a86b). VERIFIED (iw3mp.exe). That one swaps
  in a flat map and still reads it. INFERRED (`R_RegisterDvars`). So it
  would not show the read's cost, and vcod does not register it.
- `r_vc_film`: 0 drops the vision set's film grade, so a frame with no
  glow and no depth of field runs no post pass.

### 25.3 The columns

`fps` and `wall` are the pass's mean frame; `gpu.total` and the pass
groups (`gpu.sunshadow`, `gpu.opaque`, `gpu.split`, `gpu.blend`,
`gpu.post`) are section 1's. Then the finer groups (`frame_prof::Group`,
`q` lines): a timestamp wherever the work changes group, in the encoder
between passes and inside the main pass (`TIMESTAMP_QUERY_INSIDE_PASSES`),
each span charged to the group it opened. VERIFIED (ours,
`frame_prof::GpuGroups`). Only groups some pass spent time in print.
VERIFIED (ours, `cod4_perf.py`).

- In `gpu.opaque`: `prepass` (the depth prepass), `sky` (the main pass's
  clear and the sky), `world` (world surfaces and the static models'
  unlit and effect stages), `smodel` (the static models' lit sets,
  `fs_cod4_model`), `ents` (entity surfaces), `gun`, `marks`, `fx`,
  `fxsoft`, `dlight`. VERIFIED (ours, `frame_prof::Group`). Since 31 a
  CoD4 stretch of world items (the items between two others or pass
  breaks) stamps once, under its first item's group: `smodel` holds the
  stretches a static model opens and `world` the rest, so the two split
  CoD4's world time by stretch, not by shader. CoD2 stamps each change.
  VERIFIED (ours, the code: `frame.rs`'s group stamp and `draw_group`).
  On mp_crossfire the group changes 18 and 22 times inside the stretches
  of `cod4_draws_live`'s two heavy views (1086 and 1079 world items) and 4
  times in its median view (185); on mp_toujane 4 to 9 times at its twelve
  spawn and intermission views (38 to 96 world items). VERIFIED (the runs
  on the Renoir card, ours).
- Between and after: `shadowmask`, `ssao`, `softcopy` (the feather's depth
  copy), `scenecopy` (distortion's colour copy), `dof`, `shafts`, `glow`,
  `bloom`, `postfx`, `shock`, `hud`, `flare`. VERIFIED (ours,
  `frame_prof::Group`).
- `draws` and `prepass` are the merged list's and the prepass's draw
  counts, `frags` the main pass's fragment shader invocations (pipeline
  statistics, `p` lines), `samples` the MSAA count. VERIFIED (ours,
  `frame_prof.rs` and `cod4_perf.py`).

Vulkan writes a timestamp at the bottom of the pipe, so a group's time
runs from the end of the last group's work to the end of its own; draws
that overlap on the card land in the later group. The main pass's groups
sum to about `gpu.opaque` plus `gpu.blend`. Every stamp inside a pass
costs a little; `VCOD_GPU_GROUPS=0` drops the finer groups.

### 25.4 Lavapipe, end to end (2026-10-28)

`SWEEP=1 SIZE=640x400 SETTLE=4 tools/cod4_perf.sh <dir> mp_crossfire 8` on
lavapipe (4 threads), nested kwin, no bots. The milliseconds rank nothing
on a real card; the run shows the columns and what each switch moves.
VERIFIED (lavapipe, ours):

| pass | frames | gpu.total | sunshadow | opaque | split | post | prepass | sky | world | smodel | ents | fxsoft | softcopy | postfx | draws | prepass draws | frags | samples |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| base | 149 | 50.7 | 6.6 | 39.2 | 0.49 | 0.88 | 15.9 | 7.9 | 1.7 | 12.5 | 3.2 | 0.24 | 0.59 | 0.68 | 1033 | 58 | 512k | 1 |
| aa4 | 32 | 256.2 | 6.5 | 237.0 | 0.65 | 0.84 | 25.2 | 15.0 | 11.8 | 116.0 | 78.0 | 0.93 | 0.83 | 0.62 | 1035 | 58 | 567k | 4 |
| prepass0 | 209 | 35.0 | 6.8 | 22.9 | 0.49 | 0.83 | 0 | 8.7 | 1.7 | 11.6 | 3.2 | 0.25 | 0.60 | 0.66 | 1036 | 0 | 584k | 1 |
| sunshadow0 | 178 | 42.2 | 0.01 | 37.4 | 0.50 | 0.83 | 15.2 | 7.3 | 1.6 | 12.1 | 3.2 | 0.26 | 0.56 | 0.65 | 1035 | 58 | 536k | 1 |
| zfeather0 | 165 | 45.7 | 5.7 | 38.1 | 0.02 | 0.76 | 15.0 | 7.2 | 1.3 | 11.8 | 2.4 | 0 | 0 | 0.61 | 1032 | 58 | 564k | 1 |
| fxdraw0 | 164 | 46.0 | 6.3 | 37.6 | 0.02 | 0.85 | 15.1 | 7.8 | 1.5 | 10.7 | 2.5 | 0 | 0 | 0.68 | 917 | 58 | 391k | 1 |
| film0 | 161 | 46.7 | 5.8 | 37.0 | 0.45 | 0.01 | 14.9 | 7.2 | 1.6 | 12.2 | 3.0 | 0.07 | 0.53 | 0 | 1036 | 58 | 548k | 1 |
| base2 | 146 | 51.5 | 6.9 | 38.9 | 0.61 | 0.97 | 15.8 | 7.8 | 2.0 | 12.1 | 3.4 | 0.31 | 0.78 | 0.72 | 1032 | 58 | 546k | 1 |

(`samples` from a second run of `base aa4 base2`, after the `# size` line
learnt to note a sample change.)

- What each switch moves: `aa4` the samples and every in-pass group
  (lavapipe shades per sample); `prepass0` the prepass draws and group;
  `sunshadow0` `gpu.sunshadow`; `zfeather0` the split, depth copy and soft
  effects (they draw as plain `fx`); `fxdraw0` 116 draws and a quarter of
  the fragments; `film0` the post pass.
- `distortion0`, `glow0` and `dof0` move nothing at this view (no glass
  or sprite to distort, no glow in the vision set, no sighted weapon).
  `specular0`, `normalmap0` and `fog0` change no counter, only pixels:
  `cod4_live_sweep_switches_change_the_frame` draws the held view (640 x
  384, 4x MSAA) under each (`fog0` under a stand-in exp fog): `specular0`
  moves 134543 pixels, `normalmap0` 136553, `fog0` 85858, `film0` 245311,
  and the defaults draw the first frame again byte for byte. VERIFIED
  (lavapipe, ours).
- `base` against `base2`: 50.7 and 51.5, the drift between passes.
- Pending: the command above on the real card, for which of these it pays.

## 26. The opaque shaders' arithmetic against 1.7's (P8)

### 26.1 The counters

- Retail: `tools/re/d3d9dis.py --count` over the technique passes
  `--example techset_shaders` writes (`wc_l_sm_r0c0n0s0` out of
  mp_crossfire, the `mc_*` sets out of `common_mp`). It counts
  instructions (no `dcl`, `def` or comment), fetches, flow control, and
  slots with the ps/vs 3.0 macros expanded (`nrm`, `pow` 3, `lrp` 2,
  `m4x4` 4, `sincos` 8). Both arms of each branch are in the bytecode, so
  it is the shader's size, not one pixel's path.
- vcod: `renderer::shader_ops` (`SHADER_OPS=1 cargo test -p vcod --lib
  shader_ops -- --nocapture`; `SHADER_OPS=2` adds each function's share).
  It writes a material's uniform switches into the WGSL as literals,
  parses it with naga and walks the IR from the entry point: calls
  inlined, a known branch takes one arm, an unknown one both, a counted
  loop its trips, constants folded. `slots` weights naga's expressions as
  ps_3_0 expands the same macros. It keeps dead code the driver would
  drop (`surface`'s CoD2 normal on a CoD4 path, about 8 slots).

### 26.2 The table

Technique 9 is `lm_sm_sun_*` / `lp_sm_sun_*` (sun and shadow map), 7 no
primary light, 8 the sun without the map, 11 a spot with its map. `(+n)`
are `textureNumLevels`/`textureDimensions` queries, left out of vcod's
slots. Columns: before this section, after it, and current (after 27's
volume fetch and 28's taps; split per pipeline in 29). VERIFIED (retail:
bytecode; vcod: the counter):

| path | retail ps instr / fetch / flow / slots | retail vs slots | vcod fs fetch / alu / slots before | after 26 | current slots |
|---|---|---|---|---|---|
| `wc_l_sm_r0c0n0s0` t9 | 131 / 19 / 11 / 140 | 37 | 19 (+3) / 202 / 244 | 19 / 152 / 191 | 125 |
| `wc_l_sm_r0c0n0s0` t7 | 41 / 6 / 0 / 48 | 33 | 7 (+3) / 85 / 101 | 7 / 74 / 87 | 87 |
| `wc_l_sm_r0c0n0s0` t8 | 57 / 7 / 0 / 64 | 33 | 7 (+3) / 85 / 101 | 7 / 74 / 87 | 87 |
| `wc_l_sm_r0c0n0s0` t11 | 89 / 12 / 0 / 99 | 37 | 11 (+3) / 170 / 206 | 11 / 159 / 192 | 192 |
| `mc_l_sm_r0c0n0s0` t9 | 116 / 17 / 8 / 125 | 47 | 18 (+4) / 201 / 243 | 18 (+1) / 151 / 190 | 110 |
| `mc_l_sm_r0c0n0s0` t11 | 78 / 10 / 0 / 88 | 47 | - | 10 (+1) / 159 / 192 | 178 |
| `mc_l_sm_r0c0n0` t9 | 92 / 15 / 8 / 96 | 46 | 16 (+3) / 173 / 209 | 16 (+1) / 123 / 156 | 76 |
| `mc_l_t0c0n0s0` t8 | 53 / 5 / 0 / 61 | 43 | 6 (+4) / 85 / 101 | 6 (+1) / 74 / 87 | 73 |
| world `vs_main` (CoD4 set) | | | 0 / 13 / 17 | 0 / 12 / 15 (fog included) | |
| entity `lp_sm_sun` (`dynamic_model` `fs_main`) | as `mc_*` t9 | | one fetch and one size query more | 16 / 368 / 408 | 119 |
| entity `vs_main` | | | 108 alu | 69 alu / 73 slots | |

vcod's vertex stage reads float positions and frames where retail decodes
packed normals (`mad v3, c8.xxxy, c8.zzzw` and the `cross` for the
binormal), so its 15 slots against 33-47 are not a gap.

### 26.3 What changed

1. Size queries: `sample_image` asked `textureNumLevels` on every fetch.
   The material uniform's free `flags.w` carries which maps have mipmaps
   (`MIP_*`, read off the view's texture at bind) and the world shader
   calls `sample_mipped`. Same pixels.
2. Sun shadow taps: `cod4_sun_pcf` scales `at` once, adds the taps in
   texels and compares a `vec4` of the four depths, as retail's `add`,
   `cmp`, `dp4 0.25`. The taps are 2^-k of the atlas and its size 2^k
   texels, so the sum rounds the same: same pixels. 135 slots for three
   calls -> 96 (then 28).
3. Fog per vertex, a retail mismatch fixed: every fogged 1.7 technique
   computes `saturate(exp2((d * fogConsts.z + fogConsts.w) * log2 e))` in
   the vertex shader (`exp o3.w_sat` in `lm_sm_sun_s_tc0n0_sm3.hlsl` and
   `lp_sm_sun_s_tc0n0_dtex_sm3.hlsl`; cod4-world.md 11.1) and the pixel
   lerps by the interpolated value. A CoD4 set's `vs_main` now writes it
   (`VsOut::fog`) and `cod4_lit`/`fs_cod4_model` lerp by it
   (`finish_fog`); CoD2 and water keep per-pixel fog. Fogged frames move
   1-3 levels on up to a few thousand pixels of 640 x 384. VERIFIED
   (bytecode; the frames).
4. Normal-mapped normal, a last-bits retail mismatch fixed: 1.7 takes `N +
   x T + y B` off the vertex's frame (`mov r1, v2; mad r1, r0.x, v4, r1;
   mad r1, r0.y, v3, r1; nrm`). vcod had sent CoD2's `N - T - B, 2T, 2B`;
   a CoD4 set's vertex now sends N, T and B as they are (and skips the
   half angle no CoD4 path reads), and the pixel does retail's two `mad`s.
   Frames move 1-2 levels on a few pixels. VERIFIED (bytecode; the
   frames).
5. Entities: `fs_main` no longer fetches CoD2's dynamic shadow for a CoD4
   probe stage, and `vs_main` no longer runs CoD2's probe grid per vertex
   for a CoD4 set. Same pixels.

Frames (items 1, 2, 5 byte for byte; 3 and 4 as stated) on the 38
deterministic `cod4_live` frames of the time. VERIFIED.

### 26.4 What is left, ranked by slots

1. The entity's lighting block: done in 27.
2. The shadow taps: done in 28.
3. One pipeline for techniques 7 to 13: done in 29.
4. Precision: 1.7's lit shaders are `_pp` throughout, vcod's f32. Modern
   drivers mostly run D3D9 `_pp` at full precision. INFERRED. Open.

## 27. The model lighting block in one volume fetch (P11)

1.7 reads a model's block with one `texld` of `modelLightingSampler` (s4,
`dcl_volume`): `texld r1_pp, r1, s4` in `mc_l_sm_r0c0n0s0` technique 9's
pixel shader, at the block centre `v7` plus the normal over its longest
axis times `lightingLookupScale` (`mul r1.xyz, r1, c5; mad r1.xyz_pp, r1,
r0.y, v7`). VERIFIED (bytecode, `tools/re/d3d9dis.py`). The image is one
256 x height x 4 A8R8G8B8 volume (`CreateVolumeTexture` at 0x62f6dd,
cod4-world.md 3.2). VERIFIED.

vcod now does the same: entities and the view model write their blocks
into a 256 x 512 x 4 RGBA volume (`entity_material::Cod4Volume`, group 3
binding 6; the light set carries the block's centre, not its 64 texels)
and `cod4_block` is one `textureSampleLevel`; the static models' volume is
a 3D texture (group 2 binding 8) read by `model_volume` in one fetch. The
lit world pass then binds 17 images, so `renderer::device_limits` asks for
the adapter's `max_sampled_textures_per_shader_stage`. Since 54 both
volumes are plain textures of the tables group (`ent_volume` at binding
13, `model_volume` at 12). VERIFIED (ours, `tables.wgsl`). Slots: entity
t9 408 -> 185, entity t11 440 -> 217, static model t9 190 -> 176 (current
values in 26's table). The hardware filter weights at fixed-point
precision, so lit models move up to 2 levels (4 on the `sweep_*` frames),
inside the HLSL gates
(`cod4_entity_set_lights_a_normal_mapped_sphere_as_the_hlsl_does`, 2
levels; `cod4_model_shades_its_volume_block_as_the_hlsl_does`, 3).
VERIFIED (lavapipe). The static model paths keep one `textureDimensions`
(the volume's height varies by map).

## 28. The sun shadow taps in a comparison sampler (P12)

Retail's taps: `wc_l_sm_r0c0n0s0` technique 9 (mp_crossfire) runs each
call as four `add`s of a tap to `s`, four `texldl` of
`shadowmapSamplerSun` (s4, `dcl_2d`), one `add` of `-s.z` to the four
reds, one `cmp` to 1 or 0 and a `dp4` with 0.25: 11 instructions plus four
`mov`s gathering the reds, 14 slots. The taps are `def c8` (1/2048,
-1/8192) and `def c7.z` (1/4096) both ways: (-0.5, 0.25), (0.25, 0.5),
(-0.25, -0.5), (0.5, -0.25) texels of the 1024 x 2048 map. The compare is
ALU work; the sampler only filters (point) and addresses (clamp).
VERIFIED (bytecode). Its point filter and clamp are a reading of the
technique's sampler state. INFERRED.

`cod4_sun_pcf` now takes four `textureSampleCompareLevel` through a
`sampler_comparison` (camera group binding 20,
`cod4_sunshadow::receive_sampler`: nearest, clamp to edge, `LessEqual`)
at `s.xy * (2/3, 1)` plus the taps in atlas uv (the partitions are the
left 1024 of the 1536 wide atlas), then a `dot` with 0.25. The taps ride
the coordinate because `offset` takes whole texels. The spot taps
(`cod4_spot_shadow`) are unchanged: their clamp to the light's 512 tile
keeps four lights' tiles apart in one column. Slots: one call 32 -> 10
(retail 14, whose compare and gathering cost slots here), the t9 paths 66
fewer each (26's current column).

Two roundings changed, no rule: a tap's texel was `floor((at + tap) *
1024)` in f32 and is now the sampler's `floor(uv * 1536)` at sub-texel
precision, so a lookup on a texel edge can land a texel over; and the
sampler clamps at the atlas's 1535, not the sun's 1023, so a tap past the
sun's right edge reads the spot column, reached only in the far
partition's edge fade where the map's weight goes to 0. Deterministic
frames moved by 1 pixel each; an outdoor wall's shadow edge (the first
`mp_tdm_spawn` at 20 up, turned 90) by 38 pixels, one column. VERIFIED
(the frames).

## 29. One lit pipeline per path, as 1.7 compiles a technique (P10)

`fs_main` and `fs_cod4_model` (`cod2_world.wgsl`) served techniques 7 to
13 off uniforms, where 1.7 compiles one shader per technique and
material combination. Now:

- `cod2_world.wgsl` reads the switches through `switches()`,
  `alpha_test()` and `light_kind()`: with the override `LIT_SPLIT` they
  return the pipeline constants `LIT_FLAGS`, `LIT_TEST`, `LIT_LIGHT`,
  without it `mat.flags.x`, `mat.flags.y` and `sun.src_col.w`. `vs_main`
  reads no constant, so the prepass keeps one vertex stage and its
  `@invariant` depths.
- A CoD4 world or model set (`LitEntry::Main` or `Cod4Model` with
  `PhongLit::cod4`) takes a pipeline keyed by `renderer::cod2::LitPath`:
  its material's `M_*` and `AT_*` and its group's light kind (none, sun,
  omni, spot). CoD2, static props and water keep the unsplit shader. The
  prepass's EQUAL pipelines split the same way.
- The load collects every key its binds ask for and compiles them in
  `Cod2Builder::finish_keeping` on eight threads off one queue
  (`par_build_on`, 34) before the first frame; each is kept in `LitShared`
  across loads. `r_vc_normalMaps 0`'s pipelines are made on the first
  switch off. A lit pipeline bound after another keeps the groups and the
  tangent buffer bound.
- `VCOD_LIT_SPLIT=0` at load keeps the one shader, for an A/B.

What a path runs is unchanged (`split_pipelines_run_their_path_alone`).
What a fragment stage compiles (every arm the walk cannot fold, the frame's
switches unknown), VERIFIED (counter):

| path | retail slots | runs (slots / fetch) | compiled unsplit: fetch / slots / branches | compiled split |
|---|---|---|---|---|
| `wc_l_sm_r0c0n0s0` t9 | 140 | 125 / 19 | 61 / 345 / 83 (`fs_main`) | 40 / 145 / 27 |
| `wc_l_sm_r0c0n0s0` t7 | 48 | 87 / 7 | same | 28 / 106 / 22 |
| `wc_l_sm_r0c0n0s0` t8 | 64 | 87 / 7 | same | 28 / 106 / 22 |
| `wc_l_sm_r0c0n0s0` t11 | 99 | 192 / 11 | same | 32 / 211 / 26 |
| `mc_l_sm_r0c0n0s0` t9 | 125 | 110 / 17 | 44 / 272 / 63 (`fs_cod4_model`) | 38 / 130 / 26 |
| `mc_l_sm_r0c0n0s0` t11 | 88 | 178 / 9 | same | 30 / 197 / 26 |
| `mc_l_sm_r0c0n0` t9 | 96 | 76 / 15 | same | 29 / 89 / 18 |
| `mc_l_t0c0n0s0` t8 | 61 | 73 / 5 | same | 26 / 92 / 22 |

The split fetch counts include both arms of `sample_mipped` per map. The
opaque sets' alpha test is a constant 0, so their split stages hold no
`discard`. Whether the driver allocates fewer registers is INFERRED: no
profiler here. `lit_pipeline_register_census` (ignored) builds the
unsplit stages and every row's split one behind a `LIT_REGS` line for a
driver that prints shader statistics.

Load (lavapipe, the `cod2 lit:` line): mp_crossfire 87 lit pipelines, 57
prepass, 205 ms compiling split (unsplit 8 and 5, 29 ms); mp_crash 60, 42,
134 ms (unsplit 27 ms). One at a time on the loading thread the split had
taken 1266 and 825 ms. Per frame: 618-621 pipeline binds (73-81 unsplit),
cut to 118-135 by 33's draw order. Frames: split against unsplit byte for
byte in one build. VERIFIED.

Pending, real card: the held view with and without `VCOD_LIT_SPLIT=0`,
reading `gpu.opaque` and the load time; with a GPU profiler, the `cod2 lit
pipeline` draws' register count and occupancy, split against unsplit.

## 30. The gamma pass folded into the post pass, the feather copy kept (P14)

### 30.1 The gamma pass

- 1.7 has no overbright bits: iw3mp.exe's dvar names hold `r_gamma`
  (0x7046d8) and `r_ignorehwgamma` (0x7046f8) and no `r_overBrightBits`;
  the only "overbright" string is a spot light dvar's description.
  VERIFIED (strings). `gamma::overbright_bits` says 0 for CoD4 whatever
  the window, as for CoD2.
- At `r_gamma` 1 with no overbright bits the ramp is the identity
  (`GammaPass::identity`). A frame that runs the post pass (a CoD4 level's
  film, glow or depth of field, or `vc_hdr`) then draws it and the 2D
  straight into the swapchain, cleared to black first, and skips the gamma
  pass (`Renderer::render`'s `gamma_direct`). Conditions: the swapchain is
  `Rgba8Unorm` (the window asks for it where the surface lists it, else an
  sRGB format, where the gamma pass linearises), it is opaque (the 2D's
  blends leave alpha below 1, which the gamma pass overwrote), and no
  shellshock capture reads the gamma scene that frame. A CoD1 or CoD2
  frame without the post pass keeps the gamma pass (its glow, `blurWorld`,
  bloom and shafts work in the gamma scene); so does every game with
  `r_gamma` off 1 or CoD1's overbright doubling (cod11-gamma.md 4).
  VERIFIED (ours).
- `pipeline_check`'s offscreen target is `Rgba8Unorm` too; its readback
  swizzles to BGRA with alpha 255, as an opaque swapchain shows.

Frame writes (24's census): held view 78963440 -> 70669040 bytes, median
74769136 -> 66474736, the gamma pass's 8294400 and a full-screen read of
the gamma scene gone. VERIFIED (ours). Frames: the 46 deterministic ones
byte for byte, `saw_mounted` one pixel by one level (the old offscreen
target was `Bgra8UnormSrgb`, so every frame went through a linearise and
an sRGB encode; INFERRED). VERIFIED (frames).

Pending, real card: `r_gamma` 1 at the held view, `gpu.total` against
before; then the Brightness slider should still brighten the picture (the
gamma pass comes back off 1).

### 30.2 The feather copy, not folded

At a feather the copy at the split held every depth-writing draw before
it; vcod's prepass then took only opaque lit world draws without alpha
test, polygon offset or water (`Cod2World::takes_prepass`) plus the
entities' opaque first stages. Per frame (a scratch count over
`cod4_worldfx_live` and `cod4_live_crossfire_frame_writes`) the prepass
missed 1-52 alpha-tested, 0-29 offset and 0-9 other opaque depth writers
against 29-620 it took. VERIFIED (ours). A `floatZ` from that prepass
would have faded sprites over foliage, fences and decals against the
depth behind them. Section 35 folds it at one sample with 1.7's own
prepass set.

## 31. The CPU frame: world bundles, the held cull, ragdolled corpses (P13)

Real-card CPU side then (7, 19): about 6-7 ms, `submit` 2.07, `encode`
0.96, `bodies` 1.21, `cull` 0.56, `hud` 0.46, `fxdraw` 0.45, `fxstep`
0.31, `gather` 0.30; retail 4.3-5.3 ms a frame.

`finish` apart from `submit`: wgpu 30 defers an encoder's work (a pass
only queues commands; `CommandEncoder::finish` validates, tracks every
resource and records into the driver, `wgpu-core`
`command::encode_commands`). The profile times `finish` between `encode`
and `submit`; on lavapipe `submit` is the rasterizer's wait, `finish` CPU
only.

What changed:

1. World runs replay from render bundles (`WorldBundles`, `renderer/bundles.rs`).
   The main pass's items between two non-world items or pass breaks are
   one run; each frame `emit_world_draw` records the run into a
   `Recording` (a handle clone each, no validation). A run whose commands
   equal last frame's at the same place replays its bundle, made on the
   second frame the commands held; one that changed replays its commands
   into the pass, so a view that changes every frame never pays for a
   bundle it uses once (trap: a bundle on every change lost 0.24 ms
   `encode` for 0.15 `finish` in the fight). A run binds its vertex, index
   and camera groups itself. CoD4 only; `VCOD_WORLD_BUNDLES=0` turned it
   off. A bundled run's static models stamp under `world` in the GPU
   groups. Since 2026-12-10 the lit world draws as multi-draw runs in
   every game, and the world bundles and `VCOD_WORLD_BUNDLES` are gone. A
   CoD4 stretch of world items still stamps under its first item's group
   (25.3); a CoD2 one stamps where its group changes, as before.
2. The cull is kept while the eye, the view and the LOD ramp hold bit for
   bit (`Renderer::cull`'s inputs): a held view walks no cells.
3. A corpse whose ragdoll runs or sleeps no longer poses and skins the
   death anim under it (`Cod4Players::posed`) and keeps no tags. Since
   2026-11-27 it poses the death anim again, unskinned, for the bones the
   ragdoll does not set (cod4-player-anims.md 10.7.2). A ragdolled
   corpse costs 12.9 us a frame for that pose (the death anim's locals
   and `worlds_of`) and 6.2 us for `Ragdolls::feed` and the skin lookup
   (19.1 us in all) at 4 ms frames, 19.9 and 8.8 us at 100 ms ones, six
   corpses over 32 s of a live server's killed bots (test profile,
   opt-level 1, lavapipe not involved; a temporary timer around the two
   calls, removed). Six corpses cost 0.1 ms of a 6-7 ms frame, so
   nothing is cut: the pose is the input of the feed and cannot be
   skipped without its own freshness test, and the feed's work is
   per-frame by design. VERIFIED (the runs, ours).

Lavapipe (640 x 372, one sample, mp_crossfire): held view `finish` 0.54
-> 0.45 ms (405 of 405 world draws bundled, three runs), `cull` 0.22 ->
0.00; fight `bodies` 2.94 -> 2.15 (p50 2.58 -> 0.52), within the views'
spread elsewhere. VERIFIED (lavapipe, ours).

Not done then: sorting world draws by pipeline (done in 33); posing only
visible bodies (an unseen body still casts a sun shadow into the view and
fires its tracers and flashes from its tags; open); a HUD and `fxdraw`
cache (33 cut the HUD's dvar reads instead).

## 32. Effects culled and faded as 1.7's, and the feather's extra (P18)

cod4-effects.md 18 has the spawn and draw path with addresses. vcod had
culled an element's spawn by its `spawnRange` only; 1.7 also culls a flag
0x4 element's spawn against the view frustum and scales every element's
alpha by its `fadeInRange` / `fadeOutRange`. Both rules are in. At the
sedan spot that drops or fades (VERIFIED, `--example fx_ranges`):

- `fire/firelp_small_pm` element 2 (`gfx_smk_white_atlas`), the nearest
  fire's smoke 1182 units off: alpha 23/255 (fade in 1000 + 200). vcod had
  drawn it whole, the smoke column over the town retail's frame lacks.
- `dust/dust_wind_slow_yel_loop` element 1 (`gfx_smk_white_atlas`), 1600
  units off behind the view: frustum culled (radius 250).

Nothing else there is culled by 1.7 and drawn by vcod: no cell, portal or
visibility test stands between an effect and its pixels (cod4-effects.md
18).

Sweep (25) on lavapipe at the sedan and crossfire views, 1920 x 1080: the
fill does not move with the change within the runs' spread (fragment
counts swing 15-fold between passes of one build as ambient dust drifts
through). Here feathered sprites do draw (`fxsoft` up to 1.05 million
fragments); `r_zFeather` 0 saved 4-10 ms in each build, the split (2.1-3.3
ms), the depth copy (2.3-3.5 ms) and the feathered blend. VERIFIED (ours).

Per fragment 1.7's `zfeather.hlsl` and vcod's `fs_soft*` match (one
`floatZ` read, shaded once a pixel under MSAA, blended per sample). The
extra was per frame: 1.7 writes `floatZ` in its depth prepass, vcod split
the pass and copied (cut in 35). On a real card the split's store and load
are 33 MB a frame at 1080p and one sample, 133 MB at four. INFERRED (the
sizes). Copying the depth attachment as a texture may also leave a card's
depth buffer decompressed for the rest of the frame. INFERRED, not
measured.

Pending, by eye: whether the town still shows smoke by the sedan, against
retail's screenshot.

## 33. 1.7's draw order, the HUD's dvars and the marks' gather (P17)

### 33.1 The draw order

A CoD4 batch draws at its first soup's place in 1.7's order (primary
light above material, the world list in the zone's surface order,
`materialSortedIndex` by `Material_Compare`; cod4-world.md 12;
`MapWorld::soup_order`, `cod4_places`). `VCOD_C4_DRAW_ORDER=0` at load
keeps CoD1's sorted shader list order. `cod4_live_crossfire_draw_census`,
joined draws, old order then new. VERIFIED (census):

| view | pipelines | bind groups |
|---|---|---|
| 5232 -888 240, yaw 225 | 618 -> 118 | 1415 -> 1529 |
| same, yaw 270 | 621 -> 135 | 1455 -> 1583 |
| 3990 -1110 60, yaw 180 | 130 -> 46 | 393 -> 415 |

At `cod4_perf.sh`'s held view (1280 x 772): 292 -> 69 pipelines, 878 ->
924 bind groups. Same draws; material groups rise about 8% as a
material's batches under two lights are now apart, as retail binds them.

Pixels moved only where two surfaces meet at one depth and the later draw
takes the pixel under LessEqual or EQUAL: mp_crash's arcade floor overlay
(501-756 pixels, up to 195 levels), mp_crossfire's bullet-hole decals on
the plaster wall through the left window (1745-2016 pixels, up to 55
levels), and 1-14 pixels along seams elsewhere. Where depths tie to the
bit retail's order decides those pixels, so the new frames take its side.
VERIFIED (the frames). Which is closer to retail's pixels needs a retail
capture of the same view, not made.

### 33.2 The HUD

`Cod4Hud::server_dvar` was 0.23-0.28 ms of `hud.build`'s 0.39-0.43: the
menus ask 30-54 dvars a frame, each copying all 128 name slots into
Strings. It compares the configstrings in place (`configstring_bytes`):
0.06 ms, `hud.build` 0.19. No cache: configstrings change under `d` and
fades run off render time. VERIFIED (scratch timers).

### 33.3 `fxdraw`

The fight's 0.34-0.45 ms: quads 0.08-0.13 (sort 0.02), upload 0.07-0.09,
clouds and lights under 0.01, marks 0.17-0.27, of which placing the
frame's impacts 0.04-0.20 for 0.6-0.7 impacts a frame.
`marks::mark_fragments` now skips a triangle wholly past one side of the
gather box grown by 1 (the clip epsilon is 0.5), and `chop` keeps its
distances on the stack: about 0.03 ms an impact. The marks code is shared
with CoD1 and CoD2; the fragments are the same. VERIFIED (scratch timers).

Lavapipe (1280 x 772, one sample): held `hud` 0.49 -> 0.30 ms; fight
`hud` 0.43 -> 0.23, `fxdraw` 0.45 -> 0.29. VERIFIED (lavapipe, ours).

Pending, real card: the held view with and without `VCOD_C4_DRAW_ORDER=0`
(`encode`, `finish`, `submit`, `gpu.opaque`, `pipelines`, `hud`); by eye,
mp_crash's arcade floor and mp_crossfire's plaster wall against retail.

## 34. Connect to the first frame in game, every game (P20)

### 34.1 The tool

Every load logs one timeline at info, `load profile <what>: <ms> ms to the
first frame`, then a line a step (start ms off the load's start, length,
step): the window, the handshake, the gamestate, each map load's laps
(`vcod_common::laps::Laps`), the level prewarms, the first frame drawn in
game. A load starts at the process start under `--connect`, at a
`connect`, or at a map change, and ends at the first frame whose session
is live (`laps::begin_load`, `laps::end_load`).
`VCOD_LOAD_PROFILE=<path>` appends the same lines to a file. VERIFIED
(log).

### 34.2 Before and after

`tools/cod4_perf.sh` (lavapipe, two shooting bots), process start with
`--connect`, three runs a side alternated, medians, ms. Lavapipe compiles
pipelines and uploads on the CPU, so those steps are larger than a real
card's. VERIFIED (log):

| | CoD1 mp_carentan | UO mp_cassino | CoD2 mp_toujane | CoD4 mp_crossfire |
|---|---|---|---|---|
| connect to first frame, before | 2410 | 3157 | 2234 | 7577 |
| after | 1731 | 2364 | 1956 | 6986 |
| level prewarm (CoD2: level models), before | 935 | 1092 | 372 | 1508 |
| after | 250 | 306 | 266 | 643 |
| CoD4 map load on the join thread, before / after | | | | 1073 / 808 |

What changed:

- `Renderer::upload_dynamic_models` uploads a level's models as one batch
  in the same order: skin pipeline keys read first
  (`EntityMaterials::skin_pipeline_keys`) and built at once
  (`EntityMaterials::prewarm`, `par_build`), images decoded on every core
  (CoD1's mipped too, `prepared_skins`). The CoD1/UO
  (`EntityScene::prewarm`), CoD2 (`Cod2Draw::preload` through
  `entities::resolve_models`) and CoD4 (`Cod4Client::prewarm`) prewarms
  take it; viewmodel preloads decode their skins the same way.
- The mark prewarm builds its stages' pipelines at once
  (`MarkPass::prewarm`): CoD1 marks 88 -> 31 ms.
- CoD4: the stock zones (`common_mp`, the sound zones) are walked during
  the handshake on their own threads (`cod4_fly::walk_stock`), or beside
  the map's zone on a map change; the HUD's assets come off the same walks
  (`cod4_fly::hud_assets`, gate `hud_assets_match_their_own_walk`). Each
  zone is walked once a load (before, the HUD walked the four HUD zones
  and the map's again, 530 ms).
- The CoD4 lit pipelines compile on eight threads off one queue
  (`par_build_on`).

Nothing is built twice (`by_skin`, `uploaded`, the model caches, the vm
cache), and the upload and material slot orders are unchanged.

Not done: the window and renderer (350-620 ms) and the CoD4 world's GPU
state (800-1000 ms) are mostly lavapipe's pipeline compiles, which a real
driver caches on disk. A second load of the same map re-walks its zones
(a kept `Walked` holds the whole zone and doubles the resident set; taken
up in 34.7). CoD2's
first frame (500-650 ms) is lavapipe's first draw of every pipeline.
CoD4's handshake (3.2 s) is the gamestate's fragments 350 ms apart at
`sv_maxRate` 5000 as 1.7 paces them (cod4-handshake.md 3), not a client
cost.

### 34.3 What 1.7 does at load

- Zones load on a database thread: the setup at 0x50b480 calls
  `CreateThread` (import 0x6911b4) with entry 0x48ade0 stored at
  0x14e8a00; `"Failed to create database thread"` (0x6d39d4) is pushed at
  0x4ff2f6 on failure. VERIFIED (disassembly). That the main thread draws
  the loading screen meanwhile is INFERRED from the thread split.
- `"Loading fastfile %s"` (0x6d38a4) is printed at 0x48a0bf for each zone
  in turn. VERIFIED (disassembly).
- `r_preloadShaders` registers at 0x62d42e (dvar pointer 0xd569744; help
  text at 0x707618: "Force D3D to draw dummy geometry with all shaders
  during level load; may fix long pauses at level start."). 0x488bb2
  tests its value after a loaded asset (0x489e50 with type 5) and, when
  set, stores it in a 1024-entry ring at 0xd53e5e0. VERIFIED (disassembly
  and string). That the ring feeds the dummy draws is INFERRED. So 1.7
  leaves shader warm-up to a dvar; vcod's prewarm is that warm-up always
  on.

Not taken on a card: this change's own before and after. 34.4 has a
card's join timelines from two later builds. Pending, by eye: the first
shot, frag and tracer should not hitch.

### 34.4 What a load keeps and what it skips (perf/client-mem)

What changed, none of it in what a frame binds or draws (read off the
draw paths, then the frames compared on a card, below):

- A world material or static model skin that draws through its stages
  (`Pass::Stage`: every CoD2 and CoD4 one, CoD1's scripted ones) binds
  white for its base image, which only the legacy draw, the cut shadow
  cast and the implicit dlight copy read, none of them on a staged batch.
  The pak its skipped read would have flagged is flagged without reading
  (`assets::mark_material_image`, `mark_skin_image`,
  `prop_skin::mark_colour_map`), so the `cp` list holds.
- The other world materials and prop skins decode and mip on every core,
  a few a core at a time, and upload in first-use order.
- The model image cache (`Renderer::model_images`) lives for one upload
  batch and the map; before, it held every model image of the session.
- A dynamic model's skin uploads once a map (`DynamicPass::skin_images`)
  where every LOD of every model uploaded its own copy, and its LODs carry
  no bone buffer.
- The client drops the parsed `MapWorld` once the renderer has loaded it.
  A renderer rebuild (`vid_restart` with a changed `vc_hdr`, sample count
  or image setting, CoD4's `r_applyPicmip`) reads the map again: CoD1's
  `.bsp`, CoD2's `.d3dbsp`, CoD4's zone walked again (`cod4_fly::load`;
  since 34.7 the zone cache's walk).
- Pipelines kept across loads beside the lit ones: the four `floatZ`
  writers, water's shader and pipelines, the CoD4 world fx pass
  (`WorldFxKeep`), and the `r_vc_normalMaps` 0 variants.
- CoD1's leaf light trace world (`StaticLighting::collision_for`) builds
  beside the batches.

The trace world alone, release, this box. VERIFIED (scratch timer, ours):
`CollisionWorld::build` takes 26.1 ms on mp_carentan (6.3 MB), 12.8 on
mp_brecourt (3.6 MB) and 28.0 on mp_harbor. The play world does not stand
in for it: it traces under the client's patch arithmetic
(`Arith::for_client`) with its brush models unlinked, and offline modes
build none.

On a card: an AMD Radeon 780M (RADV PHOENIX, Mesa 26.3.1), release
builds, stack/p23 3b4ec6fc8 against perf/client-mem 7a8613e9c, 2026-11-21.
Each run starts the base build's vcod-server on 127.0.0.1 with four
shooting bots and a client joined as a spectator under
`VCOD_LOAD_PROFILE`; 8 s after the join's first frame it reads the
client's VmRSS and VmHWM, changes the map on the server's console, and
reads them again after that load. Three rounds, each game and build in
turn, medians (ms, MB). VERIFIED (live runs on the 780M, ours):

| | p23 | perf/client-mem |
|---|---|---|
| CoD1 mp_carentan join, to first frame | 1096 | 957 |
| CoD1 join, world GPU state | 243 | 167 |
| CoD1 change to mp_brecourt, to first frame | 406 | 303 |
| CoD1 change, world GPU state | 209 | 130 |
| CoD1 RSS after join / after change | 255 / 300 | 249 / 303 |
| CoD1 peak RSS after change | 314 | 321 |
| CoD2 mp_toujane join, to first frame | 1058 | 1033 |
| CoD2 change to mp_burgundy, to first frame | 486 | 460 |
| CoD2 RSS after join / after change | 338 / 537 | 322 / 452 |
| CoD2 peak RSS after change | 587 | 513 |
| CoD4 mp_crossfire join, to first frame | 5053 | 4854 |
| CoD4 join, `cod4 prewarm` | 410 | 257 |
| CoD4 map load (`load cod4 map`), mp_crossfire / mp_crash | 631 / 835 | 626 / 828 |
| CoD4 RSS after join / after change to mp_crash | 1297 / 2168 | 1140 / 1974 |
| CoD4 peak RSS after join / after change | 1419 / 2429 | 1419 / 2203 |

The CoD4 frames held byte for byte: `cod4_live` under `VCOD_C4_SHOTS`
(39) wrote 93 files on each build, 93 the same, 109 tests ok each.
VERIFIED (frames on the 780M, ours).

Open: CoD4's map-change timeline (`load profile cod4 map change`) ends 5-6
ms in, on a frame drawn before the new map loads; the map load itself is
the `load cod4 map` lap above. VERIFIED (the client logs). CoD1's peak RSS
after the change rose 314 -> 321 MB; a `malloc_trim` after the load is the
untried follow-up. Both taken up in 34.5.

### 34.5 The heap trim, the CoD4 change timeline, skins and pipelines a load skips (perf/gpu-load-2)

What changed, none of it in what a frame binds or draws:

- After each load's first frame in game the client calls glibc's
  `malloc_trim(0)` on a thread of its own (`laps::trim_heap`, glibc
  builds only) and logs `heap trim: <ms> ms, RSS <before> -> <after>
  MB`. glibc keeps the pages a load's parses and decodes freed, the
  worker threads' arenas included, until a trim.
- A CoD4 session is out of the game while a map change loads under the
  loading screen (`Cod4Client::in_game` is false while `map_load` is
  set), so `load profile cod4 map change` ends at the new map's first
  frame, past the zones, the world's GPU state and the prewarm. The same
  test holds `--exec-in-game` and `cl_avidemo` (`client_active`) through
  the load.
- CoD2 and CoD4 dynamic models: a skin's image uploads only when its
  entity material reads it (`EntSkin::reads_skin_image`: a `$texturename`
  stage, or the fallback past the stage slots). Every other skin binds
  the materials' white group, its stages binding their images by path,
  and its colour map's pak read is marked without reading
  (`prop_skin::mark_colour_map`), so the `cp` list holds. The entity
  material is built before the skin's image, in the same skin order as
  before, so stage slots and load order are unchanged; the upload order
  differs only in the skins left out and in each kept skin image now
  following its material's own images.
- The four `floatZ` writers are built only for a map with a draw whose
  material writes `floatZ` (`Material::floatz`, every CoD2 map has none).
- Water's pipelines a load has not made before build at once on eight
  threads at the end of the world build (`WaterBuilder::finish`), their
  time in the `cod2 lit` line's compile figure.

Without a card, the CPU side, this box (30 cores), the dev profile
(opt-level 1), each load through the client's own code with the map
dropped as the client drops it. VERIFIED (scratch timer, ours):

| | RSS before trim | after | trim |
|---|---|---|---|
| CoD1 mp_carentan, the bsp dropped | 30 MB | 24 MB | 0.3 ms |
| CoD1 then mp_brecourt, the first map and the bsp dropped | 48 | 27 | 1.0 |
| CoD2 mp_toujane (parse, prediction world), the bsp dropped | 42 | 26 | 0.7 |
| CoD2 then mp_burgundy, the first map and the bsp dropped | 72 | 27 | 1.3 |
| CoD4 mp_crossfire (the worker's `Loader::start_map`), kept | 705 | 438 | 15.2 |
| CoD4 then mp_crash, mp_crossfire dropped | 935 | 417 | 30.9 |

A main-thread allocation loop running beside the CoD4 trim stalled 0.17
ms at worst. VERIFIED (scratch timer, ours).

mp_crash's level models as the csb0 capture's gamestate names them
(`play-1.7-csb0-shooter.txt`, `entity_assets`): 535 models drawing 275
skins, of which one material reads the skin image. The 275
`prepare_skin` calls (a colour map's copy and its mip chain, on the main
thread) take 187 ms and make 107 MB of image; the load now makes one.
VERIFIED (scratch timer, ours; the one that reads it counted off the
materials' stages).

Not taken here: the card's numbers (kit `perf-mem`, after against wave
4), and the frames byte for byte (kit `shots`, `render`); this box has no
Vulkan adapter.

### 34.6 The CoD4 change load after the trim

Kit pack 4 (the 780M box, master4 9e2e5196e against wave4 fe7a1d0a0,
three runs a side, mp_crossfire then mp_crash): the change's `load cod4
map mp_crash` lap rose from 776, 793, 785 ms to 884, 901, 838 ms, while
the join's mp_crossfire lap held (564, 561 past a cold first run,
against 566, 561, 559).
VERIFIED (the kit's client logs). By lap, medians: `map and stock zones`
337 -> 382, `hud assets` 91 -> 115, `entity models` 74 -> 79, `sound and
fx` 117 -> 123, while `mapworld` (56), `clip map` (9) and `player anims`
(72 -> 75) held. On the GPU side `buffers` rose 37 -> 49 and `prefetch`
157 -> 166, `prop skins` held at 0.1 and `stage images` within the runs.
VERIFIED (the same logs). What rose is the laps that fill fresh buffers
(zone reads and inflates, buffer and image copies), not the ones that
compute. The skin skip is not in the map lap, and its own lap held.
INFERRED (the laps).

Of what the two builds differ by, only the heap trim (34.5) acts before
a change:
after the join's first frame it handed back 476 MB (RSS 1190-1195 ->
703-741 MB) that master4 still held when the change loaded. The change
load then takes its buffers from fresh pages, each a page fault and a
zeroed page, where master4 reused the freed ones. The same pair of
loads through `Loader::start_map` on this box (dev profile, mp_crossfire
kept, then mp_crash), with and without a trim between, three runs a
side, the process's transparent huge pages off (`PR_SET_THP_DISABLE`,
4 KB faults as a box without THP `always` takes them): minor faults
126k-146k without the trim, 191k-192k with it (+46k to +66k), and the
mp_crash load 750-781 ms against 796-813 ms. With this box's THP
`always` the faults rise only 15k-30k and the time within the runs'
spread. VERIFIED (scratch timer and `/proc/self/stat`, ours, loaded
box). So the rise is the trim's, paid once by the next load: 40-100 ms
of a change whose first frame is 1755 ms in, against 476 MB less
resident between loads and 1 GB less after a change (34.5). INFERRED
(the two measurements together).

Kept as is: no trim that keeps pages for the next load exists in glibc
(`malloc_trim`'s pad only spares the main heap's top), and the trade
favours the trim. `VCOD_HEAP_TRIM=0` turns it off so the kit can run
the same build both ways. Pending, on a card: kit pack 5's `perf-mem`
trim A/B (`GAMES=cod4`, the build with and without `VCOD_HEAP_TRIM=0`),
whose `change: map load (log)` row should part by the rise above.

### 34.7 The zone cache: a map loaded again, and the stock zones

Before, every CoD4 level load walked `common_mp`, the three sound zones
and the map's zone afresh (the `map and stock zones` lap), the map's on
the loading thread beside the stock ones on another. A scratch timer
(release, this box, three runs) put the stock walk at 200-260 ms and
150 MB of heap, mp_crash's walk and `Map::from_assets` at 140-190 ms and
90 MB, mp_crossfire's at 145-160 ms and 100 MB, `from_assets` alone at
8-14 ms and the `_load` zone under 1 ms. VERIFIED (scratch timer, ours).

What changed: `vcod_cod4::zone_cache::ZoneCache` keeps the `Arc<Assets>` of
each walk under the file's path, length, modification time and bulk flag.
`walk_level` takes the map's zone, the stock zones and `mod.ff` through it
and then keeps those alone, so between loads it holds one level's zones;
the join's stock walk fills it during the handshake. The level's
`Cod4Source` shares the same `Arc`s, and `Map::from_assets` runs each load
as before (the load mutates its `Map`). The `_load` zone is walked each
time. Gate `a_map_loaded_again_reuses_its_walks_and_builds_the_same_level`:
mp_crash loaded twice through one cache builds the same draw lists, entity
text, material names, spawn, sound files and ambient, its second load walks
neither its zone nor `common_mp`, and a load drops another map's zone.
`zone_cache`'s own test holds the key. VERIFIED (ours).

`client_tools cod4_load_profile` (release, this box loaded by other jobs,
`VCOD_PROFILE_MAPS="mp_crash mp_crash mp_crossfire mp_crossfire"`, the
list twice, three runs a side alternated, medians of the loads past the
process's first, ms). VERIFIED (the tool's lines, ours):

| | before | after |
|---|---|---|
| the same map again, whole zone load | 580 | 212 |
| its `map and stock zones` lap | 350 | 9 |
| a change to the other map, whole zone load | 636 | 350 |
| its `map and stock zones` lap | 383 | 128 |
| live heap between loads, mp_crash / mp_crossfire | 0 / 0 MB | 213 / 221 MB |

The first load of a process is unchanged (550-840 ms both sides). The
resident set between loads read the same on both sides in the tool (glibc
kept the freed pages without a trim); in the client the 34.5 trim hands
back what the cache does not hold, so the cache costs about the 213-221 MB
of live heap on these maps. The cache is off in the client's unit tests
(the live tests' memory cap, testing.md "CoD4 live tests", and a connect
screen gate that times a cold load). The change on a card is below.

On a card: an AMD Radeon Graphics iGPU (Renoir/Cezanne, RADV RENOIR,
radv, Mesa 26.3.1), 2026-12-05, release builds of the commit before the
cache (baa4129fb) and master (84633bc2d), three sessions a side
alternated. Each session runs vcod-server (dm, no bots, bound to
127.0.0.1) on mp_crash and a windowed client (1280x800) joined as a
spectator, which then runs 30 s apart: `rcon map mp_crossfire`, `rcon
map mp_crossfire` again, `reconnect`, `rcon map mp_crash`. The ms come
from the client log's load profile (34.1): the whole load to the first
frame, the `cod4 map <name>` lap and its `map and stock zones`. RSS is
the client's `VmRSS` in `/proc/<pid>/status`, sampled each second, 15 s
after the load's first frame (past the 34.5 trim). Medians, the three
runs in brackets. VERIFIED (live runs on the card, ours):

| Load | Build | to the first frame, ms | `cod4 map` lap | `map and stock zones` | RSS after, MB |
|---|---|---|---|---|---|
| join, mp_crash | before | 5001 (5000-5006) | 830 | 217 | 737 (730-753) |
| join, mp_crash | master | 4960 (4958-4961) | 777 | 216 | 1002 (987-1030) |
| change to mp_crossfire | before | 3569 (3537-3590) | 2285 | 918 (908-957) | 801 (776-816) |
| change to mp_crossfire | master | 2864 (2821-3010) | 1571 | 244 (237-274) | 1049 (1034-1071) |
| `map` of the running map | before | no load | | | 820 (797-835) |
| `map` of the running map | master | no load | | | 1068 (1054-1090) |
| `reconnect`, mp_crossfire again | before | 5932 (5881-6190) | 1431 | 415 (397-465) | 911 (862-927) |
| `reconnect`, mp_crossfire again | master | 5650 (5597-5675) | 1180 | 35 (25-40) | 1128 (1120-1141) |
| change to mp_crash | before | 3422 (3419-3441) | 2144 | 850 (840-851) | 975 (955-976) |
| change to mp_crash | master | 2439 (2369-2786) | 1170 | 229 (225-229) | 1176 (1174-1222) |

- A `map` of the running map is no level load in the client on either
  build: the new gamestate names the loaded map and
  `Cod4Session::take_map_change` logs "the map stays loaded" and keeps
  it (`play/cod4.rs`). The cache's same-map case is reached by a load
  that drops the level, here a `reconnect`. VERIFIED (the client log).
- A change to the other map is 0.7-1.0 s faster to its first frame,
  most of it the `map and stock zones` lap (918 -> 244, 850 -> 229 ms:
  `common_mp` and the sound zones come from the cache, the new map's zone
  is walked). On this card the base's change lap ran 2.2-2.5 times
  `client_tools cod4_load_profile`'s 383 ms on the other box. INFERRED
  (the laps).
- A reconnect to the same map walks no zone (415 -> 35 ms); its first
  frame is 0.3 s sooner, and the handshake (about 3.3 s on both) is the
  rest. VERIFIED (the client log's laps).
- The resident set after each load is 200-265 MB higher on master, the
  cache's live heap of the table above plus what the trim cannot hand
  back. The commits between the two builds beside the cache are not
  separated here. INFERRED (the two builds' RSS).

## 35. `floatZ` written in the depth prepass, no split and copy (P22)

### 35.1 What 1.7's prepass draws

All iw3mp.exe, read off the disassembly.

- `R_DepthPrepassCallback` (0x658f40, handed to the draw call at
  0x6590fb) turns the scissor on (render state 0xae), then reads the
  view's `needsFloatZ` byte (`GfxViewInfo`+0x13a8, 0x658fa6). Set, it
  binds render target 5 (`mov eax,0x5`, 0x658fb4, into 0x632b60), draws
  the clear quad with the material at 0xcc9a2cc (0x636e90), writes (0, 0,
  0, 1) into the code constant at `+0xb60` (`depthFromClip`,
  0x658fe0..0x658ff9) and takes technique 1; clear, target 6 and
  technique 0. It then draws two surface lists through `R_DrawSurfs`
  (0x612260), `GfxViewInfo`+0x6304 and +0x632c, each a copy with the
  technique patched in (0x659021, 0x65904e). VERIFIED (the code). The
  names (`R_RENDERTARGET_FLOAT_Z`, `TECHNIQUE_BUILD_FLOAT_Z`, `litInfo`,
  `decalInfo`) are INFERRED.
- `R_SetupMaterial` (0x648f10) sends a technique of 1 or less to
  `R_SetPrepassMaterial` (0x648df0): a draw surface's prepass key (bits
  40..41, `shr ecx,0x8; and ecx,0x3` on the high dword) of 3 draws
  nothing; the material is `sortedMaterials[materialSortedIndex]`
  (0xcc98280), on key 0 with `stateFlags` 0x1 (`Material`+0x3d) the one at
  0xcc9a2e0 (`depthPrepassMaterial`); a null `techniques[1]` (`+0x40`,
  `+0xc + 4 * technique`) draws nothing. VERIFIED (the code).
- So the prepass draws the lit and decal lists, world, static models and
  entities alike: every surface whose material has prepass key 0, 1 or 2
  (0x6211d0, cod4-world.md 12.2) and a `build floatz` technique. Blended
  materials have key 3 (every blended world material of mp_crash and
  mp_crossfire, a scratch census of `MaterialOrder::prepass`). VERIFIED
  (the census).
- Key 1 is the alpha-tested ones: their technique 1 is
  `build_floatz_test`, whose pixel shader (`floatz_build_atest.hlsl`)
  `texkill`s on the colour map's alpha times the vertex alpha minus
  0.50196 and writes the vertex shader's `depthFromClip` dot as `oC0`; its
  state has no alpha test and no polygon offset, as every technique 1
  state on those maps. VERIFIED (`--example techset_shaders` on
  `wc_l_sm_t0c0n0s0` through `tools/re/d3d9dis.py`, and the states). A
  model material with a polygon offset in its lit state draws there
  unoffset when its key allows (`mc/mtl_brush_toujanebigbushy`, key 2)
  and not at all with key 3 (`mc/mtl_canopy_metal`). VERIFIED (the keys).
- The view model draws in the lit list behind its depth hack
  (`primarySortKey` lowered, `R_AddDObjSurfaces`), so 1.7's `floatZ`
  likely holds the gun too. INFERRED. vcod's prepass leaves the gun out;
  where the gun covers a pixel the sprites behind it fail the depth test
  either way.

### 35.2 What vcod does now

A CoD4 frame at one sample with a feathered effect or world surface in
view and `r_zFeather` 1 runs the prepass as a `floatZ` prepass
(`Renderer::encode_depth_prepass`): the R32F target is its colour
attachment, cleared to the far plane, and each draw writes its view depth
(`fs_floatz` in `cod2_world.wgsl` and `dynamic_model.wgsl`, the same
`@invariant` depth linearised). It takes the world and entity draws whose
CoD4 material 1.7's prepass draws (`MaterialOrder::draws_floatz`,
`Material::floatz`), alpha-tested ones with the material's test; water
stays out (its own vertex stream). The scene pass neither splits for the
feather nor copies; the effects read the prepass's `floatZ` from the first
item on. Draws the prepass laid down untested draw their colour under
EQUAL, now only those in 1.7's set. Left on the copy: four samples (a
fragment's write is not the copy's sample 0), `vc_softParticles` (it fades
every sprite, not 1.7's), distortion alone, `r_zFeather` 0, CoD2, and
`VCOD_C4_FLOATZ=0` for an A/B.

### 35.3 Every feathered pixel against the copy

The `cod4_live_floatz_prepass_against_the_copy_*` tests (lavapipe, 960 x
540, one sample) each draw a view with the copy and with the prepass,
comparing frames and both `floatZ`s texel by texel, and `r_zFeather` 0
under both. Measured 2026-12-23, the same in two runs. VERIFIED (ours):

| view | prepass draws copy / floatZ | feathered pixels | frame pixels moved | `floatZ` texels moved |
|---|---|---|---|---|
| sedan, `-279 1396 233 -15 28` | 120 / 136 | 22182 | 0 | 0 |
| crossfire held, `5232 -888 180 225 0` | 249 / 271 | 0 | 0 | 5 farther |
| mp_crash, facing a feathered surface | 125 / 145 | 9070 | 0 | 0 |
| mp_crossfire, facing a feathered surface | 135 / 139 | 9514 | 0 | 424 farther |

- A held view waits up to 40 s for the smoke to drift in, a look a second.
  It never does at mp_crossfire's, so two tests also face a feathered world
  surface or sprite from 160 units.
- `r_zFeather` 0 draws the same bytes on both paths at all four views.
- The first measure, before 2026-10-30, had 5 / 4, 46 / 30, 11 / 15 and
  20 / 8 draws, no feathered pixel at either held view, and 818 texels
  farther at both faced ones. Those 818 were one rectangle at the screen's
  middle, 161 units off in the copy and 178-185 in the prepass: a
  polygon-offset surface in front of the faced one is in the copy and not
  in `floatZ`. The only offset lit material both maps share is
  `mc/mtl_canopy_metal`, key 3, which 1.7 leaves out too. INFERRED (which
  material). I have not looked at what the 424 and the 5 are. No frame
  pixel moves.
- The joined prepass draws now follow 1.7's set: key 3 and sets without
  technique 1 (`wc_shadowcaster` among them) out, alpha-tested and key 2
  draws in.

Sweep (25) on lavapipe, 1920 x 1080, sedan and crossfire views, against
`VCOD_C4_FLOATZ=0`. VERIFIED (ours): with the feather on, `gpu.split`
(2.9-3.3 ms) and `gpu.softcopy` (3.1-3.6) go to 0 and `gpu.opaque` grows
2-4.4 ms as the old blend half stamps there; `gpu.total` falls 3-9 ms
(sedan 89.9 -> 84.3, crossfire 97.8 -> 88.7); crossfire's prepass falls 6
ms, 58 joined draws -> 40; fps up 0.5-1.0. `aa4` keeps the copy and holds
still. The copy's depth-as-texture read is gone with it.

Pending, real card: section 32's sedan sweep with `VCOD_C4_FLOATZ` 0 and
1 (`VIEW="-279 1396 233 -15 28" PASSES="base zfeather0 fxdraw0 aa4 base2"
VCOD_FRAG_STATS=1`): if `base` now comes near `zfeather0`, the split and
copy were the playtest's halving. By eye: soft smoke against fences,
foliage and wires by the sedan, against retail's.

## 36. The CPU frame with the view moving (P24)

### 36.1 The tool

`TURN=<deg/s>` on `tools/cod4_perf.sh` sets `VCOD_PERF_TURN` on the
client, which yaws the view by that rate times the frame's time on every
live frame, as a held key would (`cod4_client.rs`, `perf_turn`).
`CULL_TURN=<degrees>` on `cull_census` (`vcod-cod4`, `CULL_CENSUS=<map>`)
turns level from every spawn point in steps of that and prints the walk's
mean time, how many steps kept the last step's cell set, soup set and
(since 38) batch set, and the triangles drawn against those of the
visible cells whole. `CULL_OLD=1` walks without 1.7's small-portal rule.

### 36.2 Where the moving frame goes

A 90 deg/s turn on mp_crossfire's held view at 18 fps (lavapipe): `cull`
0.13-0.16 ms (the cell walk and the static LOD picks), `gather` 0.10-0.15
(ranges 0.02, index list with cookie boxes 0.05-0.08, order 0.01, upload
0.015-0.02; every turned frame changes the soup set), `build` 0.09-0.13
(entity instances, bones and light sets 0.075, joined entity sort 0.02).
In the walk itself the cells' cull groups took 82% on mp_overgrown: a
CoD4 static model placement is one cull group and a cell lists hundreds
to thousands. VERIFIED (scratch timers, `cull_census`, ours).

### 36.3 What changed

1. A cell's cull groups are a box tree built at load
   (`WorldVis::cell_groups`, eight groups a leaf, split at the median
   along the longest axis); a box out of view skips its groups. The marks
   equal the flat list's (asserted over every `cull_census` view on
   mp_crash, mp_overgrown, mp_bloc and CoD2's `cell_walks_side_by_side`).
   Walk mean at 5 degree steps: mp_crossfire 0.086 -> 0.061 ms,
   mp_overgrown 0.364 -> 0.182. VERIFIED (`cull_census`, ours).
2. 1.7's `r_portalMinClipArea` and `r_portalMinRecurseDepth`
   (cod4-world.md 9.9): fidelity; the walk's time does not move.
3. The ragdoll steps as 1.7's (below).

Tried and dropped: kept chop buffers (within spread); skipping planes a
parent box lies wholly inside of (the groups were the cost, not the
nodes).

### 36.4 A world bundle per cell set

`CULL_TURN=1`, every spawn point, level. VERIFIED (`cull_census`, ours):

| map | same cells | same soups | tris drawn | tris of the cells whole |
|---|---|---|---|---|
| mp_crossfire | 93.2% | 11.1% | 40859 | 236856 |
| mp_overgrown | 93.9% | 16.3% | 86968 | 376413 |
| mp_crash | 95.0% | 11.4% | 60571 | 291419 |

At 5 degrees the cell set holds on 75-78% of steps, at 7 on 69%. A bundle
keyed by the cell set would draw the cells whole, 4.3-5.8 times the
triangles 1.7 draws (its leaves and static models are frustum culled
too). Not done: it trades 0.7 ms of CPU for several times the vertex
work.

### 36.5 The ragdoll's steps

- 1.7's ragdoll world steps in `Phys_RunToTime` (iw3mp.exe
  0x5a6dfb..0x5a6e6b): `maxIter` 2 (0x5a6dfb), each step `max(msecStep,
  (timeNow - timeLastUpdate) / maxIter)` (0x5a6e06..0x5a6e19), its time in
  seconds to `Phys_RunFrame` (0x5a6440), `timeLastUpdate` advanced by it,
  until it reaches `timeNow`. VERIFIED (disassembly).
- `g_phys_msecStep` is 0x71e798 (17, 17, 17), set each frame to `min +
  (max - min) * f` from the tables at 0x71e7a4 (17, 17, 17) and 0x71e7b0
  (67, 67, 34) (0x5a6791..0x5a67bb). VERIFIED (.data, disassembly). That
  `f` rises from 0 past 32 awake bodies, and that the ragdoll world is the
  third, is INFERRED (`Phys_RunFrame`, `PHYS_WORLD_RAGDOLL`).
- `ragdoll_fps` (int, default 20, 0 to 100, registered at 0x5ba3f8, dvar
  at 0xcc789ec, "Ragdoll update frames per second") is stored and never
  read: no other instruction names 0xcc789ec. VERIFIED (disassembly).
- So 1.7 steps 17 ms at most twice a frame: at 200 fps one step every
  third or fourth frame, at 10 fps two 50 ms steps; the bodies between
  steps are interpolated (`timeNowLerpFrac`). INFERRED (the loop).
- vcod had stepped 1000/60 ms up to twelve times a frame. It then stepped
  as 1.7 (17 ms, at most two a frame, the first `max(17, owed / 2)`, the
  second the rest when a step is still owed), carrying a point's velocity
  across a longer step and the damping per sixtieth of a second, a step
  capped at 100 ms (vcod's; a hitch loses time). Since the ODE port
  (cod4-player-anims.md 10.7) world 2 steps as `Phys_RunToTime` does,
  uncapped, its step's floor `msecStep` off the awake bodies. At 200 fps the count is
  as before; at lavapipe's 10-18 fps a third. The corpses' spin at rest
  and the head's twist are the solver's, not the step rule's
  (cod4-player-anims.md 10.2).

Lavapipe (1280 x 772, one sample, mp_crossfire): turn within spread
(`cull` 0.15 -> 0.14, `encode` 0.45 -> 0.39); fight `bodies` 3.68 -> 1.97
ms, fps 9.8 -> 12.8 (each fight follows another bot). VERIFIED (lavapipe,
ours). Left on a moving view above 0.1 ms: `encode` and `finish` (no
bundle holds), `hud` (0.3), `gather`'s index copy and `build`'s entity
uploads.

Pending, real card: `TURN=180 GAMETYPE=war BOTS=0` at the held view,
reading `cull`, `gather`, `build`, `encode`, `finish`; `BOTS=12
GAMETYPE=dm` for `bodies`. By eye: a corpse falling at a high frame rate
should look as before; at a low one it takes fewer, longer steps.

## 37. The sedan's fill: its prepass set and its glass (P26)

Real card at section 35's sedan spot with the eye at standing height
(`VIEW="-279 1396 293 -15 28"`, 1920 x 1080, one sample), before this
section: `base` 187 fps, `gpu.ents` 3.73 ms, 10.99 M fragments;
`zfeather0` 314 fps, `ents` 1.93, 6.40 M; `fxdraw0` 329 fps, `ents` 1.88,
4.47 M; retail 220-260. The view is the sedan's side filling the screen.

Two fixes, VERIFIED (the sweep's `p` lines on lavapipe; the per-surface
counts through `cod4_live_sedan_entity_fill`):

1. Stub sets resolved late. With the feather on the sedan dropped out of
   the `floatZ` prepass: `cod4_fly::load_from` resolved the stub technique
   sets (`Map::resolve_material_orders`) before `entity_models` and
   `sound_and_fx` added the entity and effect materials
   (`Map::add_material`), and the sedan's are stubs in mp_crash's zone, so
   they kept key 3 and no `build floatz` technique. Out of the prepass the
   body drew under LessEqual and the world behind it shaded under EQUAL
   first: 1.7 million more world and 1.96 million more entity fragments
   (the real card's 4.6 million and 1.85 ms). The resolve runs again once
   every material is in; `world` and `ents` now read the same with the
   feather on and off. Lavapipe `base`: world 2173511 -> 467410
   fragments, `gpu.ents` 112.6 -> 66.5 ms.
2. Entity back-face cull. The sedan (`vehicle_80s_sedan1_red_destructible_mp`,
   32 drawn surfaces here) is 20 opaque surfaces (`mc/mtl_80s_econ_red`,
   `mtl_80s_econ_green_rubber`, `mtl_engine`, `mtl_80s_econdestroy_green`;
   `mc_l_sm_r0c0n0*`, prepass key 0, a `build_floatz_dtex` technique) and
   12 blended ones (`mc/mtl_80s_econ_glass_outside`, sort 39, and
   `_glass_inside`, sort 38; `mc_l_sm_b0c0s0`, `(One, InvSrcAlpha)`, alpha
   test `> 0`, back cull, no depth write, key 3). VERIFIED (the zone, a
   scratch dump through `MaterialOrder`). The glass is two coincident
   sheets a window, outside facing out and inside facing in, both back
   culled (`GFXS0_CULL_BACK`, handed to D3D as `D3DCULL_CCW`;
   cod4-world.md 8), so from outside 1.7 draws the near windows' outside
   sheets and, through them, the far ones' inside sheets. INFERRED (the
   states). vcod drew every entity two-sided (`ent_pipeline`'s
   `cull_mode: None`, kept for CoD1's guns and hands). A CoD4 material
   whose lit state culls back faces now culls on a world entity
   (`Material::entity_cull`, the entity pipelines' fourth key; the prepass
   and `floatZ` pipelines in a culled pair too); the view model stays
   two-sided; `VCOD_C4_ENTITY_CULL=0` keeps the old draw. Sedan fragments
   4985775 -> 3479892, glass 2.96 -> 1.43 million; lavapipe `ents`
   3879983 -> 2792511.

After both the sedan draws 2.05 million fragments of body (about a screen
under EQUAL) and 1.43 million of glass, the same surfaces and layers as
1.7. Its body's 1.7 technique 9, `lp_sm_sun_r0c0n0s0_sm3`, is 108 pixel
shader instructions with 17 texture reads, where vcod's `cod4_model` and
`cod4_sun_pcf` read 4 maps and 4 taps. VERIFIED (`--example
techset_shaders` on `mc_l_sm_r0c0n0s0`, `tools/re/d3d9dis.py`; vcod's
WGSL). Nothing drawn twice is left there.

Frames: ten differ in both on-off pairs and never between runs of one
mode: a parked sedan's windows (`scope_bare` 4473 pixels, `dof_off`/`_on`
394, `scope_live` 412, `tracer_off` 219: one glass sheet, the seats seen
through), a body's silhouette back face (`crash_lit_*`,
`mp_crash_prepass_*`, 5 pixels), `saw_mounted` one pixel; `sedan_fill` up
to 243 levels over the windows. VERIFIED (frames).

Pending, real card: the sedan sweep (`VIEW="-279 1396 293 -15 28"
PASSES="base zfeather0 fxdraw0 base2" VCOD_FRAG_STATS=1`) with
`VCOD_C4_ENTITY_CULL` 1 and 0: `base` and `zfeather0` should read the same
`ents` and fragments. By eye: the windows against retail's at the same
spot (one glass layer, the seats visible).

## 38. The real card's CPU frame: binds, shadow casters, ragdoll skins (P25)

The current real-card fight (bundle 10b339d0, `BOTS=12 SIZE=1920x1080
SESSION=1`, dm on mp_crossfire, following a bot): 280 fps, wall 3.57 ms,
`gpu.total` 3.07, the CPU stages summing to the wall: `finish` 0.67,
`encode` 0.44, `submit` 0.33, `bodies` 0.52 (p95 1.11), `hud` 0.23; 691
draws, 857 bind groups. Retail 190-230 fps.

The profile adds `calls` (draw calls in the prepass and main pass, a
bundle's counted; `draws` counts sorted items, a joined entity run once),
`shadowdraws` (the sun and spot passes' calls) and `huddraws` (the HUD's
texture runs).

Where `encode` and `finish` went (lavapipe fight, the encoder cut into
four command buffers, ms a frame). VERIFIED (scratch timers, ours):

| part | encode | finish |
|---|---|---|
| shadow maps, cookies, sun and spot shadows | 0.22-0.31 | 0.08-0.17 |
| depth prepass | 0.03-0.07 | 0.03-0.08 |
| main scene pass | 0.08-0.22 | 0.17-0.50 |
| post passes, HUD | 0.02 | 0.04 |

Inside the shadow part: the static LOD picks 0.06-0.07, the sun
partitions' static layer keys 0.07-0.09 (a cull test and hash over every
caster static model, each partition, each frame), the entity casters
0.01, the spot tiles 0.02-0.05.

What changed:

1. Entity draws in the main pass and prepass take their instance as
   `first_instance` over the whole instance buffer, bound once per run; the
   entity geometry pool (`renderer/geometry_pool.rs`, every model's
   vertices and indices) is bound once per pass section, where a model's
   own buffers once stayed bound across its instances; a stage rebinds its
   image and parameter groups only when they change (`EntBound`,
   `renderer/dynamic.rs`). VERIFIED (ours, the code).
2. The sun and spot passes' entity casters (`draw_entities`,
   `cod4_sunshadow.rs`) bind the instance and bone buffers and the
   geometry pool once, set pipeline and image only on change, and join an
   instance's next surface on the same base vertex and image when its
   indices follow on (a depth-only pass keeps the nearest depth in any
   order). Before the pool the join also keyed on the model's buffers;
   separate pool allocs never share rows, so the same indices and base
   vertex are the same rows. VERIFIED (ours, `GeometryPool::alloc`).
3. A sun partition's or spot tile's static layer keeps the static models
   it drew and their LOD picks; while its other inputs hold the layer
   holds while their picks do, a compare instead of the cull and the
   hash.
4. A ragdoll keeps its skins against a version its step and an explosion
   bump, the rig and the corpse's transform: stepping 17 ms at a time
   (36), at 280 fps it moves one frame in five and an asleep one never.
5. The grenade indicators' ceiling trace runs only when a frag passes the
   indicator's other tests (it ran every frame, 0.02-0.08 ms on
   lavapipe).

Lavapipe: bind groups per draw item 1.07 -> 0.98 (turn) and 1.13-1.34 ->
0.90-1.27 (fights); `encode` and `finish` 0.03-0.07 ms lower at the same
view. VERIFIED (lavapipe, ours). `cull_census`' batch set (material and
lightmap) holds on 40.3% of one-degree steps on mp_crossfire (68.7% at
0.3 degrees) against 11.1% and 20.0% for the soup set; a bundle keyed on
it would still rebuild its index ranges each frame. VERIFIED (ours).

Not done:

- Multi-draw indirect and push constants: the world's draws change
  material groups between draws (two bind groups each), so a multi-draw
  needs bindless materials across every lit pipeline; push constants
  would replace the dynamic-offset stage parameters, not the material
  groups that dominate.
- Posing only seen bodies (31; done in 51).

Pending, real card: the fight (`COD4_DIR=<install> BOTS=12
SIZE=1920x1080 SESSION=1 tools/cod4_perf.sh <out> mp_crossfire 30`) base
against this, reading `encode`, `finish`, `submit`, `bodies`, `hud`,
`calls`, `shadowdraws`, `bindgroups`; then the `TURN=180` held view. By
eye: a ragdolled corpse should fall as before.

### 38.1 The fight on a smaller card

An AMD Radeon Graphics iGPU (Renoir/Cezanne, RADV RENOIR, radv, Mesa
26.3.1) on a Ryzen 7 PRO 5850U, 2026-12-05, master 84633bc2d in release:
`COD4_DIR=<install> BOTS=12 SIZE=1280x800 SESSION=1 tools/cod4_perf.sh
<out> mp_crossfire 30`, the install's saved `r_aaSamples 4`, the server
bound to 127.0.0.1, two runs. Mean ms. VERIFIED (live runs on the card,
ours):

| run | fps | wall | `gpu.total` (p50) | `sunshadow` | `opaque` | `finish` | `encode` | `bodies` | `submit` | `acquire` |
|---|---|---|---|---|---|---|---|---|---|---|
| 1 | 94.0 | 10.64 | 9.33 (8.62) | 2.83 | 4.07 | 2.08 | 1.29 | 1.35 | 0.89 | 0.87 |
| 2 | 99.5 | 10.05 | 8.73 (8.26) | 2.26 | 4.21 | 2.11 | 1.29 | 1.35 | 0.90 | 0.33 |

979-995 draws, 923-1008 calls, 111-114 shadow draws, 340-393 entity
calls (228-276 from a bundle). The CPU stages sum to the wall as on the
780M, but the GPU's 8.3-8.6 ms p50 sits under it by about 1.3 ms: on
this card a CPU cut buys at most that before the GPU holds the frame,
where on the 780M (3.07 ms of GPU in a 3.57 ms wall, 38) the CPU frame
is the whole limit. `finish`, `encode` and `bodies` run about three
times the 780M's on this CPU. INFERRED (the two cards' runs).

## 39. The live frames repeat run to run (TOOL-LIVEDET)

Every "byte for byte" claim rests on the frames two runs of one build
agree on. At d06a1335 two runs of `VCOD_C4_SHOTS` over `cargo test -p vcod
--bins cod4_live` (97 tests, 85 TGA frames and 8 `floatZ` dumps) differed
on 45 of 93 files, every one from a test that joins a live vcod-server.
Sections 24 to 38 judge a change only on the frames outside that set.
VERIFIED (frames, lavapipe, ours).

| Cause | Fix | Files held across two runs |
|---|---|---|
| The renderer, heli and SAW live tests (`renderer::cod4_{worldfx,distort,dof,scope,spot,spot2}_live`, `cod4_vehicles`, `cod4_client::saw_tests`) ran vcod-server in a loop on `Instant::now` beside a client on the wall clock, so which snapshot a capture saw rode lavapipe's frame time and the other test threads | `play::cod4::tests::run_held`: server and client on one `tests::sim` clock held for the client's whole run, only the client's 16 ms sleeps moving it; each frame loop sleeps first (a pass that `continue`d past its sleep ran again at the same time for ever); the SAW test's spectator steps inside the gunner's frames | 48 to 84 |
| `Cod4Client::now_ms` (the session's `step` clock) and the script menus' clock read `Instant`, wall time even under the sim clock; the heli test failed every run on the sim clock (no `explosions/clusterbomb`) | both read `play::cod4::clock_now`, the wall's outside a test, the sim's inside one | 84 to 90 |
| The bots' nav graph builds on a thread and lands when done, so the spot tests' bot set off at a wall-chosen tick | `run_held` sets `wait_for_graph`: the graph lands on the tick that asks | 90 to 93 |

After all three, two runs at d06a1335 held 93 of 93 files, and three runs
of the merged branch (`cargo test -p vcod --bins cod4`, 295 tests, 95
`cod4_live` files) held all 95, about 520-540 s of wall each at four test
threads. VERIFIED (frames).

`cod4_live_saw_gunner_view` failed about one run in three ("9 client
rounds, 27 server rounds"): on the wall clock a slow frame let snapshots
go by uncounted, and the client's step ran on its own wall `now_ms`. Held,
every 16 ms client frame reads every 50 ms server frame's snapshot.
VERIFIED (the test, ours).

What is left:

- `play::cod4_menus`' `tableLookup` random row and the join's qport read
  `SystemTime`; neither reaches a frame these tests write. INFERRED.
- Audio voices' end times run on `Instant` (`audio::voices`); the tests'
  mixers are silent. INFERRED.
- `cod4_join_menu_draws_offscreen`'s `join.tga` (not a `cod4_live` test)
  differs every run: its browser pings a wall-clock server thread and
  draws the ping. INFERRED.
- Rule: a new live test that writes frames goes through `run_held` with
  the `tests::{clk_now, clk_sleep, since}` clock and sleeps at the top of
  each frame loop.

## 40. Entity runs and the depth prepass from render bundles (P32)

1. `WorldBundles` (`renderer/bundles.rs`) keeps any pass's runs: the main pass's
   world runs, its entity runs (the non-gun entity items between two
   other items or stops), and the depth prepass's world draws and entity
   surfaces, each pass with its own targets (no colour target, or
   `floatZ`'s R32F). A run bundles on the second frame its commands held
   (31). `draw_ent_stages` and the prepass write through `DrawSink`, so a
   run records or encodes from the same code. A bundled run binds its
   camera, bones and instance buffer itself. CoD4 only;
   `VCOD_ENT_BUNDLES=0` turns it off (`VCOD_WORLD_BUNDLES=0` was the
   world's until the world's runs became multi-draws, 31). VERIFIED
   (ours, the code at the time).
2. The profile counts `entcalls` (entity draw calls in the prepass and
   main pass, the gun's left out), `entbundled` (from a bundle) and
   `prebundled` (prepass world draws from a bundle). VERIFIED (ours, the
   code at the time). `prebundled` read 0 from 31 on, since the world
   draws as multi-draw runs. VERIFIED (ours, `frame_prof::Count` at
   302028244).
3. Since 2026-12-10 the entity runs draw as multi-draw runs in every
   game (53). `WorldBundles`, `bundles.rs`, `DrawSink`,
   `VCOD_ENT_BUNDLES` and the bundle counts are gone. VERIFIED (ours,
   the code). This section is their history.

How often the lists hold (lavapipe, mp_crossfire, the last two thirds of
each run). VERIFIED (lavapipe, ours):

| run | size | fps | entity calls | bundled | prepass world bundled |
|---|---|---|---|---|---|
| fight | 320 x 180 | 55 | 35.0 | 67.1% | 3.5 of 18.2 prepass draws |
| fight | 1920 x 1080 | 8 | 87.8 | 59.0% | 6.1 of 49.2 |
| held | 320 x 180 | 64 | 32.3-38.7 | 99.8% | 7.5-9.0 of 16.8-20.1 |
| turn | 320 x 180 | 80 | 9.0-10.4 | 35.8-36.0% | 0.1 of 7.1-8.1 |

A fight's list holds between most frames even at lavapipe's 18-125 ms
frames; at the card's 3.6 ms it holds longer. The prepass's world draws
are one run over the view's soup set, so they hold only while the view
does. Held view: `encode` and `finish` 0.01-0.02 ms lower each at the same
draws; turn within spread (`rebundled` 0.2); the fights follow different
bots (`finish` per call 0.99 -> 0.96 us at 320 x 180, 0.90 -> 1.19 at
1920 x 1080, where a bundle is made on most frames). VERIFIED (lavapipe,
ours). Frames: 95 of 96 files byte for byte on and off; `join.tga` is
39's measured ping.

Not done: a run split per body. An entity's instance index is its draw's
`first_instance` over every placed entity in LOD order, so a body that
enters or leaves renumbers every body after it; with two thirds of the
fight's calls already bundled, a split could add under a tenth of
`finish`'s entity share.

Pending, real card: the fight with and without `VCOD_ENT_BUNDLES=0`,
reading `encode`, `finish`, `submit`, `calls`, `entcalls`, `entbundled`,
`prebundled`, `rebundled`; then the held view. If the fight's `finish`
rises with it on, bundles are made more often than they replay, and the
fix is a longer hold before a bundle, not the per-body split. The frames
with bundles off match those with them on, on a card (43). Moot since
53: the bundles are gone.

## 41. The map's dynamic entities

cod4-world.md 13 draws each map's dynamic entities as entity models, first
in the frame's instances so their indices hold while bodies and entities
come and go: 516 on mp_crash, 678 on mp_backlot, 1901 on mp_shipment, 141
distinct models over the stock maps (`dynent_dump`). VERIFIED (the
census).

- CPU, the bodies: mp_crash's densest pile under a frag (12 woken) ran
  2.2 s of world 0 in 12 to 18 ms over three runs, under 0.1 ms a 16 ms
  frame (`dynent_census`, debug build). A blast wakes at most 20 a list
  (`dynEnt_explodeMaxEnts`), and a sleeping body is dropped. VERIFIED
  (the runs, ours).
- The frame, on a card (AMD Radeon 780M, RADV, Mesa 26.3.1; 1280x800,
  `SESSION=1 GAMETYPE=war tools/cod4_perf.sh <out> <map> 25`, 12 bots;
  mean ms a frame): with the dynents mp_crash spends 0.92 ms in `build`
  and 0.12 in `pose`, against 0.13 and 0.04 with `VCOD_NO_DYNENTS=1`, at
  4.09 ms against 3.37 a frame (245 against 297 fps). `gpu.scene` reads
  2.79 against 2.86 ms: the instances cost no GPU time past the runs'
  spread. mp_backlot: `build` 1.37, `pose` 0.18, `gpu.scene` 3.49, 5.58
  ms a frame. VERIFIED (the runs, ours, 2026-11-19).
- PERF-002's change (a dynent poses from its model by reference, not a
  deep clone each frame), the same runs a side, the build before and
  after merge 524510409: `pose` on mp_crash 0.33 -> 0.12, mp_backlot 0.49
  -> 0.18, mp_crossfire turning at 90 deg/s (`TURN=90`) 0.59 -> 0.16; the
  frame 4.19 -> 4.09, 5.64 -> 5.58 and 7.23 -> 6.73 ms (138 -> 149 fps on
  the turn). `build`, `hud` and the GPU groups move within the runs'
  spread. VERIFIED (the runs, ours, 2026-11-19).

- After 42, the same card and command at 1280 x 800 and four samples
  (`SESSION=1 SIZE=1280x800 GAMETYPE=war tools/cod4_perf.sh <out>
  mp_crash 25`, 12 bots, one run a side), perf/client-frame c7a121895:
  with the dynents `build` 0.30, `pose` 0.11, `encode` 0.40, `finish`
  0.82 and 369 entity calls, against 0.10, 0.03, 0.29, 0.60 and 76 with
  `VCOD_NO_DYNENTS=1`; `gpu.scene` 2.85 against 2.66; 268 against 324
  fps. VERIFIED (the runs on the 780M, ours, 2026-11-21).

What the dynents still cost is CPU: 0.2 ms of `build` and 0.3 of `encode`
plus `finish` on mp_crash, the last two from their 290-odd entity calls.
41.1 keeps their `build` work from frame to frame. The next cut is
batching each model's dynents into one static draw while none is awake,
which takes the calls with it.

### 41.1 The held dynents' frame work kept

A held dynent's inputs are the same bits frame after frame, so what the
renderer derives from them is kept and reused while they hold:

1. `PlacedBoxes`: each placed entry's posed light box and grown view box,
   kept while its handle and transform bits hold and it is unskinned
   (bone base 0, every box bone inside the identity block).
2. `Cod4EntityLight::frame_sets` keeps last frame's packed sets and
   blocks: a pair in the same place packs nothing (42's lookups were
   already kept; the packing was not), and it returns the range of sets
   that can differ. `Written::write_within` and `write_blocks` compare
   only that range, so a held list is not compared byte by byte either.
   The bytes written are those of the full compare.
3. `EntSorted`: every instance's entity draws sorted by material, kept
   while the leading instances keep their models; only those after them
   sort again, merged after the kept ones on a tie. The view cull filters
   the kept list, which a stable sort allows.
4. The light pick's origin dedupe hashes the float bits with FxHash's step
   (`BitsMap`), sized for the instances, in place of SipHash.
5. The client keeps each dynent's model handle by its def, not a name
   lookup a frame.

A test build checks each kept result against a fresh one on every frame
it draws (the hinted span against the full compare, each kept box, the
kept sort), so the GPU runs of the client suite cover it. Frames are the
same by construction.

CPU per frame, opt-level 1 test build on this box (no adapter), held lists
of 516, 678 and 1901 instances (mp_crash, mp_backlot, mp_shipment), one
origin each, two surfaces each over 20 models, microseconds. VERIFIED
(scratch timer, ours):

| Step | 516 | 678 | 1901 |
|---|---|---|---|
| origin dedupe, SipHash -> `BitsMap` | 25.0 -> 7.6 | 28.1 -> 10.1 | 93.0 -> 28.3 |
| sets packed and compared -> kept | 64.3 -> 10.2 | 84.0 -> 13.6 | 222.0 -> 37.5 |
| entity draw sort -> kept, filtered and merged | 22.5 -> 7.5 | 29.0 -> 9.6 | 84.9 -> 26.3 |
| posed boxes, each of the two passes (now a compare) | 5.0 | 6.4 | 17.7 |

Pending, on a card: the kit's `perf-frame` cases `crash`, `crash-nodyn`
and `crash-held` (and `backlot`, `shipment`) against the build before it.

### 41.2 One draw per model's run of instances

A map's dynent defs come grouped by model: mp_crash's 516 dynents are 28
runs of one model in def order over 28 models, mp_backlot's 678 are 35
over 35, mp_shipment's 1901 are 9 over 9 (`dynent_dump`, def order).
VERIFIED (the zones). They lead the instance list in def order (41), so
each model's dynents hold consecutive instance slots, and the sorted
entity draws of one material run instance by instance.

- The scene pass: a run of entity items (`renderer::ent_run`'s surfaces of one
  instance) and each next run of as many items that is the next instance
  of the same model on the same surfaces, no stop (a split, the dlights)
  among them, draw as one call over the instance range
  (`renderer::ent_instances`). Only a one-stage skin repeats: a second
  stage draws after its own instance's first, not after every
  instance's.
- The depth prepass: an instance's joined surfaces repeat on the next
  instances of its model the same way (`renderer::prepass_instances`).
- The sun and spot shadow casters: a caster draw with no state change
  before it, over the last draw's indices and base vertex on the next
  instance, extends that draw's instances (`cod4_sunshadow::plan_draws`).

An instanced draw rasterizes its instances in order, each instance's
primitives before the next one's, so the same fragments meet the depth
test and blend in the same order as one call each (the Vulkan spec's
primitive order; INFERRED for every backend wgpu drives): frames are the
same by construction. Bodies, culled dynents (a gap in the slots), a LOD
change and every other entity split a run. All three follow
`draw_joins`, so `cod4_draws_live`'s one-by-one frames against the
joined ones gate them on a card. `entcalls` and `shadowdraws` fall; the
census rows' draw counts move with them.

Pending, on a card: kit pack 5's `perf-frame` cases `crash`,
`crash-held`, `backlot` and `shipment` against master (`encode`,
`finish`, `entcalls`, `shadowdraws`), its `shots` and census frame
hashes.

## 42. Entity lighting held across frames, and the frame's uploads by span

1. `Cod4EntityLight::frame_sets` keeps each lookup with its lighting
   origin and world box, by their bits, for the next frame: a set whose
   pair held is not looked up again (the lighter reads the world's clip
   map alone, no movers). 1.7's `R_AllocModelLighting` keeps a model's
   block while its lighting origin holds (cod4-world.md 3.3, INFERRED
   there). Set `i` still names block `i`, so the sets, blocks and frames
   are the ones a fresh lookup gives. Gate:
   `cod4_lookups_hold_while_their_origin_and_box_do`.
2. The light sets, instances and bone matrices (`renderer::Written`) and
   the entity volume's block rows (`Cod4Volume::write_blocks`) are written
   from the first element whose bytes changed since the last write to the
   last one. The map's dynamic entities lead the instance list (41), so a
   held scene writes nothing of theirs; a moving body writes its own tail.
3. The waters' height maps build into buffers kept from frame to frame
   and only the levels their texture keeps (`WaterSetup::levels_into`,
   bytes as before: `levels_into_reuses_its_buffers_for_the_same_bytes`).
4. CoD1's mark clip skips a run of 16 triangles whose box lies past the
   gather box (cod11-events-and-fx.md 9.6), the same fragments.

CPU before the change, opt-level 1 test build on this box (no adapter):
the dynents' lookups alone, one a dynent at its origin with a 16-unit box,
take 0.44 ms a frame on mp_crash (516), 1.04 on mp_backlot (678) and 1.57
on mp_shipment (1901). VERIFIED (scratch timer, ours). The 21 stock
maps' 14 water materials are all 64 x 64, 0.05 ms a sim a frame at
opt-level 1. VERIFIED (the zones, scratch timer, ours). Twelve
`markShadow` gathers of radius 24 a frame, same run, without and with the
run boxes: mp_carentan 0.11 -> 0.07 ms, mp_brecourt 0.35 -> 0.08,
mp_harbor 0.10 -> 0.05, mp_depot 0.10 -> 0.06, at opt-level 1, the same
fragments. VERIFIED (scratch timer, ours). A full pool's regroup and
rebuild (1024 marks, eight shaders, PERF-081) is 0.06 ms at opt-level 1,
under its 0.1 ms bar: left as is. VERIFIED (scratch timer, ours).

Done in 41.2 (5ffd40d3d), not done when this was written: a draw per model of the sleeping dynents (41's next cut). With
the lookups gone a held dynent cost its placement, LOD pick, posed box,
light set pack and draw sort each frame, 0.2 ms of `build` on mp_crash
on the card, and its entity calls in `encode` and `finish` (41). 41.1
keeps all of those but the LOD pick and the instance packing; the calls
stay.

### 42.1 On a card

AMD Radeon 780M (RADV PHOENIX, Mesa 26.3.1), release builds, stack/p23
3b4ec6fc8 against perf/client-frame c7a121895, 2026-11-21. Each case is
`SESSION=1 SIZE=1280x800 tools/cod4_perf.sh <out> <map> 25` (12 shooting
bots, `war`, the spectator spot, the first 10 s dropped), once a side,
the p23 build first. CoD4 draws at four samples, CoD1 and CoD2 at one.
Mean ms. VERIFIED (the runs on the 780M, ours):

| Case | fps | wall | `build` | `encode` | `finish` | `gpu.total` |
|---|---|---|---|---|---|---|
| mp_crash | 268 -> 268 | 3.73 -> 3.73 | 0.83 -> 0.30 | 0.36 -> 0.40 | 0.68 -> 0.82 | 3.20 -> 3.25 |
| mp_crash, `VCOD_NO_DYNENTS=1` | 329 -> 324 | 3.04 -> 3.09 | 0.11 -> 0.10 | 0.29 -> 0.29 | 0.62 -> 0.60 | 2.94 -> 3.00 |
| mp_crash, `BOTS=0` (held) | 332 -> 344 | 3.02 -> 2.90 | 0.70 -> 0.16 | 0.30 -> 0.31 | 0.56 -> 0.59 | 2.92 -> 2.83 |
| mp_backlot | 194 -> 227 | 5.15 -> 4.41 | 1.31 -> 0.36 | 0.51 -> 0.47 | 0.80 -> 1.05 | 3.86 -> 3.80 |
| mp_shipment | 184 -> 226 | 5.44 -> 4.43 | 2.00 -> 0.71 | 0.37 -> 0.42 | 0.58 -> 0.66 | 3.61 -> 3.49 |
| mp_crossfire, `TURN=90` | 154 -> 220 | 6.48 -> 4.54 | 2.53 -> 0.49 | 0.48 -> 0.49 | 0.71 -> 0.65 | 4.01 -> 3.02 |
| CoD1 mp_carentan, `cg_shadows 1` | 851 -> 839 | 1.17 -> 1.19 | 0.11 -> 0.12 | 0.07 -> 0.07 | 0.28 -> 0.29 | 0.82 -> 0.83 |
| CoD2 mp_harbor | 582 -> 576 | 1.72 -> 1.74 | 0.03 -> 0.05 | 0.19 -> 0.21 | 0.54 -> 0.53 | 1.61 -> 1.61 |

mp_crash with bots keeps its fps though `build` fell 0.53 ms: the other
CPU stages took the time up. CoD1 and CoD2 move within one run's spread. `cod4_live` under `VCOD_C4_SHOTS` (39) wrote 93 files on each
build, 93 the same, 109 tests ok each. VERIFIED (frames on the 780M,
ours).

Open: `finish` rose 0.03-0.25 ms on the CoD4 maps that draw dynents
(mp_crash, held mp_crash, mp_backlot, mp_shipment) and not on mp_crash
without them or the turn. The calls held: mp_backlot 2231 against 2230,
0.36 -> 0.47 us a call, its p50 0.77 -> 1.05 ms. The span compare does
not explain it: `changed_span` and the `write_buffer`s run inside
`build`, which fell, and `finish` times `CommandEncoder::finish` alone
(31), which encodes the pass commands and none of the queue's writes.
VERIFIED (the runs on the 780M; `renderer/frame.rs` and `wgpu-core` 30.0.2
`command::encode_commands`). The held view with no bots, where a frame
writes no span (43's census), rose 0.03. One run a side with the base always first
cannot tell that from the APU's clocks or the bots' fight; the next run
alternates three a side on mp_backlot and mp_shipment, and adds a build
that writes the whole lists, to split the partial writes from the rest. The kit mode and the switch are in 42.2.

### 42.2 The `finish` probe

What the next run takes (42.1's open item):

- `VCOD_WRITE_ALL=1` on `vcod`: the light sets, instances, bones and the
  CoD4 volume's blocks are written whole each frame, from offset 0, not
  their changed span (`renderer::write_span`). Off by default; read once.
- The GPU kit's `finish` mode: mp_backlot and mp_shipment as `perf-frame`
  runs them (12 shooting bots, `war`, 25 s), three rounds of the base, the
  candidate and the candidate with `VCOD_WRITE_ALL=1`, each round in
  another order so no build always runs first, each run's `finish`,
  `build`, `encode`, `submit`, `gpu.total`, `calls`, `entcalls` and
  `entbundled` with their mean.

A `finish` that falls with the whole lists written puts the rise on the
partial writes; one that holds puts it elsewhere (the APU's clocks, the
fight). Pending, on a card.

## 43. The renderer refactors checked on a card (P2, P3, P4)

The renderer stack (P2's `FramePlan` and one draw encoder, P3's layout
helpers and `build_instances` steps, P4's image rules and renderer-held
sample count, with perf/client-mem and perf/client-frame) was built to
draw what its base drew. These checks ran on an AMD Radeon 780M (RADV
PHOENIX, Mesa 26.3.1), release builds, 2026-11-21, in two packs: base
7f386db5c against stack/p23 3b4ec6fc8 (P2 and P3), then master e9931d894
against the whole stack on it, 2e143b02c (merged as bddb9de0c).

- The frame digest (`VCOD_FRAME_DIGEST`, `frame_digest.rs`: the view,
  every model's transform and bones, HUD, sound, effects; not the pixels)
  over a `timedemo` in a 1024 x 768 window, `--vanilla --no-audio`, each
  build twice, the lines compared without their clock field: a CoD1 1.1
  demo, 588 frames, and CoD2's `mp_toujane-retail` demo, 1255 frames. Each
  build's two runs the same, and base against p23 and master against the
  stack the same, both games. VERIFIED (the runs on the 780M, ours).
- The client suite with `VCOD_REQUIRE_GPU=1` (a render test that finds no
  adapter fails): base 1887, p23 1888, perf/client-mem 1889,
  perf/client-frame 1890, master 1892, the stack 1896 passed, 0 failed,
  19 ignored each. `renderer::pipeline_check`: 12 passed on base, master
  and the stack. VERIFIED (the runs on the 780M, ours).
- The CoD4 census (`cod4_census`, `cod4_draws_live::`,
  `cod4_live_crossfire_frame_writes`, 4 tests) on master, the stack, and
  the stack with `VCOD_WORLD_BUNDLES=0 VCOD_ENT_BUNDLES=0`: 429 rows each.
  Master and the stack differ only in the held frames' `upload entity
  lights, instances and bones`, 797184 bytes -> 0 (42's spans), and the
  totals with them. The two frame hashes (`view 1`, `view 2`) are the same
  on all three. VERIFIED (the runs on the 780M, ours).
- `cod4_live` under `VCOD_C4_SHOTS` (39): 93 files, 93 the same, for p23
  against perf/client-mem, p23 against perf/client-frame, and master
  against the stack; 109 tests ok each. VERIFIED (frames on the 780M,
  ours).
- `r_aaSamples` 1, 4, 1 through `vid_restart` in each game on master and
  the stack: frames drawn at each, no error line. CoD4 started at 4 on
  master and 1 on the stack: both read the archived value, which master's
  run had latched to 1 in the CoD4 profile config before the stack's run.
  1.7 registers `r_aaSamples` archive and latch, default 1
  (cod4-front-end.md 9.1). VERIFIED (the runs on the 780M, ours). A
  repeat sets `r_aaSamples 1` and restarts first.

Pending, by eye, on the stack: CoD4's flash, stun, sight blur, scope and
sun flare, and `vc_ssao 1`'s F3 line; `r_picmip`, `vc_hdr` and CoD4's
`r_applyPicmip` through `vid_restart` in each game (34.4's re-read map);
CoD2's effects and the CoD2 and CoD4 HUDs against master.

## 44. The 60-bot fight's long frames: entity light sets in scratch

A report from play: a 60-bot fight on mp_carentan stutters on a Radeon
780M iGPU, at an average frame rate above retail's, worst when firing a
mounted SAW into the enemy team. Sections 1 to 43 measured 12 bots and
the mean to p99, never single long frames.

These runs are on another machine: an AMD Radeon Graphics iGPU (RADV
RENOIR, radv, Mesa 26.3.1) on a Ryzen 7 PRO 5850U, 2026-12-05. The
reported card is a 780M. This laptop is closer to GPU-bound (38.1), so its
long frames show the GPU's share more than the 780M's do. The 780M is
not measured here.

### 44.1 The runs

- `cod4_perf.py` prints, after the summary, the frames over 25 and 50 ms,
  their rate a minute, and the longest frames, each with its three
  largest CPU stages, its GPU total and largest group, and the slowest
  GPU total of the two frames before it. A GPU-bound frame waits in
  `acquire` on an earlier frame's GPU work.
- `--ticks <server.log>` lines the frames up with the server's long
  ticks. The profile's `# epoch` line is frame 0's start, and each
  `VCOD_TICK_PROFILE_MS` line now carries its unix start. A spike counts
  as with a tick when it overlaps one or starts within 100 ms after one
  ends. "Frames near one" is the share of all frames that do, the chance
  rate.
- `MG="x y z yaw pitch"` on `cod4_perf.sh` is the gunner's fight. The
  client joins axis with the first class on `war` (`sv_cheats 1`).
  `VCOD_PERF_MG` puts it back on the gun whenever it is alive and off the
  gun: `setviewpos` to the spot, then a use press, again every 2 s, so a
  bot that took the gun is waited out. `VCOD_PERF_AIM` sets the view on
  the chest of the enemy nearest the crosshair whose line the clip map
  leaves open within 3000 units, and the trigger is held while one is
  in sight. Both act only while the server's `sv_cheats` is 1.
- The gun is mp_carentan's crouch SAW at -508.1 1895.1 178.6, angles 0
  314.9 0. The spot is `MG="-526 1913 215 315 3"`. From the other two
  SAWs, the turret facing the axis start as allies (-198 -196) and the
  standing one (1696 1820), the enemies stay behind buildings: 1-6 kills
  in 25 s against 24 here.
- Every run: `COD4_DIR=<install> SESSION=1 SIZE=1280x800
  VCOD_TICK_PROFILE_MS=25 SERVER_ARGS="--set net_ip=127.0.0.1"
  tools/cod4_perf.sh <out> mp_carentan 60`, BOTS 60 or 12, the install's
  saved `r_aaSamples 4`, release builds, the first 10 s dropped. The
  spectator runs are `dm` following a bot. The MG runs add `MG=` above.

### 44.2 Where the long frames go

Master's MG fight, 60 bots, three runs at 4948fb5c1 (master d009b698c and
the tools above). VERIFIED (live runs on the card, ours):

- 53.5-56.2 fps, wall p99 31.6-33.9 ms. 383-411 frames over 25 ms, 458-491
  a minute. None over 50 ms. The longest are 36-43 ms.
- In those runs' runs of slow frames the GPU holds the frame. In mgb-2
  frames 5540-5560, `gpu.opaque` is 31-37 ms against 10 ms. Of the finer
  groups (`q` lines), `ents` (the entity draws in the main pass) is 27.6
  ms against 5.7, and the counts barely move: draws 1864 against 1736,
  entity calls 738 against 679. The `p` line shows the cause: an entity
  covers 920k fragments, about 90% of the 1280 x 800 window, so a body
  stands in front of the gun.
- `ents` costs 36.0-37.0 ns a fragment over all frames of the three
  A/B base runs (44.5). A body that fills the screen therefore costs
  about 33 ms of GPU.
- The other slow frames are those where the view turned (`cull` over 0.8
  ms; a held view keeps the walk and the bundles). In mgb-2 the turned
  frames have a 23.2 ms wall against 16.9 held, and 46-49% of them spike
  against 2-6% of the held ones. The same draws cost `cull` 1.75 against
  0.03 ms, `gather` 1.47 against 0.32, `finish` 4.46 against 3.34 and
  `encode` 2.59 against 1.82 (877 bundled world draws fall to 26), and on
  the GPU `sunshadow` 6.39 against 1.55. The gunner's aim turns in jumps
  to each new target, so these frames come in bursts.

The 60-bot spectator run on master (base60-1, `dm`, following a bot): 63.6
fps, 495 frames over 25 ms (586 a minute), the longest 51.2 ms with
`gpu.opaque` 30.8 ms and `acquire` 24.2. VERIFIED (live run on the card,
ours).

### 44.3 The server's long ticks

The server logs a tick over 25 ms 304-465 times in a 60 s MG run at 60
bots, and 662-679 times in a spectator run. Their median is 28-31 ms, and
2-4 a run pass the 50 ms frame (55-61 ms the longest). Averaged over the
1080 long ticks of the three A/B base runs: `head/bots` 18.6 ms
(`bots/moves` 7.4, `bots/plans` 4.3, `bots/sense` 3.3), `frame` 10.7
(`frame/scripts` 5.0, `frame/end frames` 3.4), `messages` 0.4. At 12 bots
one tick passes 25 ms, the map's start. VERIFIED (the runs' server logs,
ours).

85-92% of the base runs' spikes fall near a long tick, at a chance rate
of 51-75%. After the fix (44.5), 59-75% do at 13-26%. VERIFIED (the
runs). Both follow the fight. A kill turns the gunner's view onto a new
target and has the server run the death, the respawn and new plans in
the same moments. A common cause fits that better than the server
starving the client. INFERRED. `VCOD_BOT_THREADS=1` on the server (one
run, no spinning workers) left 451 spikes a minute against 458-491.
VERIFIED (live run on the card, ours).

The fixed client also cut the server's long ticks: 78-165 a run against
341-386 in the same alternated runs, at the same median. Both processes
share the chip's memory and power. The scratch traffic of 44.4 slowing
the server's CPU work is INFERRED from the counts alone.

### 44.4 The cause: the entity shaders' light sets in scratch

`RADV_DEBUG=shaderstats` on the client prints each pipeline's VGPRs,
scratch and waves. On master, the three entity pipelines (`dynamic_model.wgsl`):
vertex shader 232 VGPRs and 40960 bytes of scratch, pixel shader 256
VGPRs and 81920 bytes of scratch, one subgroup a SIMD each. The view
model's vertex shader: 200 VGPRs and 40960 bytes. VERIFIED (shader stats,
Mesa 26.3.1).

A `LightSet` is 656 bytes (an ambient and eight 80-byte lights).
`light_sets[in.light_set]` passes it by value, and two places indexed its
`lights` at run time: `gl_lighting`'s loop (vertex) and `ls_float`'s
attenuation row (`cod4_attenuation`, pixel). Scratch per lane is 640 and
1280 bytes, one and two copies. Replacing `ls_float`'s index by a
`switch` of constant picks cleared the scratch but kept the pixel shader
at 256 VGPRs. With `ls_float` returning 0 it fell to 64. VERIFIED
(shader stats).

The change: `gl_lighting` reads `light_sets[i]` in the buffer (the view
model's reads its uniform), and `cod4_attenuation` reads the row through
each shader's `light_float`, a run-time index into the buffer or uniform.
After it the entity shaders run at 84 VGPRs in both stages, no scratch,
three subgroups a SIMD. The view model's vertex shader runs at 64 VGPRs,
no scratch. VERIFIED (shader stats). An entity fragment costs 5.8-6.4 ns,
against 36.0-37.0. VERIFIED (44.5's runs).

The frames: `cargo test -p vcod --lib cod4_live` under `VCOD_C4_SHOTS`
on the card, once on each build: 112 tests passed each time, 93 files,
and all 93 the same bytes. VERIFIED (frames on the card, ours).

### 44.5 Before and after

The MG fight, 60 bots, three runs a side alternated (base, fix, base,
...): base 4948fb5c1, fix e8b80fa00. "Ticks" is the long ticks the server
logged. "Near tick" is the spikes near one, then the chance rate.
VERIFIED (live runs on the card, ours):

| run | fps | wall | wall p99 | `gpu.total` | `gpu.total` p99 | `ents` | > 25 ms (a min) | > 50 ms | longest | ticks | near tick | kills |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| base 1 | 54.6 | 18.31 | 31.68 | 16.25 | 30.87 | 4.57 | 325 (388) | 0 | 39.2 | 341 | 287 / 57% | 42 |
| fix 1 | 70.0 | 14.29 | 28.55 | 12.15 | 22.78 | 0.80 | 162 (194) | 0 | 31.6 | 165 | 122 / 26% | 57 |
| base 2 | 57.1 | 17.51 | 32.10 | 15.59 | 31.54 | 4.03 | 312 (373) | 0 | 38.3 | 353 | 286 / 57% | 37 |
| fix 2 | 74.3 | 13.46 | 26.72 | 11.33 | 21.16 | 0.76 | 86 (103) | 0 | 31.4 | 78 | 51 / 13% | 50 |
| base 3 | 52.3 | 19.13 | 37.62 | 17.19 | 37.54 | 4.59 | 420 (502) | 1 | 52.0 | 386 | 383 / 62% | 44 |
| fix 3 | 74.9 | 13.35 | 27.34 | 11.23 | 22.97 | 0.93 | 134 (160) | 0 | 31.2 | 115 | 96 / 17% | 45 |

The spikes left are turned-view frames: in fix 2, turned frames run 18.1
ms against 12.2 held, with `cull` 1.39, `gather` 1.25, `finish` 3.42
against 2.38 and `sunshadow` 7.17 against 1.45. The longest frames now
hold `finish` 5-7, `bodies` 4-6 and `encode` 3. VERIFIED (fix 2).

### 44.6 What grows with the bots

One run each, base and fix as in 44.5. VERIFIED (live runs on the card,
ours):

| run | fps | wall | wall p99 | `gpu.total` | `gpu.total` p99 | `ents` | > 25 ms (a min) | > 50 ms | longest | ticks |
|---|---|---|---|---|---|---|---|---|---|---|
| spectator 12, base | 75.3 | 13.28 | 26.61 | 11.92 | 25.76 | 0.56 | 123 (146) | 0 | 36.7 | 1 |
| spectator 12, fix | 97.8 | 10.22 | 19.86 | 8.90 | 16.33 | 0.19 | 1 (1) | 0 | 29.7 | 1 |
| spectator 60, base | 63.6 | 15.73 | 37.54 | 14.22 | 36.78 | 1.80 | 440 (521) | 1 | 52.5 | 679 |
| spectator 60, fix | 72.6 | 13.77 | 25.31 | 11.66 | 22.01 | 0.35 | 41 (52) | 0 | 37.6 | 451 |
| MG 12, base | 79.7 | 12.55 | 21.29 | 11.41 | 18.14 | 3.45 | 0 (0) | 0 | 23.0 | 1 |
| MG 12, fix | 109.2 | 9.16 | 20.16 | 7.77 | 15.69 | 0.48 | 0 (0) | 0 | 23.6 | 1 |

From 12 to 60 bots: `bodies` 1.5 to 2.8-3.5 ms, the server's long ticks
from 1 a run to 300-680, and the entity fragments, which the fix made six
times cheaper. INFERRED (the tables; one run each at 12).

### 44.7 What is left

- Turned-view frames: `cull` and `gather` about 2.6 ms more than a held
  view on this CPU, `finish` and `encode` about 1.7 more with no world
  bundle held, `sunshadow` about 5.7 ms more of GPU. VERIFIED (44.5, fix
  2). A human's aim turns most frames and pays this on each, so it is a
  slower frame more than a spike. INFERRED.
- `bodies` at 60 bots, 2.5-3.5 ms here. Posing only the bodies in view
  would cut the mean, but spike frames hold 0.4-1.6 ms more `bodies` than
  others, not the spike. VERIFIED (the runs). Unseen bodies still cast
  shadows and fire tags. Done in 51.
- The CoD1/UO `bodies` rise between bdc958b07 and master
  (cod11-client-perf.md 7.1) does not reach CoD4. Its candidates change
  `entities.rs` and the CoD1 record sampler and tree walk in
  `skeleton.rs`. CoD4 bodies sample through `vcod_cod4::xanimcalc`
  (`play/cod4_players.rs`) and use `PoseBuffer` only to hold the pose.
  INFERRED (the code).
- The 780M itself: the reported fight with the fix, pending a run there.
- The server's long ticks of 44.3: cut by a third to a half in
  cod4-server-frame.md 14.

## 45. The turned view on mp_carentan: the walk, the bundles, the sun

44.7 left the gunner's turned frames: `cull`, `gather`, `encode` and
`finish` about 4 ms more than a held view, `sunshadow` about 5.7 ms more.
Same card, driver and runs as 44 (RADV RENOIR, Mesa 26.3.1, closer to
GPU-bound than a 780M), MG fight at 60 bots unless named.

### 45.1 The method

- A scratch build logged each walk (the eye, the view-projection, the
  marks' counts), the gather's steps on each frame whose ranges changed,
  and why each sun partition's static layer redrew. Not committed.
- The logged views replay offline through `WorldVis::visible` (test
  profile, the same CPU): 752 walks of one 40 s run, ten passes, the best
  pass's mean. A hash over every view's soups and cells checks two builds
  give the same marks. So does a sweep of every stock map: each spawn
  point at 5 degree yaw steps and three pitches (-20, 0, 25), 945000
  views.
- A frame "turned" ran the walk; a held view keeps 31's cached cull.

### 45.2 Why the walk costs more than mp_crossfire's

The gunner's eye is near -523 1915 195, looking about 310 degrees yaw, 5
degrees down, over the town from a window. VERIFIED (the logged views).

| views | cell visits a walk | cells | soups marked | group tests |
|---|---|---|---|---|
| the MG view, 752 walks | 40.7 | 14 | 7021 | 2748 |
| mp_carentan spawns, 5 degree turn | 14.1 | 5.1 | 2040 | 675 |
| mp_crossfire spawns, 5 degree turn | 12.6 | 5.8 | 1364 | 688 |

VERIFIED (the logged walks; `cull_census` with scratch counters). Soups
are counted before the static model LOD pick.

- The walk visits a cell once for each portal into it that it opens:
  the MG view's 14 cells are visited 41 times, and each visit walks the
  cell's AABB tree and cull group tree again under that portal's
  frustum. Per walk: 7415 tree node tests, 10594 soup box tests (5531
  pass), 2748 cull group tests and 1740 group tree nodes. VERIFIED (the
  replay).
- On revisits, 2160 of the 7415 node tests fall in subtrees whose soups an
  earlier visit marked all, and 974 of the 2748 group tests on groups
  already marked. VERIFIED (the replay).
- So the view costs, not the map: carentan's spawn views cost about what
  crossfire's do (walk 0.14 against 0.09 ms in the sweep; 36's 0.06-0.15
  ms were another machine's). The MG view's walk is 0.59 ms offline.
  Live, its `cull` stage is 1.34-1.38 ms, of which the marks take 1.12,
  in two modes over the same counts (0.7 and 1.8 ms a walk). VERIFIED (the sweep, the replay, the scratch log). That
  the slow mode is the CPU's state under the 60-bot server, not the code,
  is INFERRED from the identical counts.
- 1.7's walk visits a cell on each portal it opens too (cod4-world.md
  9.9), and adds the cell's surfaces on each visit. INFERRED (9.9's
  `R_VisitPortals`).

### 45.3 What changed: four planes a test

A cell visit's box tests (tree nodes, soups, group tree nodes, groups) go
through `Planes4` (`vis.rs`): the frustum's planes four to a block, each
lane computing `Frustum::intersects_aabb`'s products and sums in its
order, a short block repeating the last plane. Each answer is the same bit
for bit; `four_lane_box_test_answers_as_the_plane_by_plane_one` checks it
over random frusta of 0 to 9 planes with signed zeros and empty boxes.

- The replay: 0.59 -> 0.33 ms a walk, three alternated runs each (0.594,
  0.590, 0.591 against 0.330, 0.331, 0.331). The sweep, one run a build:
  the same hash on all 21 stock maps, each map's walk 33-47% shorter
  (mp_carentan 0.139 -> 0.081, mp_crossfire 0.085 -> 0.054, mp_backlot
  0.251 -> 0.157 ms). VERIFIED (the replay and the sweep).
- Frames: `cargo test -p vcod --lib cod4_live` under `VCOD_C4_SHOTS` on
  the card, once on each build: 112 tests passed each time, 93 files, all
  93 the same bytes. VERIFIED (frames on the card, ours).
- Tried and dropped: a node wholly inside a plane passing its children
  that plane untested (the same answers too). The node tests fell from
  7415 to 7335 and the walk rose to 0.75 ms: a portal's frustum is narrow
  against the tree's boxes, so few boxes lie wholly inside one. VERIFIED
  (the replay).

The live runs, base 48d2e2f15 and the fix, three a side alternated, 60 s,
the first 10 s dropped. "Turned" is frames whose `cull` passed 0.2 ms.
VERIFIED (live runs on the card, ours):

| run | fps | turned frames | turned wall | turned `cull` | `gather` | `encode` | `finish` | soups | `sunshadow` | held wall | held `cull` |
|---|---|---|---|---|---|---|---|---|---|---|---|
| base 1 | 74.1 | 726 | 18.09 | 1.34 | 1.25 | 2.08 | 3.54 | 6975 | 7.70 | 12.38 | 0.00 |
| fix 1 | 73.9 | 903 | 17.65 | 0.84 | 1.23 | 2.08 | 3.60 | 6886 | 7.43 | 12.20 | 0.00 |
| base 2 | 72.0 | 828 | 17.99 | 1.38 | 1.26 | 2.07 | 3.57 | 6964 | 7.27 | 12.68 | 0.00 |
| fix 2 | 75.0 | 886 | 17.07 | 0.82 | 1.26 | 2.04 | 3.43 | 7143 | 7.08 | 12.18 | 0.00 |
| base 3 | 72.8 | 854 | 17.94 | 1.34 | 1.22 | 2.03 | 3.48 | 7059 | 7.54 | 12.47 | 0.00 |
| fix 3 | 70.8 | 951 | 17.90 | 0.84 | 1.34 | 2.10 | 3.51 | 7038 | 7.46 | 12.73 | 0.00 |

The turned frames' `cull` falls 0.52 ms at the same soups. Their wall
moves within the fight's spread: on this card the turned frame waits on
the GPU's `sunshadow` (45.5). INFERRED (the columns).

A spectator at the gun's eye (`war`, no bots, `setviewpos -523 1915 135
315 3`), 30 s, three a side alternated. VERIFIED (live runs on the card,
ours):

| run | fps | wall | `cull` mean | `cull` p50 |
|---|---|---|---|---|
| base, `TURN=90` | 106.7, 107.8, 106.9 | 9.37, 9.27, 9.36 | 0.34, 0.34, 0.34 | 0.29, 0.29, 0.29 |
| fix, `TURN=90` | 108.1, 107.4, 107.9 | 9.25, 9.31, 9.27 | 0.27, 0.27, 0.26 | 0.24, 0.25, 0.24 |
| base, held | 177.8, 177.7, 177.7 | 5.62, 5.63, 5.63 | 0.00 | 0.00 |
| fix, held | 177.9, 178.3, 178.8 | 5.62, 5.61, 5.59 | 0.00 | 0.00 |

A held view walks nothing, so it cannot slow down; it does not.

### 45.4 Why the world bundles drop on a turn

31 replays a world run's bundle only when the run's recorded commands equal
last frame's. A world draw records its index range in the frame's
gathered index buffer. On a turned frame the soups change, so the gather
changes and so does every later draw's first index: the runs replay their
commands one by one. Bundled draws: 886-920 held, 23-52 turned (the
table's runs). VERIFIED (the runs). From carentan's spawn points a 5
degree step keeps the soup set on 3.9% of steps and the batch set on
17.7%. VERIFIED (`cull_census`, `CULL_TURN=5`).

The gather itself, on 947 turned frames of one run: the visible ranges
0.12 ms, the index copy 0.62 ms (491k indices, 1.97 MB, 882 draws), the
draw order 0.08, the dynamic lights' lists 0.28, the upload 0.17.
VERIFIED (scratch timers, ours). The lights' lists are built on every
frame with a light, held or not. INFERRED (the code).
49 measures each step and cuts the lists and the held frame's ranges.

Not done. A run that held across a turn would have to record draws that
do not name their range: an indirect draw per batch with its arguments
written each frame, every batch the run can hold recorded whether in
view or not. That trades the 1.7 ms of `encode` and `finish` for empty
draws on the GPU, unmeasured.
48 measures it: not kept.

### 45.5 Why the sun shadow redraws in full on a turn

A partition's static layer holds while `SunStatic` holds bit for bit:
the casters, the partition's projection, viewport, polygon offset and cull
planes (10). On 1504 partition redraws in one run (752 turned frames, both
partitions each): the cull planes changed on 1502, the projection on
1258, the viewport on 1056, the static model LOD picks on 16; 2 were the
first. VERIFIED (scratch log, ours). `sunshadow::setup` fits each
partition's square to the view's near corners and the eye on the sun's
plane, and culls by the view's side planes that face away from the sun
(cod4-world.md 3.6), so a turn with the eye still moves the square's
texel placement and the planes. INFERRED (`sunshadow::setup`).

Each redraw drew about 33k triangles into the near partition (31.2k of
the world's caster groups, 2.0k of static models) and 106k into the far
one (82.2k and 24.2k). Of those, the groups whose projected box misses
the partition's scissor hold 4.0k and 0.4k: a cull by the scissor would
save little. VERIFIED (scratch counts, ours). `gpu.sunshadow` (the
profile's stamps around the sun pass, the redraw included) is 7.1-7.7 ms
turned against 1.3-1.5 held.

Not done. A layer that held over a turn would move its texels with the
view: integer texel steps, but rasterized from another matrix, so not the
same bytes. Where the 5.7 ms of a redraw go on this card (alpha-tested
casters against solid ones, the far partition's fill) is not measured.
47 measures it and cuts it.


## 46. Every pipeline's registers and scratch on a Renoir iGPU

After 44.4's fix, every pipeline the client builds in all four games,
checked for 44.4's kind of cost: scratch memory, spilled registers, more
than 128 VGPRs, or two waves or fewer a SIMD. The card is 44's: an AMD
Radeon Graphics iGPU (RADV RENOIR, radv, Mesa 26.3.1) on a Ryzen 7 PRO
5850U, 2026-12-05, closer to GPU-bound than a 780M (38.1). The
build is 48d2e2f15.

### 46.1 The method

- `RADV_DEBUG=shaderstats,nocache` and `MESA_SHADER_CACHE_DISABLE=true`
  on the client. Without `nocache`, RADV prints no stats for a pipeline
  whose stages it already holds: 107 of a CoD4 session's 309 pipelines.
  VERIFIED (the runs).
- RADV's block names the stage, not the entry point. A local build, not
  committed, printed each `create_render_pipeline`'s label and entry
  points on stderr and created one pipeline at a time, so each block
  follows its pipeline. The client builds its pipelines on several
  threads, and their blocks interleave otherwise. VERIFIED (the runs).
- Sessions through `tools/cod4_perf.sh` (`SESSION=1`, 1280 x 800): CoD4's
  60-bot MG fight (44.1) and 4-bot `dm` on mp_bog, mp_citystreets and
  mp_crossfire; CoD2 mp_toujane (12 bots) and mp_burgundy; CoD1 1.1
  mp_carentan (12) and mp_brecourt; UO mp_carentan (12).

### 46.2 What the stats say

VERIFIED (shader stats, all the runs above):

- No stage in any game uses scratch or spills a register.
- The most VGPRs is 84, the fewest waves 3 a SIMD: the entity pipeline
  (`dynamic_model.wgsl` `vs_main` and `fs_main`, 2160 and 2034
  instructions), the same in all four games.
- At 64 VGPRs and 4 waves, vertex stages only: `shader.wgsl`'s
  `vs_stage` (the stage, mark, world fx and multiply pipelines, 1133-1184
  instructions) and `vs_dlight`, `viewmodel.wgsl`'s `vs_main`, the entity
  prepasses' `vs_main`, `cod2_cookie.wgsl`'s `vs_caster`,
  `cod4_sunshadow.wgsl`'s `vs_cast_entity` and `shadow_cast.wgsl`'s
  `vs_entity`.
- At 48 VGPRs and 5 waves: `fs_stage` and its premul and feather forms,
  the view model's `fs_main`, `shadow_cut.wgsl`'s `vs_cut_stage`.
- The world's pixel shaders hold 20-36 VGPRs at 7-10 waves: `cod2_world.wgsl`'s
  `fs_main`, `fs_cod4_model` and `fs_smodel` across their `LIT_FLAGS`
  constants, `shader.wgsl`'s `fs_main` and `fs_main_solid` at 32. The
  effects' stages (`fx.wgsl`, `fx_cloud.wgsl`) hold 20-32 at 8-10, the
  post passes 4-40 at 6-10.
- Five entry points built in none of the sessions: `sky.wgsl`'s
  `vs_sun` and `fs_sun` (a `.sun` sprite), `shader.wgsl`'s
  `vs_world_distort` and `fs_world_distort`, and `fs_stage_feather_rgb`.
  Their code is straight-line and indexes no array. INFERRED (the WGSL).

So no stage meets the audit's bar, and nothing was changed for it.

### 46.3 What the frame shades with them

The groups of the MG fight above (60 bots, 30 s after the first 10,
`q` and `p` lines). VERIFIED (live run on the card, ours):

| group | GPU ms a frame | fragments a frame | its pixel shader |
|---|---|---|---|
| `prepass` | 1.42 | | the entity and world prepasses |
| `smodel` | 1.05 | | `cod2_world.wgsl` `fs_cod4_model` (7-10 waves) |
| `ents` | 0.67 | 200k (977k the most) | `dynamic_model.wgsl` `fs_main` (3 waves) |
| `fxsoft` | 0.44 | 2168k | `fx.wgsl` `fs_soft` (10 waves) |
| `world` | 0.19 | 1805k | `cod2_world.wgsl` (7-10 waves) |

The entity pipeline is the one at 3 waves, and `ents` the costliest
group a fragment of the large ones: 3.3 ns against 0.1-0.2, its vertex
work included. A body that fills the screen (44.2) shades about a
million fragments at 44.4's 6 ns.

### 46.4 What is left

- The entity pixel shader is one shader for every game's model paths
  (`F_OBJECTIVE`, `F_COD2_PROBE` with the CoD4 set's eight lights, the
  plain stage, the sun shadow) chosen by uniform flags, and its VGPRs are
  its widest path's. `cod2_world.wgsl` already splits its paths by
  override constants (`LIT_FLAGS`). Whether a split cuts the CoD4 path
  under 64 VGPRs (4 waves), and whether that buys fill on this card, is
  not measured. 50 measures it: not kept.
- `renderer::tests::wgsl_indexes_no_array_value_at_run_time` fails on
  44.4's pattern: an array value (a copied struct's array, an array in a
  by-value argument) indexed at run time. On 44.4's base it names
  `gl_lighting` and `ls_float` in `dynamic_model` and `viewmodel`.
  VERIFIED (the test on e8b80fa00's parent's shaders). A function-local
  `var` array indexed in a loop of fixed count (`bloom.wgsl`'s `down`,
  `cod4_spot_shadow`'s taps) is left to it: unrolled, those hold no
  scratch (46.2).

## 47. The sun shadow's static redraw: fill behind a written depth

45.5 left a turned frame's `gpu.sunshadow` at 7.1-7.7 ms against
1.3-1.5 held. The card is 44's: an AMD Radeon Graphics iGPU (RADV
RENOIR, radv, Mesa 26.3.1) on a Ryzen 7 PRO 5850U, 2026-12-05, closer
to GPU-bound than a 780M (38.1). The base is db313f765.

### 47.1 The method

- A scratch build, not committed, split the sun pass into one render
  pass per part: each partition's world solid casters, world
  alpha-tested casters, static model solid and alpha-tested runs, then
  each partition's static blit and its entities. Each pass took a
  begin and end timestamp and a pipeline statistics query (fragment
  shader invocations, vertex shader invocations, clipper primitives),
  read back a few frames late. `VCOD_SS_FORCE=1` redrew both static
  layers every frame.
- The bench: a spectator at the gun's eye (`war`, no bots,
  `setviewpos -523 1915 135 315 3`), the view held, the static layers
  redrawn every frame, 20 s, the first 8 s and then the first fifth of
  the probe's frames dropped. It draws the MG view's casters on every
  frame: 29.4k world triangles into the near partition and 89.5k into
  the far one, against 45.5's 31.2k and 82.2k on turned frames.
- Variants, one 20 s run each, by an environment knob: the pixel shader
  with `@early_depth_test(greater_equal)`; no pixel shader (the solid
  casters write the rasterized depth); `stored` without its slope part;
  the alpha-tested runs through the solid pipeline; a 1 x 1 scissor,
  which leaves the vertex work and no fill.

### 47.2 Where the redraw goes

The bench, per frame. VERIFIED (scratch probe, live runs on the card,
ours):

| part | GPU ms | fragments | triangles | draws |
|---|---|---|---|---|
| near, world solid | 2.39 | 17.38M | 29.4k | 47 |
| near, world alpha-tested | 0.09 | 0.78M | 0.1k | 10 |
| near, static models | 0.01 | 0.00M | 3.1k | 5 |
| far, world solid | 1.78 | 11.56M | 89.5k | 154 |
| far, world alpha-tested | 0.07 | 0.56M | 1.2k | 70 |
| far, static models | 0.22 | 1.23M | 40.8k | 737 |
| static blits, both | 0.40 | 1.98M | | 2 |
| entities, both | 0.06 | 0.11M | | 127 |

The static layers take 4.56 ms of the pass's 5.02. The near partition's
solid casters cover its 1024 square about 17 times: of their 29.4k
triangles 5.5k leave the clipper, and large ones (floors, roofs, the
ground) lie over each other under the sun. VERIFIED (the counts). The
world's alpha-tested casters cost 0.16 ms.

| variant | static layers, ms | near solid fragments |
|---|---|---|
| base | 4.56 | 17.38M |
| `@early_depth_test(greater_equal)` | 3.29 | 12.14M |
| no pixel shader | 1.29 | 0 |
| `stored` without the slope part | 4.54 | 17.38M |
| alpha-tested through the solid pipeline | 4.60 | 17.38M |
| 1 x 1 scissor | 0.30 | 0 |

VERIFIED (scratch probe, ours). So the redraw is fill, not vertices
(0.30 ms) and not the shader's arithmetic or the alpha test: every
covered fragment launches the pixel shader, because a shader that
writes `frag_depth` runs its depth test after it.

### 47.3 What changed: the test before the shader, nearest the sun first

- `fs_cast_sun` and `fs_cast_sun_cut` (`cod4_sunshadow.wgsl`) are
  `fs_cast` and `fs_cast_cut` with `@early_depth_test(greater_equal)`
  (SPIR-V `DepthGreater`). `stored` adds `shadowmapPolygonOffset` to the
  rasterized depth (the sun's z is clip z over w, the rasterizer's
  depth), so with both offsets at or over zero the depth written is
  never less, and a fragment the test would fail on its rasterized
  depth fails on the written one too. The sun's static redraw takes
  them while the bias is over zero and the slope part at or over zero
  (the defaults: 0.5 and 2.0). The spot tiles keep `fs_cast`: their z is
  clip z times a scale, not the rasterized depth. A device without
  `SHADER_EARLY_DEPTH_TEST` gets the source with the attribute
  stripped, the test late, the same bytes. INFERRED (the WGSL and the
  attribute's contract).
- `Casters` orders each caster group's triangles nearest the sun first
  (by each one's vertex nearest it along the map's sun direction) and
  the solid groups by their box's corner nearest it, at load. A depth
  pass under `Less` keeps the nearest depth whatever the order.
  INFERRED (the depth test). The order alone changes nothing (17.38M
  fragments, 4.54 ms); with the early test the casters behind are
  rejected before their shader runs.

The bench, both changes: static layers 1.75 ms against 4.56, near solid
fragments 4.00M against 17.38M, far 4.34M against 11.56M. VERIFIED
(scratch probe, ours).

Frames: `cargo test -p vcod --lib cod4_live` under `VCOD_C4_SHOTS` on
the card, once on each build: 112 tests passed each time, 93 files, and
all 93 the same bytes. The live tests draw with the sun shadow on, at
CoD4's defaults. VERIFIED (frames on the card, ours).

### 47.4 Before and after

The MG fight (44.1), 60 bots, 60 s, three runs a side alternated, base
db313f765 and the fix, the first 10 s dropped. "Turned" is frames whose
`cull` passed 0.2 ms, as 45.3. VERIFIED (live runs on the card, ours):

| run | fps | > 25 ms a min | turned frames | turned wall | `cull` | `gather` | `encode` | `finish` | `sunshadow` | held wall | held `sunshadow` |
|---|---|---|---|---|---|---|---|---|---|---|---|
| base 1 | 83.8 | 45 | 453 | 17.25 | 0.81 | 1.20 | 2.06 | 3.56 | 7.25 | 11.29 | 1.16 |
| fix 1 | 78.5 | 0 | 880 | 15.30 | 0.76 | 1.23 | 1.89 | 2.99 | 3.88 | 11.99 | 1.31 |
| base 2 | 76.5 | 88 | 743 | 17.60 | 0.83 | 1.22 | 2.07 | 3.54 | 7.31 | 12.00 | 1.33 |
| fix 2 | 82.4 | 0 | 1103 | 14.71 | 0.72 | 1.24 | 1.78 | 2.89 | 3.70 | 11.20 | 1.05 |
| base 3 | 70.1 | 166 | 718 | 18.66 | 0.87 | 1.23 | 2.20 | 3.75 | 8.16 | 13.14 | 1.57 |
| fix 3 | 68.2 | 32 | 699 | 17.84 | 0.86 | 1.26 | 2.15 | 3.55 | 5.01 | 13.85 | 1.45 |

A turned frame's `sunshadow` falls 3.3-3.6 ms in the matched runs and
its wall 1.9-2.9 ms; the frames over 25 ms fall from 45-166 a minute to
0-32. The fps follows the fight (how many enemies come into view), not
the build. INFERRED (the columns).

### 47.5 What is left

- The no-shader variant's 1.29 ms is the floor of this card's fill for
  these casters. In the fix's 1.75 ms the world's solid casters still
  run 8.3M fragments: the order is per triangle within a group and per
  group, not per fragment.
- The far partition's static models: 737 draws for 40.8k triangles,
  0.22 ms. Not sorted.
- A layer that held over a turn (45.5) is still not done.

## 48. World bundles over a turned view: measured, not kept

45.4 left the idea of a world run that held across a turn: an indirect
draw per batch, its arguments written each frame, every batch the run
can hold recorded whether in view or not. Same card, driver and fight as
47 (RADV RENOIR, Mesa 26.3.1, closer to GPU-bound than a 780M), on 47's
tip.

### 48.1 The method

- A scratch build, not committed, made one bundle of every world batch
  of the map (3090 on mp_carentan) in `order_draws`' order, each through
  `emit_world_draw` with its pipeline and groups and an indexed indirect
  draw whose arguments are zero, and ran it in the main pass before the
  first world run of every frame (`VCOD_IND_BENCH=1`), its arguments
  written each frame. Its GPU time is its own group's. The bundle holds
  3090 draws, 346 pipeline sets and 4013 group binds. VERIFIED (the
  scratch log).
- That is the cost the idea adds to the main pass on every frame, held
  or turned: the bundle a run would replay, with no range in it. The
  prepass would add a second.
- A second scratch counter compared each turned frame's gathered
  ranges with the last frame's, batch by batch.

### 48.2 What it costs

The MG fight, 60 bots, 60 s, the same binary three runs a side
alternated, side b with the bench. "Turned" is `cull` over 0.2 ms.
VERIFIED (live runs on the card, ours):

| run | bench GPU ms | held `encode` | held `finish` | turned `encode` | turned `finish` | fps |
|---|---|---|---|---|---|---|
| a 1 | | 1.40 | 2.46 | 1.90 | 3.01 | 76.3 |
| b 1 | 0.342 | 1.26 | 4.53 | 1.68 | 4.99 | 70.3 |
| a 2 | | 1.22 | 2.16 | 1.88 | 3.17 | 74.0 |
| b 2 | 0.352 | 1.20 | 4.32 | 1.62 | 4.93 | 73.2 |
| a 3 | | 1.37 | 2.52 | 1.86 | 3.08 | 76.5 |
| b 3 | 0.346 | 1.25 | 4.45 | 1.71 | 4.85 | 71.2 |

- The bundle costs 1.9-2.2 ms of `finish` on every frame and 0.34-0.36
  ms of GPU. wgpu replays a bundle's commands into the driver at
  `finish`, each bind group's resources tracked, so a bundle is not free
  to execute, only to record. INFERRED (wgpu-core's bundle execution;
  the columns).
- A turned frame costs 0.5 ms of `encode` and 0.6 of `finish` over a
  held one in these runs (side a). The idea would save at most that on
  turned frames and pay about 2 ms on all of them. VERIFIED (the
  columns).

### 48.3 Why the runs change on a turn

On 900 gathers of one run (each a frame whose ranges changed), 888
batches were in view on average; 852 changed their ranges from the last
frame, and 852 their index count. Of the runs of 32 batches in batch
order, 0.7 of 27 held. VERIFIED (scratch counters, ours). A material's
batch holds its soups across the whole map, so a turn changes nearly
every batch in view. A layout that gave each batch a fixed place in the
index buffer, so a draw's first index held over a turn, would still
change nearly every draw's count, and every run with it. INFERRED (the
counts).

So nothing is changed: a turned frame replays its world runs. Fewer
draws a run (the gather already joins a batch's soups into one draw)
or a cheaper `finish` (wgpu's tracking) are where the 1.1 ms is.

## 49. The gather, the dlight lists and the walk's revisits

45.4 left a turned frame's `gather` at about 1.25 ms (the index copy 0.62
ms) and the dlight lists at 0.28 ms on every frame with a light; 45.2 left
the walk's revisits testing nodes and groups an earlier visit marked.
Same card, driver and fight as 47 (RADV RENOIR, Mesa 26.3.1, closer to
GPU-bound than a 780M), on 48's tip.

### 49.1 Where the gather goes

A scratch build, not committed, timed the gather's steps. The MG fight,
60 bots, one 60 s run, ms a frame. VERIFIED (scratch timers, ours):

| step | turned, a light | held, a light | held, no light |
|---|---|---|---|
| the visible ranges | 0.098 | 0.098 | 0.117 |
| the index copy | 0.655 | 0 | 0 |
| the draw order | 0.078 | 0.001 | 0.001 |
| the dlight soups filtered | 0.237 | 0.203 | 0 |
| the dlight lists per light | 0.011 | 0.013 | 0 |
| the world indices' upload | 0.178 | 0.002 | 0.002 |

- A frame with a light had 3.0 of them. The filter ran over all 40200
  soups and kept none: no batch of mp_carentan takes dlights ("dlight
  pass: 0 stage draws over 0 batches" at load). VERIFIED (the scratch
  log, the load log).
- A held frame collected the visible ranges only to compare them with
  last frame's, 0.1 ms, though the kept cull (31) had not changed them.
  VERIFIED (the timers; the code).
- The copy itself (the gather's per-batch lists apart) is 0.556 ms for
  about 491k indices in about 7000 ranges over the 4.9M-index buffer:
  about 80 ns a range. VERIFIED (scratch timers, ours). One cache miss a
  range fits that. INFERRED.

### 49.2 What changed

- `WorldGpu::dlight_soups` lists, at load, the soups whose batch takes
  dlights, in soup order. A frame's lit soups are those of them that are
  shown and visible: the same list as the filter over every soup.
- `WorldGpu::gathered_key` keeps the kept cull's key the gathered ranges
  were taken under. While the frame's key (31's eye, view and LOD ramp,
  bit for bit) and the props' LOD picks hold, the ranges are the ones
  last collected, and the frame does not collect them.
- The walk (`WorldVis::mark_cell`, `mark_group`) marks a cull group's
  soups at most once a walk: a group marked is not tested again. The
  marks are the same: a group's test only ever sets its soups.

### 49.3 Tried and dropped

The copy's numbers are the copy step's mean over the MG fight, one
40-60 s run a build.

- The copy over 2 or 4 scoped threads into disjoint slices: 0.786 and
  0.757 ms against 0.655. VERIFIED (scratch builds, ours). That the
  server's 60 bots hold the other cores is INFERRED.
- Reading each range's first index 4, 8 or 16 ranges ahead (a load
  folded into a value: the client crate forbids `unsafe`, and so a
  prefetch intrinsic): 0.723-0.738 ms against 0.564. VERIFIED (scratch
  builds, ours).
- A node of a cell's tree whose subtree a walk had marked whole, skipped
  on a revisit, a bottom-up pass after each tree finding the nodes done:
  the same marks, node tests 6205 -> 4991 a walk at the gun eye, but the
  walk 0.2447 -> 0.2647 ms (`visible` over 1284 views around the gun's
  eye, best of ten passes, test profile). VERIFIED (scratch test, ours).
  The pass and the per-walk arrays cost more than the tests they save.
  INFERRED.

### 49.4 The marks and the walk

A scratch test, not committed, hashed every stock map's marks (soups and
cells) over its spawn points at 5 degree yaw steps and three pitches
(-20, 0, 25): 945000 views over 21 maps, the same hash on each map before
and after the group skip (and the node skip). The walk at the gun's eye,
three builds a side alternated, best of ten passes over 1284 views:
0.2483, 0.2467, 0.2492 ms before against 0.2391, 0.2403, 0.2381 after.
VERIFIED (the scratch test, test profile, ours).

### 49.5 Before and after

The MG fight, 60 bots, 60 s, three runs a side alternated, base 48's tip
893625cca and the fix. "Turned" is `cull` over 0.2 ms. VERIFIED (live
runs on the card, ours):

| run | fps | > 25 ms a min | turned frames | turned wall | turned `cull` | turned `gather` | held `gather` (p50) |
|---|---|---|---|---|---|---|---|
| base 1 | 76.5 | 0 | 1031 | 14.99 | 0.73 | 1.22 | 0.221 (0.192) |
| fix 1 | 77.4 | 1 | 913 | 15.13 | 0.75 | 1.00 | 0.021 (0.022) |
| base 2 | 78.9 | 4 | 1062 | 14.85 | 0.75 | 1.21 | 0.220 (0.206) |
| fix 2 | 78.8 | 4 | 1227 | 14.95 | 0.73 | 0.98 | 0.011 (0.004) |
| base 3 | 79.8 | 1 | 893 | 14.67 | 0.73 | 1.30 | 0.217 (0.200) |
| fix 3 | 80.2 | 4 | 808 | 15.07 | 0.75 | 0.97 | 0.015 (0.007) |

A held frame's `gather` falls 0.2 ms and a turned frame's 0.22-0.33 ms.
The walk's 0.01 ms is under the `cull` stage's spread. The turned wall
moves within the fight's spread: on this card the turned frame waits on
the GPU. INFERRED (the columns).

### 49.6 What is left

- The index copy, 0.56 ms of a turned frame. Drawing each batch's soups
  in place (one indirect draw a range, or a multi-draw) would drop it
  and the upload, at the cost of about 7000 draws' arguments a frame;
  not tried.

## 50. The entity pixel shader split by path: measured, not kept

46.4 left the entity pixel shader at 84 VGPRs and 3 waves a SIMD, its
widest path's. Same card, driver and fight as 47 (RADV RENOIR, Mesa
26.3.1, closer to GPU-bound than a 780M), on 49's tip.

### 50.1 The registers

46.1's method (`RADV_DEBUG=shaderstats,nocache`), on one headless CoD4
live test that draws bots (`cod4_live_saw_gunner_view`). Each variant is
a scratch edit of `dynamic_model.wgsl`'s `fs_main`. VERIFIED (shader
stats, ours):

| `fs_main` | VGPRs | waves | instructions |
|---|---|---|---|
| as built, every path | 84 | 3 | 2034 |
| the probe path alone (no `F_OBJECTIVE` arm, no plain arm) | 64 | 4 | 1925 |
| the CoD4 set alone (`cod4_model` called directly) | 64 | 4 | 1599 |
| the CoD4 set, CoD2 fog fixed on | 64 | 4 | 1559 |

The vertex shader stays at 84. VERIFIED (the stats). The probe path
alone meets 46.4's bar. The CoD4 set alone cuts instructions, not
registers.

### 50.2 The split

- An `override ENT_PROBE: bool` in `fs_main`: with it on, the objective
  arm folds away and the probe arm is taken. The entity pipeline key
  gained a probe bit, set where the stage's flags carry `F_COD2_PROBE`
  and not `F_OBJECTIVE`, and the world pipeline of such a key set the
  constant. A view model kept every path. Stock CoD2 models need two
  more prewarmed keys: the opaque and the `SrcAlpha OneMinusSrcAlpha`
  forms of a probe stage. VERIFIED (the census
  `cod2_model_pipelines_cover_every_stock_model` on CoD2 1.3).
- The probe pipelines' pixel shader then held 64 VGPRs at 4 waves, in
  1925 instructions. The other pipelines kept 84. VERIFIED (the stats).
- Frames: 93 of 93 CoD4 live frames have the same digest as 49's tip
  (`cod4_live`, 112 passed). A CoD2 demo on mp_toujane drew 10 of 10
  frames the same with the constant on and off, but no probe entity
  was in view. VERIFIED (the digests, ours).

### 50.3 What it buys

The MG fight, 60 bots, 60 s, base (49's tip) against the split, three
runs a side alternated. `ents` is the entity GPU group on every kept
frame, `frags` its fragments. VERIFIED (live runs on the card, ours):

| run | fps | >25 ms a minute | `ents` ms | `ents` frags | ns a fragment |
|---|---|---|---|---|---|
| base 1 | 80.8 | 0.0 | 1.328 | 206.6k | 6.43 |
| split 1 | 80.7 | 0.0 | 0.981 | 138.3k | 7.09 |
| base 2 | 75.4 | 1.2 | 1.198 | 175.4k | 6.83 |
| split 2 | 80.0 | 0.0 | 1.314 | 254.5k | 5.16 |
| base 3 | 84.1 | 8.4 | 0.988 | 276.3k | 3.58 |
| split 3 | 80.9 | 2.4 | 0.980 | 143.4k | 6.84 |

- The two sides overlap in every column. Turned frames' `ents` read
  1.10-1.21 ms against 1.02-1.23. VERIFIED (the runs).
- `ents` does not follow its fragments: base 3 shaded 276k in 0.99 ms
  and base 1 206k in 1.33. The bodies' vertex work (60 skinned bodies,
  through a vertex shader still at 84 VGPRs) and their draws, not the
  pixel shader's waves, set the group's time in this fight. INFERRED
  (the columns).

So nothing is changed. A body filling the screen, where the pixel
shader would carry `ents`, was not measured.

## 51. Posing only the bodies the view can show

31, 38 and 44.7 left every body posed and skinned each frame, seen or
not; at 60 bots `bodies` was 2.5-3.5 ms on a Renoir iGPU (44.6). An
unseen body still casts a shadow into the view, its shots flash and
trace from its tags, and a name can draw over its head, so it cannot
simply be dropped.

### 51.1 What changed

- `Cod4Players::posed_where` (`play/cod4_players.rs`) steps every body
  as before (its clips, its seen clock), then poses and skins only the
  bodies `cod4_client`'s `Reach` keeps. The others are held: their
  rig, frame and tag bones are kept for the frame, and they draw in no
  pass. A corpse (its ragdoll reads the death anim's pose each frame,
  31) and a gunner on a gun (the placement moves him) always pose.
  INFERRED (the code).
- `Cod4Players::finish` poses a held body for its tags and `j_head`
  alone, through the same `bone_worlds` the drawn pose runs, so its
  tags carry the bits the drawn pose gives. The client finishes, before
  their readers: the shooter of each fired event and the
  `otherEntityNum` of each event that names one (a bullet hit's
  shooter, `cod4_fx::server_round`), before `sound_and_fx`; each body a
  live effect element or looper rides (`FxSystem::tag_bolts`,
  `Cod4Effects::looper_bolts`), before `set_tags`; and a name's head
  through `Cod4Players::head`, when `cod4_names` asks for it. INFERRED
  (the code).
- `Reach` keeps a body whose sphere (36 units over its origin, radius
  112) meets one of:
  - the view swept toward the sun: the cone the view frustum's four
    corner rays and the direction to the sun span, apex at the eye,
    each face a plane through two of the rays with every other ray on
    one side. A shadow texel a visible point samples lies on the ray
    from that point toward the sun, and a caster that changes it lies
    on that ray. INFERRED (the geometry);
  - the sphere of a spot light that can take a shadow map
    (`spot && can_shadow`) and whose own sphere meets the view
    frustum. INFERRED (the geometry).
- The frustum is this frame's widest: `widest_view_fov`
  (`cod4_viewmodel`), `view_fov`'s bound for the view weapon's def at
  any sight fraction (90 at the intermission, else the larger of 65
  and the def's `adsZoomFov` when it aims down the sight), taken Hor+
  at an aspect from 4:3 to 16:9 or the window's, both axes at the
  wider, 2% over. The sight's ease steps after the bodies pose, so the
  frame's own fov is not known yet. INFERRED (the code).
- Every body poses as before with a free camera, on the client's own
  gun (`CG_CalcTurretViewValues` moves the eye after the bodies pose)
  and before the first drawn view. INFERRED (the code).

### 51.2 What it cuts

The posing alone, apart from the rest of the frame (the client's
fight on lavapipe is 51.5). A scratch test, removed after, ran
vcod-server's dm on mp_carentan with 60 shooting bots in the test
process on the `sim` clock, joined as a spectator, and handed each
frame's bodies to two `Cod4Players`: one posing all, one through
`posed_where` with the client's `Reach` (16:9, the map's sun and its
shadowing spot lights), plus `finish` for each frame's shooters. Test
profile (opt-level 1), 1875 frames after the first 10 s, three runs.
VERIFIED (scratch timer, ours):

| run | all bodies, ms a frame | `Reach`, ms a frame | cut |
|---|---|---|---|
| 1 | 1.063 | 0.687 | 35% |
| 2 | 0.863 | 0.574 | 33% |
| 3 | 1.656 | 1.030 | 38% |

- A frame held 41.1 live bodies and 8.0 corpses (the runs are the same
  frames: the `sim` clock repeats them). `Reach` held 16.9 bodies a
  frame and finished 1.71 of them for a shot. VERIFIED (the
  runs).
- Of 119715 body frames, finishing every held body gave the same tag
  and head bits as the pose of all: none differed. VERIFIED (the runs).
  `held_bodies_pose_their_tags_as_drawn_ones_do` holds it on the
  spectator capture.
- Live bodies held, by bound (same runs). VERIFIED (the runs):

| view bound | sun | spot lights | held |
|---|---|---|---|
| 90 degrees at 16:10 | no | no | 53.7% |
| 65 degrees at 16:10 | no | no | 61.1% |
| 65 degrees at 16:10 | yes | no | 45.6% |
| the view weapon's widest at 16:9 (65 here) | yes | meeting the view | 39.2% |

  Every spot light that can shadow, kept whether or not it meets the
  view, left 12.6% held: mp_carentan has dozens of them. VERIFIED
  (the runs).
- Where a body's pose goes (the spectator capture on mp_crash, ten
  replays, 50290 poses, same profile): stepping 0.3 us, locals 7.5,
  bone worlds 3.0, skins 1.0. Skinning alone is a twelfth of it, so
  holding the skins and posing the tags of every body would cut little.
  VERIFIED (scratch timer, ours).
- Not in the scratch: the client's uploads and instances per posed
  model, which a held body skips too, and the ragdoll steps, which run
  as before.

### 51.3 The frames, and what a card still owes

Master 80b957be0 and this change merged onto it, each under lavapipe
with `VCOD_REQUIRE_GPU=1 VCOD_C4_SHOTS=<dir> cargo test -p vcod --lib --
renderer::pipeline_check cod4_live` at four test threads: 127 tests
passed on each, and all 95 files the two wrote are the same bytes.
Master's first run lost `cod4_live_floatz_prepass_against_the_copy` to
the harness's 600 s still-clock limit under the load and passed alone
on a second run into the same directory. VERIFIED (frames, lavapipe,
ours).

On a card, the fight, 60 bots on mp_carentan, three runs a side
alternated, each build in its own directory:

```
COD4_DIR=<install> BIN=<build dir> BOTS=60 SESSION=1 SIZE=1280x800 \
  VCOD_TICK_PROFILE_MS=25 SERVER_ARGS="--set net_ip=127.0.0.1" \
  tools/cod4_perf.sh <out> mp_carentan 60
```

reading `bodies`, `finish`, `encode`, wall and fps; then the gunner's
fight with `MG="-526 1913 215 315 3"` (44.1). By eye: a body walking
in from the edge of the view, and one behind a wall whose shadow falls
into it, should draw and shadow as before.

### 51.4 Not done

- Push constants: they would replace the stage parameters' dynamic
  offsets, not the material groups that set the bind count (38), and
  no adapter here could measure the change.
- Multi-draw indirect: a run of draws becomes one call only when it
  binds nothing between draws. The world's lit pipelines (`cod2_world.wgsl`)
  bind a material group (a uniform and four images) and a lighting
  group (the sun, three lightmap pages, the sun page, the weights,
  specularity, probe and model volume) per batch; the entity pipelines
  (`dynamic_model.wgsl`) an image group and a stage-parameter offset
  per stage; the prepass and the sun and spot casters a cut image per
  cutout. Each needs its images in binding arrays and its parameters in
  a storage buffer indexed by draw (wgpu's texture binding arrays with
  non-uniform indexing, and indirect multi-draw), with today's path
  kept for an adapter without them, over the 87 lit and 57 prepass
  pipelines of mp_crossfire (29). INFERRED (the shaders and 29).

### 51.5 The fight on lavapipe

`LVP_ICD=<lavapipe icd> BIN=<build> BOTS=60 SIZE=640x400
tools/cod4_perf.sh <out> mp_carentan 60`, dm, the client a spectator
following a bot, master 80b957be0 against this change merged onto it,
release builds, three runs a side alternated, the first 10 s dropped.
Mean ms a frame. VERIFIED (lavapipe, ours):

| run | frames | `bodies` | `scene` | `events` | `encode` | `finish` |
|---|---|---|---|---|---|---|
| base 1 | 312 | 2.06 | 0.92 | 1.43 | 1.13 | 1.12 |
| `Reach` 1 | 483 | 0.85 | 0.47 | 0.76 | 0.70 | 0.72 |
| base 2 | 315 | 1.96 | 0.95 | 1.31 | 1.07 | 1.08 |
| `Reach` 2 | 324 | 1.66 | 1.48 | 1.79 | 1.07 | 1.09 |
| base 3 | 453 | 1.54 | 0.81 | 0.94 | 0.79 | 0.78 |
| `Reach` 3 | 412 | 1.25 | 0.92 | 1.30 | 1.01 | 0.92 |

- `bodies` averages 1.85 ms on master and 1.25 with `Reach`, 32% less.
  VERIFIED (the runs).
- The stages the change does not touch swing up to threefold between
  runs (`scene` 0.47 to 1.48), with the box's load and the bot
  followed. Against `encode` in the same run, `bodies` is 1.82, 1.83
  and 1.95 times it on master and 1.21, 1.55 and 1.24 with `Reach`.
  VERIFIED (the runs).
- Lavapipe's raster sets the wall (6 to 9.5 fps), so fps says nothing
  of the change. INFERRED (the runs' `submit`).

## 52. The fight on a desktop card: recording against the frame

`tools/cod4_perf_kit.sh` (docs/dev/testing.md, Performance), build
07ce9f4aa in release, on an NVIDIA GeForce RTX 4080 SUPER (driver
620.85.02, Vulkan 1.4) and a Ryzen 9 7950X, Wayland, 1920x1080, the
profile's saved `r_aaSamples 4`, the server on 127.0.0.1. Each run is 30 s
after the first 10 s are dropped. Mean ms a frame, `gpu.total` at its
median. VERIFIED (live runs on the card, ours):

| run | fps | wall (p50) | `gpu.total` p50 | `encode` | `finish` | `submit` | `bodies` | calls | bind groups |
|---|---|---|---|---|---|---|---|---|---|
| fight 1 | 487 | 2.05 (2.05) | 0.64 | 0.33 | 0.44 | 0.12 | 0.19 | 1065 | 1098 |
| fight 2 | 487 | 2.05 (2.00) | 0.57 | 0.32 | 0.42 | 0.12 | 0.19 | 1041 | 1052 |
| turn 180 | 462 | 2.16 (2.08) | 0.67 | 0.34 | 0.43 | 0.12 | 0.19 | 982 | 1014 |
| mg60 | 259 | 3.86 (3.63) | 1.09 | 0.44 | 0.69 | 0.14 | 0.72 | 1734 | 1839 |

The fight is the 12-bot dm on mp_crossfire following a bot (38). The turn
adds `TURN=180` (36). mg60 is the 60-bot war on mp_carentan from the
window MG (44).

- The CPU holds every run. The GPU's median is 0.57-1.09 ms of a 2.0-3.6
  ms median frame, and `acquire` is 0.01 ms. VERIFIED (the runs).
- `encode` + `finish` is the largest share of the CPU frame: 0.74-0.77 ms
  (35-38% of the wall) in the fights, 1.13 ms (29%) in mg60. Apart from
  `bodies` in mg60, no other stage passes 0.14 ms (`scene` 0.14, `hud`
  0.13, `fxdraw` 0.12, `build` 0.11). VERIFIED (the runs).
- A cut in recording shortens the median frame until the GPU's median
  holds it. Even if it took all of `encode` and `finish`, the fight would
  go from 488-501 fps to about 765-793, and mg60 from 276 to about 401.
  A multi-draw over bindless materials (38, "Not done") keeps one command
  per run that binds nothing between draws and the 113-231 pipeline
  changes, so it removes part of that share, not all of it. INFERRED
  (the runs and 38).
- Against the other cards, `encode` + `finish` stays about a third of the
  wall: 1.11 of 3.57 ms on the 780M (38) and 3.4 of 10.1-10.6 ms on the
  Renoir iGPU (38.1). On this card the GPU leaves the most room under the
  CPU frame. Retail's 190-230 fps on the 780M (38) is under half of this
  card's fight. INFERRED (38, 38.1 and the runs).
- The 30 s fights hold no frame over 25 ms. The longest are 7-9.5 ms: a
  `ui` stage of 4.4-7.0 ms in two frames, and seven frames in a row at
  7.66 s with `finish` 1.6-2.1 ms. VERIFIED (the runs' spike lists).

### 52.1 The same card at 3824x1522

The same kit and card with `SIZE=3840x1600`. The window drew 3824x1522,
2.8 times 1920x1080's pixels. Mean ms a frame, `gpu.total` at its median.
VERIFIED (live runs on the card, ours):

| run | fps | wall (p50) | `gpu.total` p50 | `encode` | `finish` | `bodies` | draws | calls | bind groups |
|---|---|---|---|---|---|---|---|---|---|
| fight 1 | 449 | 2.23 (2.18) | 0.99 | 0.36 | 0.47 | 0.19 | 1406 | 1182 | 1234 |
| fight 2 | 444 | 2.25 (2.24) | 0.90 | 0.36 | 0.49 | 0.20 | 1379 | 1277 | 1330 |
| turn 180 | 416 | 2.40 (2.30) | 1.27 | 0.41 | 0.55 | 0.21 | 1821 | 1403 | 1425 |
| mg60 | 256 | 3.91 (3.68) | 1.21 | 0.46 | 0.71 | 0.70 | 1972 | 1956 | 2036 |

- The GPU's median grows by 0.1-0.6 ms, not with the pixels, and stays
  1.1-2.5 ms under the median frame. The CPU still holds every run.
  VERIFIED (the runs).
- The frame grows because the wider view draws more: 1379-1406 draws in
  the fight against 1118-1221 at 1920x1080, 1821 against 1088 in the
  turn. `encode` + `finish` grows with them, to 0.84-0.96 ms (37-40% of
  the wall). INFERRED (the runs and 52).
- A full cut of recording would take the fight to about 718-743 fps and
  mg60 to about 399, the same ceiling as at 1920x1080. INFERRED (the
  runs).

## 53. Lit world and entity runs as multi-draws

Since 2026-12-10 the lit world's draws (CoD2 and CoD4) and every game's
entity draws read their material, stage and image through the tables
group and draw as `multi_draw_indexed_indirect` runs
(`renderer/multidraw.rs`): consecutive draws on one pipeline and geometry
(the world's buffers or the entity geometry pool) push their args into
one per-frame buffer and go as one call. A run ends at a direct draw (the
gun, marks, effects, the world's stage, water and dlight draws), a
pass end, a GPU group stamp and a fragment count switch. The render
bundles of 31 and 40, `VCOD_WORLD_BUNDLES` and `VCOD_ENT_BUNDLES` are
gone. Every frame of the shot set is byte for byte the bundles' on RADV
and on lavapipe (91 of 91). VERIFIED (the shot compare, ours).

### 53.1 The counts

- `multidraws` counts the multi-draw calls. `calls` counts each draw in
  one as before (38), `pipelines` the pipelines the runs set, one a run.
  `bundled`, `rebundled`, `entbundled` and `prebundled` are gone.
  `skippeddraws` counts draws past the frame's arg reserve; it reads 0 in
  every run below. VERIFIED (the profiles).
- `cod4_live_crossfire_draw_census`, lavapipe, joined: view 1 draws 1722
  times (world 1086, entities 268, prepass world 67, prepass entities
  235) in 112 multi-draws, 141 pipelines and 325 bind groups; view 3 draws
  364 times in 49 multi-draws and 137 bind groups. The draws and bind
  groups match the bundles' counts. VERIFIED (the test's output, ours).

### 53.2 A profiled frame broke its runs

The profile turns the fragment counts on (`VCOD_FRAG_STATS`, 1), and
the scene pass ended its run before every item while they were on. A
profiled mg60 frame drew 1739 times in 1245 multi-draws and set 1382
pipelines; with a run ended only where the count's query begins or ends,
1753 draws go in 105 multi-draws and 230 pipelines. The unprofiled frame
never ended a run there. VERIFIED (the profiles, ours). The world-only
multi-draw profiles of 2026-12-10 carry the same break, so their GPU
cost over master (+0.5 to +0.8 ms in mg60) measured the break as much
as the runs. INFERRED (the two sets below).

### 53.3 Against master on the Renoir iGPU

The fight, turn and mg60 scenarios of `tools/cod4_perf_kit.sh` (52),
release builds, RADV on the Ryzen 7 PRO 5850U's iGPU at 1280x800, four rounds a
side alternated with master (82275cfb9, the bundles). Medians of the run
medians in ms, the spread in brackets; `e+f+s` is `encode` + `finish` +
`submit`. VERIFIED (live runs on the card, ours):

| run | master e+f+s | runs e+f+s | master `gpu.total` | runs `gpu.total` |
|---|---|---|---|---|
| fight | 3.45 (3.17-3.71) | 3.12 (2.71-3.32) | 7.18 (6.66-7.58) | 7.31 (6.36-7.60) |
| turn | 3.54 (3.48-4.13) | 3.32 (2.79-3.57) | 7.38 (7.24-8.62) | 7.68 (5.79-8.83) |
| mg60 | 4.20 (4.14-4.49) | 3.17 (3.04-3.22) | 10.08 (9.68-10.26) | 10.00 (9.47-10.25) |

- The CPU drops in every run, by 1.03 ms in mg60, below master's least.
  VERIFIED (the runs).
- The GPU medians sit inside master's spread. mg60's per-group medians
  move by under 0.15 ms each (`sunshadow` -0.14, `prepass` -0.09,
  `smodel` +0.06, `ents` +0.04). VERIFIED (the runs' `q` lines).
- With the profile's run break (53.2), the same build's mg60 measured
  10.45 ms of GPU against master's 9.91 in an earlier alternated set,
  `ents` +0.09 and `fxsoft` +0.11. VERIFIED (the runs).

## 54. Bindless tables and multi-draw: the whole change, measured

Between 2026-12-09 and 2026-12-11 the lit world, the entities, the view
model and every shadow caster moved onto one tables group, one entity
geometry pool and multi-draw runs, in four merged steps on wgpu 31.0.1:
master 82275cfb9 before, e30dc8a60 after. 53 has the runs and their
counters, 38 the binds before them. This section has the whole change:
what moved, why the images went into buckets, the counters, the medians
on both machines and the spike's compile answers.

### 54.1 What changed

- The renderer requires texture binding arrays, non-uniform indexing of
  them and of storage buffers, partially bound arrays,
  `INDIRECT_FIRST_INSTANCE` and the indirect execution downlevel flag, as
  it required BC textures before (`renderer/gpu_caps.rs`). No fallback
  path is left. VERIFIED (ours, the code).
- Image buckets (`renderer/image_buckets.rs`): each 2D image the lit
  world, the entities, the view model and the casters sample is a layer
  of a `texture_2d_array` that holds one (format, width, height, mip
  count). A `u32` handle packs the bucket (high 16 bits) and the layer
  (low 16). A full bucket doubles by a GPU copy, and a map unload resets
  them all. The load's first frame in game shrinks each bucket with a MiB
  or more spare to its use (54.8.5). VERIFIED (ours, the code).
- The tables group (`renderer/tables.rs`, `tables.wgsl`, group 1): the
  buckets, the world's probe cubes and storage tables of materials,
  lights, lighting, world records, transforms, stage parameters, entity
  records and instances. A world record is fixed at load, one per lit
  batch. An entity record is written each frame, one per drawn instance
  of a stage. A draw's `first_instance` is its record. VERIFIED (ours,
  the code).
- The entity geometry pool (`renderer/geometry_pool.rs`, 38 item 1): one
  vertex buffer and one `Uint16` index buffer for every entity model LOD
  and the view model. VERIFIED (ours, the code).
- Runs (`renderer/multidraw.rs`, 53): the lit world's draws and every
  game's entity draws in the scene pass and the depth prepass go as
  `multi_draw_indexed_indirect` runs. The render bundles of 31 and 40
  are gone. VERIFIED (ours, the code).
- Casters: the CoD4 sun and spot passes' static and entity casters,
  CoD2's cookie casters and `vc_shadows`' entity casters read the tables
  and the pool and draw as runs, one encoder per depth target. A static
  cut run's `first_instance` is its cut image's handle. `vc_shadows`'
  world cut casters still bind their batch's material group (a staged
  one its stage group too) and draw one by one (`shadows.rs`,
  `draw_cuts`). The entities' per-image skin groups and their
  stage-parameter uniform are gone, and an entity image is held once, in
  its bucket. So is a lit world image no stage-path group binds (54.8).
  VERIFIED (ours, the code).
- After each of the seven tasks that changed a draw, every frame of the
  shot set (testing.md, Performance, "Shot compare") matched the base
  byte for byte, 91 of 91 on RADV and 91 of 91 on lavapipe
  (`tmp/bindless-1209/t5-cmp-radv.txt` to `t12-cmp-lvp.txt`, and
  `t14/cmp-radv.txt`, `t14/cmp-lvp.txt` for the casters). VERIFIED (the
  shot compares, ours).

### 54.2 Why buckets: the bind cost

The `bind_cost` example (branch `bench/bindless-bind-cost-1209`, commit
1fd694e2b, not merged) times recording on wgpu 31.0.1: release,
offscreen 1920x1080, 64x64 BC1 images with full mips, 300 warm-up and
2000 timed frames. Shape A is the frame before the change: 1000
`draw_indexed`, 1100 group sets over 300 small groups (a uniform and four
images each) and 130 pipeline sets. The bindless shapes draw the same
1000 draws as 130 multi-draws that read records by `first_instance`, and
bind one image array K times a frame between direct draws. B binds an
8192-element array in full (1500 images, the rest one padding view), C a
1500-element array, D an 8192-element layout with 1500 bound (partially
bound). Median `encode` + `finish` + `submit`, ms a frame. VERIFIED (the
bench, `tmp/bindless-1209/bind_cost/renoir/results.txt` and
`lavapipe/results.txt`):

| shape | K | Renoir iGPU | lavapipe |
|---|---|---|---|
| A | - | 0.771 | 1.115 |
| B | 1 | 0.463 | 0.812 |
| B | 5 | 1.495 | 2.007 |
| B | 10 | 3.034 | 3.560 |
| C | 1 | 0.261 | 0.584 |
| C | 5 | 0.535 | 0.879 |
| C | 10 | 0.873 | 1.269 |
| D | 5 | 0.527 | 0.881 |
| D | 10 | 0.870 | 1.275 |

- `encode` is 0.005-0.027 ms in every shape on Renoir. The bind and draw
  work lands in `finish`. VERIFIED (the bench).
- One bind of the array costs about 0.28 ms with 8192 elements bound and
  0.07 ms with 1500: about 34 and 46-50 ns an element, on both adapters.
  Padding costs what an image costs. The layout's size costs nothing: D
  costs what C costs. VERIFIED (the bench, B, C and D over K).
- In a profile of B at K 10 on Renoir (user task-clock samples),
  wgpu-core's `register_init_action` takes 40.2% of the self time,
  `TextureInitTracker::check_action` 22.6% and
  `TextureUsageScope::merge_single` 14.5%. VERIFIED (`perf report`,
  `tmp/bindless-1209/bind_cost/perf/top_all.txt`). Each runs once for
  every texture in a bound group. INFERRED (the names and the per-element
  cost above).
- A frame binds the tables in the prepass, in one to three scene passes,
  in the shadow passes and after each direct draw. With one array slot an
  image, a 1500-slot array beats A only up to about 8 binds a frame (K 10
  loses on both adapters), an 8192-slot one only up to 2. So the images
  went into buckets: a bind walks one texture a bucket, not one an image.
  INFERRED (the bench and the frame's passes).
- `create_bind_group` takes 0.105 ms with 1500 elements and 0.416-0.598
  ms with 8192 on Renoir: cheap once a map, too slow once a frame.
  VERIFIED (the bench, shape F).
- Indirect validation costs 0.03-0.04 ms a frame for 130 multi-draws (E,
  B, C and D at K 5 without it), so it stays on. VERIFIED (the bench).

### 54.3 The spike's compile answers

The spike (branch `spike/bindless-cost-1209`, commit 5fe403c73, not
merged) read the lit world's material and sun from a storage table at
`first_instance`, passed flat to the fragment stage, and its four images
from a per-material `binding_array<texture_2d_array<f32>, 4>` of
one-layer views.

- naga 31 accepts a `binding_array` element passed to a helper that takes
  `texture_2d_array<f32>`. The shader validates under
  `ValidationFlags::all()` with the binding array features, and its
  pipelines build on RADV and lavapipe. VERIFIED (the spike's tests).
- The SPIR-V naga writes marks the array reads `NonUniform` (`fs_main`
  10, `fs_cod4_model` 8, `fs_smodel` 8, `fs_cod4_water` 4, `fs_floatz` 2)
  and declares `ShaderNonUniform`. VERIFIED (the spike's SPIR-V test).
- naga 31.0.1 reports no derivative-uniformity error with
  `diagnostic(off, derivative_uniformity)` removed, not even for a sample
  under a branch on a flat input, at an index read from storage at a flat
  index, or after a `discard` on a flat condition. `prelude.wgsl` keeps
  the line for a later naga. `enable wgpu_binding_array;` is required:
  without it the parse fails at the declaration. VERIFIED (the spike's
  tests).
- Its frames matched master's byte for byte: 91 of 91 on RADV, 83 of 83
  on lavapipe (`tmp/bindless-1209/spike2/cmp-radv.txt`, `cmp-lvp.txt`).
  VERIFIED (the shot compares).
- The record index costs the lit pixel shaders 4-16 VGPRs and up to 3 waves a
  SIMD on RADV (the world's `fs_main` 48 -> 64 VGPRs, 5 -> 4 waves), with
  no scratch, and ACO's latency estimate rises 2.3-4.7 times. VERIFIED
  (`RADV_DEBUG=shaderstats`, `tmp/bindless-1209/spike2/ss-compare.txt`).
  ACO treats the flat index as divergent, so record reads go per lane
  and image reads loop. INFERRED (the stats).
- On the RTX 4080 SUPER (NVIDIA 620.85.02) the spike's client stopped
  during the mp_crossfire load, right after the `cod2 sky:` log line and
  with no panic, in all four scenarios: 0 frames each. VERIFIED
  (`tmp/results/xspike/spike-1`). The owner's backtrace put a SIGSEGV in
  `libnvidia-glvkspirv` during a pipeline creation; the backtrace is not
  kept with the runs. UNVERIFIED (reported).
- The merged shaders, which index `binding_array<texture_2d_array<f32>>`
  buckets by a handle read from a record, load and play on that card at
  every step. VERIFIED (`tmp/results/x/step1-*`, `tmp/results/x3/s3-*`,
  `tmp/results/x14/t14-smoke`). Which spike construct trips the compiler
  is not known; its per-material group of one-layer views is the shape
  the merged code does not have. INFERRED (the two shaders).

### 54.4 The counters

On the 4080 (52's kit, 1920x1080), means a frame. VERIFIED (live runs on
the card, `tmp/results/x` and `tmp/results/x3`, each run's
`summary.txt`):

| run | tree | calls | bind groups | bundle draws | multi-draws |
|---|---|---|---|---|---|
| fight | 82275cfb9 | 884-1154 | 966-1175 | 395-660 | - |
| fight | step 1 | 1001-1283 | 327-418 | 527-661 | - |
| fight | step 1 and the pool | 845-1173 | 339-390 | 449-624 | - |
| fight | runs | 880-1125 | 320-374 | - | 66-80 |
| turn | 82275cfb9 | 1077-1164 | 1142-1163 | 553-596 | - |
| turn | step 1 | 1118-1279 | 377-393 | 618-704 | - |
| turn | step 1 and the pool | 985-1136 | 371-382 | 501-693 | - |
| turn | runs | 967-1411 | 369-440 | - | 72-86 |
| mg60 | 82275cfb9 | 1793-1917 | 1865-1984 | 751-1211 | - |
| mg60 | step 1 | 1810-1866 | 445-480 | 1137-1219 | - |
| mg60 | step 1 and the pool | 1802-1899 | 461-492 | 1103-1298 | - |
| mg60 | runs | 1788-1877 | 441-477 | - | 103-107 |

"bundle draws" sums `bundled`, `entbundled` and `prebundled`, the draws
replayed from a render bundle. "step 1" is daf929f14 (records and
buckets), "step 1 and the pool" 61823b93b, "runs" aa3fff9c8 (53).

- The records cut the bind groups to a quarter to a third: 966-1175 to
  327-418 in the fight, 1865-1984 to 445-480 in mg60. `calls` holds.
  VERIFIED (the runs).
- The runs replace the bundles' 449-1298 replayed draws with 66-107
  multi-draws. VERIFIED (the runs).
- `pipelines` is not comparable across the runs step: a run sets its
  pipeline once (53.1). VERIFIED (the code).

On the Renoir iGPU, the same two binaries (54.5), the range of the run
means. VERIFIED (live runs on the card, `tmp/bindless-1209/alt15`):

| run | tree | calls | bind groups | bundle draws | multi-draws |
|---|---|---|---|---|---|
| fight | 82275cfb9 | 914-1143 | 952-1208 | 337-680 | - |
| fight | e30dc8a60 | 836-1112 | 308-394 | - | 57-69 |
| turn | 82275cfb9 | 847-1205 | 928-1162 | 382-498 | - |
| turn | e30dc8a60 | 719-1050 | 290-354 | - | 53-74 |
| mg60 | 82275cfb9 | 1649-1891 | 1804-1967 | 823-1003 | - |
| mg60 | e30dc8a60 | 1783-1901 | 476-525 | - | 106-109 |

- `skippeddraws` reads 0 in every run after. VERIFIED (the runs).

### 54.5 Before and after on the Renoir iGPU

The fight, turn and mg60 scenarios (52) on the Ryzen 7 PRO 5850U's iGPU
(RADV, Mesa 26.3.1) at 1280x800, the saved `r_aaSamples 4`: the 4080
kits' container builds of 82275cfb9 (before) and e30dc8a60 (after), four
rounds a side alternated, 30 s a run after a 10 s skip. Medians of the
run medians in ms, the spread in brackets; `e+f+s` is `encode` + `finish`
+ `submit`. VERIFIED (live runs on the card,
`tmp/bindless-1209/alt15/before` and `alt15/after`):

| run | fps before | fps after | e+f+s before | e+f+s after | `gpu.total` before | `gpu.total` after |
|---|---|---|---|---|---|---|
| fight | 118 | 119 | 3.47 (3.09-3.82) | 3.21 (2.82-3.56) | 7.06 (6.36-7.84) | 7.54 (6.61-7.98) |
| turn | 112 | 116 | 3.75 (3.15-3.86) | 3.16 (2.52-3.52) | 7.41 (6.49-7.84) | 7.29 (6.15-7.87) |
| mg60 | 81 | 81 | 4.27 (3.71-4.33) | 3.28 (3.24-3.33) | 10.00 (9.01-10.34) | 10.36 (10.23-10.70) |

Per GPU group, medians of the run p50s in ms. VERIFIED (the runs'
summaries):

| group | fight before | fight after | turn before | turn after | mg60 before | mg60 after |
|---|---|---|---|---|---|---|
| `sunshadow` | 1.70 | 1.61 | 1.69 | 1.66 | 1.51 | 1.64 |
| `opaque` | 2.99 | 3.26 | 3.19 | 3.24 | 6.02 | 6.20 |
| `blend` | 0.62 | 0.71 | 0.83 | 0.72 | 1.26 | 1.08 |
| `split` | 0.30 | 0.31 | 0.31 | 0.31 | 0.38 | 0.37 |
| `post` | 0.22 | 0.24 | 0.20 | 0.19 | 0.23 | 0.20 |
| `gamma` | 0.18 | 0.18 | 0.18 | 0.18 | 0.23 | 0.20 |

- The CPU drops in all three: `e+f+s` by 0.25 ms in the fight, 0.59 in
  the turn and 0.99 in mg60, where every run after sits under every run
  before (3.24-3.33 against 3.71-4.33). VERIFIED (the runs).
- The frame rate holds: mg60 81 fps on both sides, the fight 118 and
  119, the turn 112 and 116. VERIFIED (the runs). This card's GPU holds
  the frame (38.1), so the CPU's cut does not reach the fps. INFERRED
  (the runs and 38.1).
- mg60's `gpu.total` rises 0.36 ms (3.6%), and three of the four runs
  after sit over every run before. Its `sunshadow` rises 0.13 ms, every
  run after (1.60-1.80) over every run before (1.23-1.59); `opaque` rises
  0.19 inside the before set's spread (5.81-6.39 against 6.07-6.42), and
  `blend` falls 0.18. VERIFIED (the runs).
- The fight's and the turn's `gpu.total` stay inside the before set's
  spread (+0.48 and -0.12 ms). The fight's `opaque` rises 0.27 ms, inside
  its spread (2.92-3.51 against 3.07-3.66). VERIFIED (the runs).
- The steps' own A/Bs are consistent with the mg60 rise coming from the
  caster step, though they do not settle it. The runs step left mg60's
  GPU level (53.3). The caster step's A/B (master
  8df0ab4f5 against it, four rounds) read mg60 `gpu.total` 10.11 -> 10.40
  and `sunshadow` 1.41 -> 1.50 ms, both inside master's spread. VERIFIED
  (live runs on the card, `tmp/bindless-1209/alt14`). The caster shaders
  read their cut images by handle, and the record index costs registers
  and latency in every table shader (54.3). INFERRED (the runs and
  54.3).

The fight on lavapipe (`LVP_ICD`, 12 bots, dm on mp_crossfire, 640x400
at the saved 4 samples, nested kwin, 50 s after a 10 s skip), one run a
side, the same binaries, means in ms.
VERIFIED (lavapipe, `tmp/bindless-1209/lvp15/before` and `lvp15/after`):

| run | frames | fps | `encode` | `finish` | `submit` | `bodies` | calls | bind groups | multi-draws |
|---|---|---|---|---|---|---|---|---|---|
| before | 224 | 3.8 | 0.77 | 0.86 | 257.91 | 1.38 | 811 | 887 | - |
| after | 211 | 3.2 | 0.56 | 0.60 | 309.36 | 1.40 | 762 | 325 | 57 |

- `encode` + `finish` falls from 1.63 to 1.16 ms (29%) with `bodies`
  and `scene` level, and the bind groups from 887 to 325. VERIFIED (the
  runs).
- At under 4 fps the bundles held little: 89 draws a frame came from
  them before. VERIFIED (the runs' `bundled`, `entbundled` and
  `prebundled`).
- Lavapipe's raster holds the frame: `submit` waits 258-309 ms on it,
  and the after run's bot showed 4.80 screens of fragments against 3.55.
  Its fps and GPU ms say nothing of the change. INFERRED (the runs'
  `frags` lines).

### 54.6 Before and after on the 4080

52's box and kit: Ryzen 9 7950X, RTX 4080 SUPER, NVIDIA 620.85.02,
1920x1080, the saved `r_aaSamples 4`. Every run is CPU-bound: the
kit's verdict puts `gpu.total`'s p50 under the wall's in each. The first
table gives the range over the runs of fps and `e+f` (the `encode` +
`finish` means), step 1 against 82275cfb9. VERIFIED (live runs on the
card, `tmp/results/x` and `tmp/results/x3`, each run's `verdict.txt` and
`summary.txt`):

| run | 82275cfb9 fps | step 1 fps | 82275cfb9 `e+f` | step 1 `e+f` |
|---|---|---|---|---|
| fight | 247-509 | 280-517 | 0.67-1.50 | 0.63-1.17 |
| turn | 276-476 | 481-505 | 0.75-1.33 | 0.64-0.70 |
| mg60 | 123-260 | 281-293 | 1.10-2.61 | 0.83-0.86 |

The first step 1 run (`tmp/results/x/step1-1`) holds only its fight, so
step 1's fight range spans five runs and its turn and mg60 ranges two.
VERIFIED (the run directories).

The second table sets the runs step (aa3fff9c8) against its base
61823b93b, three alternated pairs (six fights a side): medians of the run
means, `gpu.total` at its p50, the spread in brackets.

| run | 61823b93b fps | runs fps | 61823b93b `e+f+s` | runs `e+f+s` | 61823b93b `gpu.total` | runs `gpu.total` |
|---|---|---|---|---|---|---|
| fight | 538 (495-556) | 542 (509-560) | 0.70 (0.65-0.75) | 0.71 (0.68-0.76) | 0.64 (0.55-0.65) | 0.60 (0.60-0.64) |
| turn | 532 (507-543) | 506 (454-530) | 0.71 (0.70-0.74) | 0.75 (0.72-0.85) | 0.59 (0.57-0.63) | 0.65 (0.64-0.71) |
| mg60 | 286 (281-306) | 288 (283-293) | 0.93 (0.84-0.94) | 0.95 (0.95-0.96) | 1.07 (1.03-1.08) | 1.09 (1.08-1.13) |

- Step 1 left no regression. Its mg60 records in 0.83-0.86 ms, under the
  best 82275cfb9 run's 1.10, at 281-293 fps against 260 at best. The
  82275cfb9 set is noisy: its first run's four scenarios ran at 159-389
  fps, and its second mg60 at 123. VERIFIED (the runs). The first run
  looks like a cold start. INFERRED (the runs).
- The runs step is level on this card. mg60's `e+f` per call rose from
  0.400-0.427 to 0.441-0.453 us, 0.03-0.05 ms a frame. The turn's slowest
  run drew 1411 calls against about 1000 in the others. VERIFIED (the
  runs). The bundles' replay was already cheap here, so the runs had
  little to take. INFERRED (the runs and 52).
- The caster step's one-scenario check (d40f164dc, `tmp/results/x14`)
  ran without a crash or a validation error; that evening's CPU stages
  ran 1.3-1.7 times slower than the other sets, so its numbers are not
  compared. VERIFIED (the run).

The third table is the whole change: the before and after kits of 54.5
(82275cfb9 and e30dc8a60, the same container builds) alternated on this
box, three pairs on 2026-12-12 with the same driver. Medians of the run
means, `gpu.total` and `gpu.sunshadow` at their p50, the range in
brackets; the counters are medians. VERIFIED (live runs on the card,
`tmp/results/x15`, `b-1`..`b-3` and `f-1`..`f-3`):

| run | 82275cfb9 fps | e30dc8a60 fps | 82275cfb9 `e+f+s` | e30dc8a60 `e+f+s` | 82275cfb9 `gpu.total` | e30dc8a60 `gpu.total` | 82275cfb9 `sunshadow` | e30dc8a60 `sunshadow` |
|---|---|---|---|---|---|---|---|---|
| fight | 470 (323-501) | 513 (384-577) | 0.92 (0.85-1.34) | 0.76 (0.66-0.99) | 0.67 (0.62-0.78) | 0.68 (0.61-0.81) | 0.15 (0.13-0.20) | 0.22 (0.18-0.25) |
| turn | 453 (381-486) | 493 (480-508) | 0.94 (0.87-1.15) | 0.76 (0.76-0.81) | 0.67 (0.62-0.73) | 0.73 (0.70-0.76) | 0.15 (0.15-0.15) | 0.21 (0.20-0.21) |
| mg60 | 249 (126-257) | 287 (266-291) | 1.31 (1.25-2.90) | 0.98 (0.97-1.05) | 1.23 (1.18-2.02) | 1.16 (1.14-1.24) | 0.17 (0.15-0.28) | 0.23 (0.22-0.26) |

| run | 82275cfb9 bind groups | e30dc8a60 bind groups | e30dc8a60 multi-draws | 82275cfb9 calls | e30dc8a60 calls |
|---|---|---|---|---|---|
| fight | 1044 | 376 | 74 | 1040 | 1048 |
| turn | 1177 | 393 | 79 | 1091 | 1141 |
| mg60 | 1964 | 473 | 109 | 1919 | 1880 |

- The change pays on the card it was built for. The CPU's `e+f+s` falls
  0.16-0.33 ms a frame (17-25%), and fps rises 9-15% in every scenario.
  Every after-run beats the before side's median in the turn and mg60.
  VERIFIED (the runs).
- `b-1`, the first run of the evening, is a cold start again: its mg60
  ran at 126 fps and 2.90 ms `e+f+s`. Without it the before side's mg60
  reads 253 fps and 1.28 ms, and the gain stands. VERIFIED (the runs).
- The GPU's total is level: within 0.07 ms either way, inside the
  spreads. `sunshadow` rises 0.06-0.07 ms in every scenario, and the
  opaque pass is level or 0.07 ms faster. VERIFIED (the runs). The sun
  casters read their alpha through the tables now (the caster step);
  that the rise comes from there is INFERRED (the caster step's diff).
  The frame stays CPU-bound, so the rise does not reach the wall.
  VERIFIED (each run's `verdict.txt`).
- Bind groups drop by two thirds to three quarters, and calls stay
  level. VERIFIED (the counters).

### 54.7 What is left

- The record index's shader cost (54.3) is still there. It is the first
  place to look for the Renoir iGPU's mg60 rise (54.5). INFERRED (54.3,
  54.5).
  54.9 hands the fragment stage the record's fields flat: 3% off the held
  view's `opaque`, under the fights' noise, and `sunshadow` untouched.
  VERIFIED (54.9's runs).
- Indirect validation is not that cost. An A/B on the lit world's
  multi-draw build with it on and off, three rounds a side, left every
  median inside the other side's spread: mg60 `gpu.total` 10.46 on and
  10.22 off (9.60-11.82 and 10.08-10.87). VERIFIED (live runs on the
  card, `tmp/bindless-1209/alt11v`).
- Which spike construct crashed NVIDIA's SPIR-V compiler (54.3) is not
  known, and RADV and lavapipe cannot catch it: a shader change needs a
  run on that card before it merges.
- The sun casters cost 0.06-0.07 ms more on the 4080 since the whole
  change (54.6). The frame there is CPU-bound, so it does not show, but
  where the time goes is not measured. VERIFIED (54.6's runs).
- About a third of the layers the buckets allocate went unused: after a
  CoD4 world load they held 1.4-1.6 times the layers in use (54.8.3).
  VERIFIED (the load logs). A full bucket doubles (54.1), which leaves
  them. INFERRED (`ImageBuckets::get_or_upload`). The load's first frame
  in game now fits them, which frees 76-133 MiB a CoD4 map (54.8.5). Left:
  6-9 MiB in buckets under a MiB spare, and an image placed in play
  doubles its bucket again. VERIFIED (the load logs, the code).

### 54.8 World images straight into their buckets

Until 2026-12-12 a lit world stage batch built its stage path's bind
groups, so each lit colour image lived twice: an own texture those groups
held for the whole map and the bucket layer the tables read, copied over
on the GPU with one submit an image. A detail map took an own texture only
to be copied. VERIFIED (ours, the code at d5ff6475c).

#### 54.8.1 What changed

- Only three things bind a world stage batch's groups: the stage path's
  draw, a `cod4_worldfx` draw and a `vc_shadows` cut through the batch's
  first depth-writing stage when it alpha tests or its shader deforms
  (`ShadowCast::Stage` and `Deformed`). A lit stage batch that is none of
  them builds no groups (`world_load::reads_tables_alone`), CoD2's water
  included, which binds its own. It notes its images' rule for a later
  load of them. VERIFIED (ours, the code).
- The cut comes from one function, `world_load::stage_cast`, for both the
  shadow casts and that choice. After the casts the load checks that each
  batch a draw or a cut binds has its groups (`groups_wanted`), so a drift
  fails at load and not in a frame. VERIFIED (ours, the code).
- A lit image loads through `upload::bundle_layer`: decoded straight into
  its bucket layer, or copied from the load's own texture when a bind
  group made one first. A group that asks for an image after its layer
  gets an own texture copied from the layer at the load's end, in one
  submit (`BundleViews::fill_from_layers`), so each image decodes once.
  The sun casters' cut images take the same path. The block-extent copy
  loop of a bucket's growth and of these copies is one function,
  `image_buckets::copy_layers`. VERIFIED (ours, the code).
- Own textures stay for the stage path's draws, worldfx stages,
  `vc_shadows` cuts, the sky, the sun and its flare and the dlight
  stages. The marks keep their own cache, which the count leaves out.
  After a load, 37-86 are left on these four CoD4 maps
  (3.5-9.7 MiB), from the `world images` log line. VERIFIED (the load
  logs, `tmp/load-world-images/vram4`).
- Every frame of the shot set matched master's (d5ff6475c) byte for byte:
  91 of 91 on lavapipe, and on RADV 90 of 91 with
  `cod11/mp_carentan_vc_shadows.tga` the odd one out; two reruns of that
  group matched (`tmp/load-world-images/shots/cmp-lvp.txt`, `cmp-radv.txt`,
  `br-radv-c1-1`, `br-radv-c1-2`). VERIFIED (the shot compares). That
  frame differs between runs of one build. INFERRED (the reruns). With
  the copy from the layer (e66a81cac) every frame matched master's, 91 of
  91 on both (`cmp2-lvp.txt`, `cmp2-radv.txt`). VERIFIED (the shot
  compares). At 4abe2eabe, with the load's check and CoD2's water
  without stage groups, every frame matched master 0f4a1eb6f's on RADV,
  91 of 91 (`cmp3-radv.txt`). VERIFIED (the shot compare).

#### 54.8.2 The CoD4 load

Release builds of master (d5ff6475c) and the change,
`tmp/load-world-images/ab2.sh`: a client joins a loopback server as a
spectator at 1280x800 on the Renoir iGPU (RADV), one fresh process a load,
the two builds alternated, three loads a build and map, each round of
eight loads under one hold of the perf lock. Medians in ms; "renderer"
runs from the start of the `world GPU state` lap to the first frame.
VERIFIED (live loads, `tmp/load-world-images/ab4r`):

| map | stage images master | stage images after | world GPU state master | after | renderer master | after | to the first frame master | after |
|---|---|---|---|---|---|---|---|---|
| mp_crossfire | 121.7 | 97.4 | 639 | 623 | 1028 | 1021 | 5446 | 5468 |
| mp_cargoship | 63.9 | 50.4 | 459 | 451 | 808 | 808 | 4785 | 4794 |
| mp_carentan | 97.4 | 78.6 | 738 | 718 | 1089 | 1076 | 5315 | 5325 |
| mp_bloc | 110.1 | 87.3 | 680 | 664 | 1062 | 1033 | 4413 | 4355 |

- `stage images` falls 13-24 ms on every map, and every load after sits
  under every load before (crossfire 97.0-101.7 against 119.3-121.9,
  cargoship 50.3-51.3 against 63.3-66.9). VERIFIED (the loads).
- The whole load moves inside its run-to-run spread (cargoship 4738-4795
  before, 4794-4810 after). VERIFIED (the loads).
- The bindless work's first step had added 19-42 ms to this lap on these
  maps (the same method, 2026-12-10, `tmp/load1209/base`); 13-24 came
  back. VERIFIED (both sets of loads).

#### 54.8.3 What the textures take

The VRAM probe: both builds again with wgpu's `counters` feature, read
`texture_memory` (the bytes wgpu-hal allocated for live textures) at the
first frame and 240 frames on; the two reads agree. One load a build and
map. VERIFIED (live loads, `tmp/load-world-images/vram4`):

| map | textures master | after | `texture_memory` master MiB | after MiB | change |
|---|---|---|---|---|---|
| mp_crossfire | 543 | 337 | 731.5 | 696.5 | -34.9 |
| mp_cargoship | 425 | 325 | 495.4 | 480.1 | -15.3 |
| mp_carentan | 532 | 395 | 636.5 | 613.3 | -23.2 |
| mp_bloc | 497 | 325 | 710.6 | 667.3 | -43.3 |

- The world's buckets after the load, from the `world images` line
  (each layer's mips in whole blocks): crossfire 666 of 1048 layers,
  135.1 of 213.4 MiB; cargoship 272 of 392, 52.6 of 71.4; carentan 503 of
  736, 105.2 of 142.5; bloc 518 of 796, 146.8 of 233.2. VERIFIED (the load
  logs). The unused layers are a full bucket's doubling (54.1). INFERRED
  (`ImageBuckets::get_or_upload`).

#### 54.8.4 CoD2

The same builds and method on CoD2 1.3 (`tdm`), three loads a build and
map. Medians in ms, and the VRAM probe's `texture_memory` after one load
each. VERIFIED (live loads, `tmp/load-world-images/ab2r` and `vram2`):

| map | stage images master | after | renderer master | after | `texture_memory` master MiB | after MiB |
|---|---|---|---|---|---|---|
| mp_toujane | 43.5 | 39.7 | 511 | 501 | 458.2 | 435.7 |
| mp_burgundy | 62.4 | 51.6 | 582 | 576 | 430.7 | 413.7 |
| mp_carentan | 67.1 | 51.4 | 671 | 655 | 482.3 | 462.3 |

- No CoD2 load got slower. The first load of the set (mp_toujane, the
  change first) read 2316 ms to the first frame against 1196-1216 for
  every other mp_toujane load: a cold read of the paks. VERIFIED (the
  loads).
- `cod2_load_profile` on lavapipe marks the same paks on both builds and,
  with each image decoded once, prints master's texture digests for all
  three maps. Before that, mp_toujane decoded three images twice and
  mp_burgundy one, which moved their digests
  (`tmp/load-world-images/cod2prof-ma.log`, `cod2prof-br.log`, `cod2prof-br2.log`). VERIFIED (the tool's output).
- At 33b0b5098, which also drops the stage groups of CoD2's water, the
  digests, the paks and the own texture counts of all three maps are
  the same (`cod2prof-br3.log`). VERIFIED (the tool's output).

#### 54.8.5 The buckets fitted to their use

A full bucket doubles (54.1), so after the world load and the level
prewarm about a third of the buckets' layers were spare (54.8.3).
VERIFIED (the load logs). Since 0497a4c03 the load's first frame in game
shrinks them. VERIFIED (ours, the code):

- `ImageBuckets::fit_plan` picks each bucket whose spare layers hold
  1 MiB or more (`FIT_MIN_SPARE`). `fit_batch` makes an array of a
  bucket's used layers and copies them over, every mip. It runs once a
  reset.
- The buckets go in batches, largest first, each at most 64 MiB of new
  arrays (`FIT_BATCH`). A bucket over that is a batch alone. Each batch
  is one encoder and one submit. Between batches `Tables::fit_images`
  rebuilds the tables group and waits on `device.poll`, so the batch's
  old arrays are freed before the next batch makes its arrays.
- The tables group is the only holder of a bucket's view. After the last
  batch the buckets are dirty, and the next frame's `Tables::prepare`
  rebuilds the group. Each copy reads an old array and writes a new one.
  No texture is both a source and a destination in one encoder.
- `Renderer::finish_load` calls the fit. The app calls it on each frame
  in game, after the frame's draw, on the test that ends the load
  profile. The first such frame comes after the world load and the level
  prewarm: CoD1's `prewarm_level`, CoD2's level models in the first scene
  step, CoD4's `Cod4Client::prewarm`.
- A renderer rebuilt in game (`App::rebuild_renderer`) loads the world
  into new buckets, so its first frame in game fits them again. The
  prewarm runs first there too. On CoD1 the rebuild comes from
  `vid_restart`, which goes on in the same call to `restart_cgame` and
  its `prewarm_level`. CoD2's `reset_render` makes the next scene step
  load the level models again, before that frame's draw. CoD4's rebuild
  calls `cod4_prewarm` itself.
- A frame drawn without a session never fits: the map viewer and the
  shot tests keep the doubled buckets.
- In the CoD2 load logs the fit's line follows the `cod2 level models`
  lap (`tmp/bucket-fit-1212/f2`). VERIFIED (the load logs).
- Growth still doubles, but for a bucket whose layer passes 4 MiB: that
  one grows by a half, and a new bucket starts with at most 8 MiB of
  layers (one to four), so a pak of 4096 x 4096 images reserves little it
  never uses. VERIFIED (ours, the code). An image placed after the fit
  grows its bucket again. `ImageBuckets::get_or_upload` logs each such growth at debug
  (`image bucket N grew after the fit`: shape, layers before and after,
  MiB, CPU ms of the array make and the submit; the copy itself runs on
  the GPU).
- How often it happens, on lavapipe with the release build, bots
  shooting. CoD1 1.1, `cod1_soak.sh` on mp_harbor (dm, tdm, sd, re, bel,
  one minute each, 30 minutes): one growth event, in the sd round at the
  bomb-planted announcement, two buckets at once. Bc1 512x512 with 10
  mips, 51 to 102 layers, 17.0 MiB, 0.20 ms. Bc1 256x256 with 9 mips,
  65 to 130 layers, 5.4 MiB, 0.87 ms. No growth in the other four
  rounds. UO, `cod4_perf.sh` on mp_carentan, sd, 12 bots, 300 s: none.
  CoD2, the same on mp_toujane, dm, 180 s: none. The CoD2 and CoD4 soaks
  do not go through `redraw.rs`, so they never fit and cannot show it.
  Not measured: a real GPU's copy time, and a run long enough to see
  every model a map brings in. VERIFIED (the client logs). The growth is
  one weapon or prop model's textures, well under 2 ms of main-thread
  time and at most once a map load in what ran, so the doubling stays.
  INFERRED (from those runs): a fitted shape grows only when a model's
  textures were not in the prewarm.
- With a scratch edit that fits before each renderer's first frame builds
  its tables group, every frame of the shot set (testing.md,
  Performance, "Shot compare") matched master's byte for byte: 91 of 91
  on RADV and 91 of 91 on lavapipe (`tmp/bucket-fit-1212/shots/cmp-radv.txt`,
  `cmp-lavapipe.txt`). The fit ran 49 times in the RADV run and 27 in the
  lavapipe one (`shots/fits.log`). VERIFIED (the shot compares).

The peak. Until the GPU has run a copy, its old array and its new one
are both alive. A probe build with wgpu's `counters` feature read
`texture_memory` before the fit, after each submit, after each wait and
240 frames on. "One submit" is 0497a4c03, all buckets in one batch
(`tmp/bucket-fit-1212/vram`, two crossfire loads and one bloc load).
"Batched" is the 64 MiB batches (`tmp/bucket-fit-1212/vram2`, three
loads a map). Every load of a map read the same bytes. MiB, and the fit's
own time in ms. VERIFIED (live loads, the probes):

| map | before | peak, one submit | peak, batched | 240 frames on | fit, one submit | fit, batched |
|---|---|---|---|---|---|---|
| mp_crossfire | 696.5 | 1040.3 | 778.3 | 536.3 | 14.7-15.2 | 34.9-37.8 |
| mp_bloc | 667.3 | 1008.2 | 753.2 | 548.2 | 12.8 | 32.4-35.0 |

- One submit raised `texture_memory` 341-344 MiB over the load's own
  figure, the size of all the new arrays at once. The batches hold it to
  82-86 MiB over, the first batch: the largest bucket alone (72.7 MiB of
  new layers on mp_crossfire, 76.3 on mp_bloc). VERIFIED (the probes).
- After each wait `texture_memory` falls by the batch's old arrays, so
  wgpu 31 frees a dropped texture on a waited poll once the group that
  held its view is gone. VERIFIED (the probes). Five batches on both
  maps.
- The batches and their waits cost about 20 ms more on the main
  thread. The lap of the first frame in game read 47-55 ms against 30-40
  for one submit on the probe builds. VERIFIED (the loads). The probe
  build counts every allocation, so its times may run a little high.
  INFERRED.
- The settled figure is 119-160 MiB under the load's either way. The fit
  lines count 100-133 MiB. INFERRED: the difference is the allocator's
  padding of each array.
- The bytes before the fit match 54.8.3's figures for the change there
  (696.5 and 667.3). VERIFIED (both probes).

Why the floor. A fit of every bucket with a spare layer copied about 75
buckets. It took 13-63 ms on the main thread (`tmp/bucket-fit-1212/ab4`),
most of it in `CommandEncoder::finish` (`tmp/bucket-fit-1212/probe`).
VERIFIED (live loads, a timing probe). On mp_crossfire 16 of the 75
buckets held 1 MiB or more spare. Together they held about 98% of the
spare bytes (`tmp/bucket-fit-1212/probe2`). VERIFIED (the probe's
per-bucket dump).

The other two options were not built. A smaller growth factor copies more
during the load, because each growth copies the whole bucket, and it
still leaves spare layers. A count of each shape's layers before the first
upload needs every image's header first. INFERRED.

The CoD4 load: release builds of master (94d23738e) and the change, with
the method of 54.8.2 (`tmp/bucket-fit-1212/ab2.sh`). Three loads a build
and map, alternated, at load average 0.8-4.0. Medians in ms. "Before" is
the fit line's count before it ran. Master keeps that for the whole map:
both builds log the same `world images` line, and no code before the fit
changed. VERIFIED (live loads, `tmp/bucket-fit-1212/f4`):

| map | layers before | after | MiB before | after | freed | fit | first frame lap master | after | world GPU state master | after | to the first frame master | after |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| mp_crossfire | 1042 of 1500 | 1204 | 305.5 of 445.4 | 312.2 | 133.2 | 13.9 | 17 | 31 | 616 | 608 | 5362 | 5378 |
| mp_cargoship | 585 of 844 | 726 | 188.9 of 271.3 | 195.0 | 76.3 | 6.0 | 15 | 20 | 441 | 447 | 4732 | 4781 |
| mp_carentan | 859 of 1308 | 1058 | 266.8 of 371.0 | 275.8 | 95.2 | 10.6 | 15 | 25 | 727 | 721 | 5257 | 5260 |
| mp_bloc | 842 of 1184 | 974 | 316.6 of 423.4 | 323.4 | 100.0 | 12.7 | 16 | 29 | 656 | 656 | 4306 | 4313 |

- The fit frees 76-133 MiB a map. It leaves 6.1-9.0 MiB spare, in the
  buckets under the floor. VERIFIED (the fit lines). These counts include
  the prewarm's entity images. They exceed 54.8.3's world-only counts.
- It costs 6-14 ms once, in the lap of the first frame in game. Within a
  map its spread is under 1 ms. VERIFIED (the loads). That was the
  fit in one submit; the batches add about 20 ms (the peak, above).
  VERIFIED (the probe loads).
- mp_cargoship's 49 ms is in `cod4 handshake to the gamestate` and the
  map's zones, before the renderer. Its `world GPU state` and prewarm
  laps match master's. VERIFIED (the load profiles). It is noise.
  INFERRED.

CoD2 1.3 (`tdm`): six loads a build and map, at load average 1.0-7.1.
Medians in ms. VERIFIED (live loads, `tmp/bucket-fit-1212/f2`):

| map | layers before | after | MiB before | after | freed | fit | to the first frame master | after |
|---|---|---|---|---|---|---|---|---|
| mp_toujane | 442 of 696 | 525 | 164.5 of 244.4 | 168.1 | 76.3 | 6.9 | 1184 | 1262 |
| mp_burgundy | 559 of 772 | 680 | 165.1 of 216.6 | 170.6 | 46.0 | 6.5 | 1296 | 1457 |

- The CoD2 loads fall in two groups, near 1.2-1.3 s and near 2.0 s. The
  slow ones came at load average 2 or more, on both builds. So the
  medians of six move with how many slow loads each build drew.
  VERIFIED (the loads).
- The two quiet rounds (5 and 6) read 1178 and 1199 against master's
  1179 and 1177 on mp_toujane. On mp_burgundy they read 1271 and 1307
  against 1277 and 1305. VERIFIED (the loads). The fit's 5.4-20.2 ms is
  the whole change. INFERRED (the laps before it run the same code).

### 54.9 The record index in the fragment stage

What 54.3's record index compiles to on RADV, and what handing the
record's fields to the fragment stage flat buys. Renoir iGPU, RADV,
Mesa 26.3.1, base master 622b84789.

The method: `lit_pipeline_register_census` and
`table_pipeline_register_census` (`renderer/cod2.rs`, ignored, run by
hand) build the lit world's pipelines, the entities' (prepass, floatZ,
opaque `fs_main`, the view model's) and the sun casters one group at a
time behind a `LIT_REGS` line, under `RADV_DEBUG=shaders,shaderstats,nocache`
and `MESA_SHADER_CACHE_DISABLE=true`. The NIR dump before each block
names its module. VERIFIED (the runs, ours).

What the base compiles, read from the RADV dumps of the census above
(`RADV_DEBUG=shaders`, master 622b84789):

- The world's `wc_l_sm_r0c0n0s0 t9` split pixel shader reads `rec` with
  `v_interp_mov_f32` into a VGPR (NIR `load_input_vertex_amd`), then
  `buffer_load_dwordx2` (`world_records`, per lane, `offen`),
  `s_waitcnt vmcnt(0)`, then `buffer_load_dwordx2` and `_dwordx3` at the
  material's offset computed from it, and only then its first sample.
  VERIFIED (the ISA).
- ACO compiles the flat input as a per-lane value because a pixel wave
  may hold several primitives, each with its own flat value. INFERRED
  (the ISA above and the NIR's divergence marks).
- Every image read is a loop: `v_readfirstlane_b32` of the bucket index,
  `v_cmp_eq_i32`, `s_and_saveexec_b64`, `s_load_dwordx8` of the bucket's
  descriptor, `s_waitcnt lgkmcnt(0)`, `image_sample`,
  `s_andn2_wrexec_b64`, `s_cbranch_scc1` back. NIR marks the branch
  `divergent always taken`. VERIFIED (the ISA and NIR).
- The t9 split shader holds 28 such loops. VERIFIED (the ISA). Each of
  `sample_img`'s sampler arms carries its own. INFERRED (the ISA's block
  layout and `sample_img.wgsl`).
- The entities' `fs_main` reads `ent_records` per lane, waits, loops for
  the image's `textureNumLevels`, then loads `stages`' flags per lane.
  VERIFIED (the ISA).
- `fs_cast_cut` runs one loop and reads no table. VERIFIED (the ISA).
  The cut casters already pass their image handle flat from
  `instance_index`, and the solid casters read no image. VERIFIED (ours,
  `cod4_sunshadow.wgsl`).

The run directories under `tmp/` named in this section are local to the
machine that ran them. The two census tests reproduce the register
tables and the ISA from the repo; the timed runs need the card and
`tools/cod4_perf.sh`.

The change: `vs_main` reads the record (it already did) and hands the
fragment stage the material's switches, its image handles, the page
handles and the material, probe and light indices as flat varyings
(`cod2_world.wgsl`, `load_flat`); an entity's vertex hands on its stage
row, image handle and stage flags (`dynamic_model.wgsl`). The fragment
stage still reads the material's detail scale, `envMapParms` and water
colour, the light and the stage's other fields at a flat index, one load
deep. The image loops stay. VERIFIED (ours, the code).

The registers, base against the change, pixel shaders unless named.
VERIFIED (`RADV_DEBUG=shaderstats`, `tmp/bindless-1209/alt1719/ss`):

| pipeline | VGPRs | waves | instructions | latency |
|---|---|---|---|---|
| world `fs_main` unsplit | 64 -> 64 | 4 -> 4 | 1811 -> 1825 | 17543 -> 16047 |
| world `wc_l_sm` t9 | 40 -> 36 | 6 -> 7 | 1041 -> 1041 | 10527 -> 9035 |
| world `wc_l_sm` t11 (spot) | 40 -> 40 | 6 -> 6 | 1139 -> 1152 | 18483 -> 17291 |
| model `mc_l_sm` t9 | 40 -> 36 | 6 -> 7 | 999 -> 1009 | 8650 -> 7678 |
| model `mc_l_sm` t11 (spot) | 40 -> 36 | 6 -> 7 | 1094 -> 1101 | 16203 -> 15456 |
| world `vs_main` (split) | 40 -> 48 | 6 -> 5 | 319 -> 331 | 2526 -> 2642 |
| entity `fs_main` | 84 -> 84 | 3 -> 3 | 2650 -> 2641 | 13682 -> 12989 |
| entity `fs_floatz` | 16 -> 16 | 10 -> 10 | 290 -> 282 | 3447 -> 2544 |
| `fs_cast_cut` | 8 -> 8 | 10 -> 10 | 50 -> 50 | 940 -> 940 |

No pipeline uses scratch on either side. VERIFIED (the stats).

The fight, turn and mg60 scenarios (52), release builds, four rounds a
side alternated, medians of the run p50s in ms, the spread in brackets.
VERIFIED (live runs on the card, `tmp/bindless-1209/alt1719/master` and
`alt1719/v1`):

| run | base `opaque` | change `opaque` | base `sunshadow` | change `sunshadow` | base `gpu.total` | change `gpu.total` |
|---|---|---|---|---|---|---|
| fight | 3.53 (3.20-3.84) | 3.54 (3.23-3.74) | 1.60 (1.51-1.71) | 1.70 (1.58-1.90) | 7.80 (7.60-8.34) | 7.82 (7.06-8.29) |
| turn | 3.16 (2.82-3.50) | 3.13 (2.87-3.53) | 1.77 (1.57-1.85) | 1.89 (1.70-2.04) | 7.15 (6.22-8.53) | 7.54 (6.23-7.71) |
| mg60 | 6.27 (6.10-6.31) | 6.19 (6.01-6.29) | 1.46 (1.39-1.55) | 1.54 (1.33-1.60) | 10.28 (10.00-10.50) | 9.98 (9.74-10.20) |

- The two sides' spreads overlap in every column. VERIFIED (the runs).
- mg60's `gpu.total` median falls 0.30 ms and the turn's `sunshadow`
  rises 0.12, each median just outside the other side's spread, while
  `opaque` moves under 0.1 ms everywhere. VERIFIED (the runs). The
  casters compile the same on both sides (the table above), so both read
  as the fights' run-to-run noise. INFERRED (the stats and the
  runs).

The held view of 1 (mp_crossfire war, no bots,
`setviewpos 5232 -888 180 225 0`, 1280x800, 30 s after a 10 s skip),
the same binaries, four runs a side alternated, run p50s in ms.
VERIFIED (live runs on the card, `tmp/bindless-1209/alt1719/still`):

| side | `opaque` | `sunshadow` | `gpu.total` |
|---|---|---|---|
| base | 1.96, 1.96, 1.95, 1.96 | 0.61, 0.61, 0.61, 0.61 | 3.62, 3.62, 3.61, 3.61 |
| change | 1.92, 1.90, 1.90, 1.90 | 0.63, 0.61, 0.61, 0.61 | 3.62, 3.56, 3.56, 3.57 |

- On the held view the world's `opaque` drops 0.05-0.06 ms (3%), every
  run under every base run. `sunshadow` holds. VERIFIED (the runs).
- In the fights the gain is under the run-to-run spread. VERIFIED (the
  runs).
- The casters compile the same on both sides, so the change cannot
  reach `sunshadow`; 54.5's caster-step rise is not the record index in
  a caster's pixel shader, which reads no table. INFERRED (the stats
  and the code).
- What the record index still costs is the image loops: one
  `s_load_dwordx8` and its wait before each sample, where a bound group's
  descriptors loaded once at the top. INFERRED (the ISA).

On the 4080 (54.6's card, NVIDIA's driver), a kit of 4a35abaaa ran the
`fight` scenario once: 15257 frames at 1920x1080, 508 fps, `gpu.total`
p50 0.72 ms, with no panic, validation error or lost device in either
log, so NVIDIA's SPIR-V compiler takes the flat varyings (54.7's rule
for a shader change). VERIFIED (the kit's run, `tmp/results/x15/s1719`).
One run on that card measures nothing about speed. INFERRED.

Not tried:

- A subgroup broadcast of the index (`subgroupBroadcastFirst`) would
  make the descriptors scalar, but only if a pixel wave never holds two
  draws of one multi-draw. A wave holds several primitives (the reason
  ACO takes a flat input as per lane), and whether the hardware packs two
  draws into one wave is not known. INFERRED (the ISA and NIR above).
- Leaving out naga's `NonUniform` decoration would have the driver read
  the index once a wave; naga decorates every index it cannot prove
  uniform, and a flat input is one. INFERRED (54.3, the SPIR-V).

#### 54.9.1 The moved models' record copies

`push_world_records` (`renderer/world_load.rs`) gives each brush model
with a lit draw its own copy of the records, under its own `transforms`
row. It copies the whole span from the lowest to the highest lit stage
batch the model's soups draw, because `mesh::build_batches` groups
stage batches across models, so a model's batches lie among the world's
and other models'. A draw reads only the rows of its model's own
batches (`WorldGpu::record`). VERIFIED (ours, the code).

The method: a temporary log in `push_world_records` counted, per map,
the rows copied and the distinct lit stage batches each model's soups
draw, and timed the copy and its pushes. A temporary ignored test loaded
every stock CoD4 MP map through `cod4_live::live` and every CoD2 MP map
through `Renderer::headless` and `load_world`, and read the table's
rows and its buffer's size after the load. Renoir iGPU, RADV, the test
build, a fresh renderer per map, base master 5d51854c0. The run log is
`tmp/perf-1934/census.log`, local to the machine that ran it. VERIFIED
(the run, ours).

The maps where the copies hold rows no draw reads, a row 16 bytes. "Own"
is the rows the draws read; "buffer" is the `world_records` buffer after
the load, and at the own rows the size the same growth rule
(`Table::reserve`: 1024 rows, then the larger of the rows and double)
would give. VERIFIED (the run):

| map | brush models | lit | static rows | copied | own | unused | of the table | buffer | at own rows |
|---|---|---|---|---|---|---|---|---|---|
| CoD4 mp_countdown | 59 | 21 | 1400 | 2243 | 47 | 2196 (34.3 KiB) | 60% | 58288 B | 32768 B |
| CoD4 mp_bog | 49 | 18 | 1273 | 487 | 27 | 460 (7.2 KiB) | 26% | 32768 B | 32768 B |
| CoD2 mp_farmhouse | 18 | 6 | 242 | 925 | 35 | 890 (13.9 KiB) | 76% | 32768 B | 16384 B |
| CoD2 mp_brecourt | 81 | 3 | 82 | 143 | 8 | 135 (2.1 KiB) | 60% | 16384 B | 16384 B |
| CoD2 mp_railyard | 12 | 2 | 197 | 120 | 4 | 116 (1.8 KiB) | 37% | 16384 B | 16384 B |
| CoD2 mp_leningrad | 12 | 2 | 212 | 70 | 4 | 66 (1.0 KiB) | 23% | 16384 B | 16384 B |
| CoD2 mp_decoy | 43 | 2 | 64 | 23 | 3 | 20 (320 B) | 23% | 16384 B | 16384 B |

- The other 19 CoD4 maps and 10 CoD2 maps copy no unused row. On 13
  CoD4 maps (mp_crossfire, mp_crash, mp_strike among them) and those 10
  CoD2 maps no brush model has a lit draw at all. On the other six CoD4
  maps every copied row is drawn: mp_cargoship's 42 lit models copy 44
  rows, mp_farm's 11 copy 11. VERIFIED (the run).
- The copy and its pushes took at most 38 µs a load (mp_countdown),
  every row counted, against 6.9-15.1 s for a CoD4 map's whole test load
  and 1.1-3.4 s for a CoD2 `load_world`. VERIFIED (the run).
- The unused rows cost at most 34.3 KiB written once at the load's first
  flush, and 25520 B of buffer on mp_countdown, 16384 B on mp_farmhouse,
  none elsewhere. VERIFIED (the run, the growth rule above). A buffer
  only grows (`Table::truncate` keeps it), so that is the most a session
  holds after any stock map. INFERRED (the code).
- The share of the table is high on two maps, the bytes and the time are
  not, so the copies stay whole spans. A map with many lit moved models
  over a large world could copy up to one span of every stage batch per
  model, 16 bytes each. INFERRED (the code).

## 55. What a map change decodes again

`Renderer::unload_world` drops the HUD and effect images with the level, as
a mod or a usermap can carry others under the same names. Before, they
stayed for the session. Measured with both behaviours in one test build
(opt-level 1, lavapipe, a busy box), mp_crash and mp_crossfire in turn
under the spectator capture's session, 12 changes to each map a side past
the first round; ms, medians (least):

| | mp_crash, kept | mp_crash, dropped | mp_crossfire, kept | mp_crossfire, dropped |
|---|---|---|---|---|
| the effects' images (81) | 0.1 (0.1) | 20 (14) | 0.1 (0.1) | 16 (14) |
| first frame's HUD, view and effects (9 HUD images) | 17 (11) | 27 (18) | 19 (14) | 26 (17) |
| zones to the first frame | 2777 (1958) | 2455 (1981) | 3846 (2911) | 3671 (2781) |

So a change costs about 25 ms more, under 1% of the load and less than the
load itself varies on that box. VERIFIED (the run). The run was not made on
a card or in release.
