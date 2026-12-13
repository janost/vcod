# Bot navigation

How vcod's debug bots (`--bots`) find their way around a stock map. The code
is `crates/server/src/nav.rs` and `nav/` (the graph in `graph.rs` and
`build.rs`, A* in `search.rs`, the path follower in `follower.rs`) and
`crates/server/src/bots.rs` (the brain's goal and steering).

## 1. Stock MP maps carry no path nodes

VERIFIED (asset census, `cargo run -p vcod-common --example node_census`):
none of the twelve stock MP maps (`mp_brecourt`, `mp_carentan`, `mp_chateau`
in `pak4.pk3`; `mp_dawnville`, `mp_depot`, `mp_harbor`, `mp_hurtgen`,
`mp_pavlov`, `mp_powcamp`, `mp_railyard`, `mp_rocket`, `mp_ship` in
`pak5.pk3`) has a single `node_*` entity in its ents lump. The SP maps in
`pak4.pk3` do: `pavlov` has 793 `node_pathnode` plus cover, concealment and
negotiation nodes, `pathfinder` 877, `pegasusday` 1754. The SP geometry is not
the MP geometry, so none of it can seed an MP graph.

VERIFIED (same census): the spawn classes an MP map does carry are
`mp_deathmatch_spawn`, `mp_teamdeathmatch_spawn`,
`mp_searchanddestroy_spawn_{allied,axis}`, `mp_retrieval_spawn_{allied,axis}`
and one `info_player_start`, 112 to 193 points per map. No `info_player_*`
class other than `info_player_start` appears. These points are what the graph
is flooded from.

## 2. The graph

A node is a feet origin where pmove came to rest; an edge `a -> b` exists only
where a body run from `a` through the shared cmd step
(`vcod_common::pmove::cmd::{chop, player_step}`, one 50 ms usercmd per tick,
standing, no weapon) ends on the ground within 8 units of `b`'s column centre.
Capsule size, step-up, slopes, clip brushes and ladders therefore come from the
same code a player moves with. Edges are directed: a drop is an edge with no
way back, up to a fall of 250 units from the highest the body rose (under
`bg_fallDamageMinHeight`, 256, section "Other rules").

### 2.1 Spacing

The lattice pitch is chosen per map: the spawn points' bounding box cut into
about 20 000 cells, rounded up to a multiple of 16 and clamped to 32..48. The
small maps get 32; `mp_brecourt`, `mp_dawnville`, `mp_hurtgen`, `mp_powcamp`
and `mp_rocket` get 48. VERIFIED (measured, 2026-10-07): at 64, where its box
put it before, `mp_hurtgen`'s Retrieval bunker, the objective's room at
z -198, came out as islands of 6 and 10 nodes its stairs never joined, and
the objective was out of every bot's reach. At 48 it joins the main
component, the graph has 27 406 nodes against 15 365, and the build takes
about 1.5 times as long. 32 is the finest worth having: with a player half
width of 15, a lattice line has to pass within a few units of a door's centre,
and the capsule's slide round a frame's edge covers most of the rest. At 48 and
64 on the small maps the measured spawn connectivity drops (`mp_carentan` 177
and 169 of 185 spawns in one component, against 185 at 32; VERIFIED,
measured).

### 2.2 The flood

- Breadth-first from every spawn point, dropped to the floor by idle cmds and
  walked onto its own column's centre.
- Cardinal walks first. A level edge (ends within 1 unit in height) already
  walked one way is taken as two-way without walking it back. Diagonals run
  two layers later, once the square's other corners exist: a level square
  whose four sides all run both ways is taken as open across, anything else
  is walked.
- A walk starts at run speed (a following bot never stops at a node), re-aims
  at the target every tick, and gives up after two ticks of moving under 2
  units or at twice the run time plus four ticks.
- A walk still in the air when its budget runs out gets up to 16 ticks more
  to land (18 since 2026-10-17; a 250-unit fall takes 16), and, landed
  past its budget, the run
  back to the target from there. VERIFIED (measured, `mp_ship`): the stair
  from the deck at z 168 down to the hull at z 104 by x 3430-3472, y 288
  rises about 48 units in 17, so a run down it leaves the top step and
  falls past the rest; the walk was in the air at z 88 when its 9-tick
  budget ran out, and lands at z 80 on tick 12. Without the extra ticks
  the hull's 126 nodes at z 56-200 and the spawns on them had 2 edges out
  and none in.
- A forward walk pinned on the ground (the two stalled ticks that end it)
  jumps once where a body box raised by the jump's 39 units has room ahead
  (`jump_clear`), and the edge it proves is a jump edge (section "Jumps").
- A door or a flight narrower than the pitch, with no column centre in
  its open band, is never walked, and the floors behind it get no node.
  A later pass that aims beside the centre reached them, and it is held
  (3.13.44.1).
- On a ladder the body looks 45 degrees up, where `ladder_move`'s climb
  saturates, and the budget stretches to 300 ticks. VERIFIED (measured, the
  `mp_ship` hold ladder): a full-rate climb makes 53 units/s, so the 560
  units of that ladder take about 210 ticks and the old 200-tick budget ran
  out short of its top. A forward walk that fell
  and never arrived is retried backing along the line facing the way it came,
  which is how a body grabs a ladder below a ledge.
- A node is refused when it lies under a sheet of ground: terrain and patches
  are surfaces, and a gap at a sheet's edge let the first flood of
  `mp_hurtgen` walk the map's floor at z -447.875 under the whole terrain
  (VERIFIED, point traces from those nodes).
  From there the ray up stops on the underside of a triangle whose
  `(b - a) x (c - a)` faces up, or passes through a one-sided terrain
  triangle that the ray back down then hits. Only terrain (`Prim::Tri`,
  which since the patch grid is terrain alone) counts on the way back down. VERIFIED (measured, point traces): `mp_ship`'s mast ladder foot
  stands 540 units under a spar's top facet (a patch), and a low doorway on
  `mp_pavlov` put a brush ceiling 3.75 units over the head, which the ray
  back down starts against. Counting either refused the node, and the
  doorway kept 540 nodes behind it off the graph. Both rays start a step
  (18 units) over the feet, not at the head: VERIFIED (measured, point
  traces, 2026-10-08) at (389, 575, -46.7) on `mp_carentan`, where a
  flood seeded west of the boundary wall reached the town ("Build times"),
  the terrain sheet is triangle 2968 at z -9, 38 units over the feet, and the rays
  from 72 units up missed it; from 18 the ray back down hits it. The
  stock graphs are unchanged by it but for one node on `mp_rocket` (12 333
  nodes, 90 852 edges); the spawn census is the same.
- No node stands where a body would touch the brushes of a `trigger_hurt`
  or a `trigger_multiple` named `minefield` (`World::hazards`), so no edge
  starts or ends in one. VERIFIED (measured, `mp_hurtgen` `re`, 2 bots,
  seed 7): the axis spawn sits against minefields, and a bot that wandered
  off it died to `MOD_EXPLOSIVE` about every 12 s, which ended each round as
  an allied win. The rule takes 3 900 nodes off `mp_brecourt`, 3 400 off
  `mp_rocket` and 10 400 off `mp_pavlov` (VERIFIED, measured; spawn
  connectivity is unchanged or better on every map). INFERRED: the count
  is the minefields plus ground the flood reached only through them.
- After the flood and the ladders, every one-way edge between two nodes on
  one floor is walked back node to node, and where that walk does not
  arrive, again aimed 8 units to either side of the node; a walk edge
  proved so keeps that aim, and a bot walks it again and steers there
  (3.13.60). VERIFIED
  (measured, `mp_rocket`, master 2000b76's pmove): the walk west from
  (11858, 4224, 262) pins on a corner at x 11840 aimed at the node at
  (11803, 4226) and arrives aimed 8 units north; without it the corridor
  to the spawn at (12406, 4209) was 54 nodes bots entered and never left. A flood walk aims at a column's
  centre, so a node off its centre is walked out of and never into. VERIFIED
  (measured): the ten axis spawns on `mp_hurtgen` stand against a wall at
  x 6304, whose columns' centres lie 32 units inside it, and each was a
  component of one node until this pass. With it `mp_hurtgen` reaches 188
  of 193 spawns in one component (178 before), `mp_brecourt` 161 (159),
  `mp_dawnville` 176 (174) and `mp_rocket` 141 (136), measured before the
patch grid moved `mp_brecourt` back to 159.
- A walk node to node (the walk back, the ladders' links and the leaps)
  arrives only on the target node's floor: within 8 units of its height
  as well as of its spot. The bound was `Z_MERGE`, 40, until 2026-10-09.
  VERIFIED (measured, `mp_ship`): the hull has a diagonal beam, 32 units
  over the floor, from about (2152, 384) to (2232, 520), with nodes on its
  top at z -31.875. Its sides slope down to an edge 16 under the top, and a
  body stands on that edge at z -47.875 (on the brush's axial bevel). The
  walk back from that edge (2208.5, 444.7) to the top node
  (2172.9, 418.2) falls straight on. Aimed 8 units aside, it came to rest
  on the edge at (2183.3, 407.6, -47.87), 16 under the node, and that
  proved the edge. Bots followed it to that spot and stalled there; it is
  the one the 2026-10-08 follow-up reported. The 8-unit bound takes 4
  (`mp_brecourt`) to 38 (`mp_ship`) edges off each stock graph. Node counts
  and the spawn census are unchanged (VERIFIED, measured with the
  `nav_build` example).
- A flood walk that comes to rest in a column whose node stands 8 to 40
  units off its height (inside `Z_MERGE`, the node it merges into) proves
  nothing about that node: the walk is run again node to node, onto the
  node's floor (all three gaits, as the flood's own walk). Where that
  fails too, the rest becomes a node of its own and floods on, and a
  column lookup takes its nearest node in height. Until 2026-10-09 such a
  rest was merged into the column's node and linked. VERIFIED (measured,
  2026-10-09, each case walked with a temporary trace of `walk_as`):
  - `mp_ship`: the walk from the hull floor (2272, 513, -63.875) toward
    the column of the beam-top node (2236.4, 512.0, -31.875) came to rest
    on the beam's edge at -47.875 (the beam is in "A walk node to node"
    below), and the edge it made sent bots onto the slope (seed 1, 16
    bot-ticks).
  - `mp_chateau`: a floor at z 260.125 by (-129, 1520), between nodes at
    236 and 291 in the same columns, never had a node; arrivals on it
    were merged into both. Its own nodes keep the spawn at (-55, 1179)
    in the main component (112 of 113, as before).
  - `mp_depot`: the run from (-28.5, 352.0, 12.125) off a ledge to the
    node at (-64.2, 352.0, 27.125) lands on a step's corner at 3.125,
    right under it, and was merged into it; the spawns at (-125, 494) had
    no other way in. The node-to-node walk jumps there ("Jumps").
  The stock graphs gain 0.1 to 0.9% nodes and 0.2 to 1.0% edges, every
  census count is unchanged (`mp_ship` 14 065 to 14 147 nodes, 95 495 to
  96 389 edges), and a build runs 1.2% (`mp_hurtgen`) to 4.7%
  (`mp_depot`) more instructions (VERIFIED, `nav_build` example, `perf
  stat -e instructions:u`).
- A rest within a unit of a column's node's height but more than a unit
  aside of it, at the foot of a drop deeper than a jump, proves nothing
  about that node either (2026-10-13): the walk is run again node to node,
  and where that fails there is no edge (the rest is not made a node of
  its own). The flood walks at a column's centre, and a node is where the
  first walk to arrive came to rest, up to 8 units off it; on level ground
  that does not matter, at the foot of a drop onto a narrow ledge it
  does. VERIFIED (measured, `mp_ship`, scratch walks): the deck node
  (3647.9, -316.9, 618.5) had an edge to the ledge node
  (3685.5, -354.3, 400.1) over the hold, proved by a back down toward the
  column's centre (3680, -352) that landed; no gait from the one node to
  the other lands, and the bots that took the edge fell past the ledge to
  the hold floor at 92 (119 of master's 249 deaths at x 3700, y -300).
  Of `mp_ship`'s 5 038 drop edges deeper than a jump, 76 had no gait that
  lands node to node, 12 after (the rest are made by passes that walk
  node to node already). The spawn census does not move (`nav_build`).
- A drop deeper than a jump whose walk, in the first gait that lands it
  from its node, falls from 4 units aside of the node is risky
  (`NavGraph::mark_risky`, 2026-10-13), and costs a plan 4 000 units more
  (`RISK_COST`): a bot takes it only where there is no other way.
  VERIFIED (measured, `mp_ship`): the back down from (3647.0, -352.9,
  611.1) to the ledge at 400 lands from the node and from 4 units north,
  east and west, and falls from 4 units south; bots held on the node and
  sent on from rest still fell past the ledge on some seeds (seed 231
  bot 4, below). `mp_ship` has 286 such edges of its 4 955 drops; away
  from ladders `mp_ship` 214 of 4 087, `mp_depot` 174 of 3 320 and
  `mp_hurtgen` 88 of 2 421. Removing those 214 instead of pricing them
  cost `mp_ship` 4 spawns from its main component (112 to 108); with the
  ladders' drops left out of the pricing, bots rerouted onto the drop
  off the mast's platform at (3564, -127, 896), which no walk from aside
  misses, and its next edge below (next bullet in section 3).
  A drop no gait lands node to node at all is risky too (2026-10-13c):
  the build's walk that made it ran from somewhere else. VERIFIED
  (measured, `mp_ship`, scratch walks): the edge from the deck node
  (3515.2, -323.1, 630.6) to the ledge node (3487.9, -357.8, 580.1) falls
  in all three gaits, and every bot that took it ran past the ledge to
  the hold floor at 56 (7 of 19 deaths in seeds 1-767 odd once the mast
  platform's run was fixed, below; `nav::walk::tests::a_drop_no_gait_lands_node_to_node_is_risky`).
  So is a drop deeper than a fall that kills (480,
  `bg_fallDamageMaxHeight`) from a node more than a half-width (15) off
  every ladder (2026-10-13f): it lands only on a grab of the rungs on the
  way down. VERIFIED (measured, the graphs): `mp_ship` has 6 drop edges
  past 480 and the other stock maps none. Four are marked: the two from
  the crow's nest exits (4963.9, 35.5 and 92.5, 1219.1) back off the rim
  into the hatch for the deck node (4929, 68, 692), 26 off the ladder box
  (`nav::build::tests::a_drop_that_kills_but_for_the_rungs_is_risky`), the mast
  top's (3301, 128, 1030) to the deck at 480, 251 off any ladder, and the
  back down from (4319, -133, 600) to the hold at 56, 55 off. The crow's
  nest head's own way down the rungs (11 off) is not, and the hold
  ladder's (4332, -87, 615), 9 off, was risky already. Effect in section
  3, 2026-10-13f.
- A walk down within a jump (more than 1 unit down, off a jump edge)
  is risky when a point 32 or 48 units from its lower node, in any of
  the eight octants, has no floor within 256 (`bg_fallDamageMinHeight`)
  under it, and the forward walk from 4 units aside of its upper node
  falls (2026-10-15f, `nav::beside_a_fall_that_hurts`,
  `nav::build::tests::a_walk_down_beside_a_deadly_fall_that_misses_from_aside_is_risky`).
  VERIFIED (measured, the `mp_ship` graph): 280 such edges; without the
  floor test, 297 of the edges down more than a step would be (most in
  the hull at 27 to 56, where a slip lands on the floor at -64). The
  motivating edge is the roof south of the mast platform,
  (3514, -283, 623) to the ridge node (3496, -318, 611), 12 down. Effect
  in section 3, 2026-10-15f.
- The largest strongly connected component with the risky edges left out
  is the graph's safe part (`NavGraph::safe`, 2026-10-16): a roam from
  inside it never ends outside it (section 3). VERIFIED (measured, the
  `mp_ship` graph): 443 of the main component's 13 954 nodes lie outside.
- Nodes with no floor under their middle within 480 are perches
  (`NavGraph::perches`, 2026-10-13f): a roam never picks one (section 3).
  VERIFIED (measured, the graph, point traces down from each node):
  `mp_ship` 74 of 14 143 (the crow's nest rails at 1254, its head over the
  hatch, the yards at 1136 to 1166, the mast top at 1030, platform edges
  at 648 and 701), `mp_depot` 9, `mp_pavlov` 7, none on `mp_hurtgen`,
  `mp_carentan`, `mp_harbor`, `mp_brecourt`, `mp_chateau`, `mp_dawnville`,
  `mp_powcamp`, `mp_railyard` or `mp_rocket`. A point goal (an enemy, an
  item, a remembered spot, an objective point) on a perch is walked to the
  nearest node off the perches within 128 of it instead, and the walked-out
  path heads at that node, not the point (`NavGraph::goal_node`,
  2026-10-18; `nav::follower::tests::a_point_goal_on_a_perch_ends_beside_it`).
  VERIFIED (the graph): both crow's nest rail nodes the test names have such
  a node within 128.
- New nodes stay within 512 units of the spawns' bounding box. Past it lies
  scenery: `mp_hurtgen`'s forest added 10 000 nodes. The box also takes in
  every `script_gameobjectname bas` entity (`World::nav_cover`), which
  leaves the pitch alone. VERIFIED (UO's ents lumps): mp_italy is the one
  stock bas map with such entities past the spawns' box, and its western
  axis bunker's stair and charge room (base at -4556 3760, the box's west
  edge at -4646) had no node (bot-objectives.md 7.2).
- Walks run on every core, a layer at a time, handed out one node at a time;
  the merge is serial in job order, so the graph does not depend on the thread
  count.
- A walk that has been on a ladder keeps its budget while it hangs in the air
  at the top before tipping onto the deck, and a climb's budget carries the
  run still left past the top. Without either, a climb to a node more than a
  column past the face ran out at the lip.

### 2.3 Ladders

The flood's neighbour walks meet few ladders square on: a climb ends a storey
up and up to 70 units past the face, out of the column the walk aimed at. A
pass after the flood (`NavGraph::link_ladders`) handles them on their own.

- The ladders are the `SURF_LADDER` brushes of the world model and of
  every submodel linked where it spawned (`CollisionWorld::model_in_place`)
  as axial boxes, touching boxes merged (a tall ladder is often several
  brushes). Each box's two broad faces, normal along its thinner
  horizontal axis, are tried.
- VERIFIED (the BSPs, UO install): every UO `bas` map keeps its bunkers'
  ladders in the base's own `script_brushmodel`, two a base, and no other
  stock map has a ladder outside model 0: mp_foy `*15`, `*60`, `*63`,
  `*66`, `*69`, `*72`; mp_italy `*2` to `*7`; mp_kursk `*73` to `*98` by
  fives; mp_ponyri `*27` to `*42` by threes; mp_rhinevalley `*28` to
  `*33`. mp_italy's allied base `*4` (targetname `ps5`,
  `script_idnumber`, 73 `clip_nosight_rock` brushes, one `clip_metal`,
  two `common/ladder` with contents 0x28010000) is the whole shell of the
  bunker round (6682, -2624, -714): its five spawns there (58, 62, 63, 64
  and 68) stand in a room it closes on every side, at a prone body's
  height too, and its ladders at x 6720 to 6764, y -2742 to -2730 and x
  6546 to 6588, y -2814 to -2804 (z -716 up to -582 and -546) are the
  way out. `bas.gsc`'s breach (`BaseAssault_base_think`) hides, unlinks
  and deletes every target of the base with a `script_idnumber`, so the
  ladders go with the walls. VERIFIED (measured, release `nav_build`
  `UO=1`, before and after the submodel ladders): mp_italy's spawns that
  reach the main component go 361 to 371 of 371 (the five above and
  245, 246, 247, 303, 304 round (2780, -4360, -72), the western allied
  base `*3`'s), in one component 361 both; mp_foy, mp_kursk, mp_ponyri
  and mp_rhinevalley move by -44 to +504 nodes and keep their counts (324 /
  381, 261 / 282, 219 / 272, 344 / 386). 1.1 has none, so its graphs
  are unchanged. (`nav::build::tests::italys_allied_bunker_ladders_are_its_bases`.)
- The foot is a body dropped 16 units in front of the face's middle, 16
  units above the box's bottom, facing away from it. Facing it, the airborne
  grab hangs the body on the face and it never lands. Where a body does not
  fit there, the drop is tried 8 and 16 units aside along the face, then
  16 units higher, up to 96. VERIFIED (measured, `mp_ship`): one ladder
  brush runs 23 units below the deck it stands on, and a bulkhead crowds
  another's edge so that only a body 8 units aside fits.
- The climb faces the face, holds forward, looks 45 degrees up while on the
  ladder, and once it stands 48 units above the foot walks on 24 units and
  stops, or stops where something at the lip pins it first. Where it comes
  to rest is the head.
- Up is proved by the bots' own run from foot to head and down by their back
  from head to foot (section 3), each having to arrive on the other end's
  floor. The back down creeps from a running start or, since 2026-10-13,
  from rest (section 3, the mast). A ladder's head often stands right above its foot, so arriving in
  the right column is not enough. The two ends become nodes, linked as
  proved, and each is walked to and from every node within two columns on
  its floor.
- The back down creeps. The body leaves the lip 15 units past the face and
  can be grabbed only while it is under the ladder's top (8 under since
  2026-10-12j, section 3) and the face is within 17 units (`check_ladder_move`: the probe box shrunk 6 per side, the
  airborne trace 8 long). At a run, 6.6 units a tick, it is past that before
  it has dropped. Inside 24 units of the foot a back down sends move key 15
  instead of 127, about 16 units/s, so two ticks of travel stay under 2
  units, and it holds the heading the creep began with (`nav::Creep`):
  re-aiming as the body passes over the foot's column turns it round in the
  air, away from the face its grab traces toward.
- VERIFIED (measured, the `mp_ship` ladders at x 3354 and 3793): the back
  down missed the grab at a full run and, without the held heading, at every
  creep speed tried; with it, move keys 15 to 30 caught both.
- The flood creeps too, but only as a third try, after a forward walk and a
  back down at a run have both fallen. VERIFIED (measured, `mp_ship`, each
  build paired with one of the old code on the same loaded machine): with
  every flood back down creeping, the build took 4.6 times the old one's;
  as a third try, 1.7 times. Without the creep in the flood, 4 spawns on
  the decks above z 760 stayed apart.
- The creep is tried only from a node within 96 units across of a ladder
  box that spans its floor down to a drop below it (`nav::ladder_near`).
  Away from a ladder it proved edges no bot follows: a bot backs toward a
  waypoint only more than 64 units below or from a ladder (section 3), and
  the creep found, VERIFIED (measured, `mp_depot`), 20-unit steps down a
  sloped roof at z 384 that a forward run and a back down at a run fell
  off. Without them `mp_depot` loses the 1 600 nodes of its roofs at z 192
  to 300 and no spawn; across the twelve maps the creep was 5 to 25% of a
  build's pmove ticks.
- A head can be perched on the ladder's own top: the body stands on the
  ladder brush with no other ground under its middle (`nav::perched`: the
  standing box's ground is a `SURF_LADDER` surface and a point trace a
  step down from the middle finds none other). Such a head links only to
  its foot and to its exits: the first spot 24, 32 or 48 units along the
  face, either way, that a walk from the head reaches with ground under
  its middle (`nav::ladder_exits`), linked back where the walk back
  arrives. It is not flooded from or walked to from the floor around it,
  and the flood takes no node where a walk comes to rest perched.
  VERIFIED (measured, 2026-10-09, `mp_ship`, point traces and walks): the
  mast hatch's plate (x 3711-3712, y 43-69, top 992) stands in a hole in
  the platform at x 3676-3711, y 37-77, against a wall at x 3720; the
  climb's head is (3704.9, 56, 992.1) on the plate's 1-unit top, and the
  flood made a second node at (3705, 62) where a walk toward the column
  centre (3712, 64) pinned on the wall within 8 units. Both crossed the
  hole to the platform by walks that arrived or fell by a few units. The
  exits are (3704.9, 27.5) and (3704.9, 84.5), on the floor south and
  north of the hole, both linked back. The crow's nest head (4963.9, 64,
  1219.1) gets exits at y 35.5 and 92.5. The mast's top (3675, -101,
  1145.1) is perched with no floor along the face and keeps its old
  links (the head of 2026-10-12j's retail ladder is elsewhere, section 3); the hold ladder's head (4332, -87.1, 615.1) stands on a lip, not
  the ladder, and is not perched.
- After the ladder pass the flood goes on from the ladders' ends, so a floor
  reached only by a ladder is flooded like any other. Before, a rung's ends
  were walked to and from the nodes within two columns and no further.
  VERIFIED (measured): with it all 112 of `mp_ship`'s spawns are in one
  component, and `mp_depot` keeps 650 nodes of its upper floors that it
  reached before only by creeping down off its roofs.
- VERIFIED (measured, 2026-10-07): every one of `mp_ship`'s 32 ladder boxes
  gets a rung from one face. Before the budget, foot and `under_ground`
  changes above, six got none: the hold ladder (box x 4320-4344, z 56-615),
  the mast (x 3666-3684, z 902-1145), the crow's nest (x 4975, z 701-1219),
  the two whose foot did not fit (x 6475 and x 3600, y -131) and one at
  x 4229 that a later collision change had already fixed.

### 2.4 Jumps

`PM_CheckJump` lifts the feet 39 units (vz `sqrt(2 * 39 * 800)` = 249.8,
`vcod_common::pmove::JUMP_HEIGHT`; docs/research/cod11-mantle.md, "Jumps"),
over the 18-unit step. Two kinds of edge use it, flagged
`nav::Edge::jump` on the edge, and a bot on one sends the jump key where the walk
that proved it jumped (`nav::PinJump`, `nav::leap_cue`, `nav::jump_key`):

- A pinned jump: the flood's forward walk above, stalled at a ledge's face
  or a low wall. A bot on the edge runs the walk's own rule, tick by
  tick: it jumps on the ground after two ticks moved under 2 units with
  its key held at the waypoint, out of a bob (below), or standing within
  16 units flat under a waypoint more than a step above, each only where
  `jump_clear` passes from where it stands (2026-10-20, "The jump cue and
  the re-proof" below). VERIFIED (measured, `mp_depot` `re`, seed 7): from the stair
  landing at z 84 to the step at z 116 by (-1759, -603) the bot came in at
  an angle, slid along the step's face and ran off the stair's side at
  every try on the pinned cue alone; the cue under the waypoint takes it up.
- A bobbing jump: the flood's forward run (`nav::walk_to`) pinned under a
  face too steep to stand on, where the step lifts the body onto the face
  and it slides back, so it is off the ground on most ticks and the
  pinned jump above never fires. A run that stalls sliding jumps on its
  next tick on the ground instead (`nav::BOB`). Only the flood's runs and
  the jump edges' re-proof do, and a bot on a jump edge: the follower's
  walks on from a bot's body never take that jump, so a way proved with
  one is a jump edge or nothing. VERIFIED (measured
  2026-10-17, UO rules, walks): mp_berlin's roof gutter, a trough
  between the roof at z 768 and a steep roof slope south-east of it, with
  a ledge at 633-652 on its south side. The slope node a 149-unit drop off
  the roof lands on, (-673.7, 4131.1, 616.1), runs south into the gutter
  and bobs between z 612 and 630 under the face; a jump from a tick on
  the ground lands on the ledge at (-718.7, 4086.4, 651.6)
  (`nav::walk::tests::a_run_bobbing_under_a_steep_face_jumps_out_of_the_gutter`).
  `jump_clear` allows 2 units over the 39 (`nav::JUMP_SLACK`): that jump
  from z 612.26 stands on the ledge at 652.42, 40.2 up, where a trace to
  exactly 39 is blocked by the ledge's lip.
- A leap (`NavGraph::link_leaps`, `nav::Edge::leap`): after the flood,
  ladders and walk-back passes, every node 2 columns off whose floor is
  between a step and a jump higher, that 3 edges do not already reach, is
  run at from a standstill with a jump on the tick the body would lose the
  ground (`nav::lip_ahead`: the tick's move, run without the jump on a
  copy of the body, leaves the ground; 2026-10-12, below). VERIFIED (measured, `mp_depot`): the Retrieval documents lie
  on a crate top at z 148.125 (x -1964 to -1796, y -576 to -464), across a
  gap from a step at z 116.125 (y -616 to -624) that a run off falls into.
  The flood walks one column, so it never tried the step to the crate. A
  leap from the step at (-1820, -609) lands on the crate; a forward walk
  falls.
- A CoD4 graph keeps no leap (`bots::cod4::LIP`, `NavGraph::build_opts`):
  its bots' route has no pmove probes (`BotWorld::PMOVE_PROBES` off), so
  `BotView::lip` stays false and a bot on a leap never jumps and runs off
  the foot. Each leap there is walked again as a plain jump edge by
  `NavGraph::reprove_jumps` and dropped where that walk falls. CoD2's
  route has no pmove probes either, and its build drops the lip too
  (`bots::cod2::LIP`, bot-objectives.md 11.8). The CoD1, 1.5 and UO
  builds keep their leaps (`build_with` passes the lip), so their graphs
  do not move. INFERRED (bot-objectives.md 12.14).
- A ladder's head is never a leap's foot: a node some edge climbs to more
  than a jump. A bot arrives there off the rungs and comes to rest where
  the climb tips it over, not where the head was measured. VERIFIED
  (measured 2026-10-10, `mp_ship`, walks): the hold ladder's head
  (4332, -87.1, 615.1) stands on the ladder brush's 8-unit lip over the
  shaft, and its leap to the ledge (4322.3, -158.1, 641.1) arrives from
  the head. A climb in seed 149 tipped the bot onto the lip at
  (4333.2, -91.5), and from there the leap falls. From 4 units off the
  head it falls to the south and arrives to the north and west. Of
  `mp_ship`'s 138 leaps this was the only one from a ladder head
  (`nav::walk::tests::a_ladder_head_is_no_leaps_foot`).
- A bot comes to rest on a leap's foot first: the follower holds the foot
  as its waypoint until the body is within 12 units of it flat, on the
  ground, under 2 units a tick, with the jump off its 500 ms cooldown
  (`nav::ready_to_leap`), and the bot slows into it. Then the follower runs
  the leap's walk again from where the body stands, and takes the edge out
  of its plans for 200 ticks when that walk does not arrive. VERIFIED
  (measured, `mp_depot`, seed 7): a bot on the move turned onto the leap at
  the lip with its pace along the step and fell into the gap, one that
  jumped onto the step 5 ticks earlier was refused the jump by the
  cooldown, and one resting 4 units nearer the lip than the node left the
  ground on the first tick of the run, before it had the pace to cross.
- A bot waits on a jump edge's foot while its jump cools down
  (`Follower::jump_wait`): `PM_CheckJump` refuses a jump inside
  `JUMP_COOLDOWN_MS` (500) of the last, and the graph's walks set off on
  every edge with one to hand. VERIFIED (measured 2026-10-13d, `mp_depot`
  `dm` seed 9, traced): the crate stack at (-2300 to -2176, 64 to 164)
  is an open crate whose walls top out at 66 round a floor at 23, beside
  a crate at 46 and the floor at 12; nodes on the walls' rims stand 5
  units from nodes inside (graph dump: (-2277, 96, 66) over
  (-2272, 96, 23)). A bot jumped from 12 onto the crate at
  (-2275, 131, 46) and 5 ticks later ran on for the rim at
  (-2277, 96, 66), 20 over it; the jump under the rim was refused and
  the run went off the crate's edge into the open crate, where the rim
  stands 43 over the floor, past any jump. It jumped at the rim for 3 s,
  planned round, came back by the stack's other jump edges the same way
  and hopped there for 12 s. From the foot with a jump to hand the run
  lands on the rim; with 150 ms on the timer it falls in
  (`nav::follower::tests::a_jump_edge_waits_on_its_foot_for_the_jump`). Set off
  from rest on the foot a body moves little on its first tick, so a
  pinned tick counts only with a move key held at the waypoint the tick
  before (`bots::walk::tests::a_bot_set_off_from_rest_is_not_pinned`).
- A body more than 8 units over the foot, under a step, with the top
  still more than a step over it, waits where it stands instead (one on
  the top's own floor beside a top 16 over its foot, as on mp_cassino's
  `ctf` at (5065, -1274, 256), still goes back to the foot) (`nav::follower::tests::a_jump_edge_is_waited_on_from_a_ledge_above_its_foot`).
  VERIFIED (measured, `uo_bots_fight_and_sprint_in_tdm` `SEED=17`, UO
  rules, 2026-10-21): mp_cassino's edge from (3648, -1249, 111.4) to
  (3698, -1200, 128.1) is a jump edge; the graph's walk steps up 17 onto
  a ledge at 128 about 8 units wide, pins on the 164 block beyond, and
  jumps from the ledge. A bot pinned on the step's face jumped there
  instead, landed on the ledge inside the jump penalty, and was sent back
  down to the foot; from the foot, 53 under the block, its jump peaks at
  150 and lands it on the ledge again, penalty and all, for 12 s (ticks
  760 to 999).
- Under 1.5's and UO's jump penalty the wait leaves the body at rest on
  the foot, and an edge the graph's walk proved only with its running
  start can miss from there: mp_cassino's from (4992, -1338, 295) over a
  trench at 256 to (4938, -1393, 303) (bot-objectives.md 10.6). A bot held
  for its jump walks it again from the wait's spot at rest, once per edge,
  and plans round one that misses (`Follower::rest_jump_fails`); one
  already avoided is waited on.
- A body off the graph that no plain walk takes to a node may still jump
  out: `NavGraph::walkable_start` walks a bot's jump from rest to each of
  the nearest few nodes more than a step up, and the plan's first leg is
  then a jump edge (`Follower::jump_start`). mp_cassino's roof dent at
  (4948, -1413, 280), 23 under the roof round it and with no node in it,
  held a bot 12 s before (bot-objectives.md 10.6).
- A level edge (both ends within a step) that is no jump, left off its
  side: a body that lands more than a step under both ends plans again
  round the edge from a node a walk or jump reaches (`Follower::follow`,
  `nav::follower::tests::a_landing_under_a_level_edge_plans_again_round_it`). Every
  stuck replan starts there too. mp_cassino's roof dent took a bot off
  such an edge and held it 4 s (seed 25, bot-objectives.md 10.6).
- A goal that flickers. A point goal that moves past `RETARGET` and comes
  back within `PARK_TICKS` (1 s) takes up the plan it left, node, closest
  approach and idle count included (`Follower`'s `Parked`,
  `nav::follower::tests::a_goal_back_within_a_second_takes_up_its_old_plan`).
  VERIFIED (measured, ours, release, stock UO paks, seed 17 `tdm` on
  `feat/bot-aim-footwork` 6b2ab6d1, a per-tick dump of bot 0's goal and
  follower): on mp_cassino's stair from (1440, -725, 13) to (1440, -669,
  56) the body at (1440, -698, 24) saw an enemy for one or two ticks, so
  `Bot::goal` went from `To(1273, -911, 137)` to `To(1703, -651, 1)` and
  back. Each move dropped the path, and the replan back started at
  `NavGraph::nearest`, the node (1441, -761, 26) behind the body (score 68
  against 68 for (1440, -725, 13) and 160 for the stair's top). The keys
  reversed, the body walked back down to z 8, turned, climbed to the same
  spot and saw the enemy again, ten times over 12 s (ticks 920 to 1128).
  With the parked plan the bot climbs on.
- A pinned walk jumps under a ceiling lower than the jump's 39 units too:
  `jump_clear` looks for room ahead at the height the body rises to, not
  at the full jump's. A floor-bound walk (node to node) also jumps where
  it stands within 16 units flat under its target floor more than a step
  up, the cue a bot on a jump edge jumps on: aimed at a point overhead,
  the run jitters a few units a tick and never counts as pinned.
  VERIFIED (measured, `mp_depot`, 2026-10-09): on the step's corner at
  (-63.9, 352, 3.125) a ceiling stops a jump 2.25 units short of 39, and
  the jump lands on the floor at 27.125 the next tick
  (`nav::walk::tests::a_walk_jumps_onto_a_floor_right_overhead_under_a_ceiling`).
- A jump edge's top counts as reached only within 15 units of its height
  (16 until 2026-12-09, 3.13.94),
  where any other waypoint passes from up to 48 above or a step below it:
  from the foot of a 32-unit ledge the top is in reach flat. It is never
  cut past (section 3).
- With both, `mp_depot` `re` (2 bots, seed 7) picked the documents up at
  tick 814 and delivered them 224 ticks later (`tests/bot_objectives.rs`).
  VERIFIED (measured 2026-10-11): master at bec4f62d picks them up at
  754 and delivers 260 later; with the follower changes of 2026-10-11
  (section 3) at 983 and 225 later. That run's attacker comes to rest on
  the leap's foot (-1784.1, -609, 116.1) 5.3 units off it at
  (-1779.3, -607.2), runs for the crate and walks off the step's north
  edge on the run's second tick without the lip's jump, twice (ticks 466
  and 874), into the gap at 84; the third run, to (-1856, -576, 148),
  lands.
- The lip is the tick's move, not the pace. VERIFIED (measured
  2026-10-12, the run above with the bot's playerstate and cmd printed
  each tick): the lip cue projected the origin by the velocity alone
  (origin + v * 50 ms) and looked for a floor a step under it. At
  (-1783.1, -603.8) the velocity was (-76, 68), 5.1 units a tick, and the
  floor was there; the tick's move, accelerating, covered 8.9 units, to
  (-1789.7, -597.9), off the step. The bot held a carbine: its first
  tick from rest gained 102 units/s where the walk's body, with no weapon
  (move scale 1), gained 86, so the walk jumped in time and the bot did
  not. `lip_ahead` now runs the tick's move without the jump on a copy of
  the body (with the bot's weapons, toward the waypoint) and reads a lip
  when the copy leaves the ground; the leap walk runs the same tick, keeps
  it when it stays down and runs it again with the jump when it does not
  (`nav::probe::tests::the_lip_reads_on_the_last_tick_on_the_ground`, which fails
  with the projection). Walks the late jump dropped into a gap now land,
  and the builds have more leaps (`examples/nav_build.rs`, master 53bdf043
  then this change): `mp_brecourt` 16 / 21, `mp_carentan` 2 / 13,
  `mp_chateau` 3 / 8, `mp_dawnville` 5 / 7, `mp_depot` 63 / 99,
  `mp_harbor` 2 / 2, `mp_hurtgen` 19 / 448, `mp_pavlov` 27 / 57,
  `mp_powcamp` 3 / 3, `mp_railyard` 14 / 47, `mp_rocket` 16 / 165,
  `mp_ship` 137 / 359. Spawns in one component are unchanged on all
  twelve (`tests/nav_census.rs`). With the follower changes of 2026-10-12
  (section 3), stalled bot-ticks over seeds 1 to 63 odd (`ship_stalls`,
  `dm`, 6 bots, 4000 ticks), master then after: `mp_depot` 7 224 / 2 620,
  `mp_hurtgen` 4 440 / 3 730, `mp_rocket` 0 / 0, `mp_pavlov` 51 / 70.
  Most of `mp_depot`'s, in both builds, are spells around
  (-2400, -1400, 0), not looked into. Seed 7's attacker now
  leaps from (-1779.3, -607.2) to the crate at (-1820, -544, 148) on the
  first try, picks the documents up at tick 483 (983 before) and delivers
  them 272 ticks later.

### 2.5 Build times

VERIFIED (measured) with `cargo run --release -p vcod-server --example
nav_build`. "Spawns in one component": spawn points in the strongly
connected component holding the most of them. `tests/nav_census.rs` builds
every map and fails on one under its floor; the floors there are the
table's last spawn column but `mp_depot` 158, plus UO's nineteen maps
(test profile: about 3 minutes, 2300 s of CPU).

The census looks each spawn up from where a body dropped at it lands
(`NavGraph::spawns_in_one_component`), as a bot spawned there stands.
From the spawn's own origin, often 100 units up, `nearest` weighs height
four times and can pick a node on a crate beside it. VERIFIED (measured,
`mp_powcamp`): five spawns at z 104 by (1600-1728, 4344-4624) land on the
floor at z 0.125, in the main component, but their origins' nearest nodes
were on a jump-added platform at z 64-94, an island bots leave and never
enter.

Superseded rounds, one line each (VERIFIED, measured):

- 2026-10-06, before the ladder pass: `mp_ship` 87 / 112 spawns in one
  component, `mp_hurtgen` (pitch 64) 178 / 193, `mp_dawnville` 174 / 185,
  `mp_powcamp` 149 / 161, `mp_rocket` 136 / 153.
- 2026-10-07, the ladder pass, BVH rework, brush-and-patch world, hazards,
  walk back, 48 pitch cap, retail facet grid: `mp_ship` 107 / 112,
  `mp_hurtgen` 190 / 193; the facet grid cost `mp_brecourt` two spawns
  (161 to 159) and gave `mp_ship` two (105 to 107), not looked into.

With jumps, leaps, the fall budget, the creep only near ladders, the flood
from the ladders' ends and the sidestep on the walk back (2026-10-07).
"master" is the same census on master 2000b76, whose pmove pinned the walk
back at (11840, 4226) that `SIDESTEP` gets past. Wall times are each map's
best of three interleaved runs at load 10-17 (the same binary's CPU time
over twelve maps ran 102 to 215 s across runs); pmove ticks (a temporary
counter in `Sim::tick`) do not depend on load: 6.10 million before, 6.39
million after (+4.7%, before the sidestep).

| map | nodes | edges | spawns in one component | master | ms before / after | pmove ticks before / after |
|---|---|---|---|---|---|---|
| mp_brecourt | 15237 | 116985 | 161 / 161 | 160 | 1272 / 813 | 725437 / 717483 |
| mp_carentan | 10197 | 72530 | 185 / 185 | 185 | 391 / 452 | 237899 / 294297 |
| mp_chateau | 7148 | 50070 | 112 / 113 | 110 | 336 / 385 | 181627 / 233376 |
| mp_dawnville | 7420 | 51805 | 178 / 185 | 176 | 549 / 547 | 348611 / 373589 |
| mp_depot | 11353 | 79231 | 154 / 161 | 153 | 733 / 652 | 519414 / 435802 |
| mp_harbor | 7715 | 54768 | 160 / 161 | 158 | 247 / 264 | 159361 / 166015 |
| mp_hurtgen | 27395 | 207433 | 190 / 193 | 190 | 2035 / 1638 | 1621316 / 1517702 |
| mp_pavlov | 16256 | 117105 | 161 / 161 | 161 | 979 / 811 | 636434 / 612428 |
| mp_powcamp | 6196 | 42913 | 157 / 161 | 154 | 293 / 321 | 176545 / 212222 |
| mp_railyard | 12037 | 86563 | 161 / 161 | 159 | 576 / 585 | 312426 / 372831 |
| mp_rocket | 12332 | 90843 | 148 / 153 | 145 | 947 / 804 | 721977 / 676427 |
| mp_ship | 14065 | 95533 | 112 / 112 | 107 | 903 / 1347 | 461897 / 775829 |

`mp_ship` costs most: its hull below the deck, reached down the stair the
fall budget lets a walk land on, is 2 900 more nodes.

Later changes to the counts, each with `nav_census` passing at the floors
(VERIFIED, measured):

- Perched ladder heads (2026-10-09; "Ladders"): spawns unchanged; nodes /
  edges move only where a walk came to rest perched: `mp_depot` 11451 /
  80007 to 11438 / 79752, `mp_powcamp` 6226 / 43140 to 6222 / 43105,
  `mp_railyard` 12109 / 87257 to 12104 / 87212, `mp_ship` 14147 / 96389
  to 14139 / 96255.
- No leap from a ladder head (2026-10-10; "Jumps"): `mp_ship` 14139 /
  96255 to 14139 / 96254, leaps 138 to 137 (other maps not counted).
- The capsule leaf gating (bsp-ibsp59-format.md, "The leaf walk") moved
  `mp_carentan`, `mp_dawnville`, `mp_pavlov`, `mp_powcamp`, `mp_railyard`
  and `mp_ship` by 6 nodes, 36 edges and 2 leaps in all.

Cost. Instructions are `perf stat -e instructions:u` (or
`perf_event_open`) over the whole process, map load included, and do not
depend on load; wall times are noisy under the loads these ran at.
Current, master 65ef830f / with the partition replay stopping at the first
met patch and the leaf walk passing an axial node the sweep stays on one
side of straight to that child (graph `digest` unchanged on all sixteen
maps; VERIFIED, measured):

| map | instructions (G) master / now |
|---|---|
| mp_brecourt | 55.1 / 55.2 |
| mp_carentan | 34.7 / 34.4 |
| mp_chateau | 29.8 / 29.7 |
| mp_dawnville | 34.6 / 34.5 |
| mp_depot | 68.5 / 68.5 |
| mp_harbor | 16.8 / 16.9 |
| mp_hurtgen | 133.0 / 133.2 |
| mp_pavlov | 66.9 / 66.6 |
| mp_powcamp | 18.0 / 18.0 |
| mp_railyard | 50.3 / 50.1 |
| mp_rocket | 65.9 / 65.9 |
| mp_ship | 110.6 / 109.3 |

UO, master / now (G): `mp_cassino` 52.0 / 52.0, `mp_peaks` 81.3 / 81.2,
`mp_arnhem` 36.1 / 36.1, `mp_uo_carentan` 35.7 / 35.4. `mp_ship`'s
`cycles:u` 43.6-45.2 G against 44.0-44.8 G, three runs each. Build ms at
the leaf walk round (best of three, load 23-25): 127 (`mp_harbor`) to 614
(`mp_ship`). VERIFIED (measured).

Build ms after the jump cue's re-proof (`NavGraph::reprove_jumps`), master
c65001bfe, one pass of the twelve 1.1 maps with no other build on the
machine (`pgrep -x cargo` empty every second of the run, the CPU 99% idle
before it, the load average 9 and falling from earlier builds; 30 threads,
2026-11-17): `mp_harbor` 190, `mp_powcamp` 241, `mp_chateau` 292,
`mp_dawnville` 322, `mp_carentan` 352, `mp_railyard` 393, `mp_depot` 658,
`mp_pavlov` 687, `mp_brecourt` 691, `mp_rocket` 711, `mp_ship` 1181,
`mp_hurtgen` 1232. VERIFIED (measured, release `nav_build`). The second and
third passes and UO's nineteen maps ran while other builds started, so no
idle best of three and no idle UO row exist.

How it got there, one line a round (VERIFIED, measured):

- Early single-threaded `mp_carentan`, before the diagonal shortcut and
  the stall cutoff: 10.6 s, 80% in `CollisionWorld::trace_node`. A debug
  build (test profile) of `mp_carentan` takes about 7 s.
- Binned surface-area BVH split with the static models in their own
  subtree: all twelve builds 288 s of CPU to 184 s, best wall time 1.2x
  (`mp_ship`) to 2.0x (`mp_railyard`) faster; a trace entered 111 BVH
  nodes on `mp_rocket` and 284 on `mp_depot` before, 58 and 85 after.
  Edge counts moved by at most 14 (INFERRED: walks whose contacts tie).
- 2026-10-08 cheaper traces, every count unchanged: instructions roughly
  halved on every map (`mp_hurtgen` 192.7 G to 87.1, `mp_ship` 108.8 to
  50.0, `mp_harbor` 22.2 to 10.9). The second pass of a trace replays the
  leaves the brush pass logged (-29% on `mp_hurtgen`, -39% on `mp_ship`);
  a terrain triangle out of the sweep's reach skips the clip
  (`mp_hurtgen` a further -34%); a patch facet whose axial bevels keep
  the sweep out is skipped (`mp_ship` -25%); a world with no posed model
  skips the poses' `RwLock` (`mp_rocket` CPU 15.7 to 10.0 s). Before,
  `perf record` put `trace_node` at 47% and `Terrain::clip_capsule` 35% on
  `mp_hurtgen`, `trace_node` 31% and `PatchCollide::trace` 26% on
  `mp_ship`. Each held to the old answer by a test (`cod11-mantle.md`,
  "Terrain is a swept sphere, a patch is a facet").
- 2026-10-16 the leaf walk (a sweep that meets a model-0 patch's box is
  clipped again in retail's leaf order; 845 000 of `mp_ship`'s 11.4
  million world traces meet one) took `mp_ship` 105.2 G to 142.8; a
  listing's box cut at the fraction (patch clips 14.1 million to 2.0) and
  a BVH walk after it that enters only subtrees with a prim outside model
  0 took it back to 110.6, digest unchanged.
- Of the met sweeps' cost on `mp_ship`: BVH pass 6.5 G (brush walk 5.65,
  partition replay 0.85), leaf walk 10.0 G (patch clips 4.9, tree descent
  2.9, listings' box tests 1.1, brush clips about 0.5), the walk after it
  1.2 G. Rejected: model 0's patches tested in the brush walk (950 000
  sweeps take the leaf walk, the digest moves on `mp_carentan`,
  `mp_dawnville` and `mp_uo_carentan`, +1.0 G `mp_brecourt`, +3.0 G
  `mp_hurtgen`); a per-node "holds a model-0 patch" BVH flag (127.3 G); a
  per-node listing box on the leaf tree (0.4 of 36 million nodes passed
  over, +2.6 G); `trace_node` without recursion (103.1 G but `cycles:u` 44
  to 49-50 G); ending the BVH pass at the first met patch and keeping the
  walk's stack between walks (nothing measurable).
- 2026-11-14 the brush rule's dead leaf lookups (bsp-ibsp59-format.md,
  "The leaf walk"): every trace stopped on a model-0 brush replays as
  before, without the leaf test and walk that never found a brush listed,
  and the cheap replay tests run first. `mp_depot` 11.5-12.0 s to
  10.4-10.7 of CPU, `mp_carentan` 6.3-6.5 to 5.8-6.2 (release, three runs
  each, the two binaries alternating, load 10-30); every graph digest of
  the 1.1 and UO builds unchanged.
- Memory, 2026-11-21 at 392a0d445 (release `nav_build`, peak RSS of the
  whole process, map load included): `mp_ship` 57-58 MB, `mp_hurtgen` 76
  MB. The build is not memory-bound; the "~4 G over" an older backlog gave
  `mp_ship` was instructions (the leaf walk round above). VERIFIED
  (measured).
- Not changed: the flood's layers are a barrier each (walks kept 16
  threads 66% busy on `mp_ship`'s 149 layers, 85-89% on `mp_rocket` and
  `mp_hurtgen`'s 46-54, at load 57); a back down off a ledge away from a
  ladder, about 8% of `mp_hurtgen`'s pmove ticks, stays, since trying it
  only near a ladder or after a forward run that fell more than 64 cost
  `mp_ship` 2 spawns and `mp_chateau` 1.

The server:

- The server builds the graph on the first tick with bots, not at map
  load, and keeps every graph for the life of the process
  (`nav::graph_for`), so a map cycle back to a map, and test gates that
  start one server per test, build it once.
- The binary builds it on a thread of its own (`nav::NavJob`) over a copy
  of the collision taken on that tick, 5-40 ms on the tick thread
  (VERIFIED, measured), so the server keeps its 20 Hz through a build of
  seconds and the bots wander until the graph lands. A `vcod --net-probe`
  on a `mp_rocket` server with two bots read 20 snapshots a second through
  the whole build (VERIFIED, measured). Tests leave
  `Server::build_nav_in_background` off and wait for the graph on that
  tick.
- The copy leaves out the brush models marked `script_noteworthy rubble`
  (`World::rubble`): UO's `bas.gsc` lifts each 1000 units at the start and
  drops it back only over a dead base, and every other gametype deletes
  it. The cache keys on which submodels clip, since each gametype deletes
  the others' brushes and one map's graph differs by gametype. The graph
  follows the script's brush links: once `GameHost::brush_links` (bumped
  by every `delete`, `notSolid` and `solid` that changes a brush model's
  link) has held still 2 s, a new build starts over the collision as it
  stands and replaces the graph when it lands, the bots' paths and zone
  stands dropped (`Server::relink_nav`; bot-objectives.md 7). `bas`
  deletes a breached base's walls, the only way to its charge. The
  rebuild takes the last build's walks where nothing changed (section
  2.5.1).
- The copy keeps the mover poses and world copies where they stand, so a
  rebuild walks round them. It leaves the vehicles' collmap instances
  out (`nav::cache::job_collision`, section 3.13.89): the followers block
  the nodes a parked one covers (section 3.5). The cache keys on the
  placements too (`CollisionWorld::placements`) and keeps the last 24
  graphs; a graph is a function of its key
  (`nav::cache::tests::the_cache_key_covers_every_placement`). Trap: keyed on the
  links alone, a test got whichever graph another test in the process had
  built round its own vehicles (VERIFIED, measured, UO mp_foy bas, seed 7:
  digest `04c80a17fac01c91` in use against `12e1ab16edbe74f5` fresh).
- A background build's walks leave one core to the tick (`nav::par_map`
  under `SPARE_CORE`). `vcod-server --trace` logs a `tick:` line a second:
  mean and slowest tick and the worst lag of a tick's start behind its
  slot. VERIFIED (measured, release, 4 bots, 16 threads, load 17-31):
  through `mp_ship`'s 2.8 s build and `mp_carentan`'s 1.3 s the slowest
  tick was 9-11 ms and the worst lag under 8 ms; the tick that takes the
  finished graph and plans every bot's first path ran 33 ms once on
  `mp_ship`. On master c65001bfe that second's slowest tick holds with
  the build's others: 1.1 `mp_ship`, 12 bots, 4.3 to 12.6 ms over four
  runs (4.5 to 5.9 with `VCOD_BOT_THREADS=1`), 4 bots 4.6 and 6.9;
  `mp_carentan`, 4 bots, 6.4 and 7.7; UO `mp_cassino` and `mp_peaks`, 12
  bots, 10.5 to 19.9, where the build's other seconds ran 8.2 to 25.0.
  VERIFIED (measured, release `vcod-server --trace` in `unshare -rn`, load
  17 to 39 from other builds, 2026-11-17). Every bot still plans on that
  tick; each search stops at `PLAN_SLICE` (section 3, "The pass on
  threads").
- `vcod-server` also keeps each graph it builds on disk (`nav::disk`,
  `--nav-cache`, by default `navcache/` beside the binary): the next start
  of the same binary on the same map loads it on the build thread instead
  of building it. A file is keyed by the map file (`CollisionWorld::source`:
  a BSP's or d3dbsp's size and CRC-32 from its archive's central directory,
  CoD4's clip map arrays hashed), the binary's own hash, a format number
  and the in-memory key, and is read as hostile input: any mismatch, short
  read, bad hash, index past the nodes or non-finite float rebuilds. The
  derived component tables are recomputed (`index_components`), the rest
  is stored as built. VERIFIED (measured, release, `--bots 4`, `unshare
  -rn`, 2026-11-19), first start then second: 1.1 `mp_carentan` built in
  361-783 ms, loaded in 6 ms; UO `mp_cassino` 2660 ms, 6 ms; CoD2
  `mp_toujane` 2390 ms, 14 ms; CoD4 `mp_crossfire` 4074-5792 ms, 8 ms.
  `nav_build` and the in-process gates keep nothing on disk. The whole
  builds' CPU, `nav_build` on 8 cores: `mp_carentan` and `mp_hurtgen`
  together 20.5 s user for 3.2 s wall; CoD4 `mp_crossfire` 41.2 s user
  for 6.8 s wall. VERIFIED (measured).

Spawn gaps, explained:

- `mp_ship`'s gap was its upper decks (ladders, closed by the ladder
  pass) and five hull spawns in two islands. VERIFIED (measured,
  2026-10-07, point traces and walks): three on the hull's deck at z
  56-200 (126 nodes, the spawn at (3534, 61, 64) among them), which a
  walk left up the stair at x 3430-3472, y 288 but never entered (a run
  down falls past the steps and its budget ran out in the air, "The
  flood"); two in a lifeboat at x 3968-4250, y -380 to -225, floor z
  394-412, walled by a gunwale about 40 over the floor, deck outside at z
  341-351, which no walk crossed without a jump. A gap pass between
  neighbouring columns added 235 edges and joined none. With the fall
  budget, jumps and the flood from the ladders' ends all 112 are in one
  component; a bot gets into the lifeboat by jumping along the deckhouse
  roof at z 641-664 from the hold ladder's head and dropping in from z
  648.
- `mp_carentan` has no playable ground at x -1180, y 1900-3300, z
  -47.875 (VERIFIED, measured, point traces, 2026-10-07): the map's base
  brush west of a concrete wall (brush 3164,
  `textures/normandy/walls/concrete@dirtywhite_wallwthrd`, solid at z
  2000) from (-1100, 1650) to (-260, 3430), the town east of it. A flood
  seeded there reaches the town only under the terrain, through (389,
  575, -46.7), 37 units under the terrain triangle at z -9.27, which
  `under_ground`'s rays from 18 units up catch ("The flood").
  `Server::test_ground_under` traces down outside the wall too; the graph
  is right to leave it out. The other maps' gaps were not investigated.

### 2.5.1 Rebuilds over the last build's walks

A rebuild's cache key is new every time (the links and placements are in
it), so before 2026-11-25 every rebuild was a full build: about 10 a UO
`bas` round on mp_foy, 72-85% of the three `bas` gates' run. VERIFIED
(measured, the gates' `bots/nav tick` share).

- A walk's answer rides only its inputs, the thread switches it reads
  (`BOB`, `ROOMLESS`; the rules and fall heights are the build's) and the
  collision its queries swept. INFERRED (the code: `walk_with` reads
  nothing else). While `vcod_common::collision::recorded` runs, every
  trace, position test, contents and water query grows a box by the
  volume it swept (start and end grown by the box; a wide capsule's by
  twice its largest half extent); off, a query reads one thread-local.
  The entry points are `trace_shape`, `position_walk`, `world_point_trace`,
  `point_contents`, `water_hit`, `model_box_trace` and `pusher_box_trace`.
  INFERRED (the code).
- `NavJob` and `graph_for` build through `nav::memo`: each `walk_with`
  (every gait of `walk`, `walk_to` and `walk_as`), `settle` and
  `beside_a_fall_that_hurts` takes the last memo's answer for its key (its
  inputs' bits) when no changed box, padded 2 units, meets the box it
  recorded, and runs and records otherwise. A memo serves the cache key
  without its links and placements, plus the map file's checksum, under
  the same rules and fall heights; a build under a game's own step
  (`with_step`) keeps none. The changed boxes come from
  `CollisionWorld::clip_state` then and now: per submodel its link, pose,
  entity number and contents, boxed where its prims spawned and where its
  pose has them; per instance its pose's box; the arithmetic and any world
  copy change everything. The graph code runs as in a full build. INFERRED
  (the code).
- VERIFIED (measured, test profile, 30 threads,
  `nav::memo::tests::a_rebuild_over_the_last_builds_walks_is_a_full_build`,
  2026-11-25): mp_foy's UO graph as a `bas` server builds it (the other
  gametypes' brushes and the rubble out), each rebuild equal to a
  from-scratch build in nodes, edges, perches, seeds and components. The
  first build: 4920 ms, 547 898 calls.

| change | nodes | rebuild ms | full build ms | calls reused / run |
|---|---|---|---|---|
| one base's walls deleted | 62409 | 548 | 4791 | 653 544 / 16 459 |
| a second base's walls deleted | 62372 | 619 | 4830 | 649 915 / 19 825 |
| that base's rubble parked as a vehicle's collmap | 62404 | 830 | 5475 | 662 799 / 36 545 |
| that vehicle moved 24 units | 62406 | 678 | 5468 | 682 986 / 16 410 |

  A call made twice in one build counts twice.
- Where a rebuild's half second goes, VERIFIED (measured, timers per pass,
  the first breach): the flood 276 ms, `link_leaps` 77 (its three-hop
  searches), `mark_risky` 65, `link_pockets` 38, `index_components` 21,
  the rest under 20 each. With walks alone memoized, `mark_risky` took
  654 ms (its `settle` and `beside_a_fall_that_hurts`) and the rebuild
  1.2 s. `perched` memoized as well left the flood at 276 ms against 277,
  so it is not.
- Memory, VERIFIED (measured): 68 bytes a call, sorted by key: mp_foy 37
  MB; UO mp_rhinevalley (146 186 nodes), the most, 2.09 million calls,
  142 MB; 1.1 mp_hurtgen 330 000, 22 MB. The cache keeps memos up to 256
  MB, the newest always (`MEMO_BYTES`). Rejected, measured on mp_foy: a
  hash table (63 MB, its slots grow by powers of two); keeping only calls
  of 32 queries or more (485 000 kept, rebuilds 0.83-0.98 s) or 128 or
  more (36 000 kept, 2.9-3.4 s).
- The gates, VERIFIED (measured, 2026-11-25, each alone, `heavy.sh`):
  `uo_bots_breach_bases_until_a_bas_round_ends` 81 s to 30 s,
  `four_shooting_uo_bots_end_a_bas_round` 87 to 38,
  `four_uo_bots_end_a_bas_round_without_shooting` 91 to 28; UO's `bots::
  bot_vehicles::` step 360-420 s to 120 s. `nav_census` at 1.1 and UO
  printed the same lines as on master 5ba0ed55e.
- The disk cache's graphs (`nav::disk` `encode`, the census's graphs: UO
  under `tdm`), VERIFIED (measured): mp_foy 3.88 MB, UO's largest
  mp_rhinevalley 9.16 MB, 1.1's largest mp_hurtgen 1.74 MB; all twelve
  1.1 maps 9.17 MB, all nineteen UO maps 38.35 MB, 47.5 MB together, each
  file a header carrying its key besides. One map keeps a file per
  gametype and per link and placement state it was built in, up to
  `MAX_FILES`.

### 2.5.2 mp_shipment's pocket runs, 2026-12-12

CoD4's mp_shipment, the smallest stock map, built slowest: `GAME=cod4
nav_build` in the dev profile took 29.3 s for 4818 nodes against 1.2 to
15.2 s for mp_killhouse, mp_cargoship, mp_crash and mp_creek. VERIFIED
(measured, 8 cores, shared machine).

- Where the time went, VERIFIED (measured, release, timer per pass,
  temporary, load about 7): `link_pockets` 15.6 of 16.7 s (94%); the
  flood from the spawns 0.25 s, the flood from the ladders' ends 0.27,
  `drop_shaky_walks` 0.16, `mark_risky` 0.16, every other pass under
  0.1.
- Why, VERIFIED (measured, node dumps): the flood from the spawns holds
  the arena, 1561 nodes inside x -733 to 704, y -610 to 739, mostly at z
  192. The map's one ladder box, (42.5, 918.6, 240) to (46.3, 934.5,
  320), lies north of it; the flood from its ends adds 3047 nodes round
  the arena, to x -1244 to 1187, y -1119 to 1248. That outer region is
  the largest strongly connected component, and the arena does not
  reach it, so `link_pockets` counts all 1564 arena nodes cut off and
  runs its 64 walks (32 headings, 2 reaches) out of every one. Each
  round the cut grows (1564, 1761, 1770 nodes) and every node of it was
  walked again: 100 096, 112 704 and 113 280 jobs, 4.7, 5.4 and 5.5 s.
- The fix: a pocket run's rest depends only on its node's spot and the
  world, and no round moves either (nodes are never moved once added),
  so `link_pockets` keeps each node's 64 rests and a later round walks
  only the nodes new to the cut: 100 096, 12 608 and 576 jobs. The
  rounds read the rests in the order a full pass would. INFERRED (the
  code). The graphs are identical: the `nav_build` digest and an FNV-1a
  hash over `nav::disk`'s whole encoding (nodes, edges, every edge flag,
  aims, landings, perches, seeds, columns, ladder boxes) matched master
  0115b9eea on CoD4 mp_shipment, mp_crossfire, mp_backlot, mp_creek and
  mp_killhouse, 1.1 mp_powcamp and mp_rocket, and UO mp_streets and
  mp_arnhem. VERIFIED (measured).

Release `GAME=cod4 nav_build`, ms, three runs of each binary alternated,
load average 7.3 to 12.4 (other builds), 8 cores (`heavy.sh`); each
VERIFIED (measured):

| map | nodes | master 0115b9eea | cached rests |
|---|---|---|---|
| mp_shipment | 4818 | 12864, 12877, 12924 | 5273, 5281, 5275 |
| mp_crossfire | 12313 | 3997, 3981, 3953 | 3993, 4055, 4015 |
| mp_backlot | 10748 | 2834, 2829, 2803 | 2775, 2731, 2752 |
| mp_creek | 8173 | 6737, 6718, 6655 | 6716, 6683, 6673 |
| mp_killhouse | 3302 | 540, 532, 531 | 527, 538, 526 |

UO's pocket maps gain too (one run each, load 5 to 8): mp_streets 2604
to 2367 ms, mp_arnhem 3217 to 2747. VERIFIED (measured).

After the fix mp_shipment's `link_pockets` is 4.3 of 5.3 s (83%), nearly
all of it the first round's 100 096 walks; the floods 0.48 s,
`drop_shaky_walks` 0.13, `mark_risky` 0.13. VERIFIED (measured, the same
timers). Tried for the rest and not kept, since each moves the graph
(VERIFIED, measured, release mp_shipment):

- Pocket runs only out of nodes with fewer than 8 edges, the cut's rim:
  `link_pockets` 4.3 to 2.3 s, the build 5.3 to 3.2 s; 4805 nodes and
  34 703 edges against 4818 and 35 271, the map's one crouched jump gone.
- The main component taken as the one holding the most seeds: the outer
  region is cut off instead and walked, `link_pockets` 3.6 s, 5308 nodes.
- No flood from the ladder's ends: 2 arena nodes are cut off, their
  pocket runs reach the outer region and flood it, and the build is
  back to the same shape (4820 nodes, `link_pockets` 4.75 s).

### 2.6 Other rules: 1.5 and United Offensive

Until 2026-10-14 every walk ran a body built by `PlayerState::spawn`,
whose `rules` is 1.1's, so a 1.5 or UO server's bots, which move by the
server's own rules (`MoveRules::for_protocol`), followed a graph proven
under 1.1's. Now:

- Every walk's body comes from `nav::body`, which takes the rules
  `nav::with_rules` set on the thread. `NavGraph::build` takes the rules
  and sets them; `par_map` hands them to its workers; `NavJob::start`
  builds under the server's; `engine::tick` runs the bots' pass
  under them, so the follower's re-proofs (`edge_holds`, `flings`,
  `runs_off`, the crease test) walk the same pmove. The graph cache keys
  on the rules. `NavGraph::rules` records them.
- 1.5's and UO's jump penalty (`cod15-movement.md` 2) cuts a jump inside
  1.8 s of the last landing to as little as 15.6 units, where every jump
  edge was proved with the full 39. A bot on a jump edge, or at a leap's
  foot, waits until it has run out as well as the 500 ms cooldown
  (`nav::jump_ready`, `nav::follower::tests::a_jump_edge_waits_out_the_jump_penalty`).
  INFERRED from the formula; not measured on a bot.
- UO's vehicle maps filled the old 60 000-node cap before the flood
  reached their far ends. VERIFIED (measured, `nav_build`, UO rules):
  with the cap at 400 000, `mp_italy` fills 77 171 nodes and its spawns
  in one component go 305 to 361, `mp_rhinevalley` 145 710 and 107 to
  344, `mp_foy` and `mp_kursk` 62 126 and 65 367, `mp_ponyri` 59 089
  (under the old cap already). The cap is 200 000 now, and A* gives up
  past the graph's node count where that is more than 40 000 (no 1.1
  map comes near either).
- The same eleven pakuo maps built under 1.1's rules and UO's (VERIFIED,
  measured, `nav_build` `UO=1 RULES=1.1` against `UO=1`, the old cap):
  node and edge counts within 0.7%, spawns in one component equal on all
  eleven, leaps more under UO's on ten (`mp_berlin` 140 to 262,
  `mp_rhinevalley` 51 to 248, `mp_ponyri` 38 to 61) and equal on
  `mp_cassino` (10 to 11). INFERRED: 1.5's step and ground snap
  (`cod15-movement.md` 5) land more of the leap walks.

CoD2's graph is walked under 1.5's rules too (`bots::cod2::GRAPH_RULES`),
though its bots move by CoD2's pmove. A game can hand the walks a step of
its own: `nav::WalkStep`, set on the thread by `nav::with_step` beside the
rules, handed to `par_map`'s workers, passed to the build by
`NavJob::start_with` and kept in `NavGraph::step`; the cache keys on it,
and `NavGraph::moving` sets both. A walk carries the step's own state
between cmds in `Sim` (`nav::WalkCarry`). CoD1 sets none, and its walks
step as before (bot-combat.md 16, every CoD1 and UO gate byte-identical).
CoD2's step (`bots::cod2::Cod2Walk`) moved its graphs by under 1% and its
bots stalled more, so it is off (bot-combat.md 16). Until 2026-10-24
CoD2's bots' pass ran outside any `with_rules`, so the follower's walks
for a CoD2 bot (`Follower::rest_jump_fails` and the re-proofs) stepped
under 1.1's rules. `Cod2Server::step_bots` now runs the driver under its
graph's `NavGraph::moving` (`GRAPH_RULES` while the graph builds), and
the body the follower reads (`bots::bridge::follower_body`) carries CoD2's jump
penalty (`pm_flags` 0x80000 with `pm_time`, 1.5's 0x2000 under the
graph's rules), so `nav::jump_ready` waits it out (bot-combat.md 17).

United Offensive's census. The first eleven maps are `pakuo00`/`pakuo01`,
the last eight the map pack (`uomappack00`). "Reach it" counts the spawns
whose node reaches the component holding the most spawns
(`NavGraph::spawn_census`): a UO base's spawns mostly stand behind a drop
out of it (mp_cassino's allied base at (192, 1072, 8), 36 spawns of three
classes, reaches the town and is never reached back), which a bot spawned
there leaves by and never needs again. Nodes, edges, ms and leaps are the
2026-10-14 build (VERIFIED, measured, release `nav_build` `UO=1`, `COD_DIR`
at the stock 1.5 `main/` with UO's `uo/`, ms rough under load); the spawn
columns are today's floors in `tests/nav_census.rs` (`UO_FLOORS`), after
the fixes below.

| map | spacing | nodes | edges | ms | in one component | reach it | spawns | leaps |
|---|---|---|---|---|---|---|---|---|
| mp_arnhem | 48 | 7640 | 49915 | 511 | 265 | 332 | 332 | 19 |
| mp_berlin | 48 | 17679 | 123026 | 1833 | 202 | 303 | 303 | 262 |
| mp_cassino | 48 | 8558 | 57393 | 707 | 94 | 180 | 180 | 11 |
| mp_foy | 48 | 62126 | 470101 | 7924 | 386 | 391 | 391 | 178 |
| mp_italy | 48 | 77171 | 590070 | 6130 | 371 | 371 | 371 | 192 |
| mp_kharkov | 48 | 40855 | 297995 | 4649 | 187 | 402 | 402 | 98 |
| mp_kursk | 48 | 65367 | 495439 | 5856 | 273 | 282 | 282 | 95 |
| mp_ponyri | 48 | 59089 | 447994 | 3605 | 265 | 272 | 273 | 61 |
| mp_rhinevalley | 48 | 145710 | 1107889 | 14672 | 362 | 386 | 386 | 737 |
| mp_sicily | 48 | 24301 | 177922 | 2227 | 236 | 241 | 241 | 44 |
| mp_uo_stanjel | 48 | 8762 | 62052 | 724 | 366 | 380 | 380 | 61 |
| mp_peaks | 48 | 8570 | 55656 | 1810 | 113 | 128 | 128 | 170 |
| mp_streets | 32 | 8087 | 53523 | 635 | 180 | 226 | 226 | 23 |
| mp_uo_carentan | 32 | 10227 | 72789 | 755 | 285 | 285 | 285 | 11 |
| mp_uo_dawnville | 48 | 7666 | 52863 | 767 | 195 | 249 | 249 | 5 |
| mp_uo_depot | 32 | 15655 | 109243 | 1638 | 275 | 351 | 351 | 184 |
| mp_uo_harbor | 32 | 7842 | 54432 | 442 | 113 | 292 | 292 | 20 |
| mp_uo_hurtgen | 48 | 27484 | 207848 | 2785 | 282 | 286 | 286 | 522 |
| mp_uo_powcamp | 48 | 6440 | 44020 | 333 | 226 | 258 | 258 | 2 |

The 2026-10-14 build's spawn counts (in one component / reach it), where
they differ: mp_arnhem 231 / 287, mp_cassino 94 / 168, mp_foy 317 / 341,
mp_kursk 258 / 270, mp_ponyri 219 / 242, mp_sicily 236 / 238,
mp_uo_stanjel 366 / 378, mp_peaks 113 / 126, mp_streets 180 / 197,
mp_uo_dawnville 189 / 243, mp_uo_powcamp 226 / 254, mp_uo_hurtgen 281 /
282.

- `mp_berlin`'s 303 went to 301 with 1.5's and UO's stored velocity tail
  (`cod15-movement.md` 7) and came back with the bobbing jump ("Jumps"
  above). VERIFIED (measured 2026-10-17, release census): the two spawns
  at (-483, 4415, 743) and (-667, 4414, 743) sit on a roof whose one way
  out is a 149-unit drop from (-624, 4180.6, 768) into the roof gutter.
  Under the old tail the slope node landed at (-675.2, 4134.9, 619.3) and
  a run from it happened to reach the ledge at (-723, 4078, 650); under
  the stored one it lands at (-673.7, 4131.1, 616.1) and every run out
  bobs under the gutter's face, so only the edge west along the gutter
  proved. The bobbing jump proves the way onto the ledge from both nodes.
  The same change joins one more spawn on `mp_uo_hurtgen` (281 to 282 in
  one component, in brackets in the table); 1.1's census and the other
  UO maps are unchanged.
- `mp_ponyri`'s 242 read 240 after the UO vehicles merge (a7b99cd6),
  before the later fixes took it to 272. VERIFIED (measured 2026-10-15, release, the
  census's own build without the rubble unlink): 59 089 nodes, 447 994
  edges, 242 reach at a7b99cd6^1; 59 128, 448 203 and 240 at a7b99cd6
  and on master. The merge put UO's vehicle-only clip brushes (contents
  0x200, `CONTENTS_VEHICLE_CLIP`) in the collision world; no player
  trace's mask meets them. Their brush rows alone change nothing (242
  with them listed and their bounds in the submodel spans, but kept out
  of the BVH); their prims in the BVH give 240. So the move is the tree's
  shape: which brush a leaf walk meets first decides a tie at a brush
  seam and the `fraction <= 0` early stop, which order a startsolid
  is found in. INFERRED, from those two runs. The player's world is the
  same either way, and the number is not more or less retail than 242,
  whose order is its own BSP's. `nav::ladders` reads brushes without a
  mask, but filtering it to brushes a player clips still gives 240.

- A UO map's spawn points are its gametypes' together: `mp_uo_spawn_*`,
  `mp_gmi_bas_*`, `mp_gmi_ctf_*` beside 1.1's classes (VERIFIED, the
  entity lumps), all matched by `nav::spawn_points`.
- `tests/nav_census.rs`'s `every_uo_maps_spawns_reach_the_fight` holds
  both columns as floors, on the graph a tdm server builds: the other
  gametypes' script brush models unlinked as `_gameobjects` deletes them.
  With every one linked, mp_peaks' dom and ctf one-way spawn walls (26
  `cliponeway` patches each, owned by `*5` and `*6`) cut its component to
  87; with tdm's unlinks `mp_rhinevalley` reaches 383, the `bas` rubble
  out (VERIFIED, measured 2026-10-16). In the test profile it takes 14 minutes and
  8 000 s of CPU (VERIFIED, measured); it returns at once without a UO
  install, so the 1.1 census costs what it did.
- Walled-in spawns (2026-10-17). `nav_build`'s `LOST=1` lists the spawns
  whose node does not reach the census's main component (`GAMETYPE=tdm`
  builds the census's graph). On master c3d1e90b mp_cassino lost 12,
  mp_streets 29 and mp_uo_dawnville none (its floor of 243 was stale).
  Each was a small cluster of nodes no walk left, and each had one of
  two causes:
  - A fall deeper than the walk allowed. VERIFIED (measured, point
    traces and a traced walk): mp_cassino's allied upper floor
    (146..193, 1008..1296, 208), 6 spawns of `mp_uo_spawn_allies`, sd
    and re, leaves only by a window sill at 240.1 on its west wall
    (x 140..162, y 1047..1257); the walk jumps onto the sill and walks
    off it into the street at 0.1, a 240-unit fall, and the walk gave up
    past 200. VERIFIED (the binaries): `bg_fallDamageMinHeight` is 256
    in 1.1d's `gameCvarTable` and in UO's (`game.mp.uo.i386.so`
    `tools/re/dump_cvars.py` rows 103 and 104, 256 and 480, flags
    0x208), and `PM_CrashLand` measures the fall from where the body's
    rise ends (`pmove::crash_land`, the height out of the landing's
    speed). A walk now gives up at a fall of 250 from the highest point
    since it last stood (`nav::max_drop`), measured on the landing tick
    too, where the old test read only the ticks in the air. The
    follower's walks again from a bot's own pace keep the old test, a
    fall past 200 under where the body last stood read in the air
    (`nav::paced_drop`): at 250 the back down onto mp_ship's ledge 211
    under the deck node (3647, -352.9, 611.1) lands at the 190 a bot came
    along the deck with, and a bot that did fell past it (section 3),
    so a bot moving onto a drop that deep is still held to take it from
    rest. Gains
    (`nav_build` `UO=1 GAMETYPE=tdm`, reach it): mp_cassino 162 to 174,
    mp_berlin 299 to 303, mp_kharkov 400 to 402; mp_ship gains about
    400 nodes of drops and keeps its 112.
  - A way out through a gap off every lattice line. The flood aims at
    column centres, and a window whose standing room lies between two
    lattice lines is never walked through. VERIFIED (measured, player
    hull sweeps): mp_streets' allied rooms at (-360..-160,
    -7068..-6788, 8), 14 spawns (`mp_teamdeathmatch_spawn`,
    `mp_deathmatch_spawn`, `mp_uo_spawn_allies_secondary`, sd and re),
    leave only by a window in the east wall at x -160 whose sill stands
    at 36; a standing body fits in it with its feet within 2 units of
    38 and 16 units across, about y -6862, between the lattice lines at
    -6848 and -6880. `NavGraph::link_pockets` now runs every node that
    reaches no node of the largest strongly connected component in 32
    headings, 48 and 80 units out; a rest on a floor no node holds that
    the run aimed at the rest itself also reaches becomes a node and
    floods on, and a rest on another node's floor is walked again node
    to node. It repeats up to three times. Gains (reach it, the census):
    mp_streets 197 to 210, mp_arnhem 287 to 332, mp_foy 383 to 391,
    mp_kursk 270 to 282, mp_rhinevalley 383 to 386, mp_sicily 238 to
    241, mp_uo_stanjel 378 to 380, mp_peaks 126 to 128, mp_uo_hurtgen
    282 to 286, mp_uo_powcamp 254 to 258; in one component mp_arnhem
    253 to 265, mp_foy 379 to 386, mp_kursk 270 to 273, mp_rhinevalley
    359 to 362. The 1.1 census does not move (mp_depot's 158 holds with
    both changes switched off; its floor of 154 was stale).
  `bots.rs`'s `uo_bots_leave_their_walled_in_spawns` places a bot in the
  cassino floor and the streets rooms; each leaves within 30 s.
  `link_pockets` runs after `link_back`, `link_leaps`, `reprove_jumps`
  and the mantle probe, so its nodes and the jump edges its walks and
  floods prove get none of them: no edge on its floors is walked back,
  no leap tried, no mantle probed, and no jump walked again as a bot
  (`as_a_bot`). Jump edges it adds, of the graph's (`nav_build`,
  `GAMETYPE=tdm`, 2026-11-19): 1.1 mp_powcamp 27 of 595, mp_rocket 15
  of 566, mp_hurtgen 8 of 1042, mp_chateau 7 of 2319, the other eight
  none; UO mp_streets 200 of 1757, mp_arnhem 198 of 1080, mp_foy 94 of
  2715, mp_rhinevalley 71 of 4173, mp_uo_stanjel 51 of 1168, mp_peaks
  47 of 1632, mp_uo_powcamp 33, mp_powcamp 31, mp_sicily 29, mp_rocket
  16, mp_uo_hurtgen 10, mp_hurtgen 9, mp_chateau 8, mp_ponyri 7,
  mp_berlin 5, mp_cassino 4. VERIFIED (counted in the build). Running the
  late passes over them would move the census; not done.
- Crouched jumps (2026-10-17). Three rooms still held 22 spawns after
  the two fixes above, each walled in by a window whose sill is a jump
  up and whose lintel stops a standing body's rise. VERIFIED (measured,
  player hull sweeps, standing 70 and crouched 50):
  - mp_cassino's axis room (5256..5576, -1708..-1272, 128), 6 spawns
    (`mp_uo_spawn_axis`, sd and re): two windows in its south-west
    wall, sills at 160.
  - mp_streets' axis room (290..570, -6900..-6570, 101), 11 spawns:
    the west sills at 127. One window there, (292, -6660), is closed
    by patch 391 against a body inside, which a sweep from outside
    passes through (not looked into).
  - mp_streets' room at (450..710, -3420..-3078, -24), 5 spawns: its
    south window at (536, -3424), sill 0.
  What retail does at the wall under each window. VERIFIED (retail UO
  1.51b, `client-probes/probe_crouchjump` and `--probe-crouchjump`,
  twelve captures in `crates/server/tests/fixtures/playerstate/
  *-crouchjump-*.txt`): run at the wall, jump, and hold crouch from
  the cmd after the jump's for a second, or don't (`-stand`). At 8 ms
  cmds all six runs get onto the sill and out: the standing body's rise
  stops under the lintel (mp_cassino: z 143.8 at ct 21991, `velocity[2]`
  -13), and the step up has it on the sill at 160.125 by the next snapshot.
  At 50 ms cmds, a bot's frame, the three standing runs fall back to
  the floor (mp_cassino: peak 167.1, back at 128.125) and the three
  crouched ones get out. `moves_ab.rs`'s
  `the_predictor_replays_uo_jumps_through_low_windows` replays all
  twelve under UO's rules with no field off.
  - `Gait::CrouchJump`: the forward walk with its jump's room read at
    the crouched height (`jump_clear`), and crouch, with `upmove` -127
    as a retail client sends it, held from the cmd after the jump's
    (`PM_CheckJump` refuses a crouched body) until the body is on the
    ground again. `NavGraph::link_pockets` tries it on every run of a
    cut-off node that arrives no other way, and on the node-to-node
    walk again; an edge it proves is flagged `Edge::crouched`
    (and `Edge::jump`). A crouched rest where a standing body does not fit
    is no node (`stands`): every walk on from a node starts standing.
    The rest on each of these sills holds a standing body.
  - A bot on a crouched jump edge (`BotView::crouch_jump`,
    `Follower::crouch_jumping`) jumps on the jump edges' cue and holds
    crouch the same way; `Follower::edge_holds` walks it again in the
    same gait.
  - Gains (release `nav_build` `UO=1 GAMETYPE=tdm`, reach it): mp_cassino
    174 to 180 (4 crouched jump edges), mp_streets 210 to 226 (53). No
    other UO map and no 1.1 map moves. `bots.rs`'s
    `uo_bots_leave_their_walled_in_spawns` places a bot in each of the
    three rooms; each leaves within 30 s, and none does with the crouch
    taken off the bot.
  - The captures also showed the client's predictor dropping a `pm_time`
    that 1.5's penalty left running without its flag
    (`cod15-movement.md` 2).

The sprint. A UO bot holds `+sprint` (`buttons` 0x8) while following its
path on the ground with no enemy in sight, keys straight ahead, and
`Follower::straight_run` at least 400 units: the path's nodes from the
body on, while each stays within 16 of the line from the body to the
last, rises or falls under a stair's 18 a step, and leaves by no jump,
leap or risky edge (40 nodes at most). It starts only with the fatigue
bar at half or more, holds on while the engine keeps the flag up, and
lets go 160 short of the straight's end. The sprint leaves the weapon's
`moveSpeedScale` out (`coduo-movement.md` 3), so it runs at 304 and the
keys are not cut to the graph's pace; the graph's walks ran at 190, so
the sprint is kept off turns and drops it never proved
(`bots::walk::tests::a_uo_bot_sprints_a_long_straight_leg`,
`nav::follower::tests::the_straight_run_stops_at_a_turn_a_rise_and_a_jump`).

VERIFIED (measured, release `ship_stalls` `UO=1`, `tdm`, 6 bots shooting
off, 2400 ticks, seeds 1 to 31 odd): sprinting bot-ticks, stalled
bot-ticks and falls, with the sprint and without it on the UO graph, and
the 1.1 graph without it (what master did):

| map | sprinting | stalled sprint / no sprint / 1.1 graph | falls |
|---|---|---|---|
| mp_cassino | 26 672 | 19 / 14 / 0 | 0 / 0 / 0 |
| mp_foy | 41 518 | 0 / 0 / 0 | 0 / 0 / 0 |
| mp_italy | 41 391 | 0 / 0 / 0 | 0 / 0 / 0 |
| mp_uo_stanjel | 23 678 | 1 840 / 685 / 0 | 1 / 0 / 1 |

Sprinting is 11 to 22% of the bot-ticks, against the 27% a full bar's 3 s
of sprint and 8 s of refill allow. `mp_uo_stanjel`'s stalls are one spot:
the stair down from (720, 244, 254) to (670, 233, 222), whose edge the
flood proved and a floor-bound walk from the node does not (blocked by a
wall west of (711, 235, 246) under both rules). It is neither the UO
graph's doing nor the sprint's: over seeds 33 to 95 odd the 1.1 graph
stalled 1 230 bot-ticks, all but one spell of them there (seed 41), the
UO graph 0 without the sprint and 431 with it (VERIFIED, measured);
which seeds send a bot down that stair is chance.

The stair turns there (VERIFIED, the brushes): the upper flight runs
south along x 696 to 736 down to a landing at z 238 over y 208 to 248,
the lower one west from x 696, and the newel between them is the
brush x 688 to 696, y 248 to 296. A body coming off the upper flight at
(711, 236, 246) presses the newel's corner with the 2 units of its
radius past y 248, and the run at (670, 233, 222), 1 unit south of the
line it slides along, slides it south slower every tick, never the last
unit (VERIFIED, `ship_stalls` `TRACE=4:1000:1060`, seed 13: y 240.7 to
234.2 over 17 ticks, then the unstick spell). `unpin_yaw` would have
turned it 10 degrees south, but it took only a waypoint within a step of
the body's height, and this one is 24 down. It now also takes one off
the body's floor up to a step plus 0.75 a unit across (a stair's 32 in
48 and some), and its runs stay on the ground between a step below the
lower of the two floors and a step above the higher. VERIFIED (measured,
2026-10-15, same runs, seeds 1 to 63 odd): `mp_uo_stanjel` 0 stalled
bot-ticks (seed 13 had 1 561), 2 falls (seeds 43 and 49, elsewhere on
the map, no death).

VERIFIED (measured, release `ship_stalls` `UO=1`, `tdm`, 6 bots shooting
off, 2400 ticks, master 447d904f and 47171373 alike, sprint on): over
seeds 1 to 31 odd, sprinting / stalled / falls `mp_cassino` 27 959 / 6 /
0, `mp_foy` 41 178 / 10 / 0, `mp_italy` 41 201 / 0 / 0, `mp_uo_stanjel`
20 793 / 0 / 1; over 1 to 63 odd, stalled / falls 29 / 2, 768 / 0, 0 / 0
and 13 / 2. `mp_foy`'s 768 are seed 51's one spell (751): a bot in the
hollow at (4635, -2241, -12) jumps for the edge to (4604, -2199, 18)
from (4601, -2213, -14), 14 units short of the top node and 32 under it,
peaks at 25 against the lip with no ground gained, lands back, and
replans to the foot node and back for about 1 000 ticks (`TRACE=2`,
ticks 1040 to 2000). Not looked into further.

The hollow on master ee4c0d0b (VERIFIED, measured, ours, release, UO
rules, `ship_stalls` `UO=1 MAP=mp_foy GAMETYPE=tdm TICKS=2400`): seed 51
stalls 0 bot-ticks and seeds 1 to 63 odd 20 (seeds 13 and 49, elsewhere
on the map); no run puts a bot in the hollow. The graph no longer has
the edge out: `nav_build` (`UO=1 GAMETYPE=tdm`, digest
2a7ea2623d0acc4a) gives the hollow five nodes, (4584, -2236, -17),
(4608, -2214, -14), (4612, -2234, -15), (4648, -2235, -11) and (4652,
-2208, -13), a component of their own that four rim nodes drop into
((4608, -2158, 36), (4656, -2159, 46), (4659, -2258, 25), (4656, -2206,
44)) and that has no edge out; the lowest rim stands 38 over the floor,
a unit under `JUMP_HEIGHT`. A bot placed in it roams only its own five
nodes (`NavGraph::roam_pool`: the largest component it reaches is its
own) and paced there all 600 ticks of three seeds. So the jump from 14
units short is no longer reachable; what is left is the pit. A bot
whose nearest node on its floor reaches no node of the largest
component (`NavGraph::pit`) is now `BotView::stranded`, as on a dead
end, and types `kill` after `STRAND_TICKS` (`tests/bots.rs`
`a_bot_in_mp_foys_hollow_kills_itself`). INFERRED: a room behind a
gametype's walls reads as a pit until the rebuild over their removal
lands (`nav_build` without `GAMETYPE` leaves ten of mp_foy's 391
spawns and ten of mp_italy's 371 reaching no node of the largest
component; with `GAMETYPE=tdm` all of mp_foy's reach it), so the rule
waits for a graph over the script's current brush links
(`Server::nav_settled`). Nor is a component a pit when a spawn that is
cut off too reaches it: a bot spawned there would kill itself over and
over. On mp_italy's `bas` (four shooting bots, seed 5) the allied
bunker spawns round (6682, -2624, -706) reach no node of the largest
component on the settled graph, nor does the charge room at z -898
under them (VERIFIED, measured, ours, `BAS_TRACE`): with the rule
counting them as pits, the allied defender spawned there, walked down
to keep the charge room and typed `kill` three times between ticks 7100
and 7800 (round over at 11679, against 12959 with no pit rule). With the
spawn test the rule never fires on that run, which ends on 12959.
mp_dawnville's spawns 38 and 74 ((-652, -17194, 56) and (-648, -17088,
80)) reach no node of it on 1.1 and UO alike, so they are no pit
either. The allied bunker's way out was its base's two ladders, which
the build read only off model 0 (section 2, "Ladders"); since
2026-10-19 its spawns reach the largest component.

## 3. Following

**Current numbers.** The latest `ship_stalls` run per map (`dm`, 6 bots,
4000 ticks, shoot off, release, 1.1, `VCOD_BOT_THREADS=1`); a round that
re-measures updates its row. VERIFIED (measured, vcod-server).

| Map | Seeds | Master | Stalled / falls / deaths | Given up | Section |
|---|---|---|---|---|---|
| `mp_ship` | 1-1535 odd | c65001bfe | 178 / 2 / 1 | 2 142 | 3.12 |
| `mp_depot` | 1-767 odd | c65001bfe | 0 / 3 / 0 | 384 | 3.12 |

The tick runs in four passes over the bots in slot order
(`bots::driver::step`, one driver over a game's `BotWorld`): every bot's
server commands first; then every bot's view (enemy refresh, view,
hearing, heal, sidestep, in that order per bot), every bot's cover look
and the objective roles over all of them; then per bot the retreat's cover, the hunt's
vantage, the goal, the seat, the follower below, the drop and lob probes
and `think`; then the replies, gamestates and cmds. The follower's rand
draws come off the bot's own generator, so a bot's walk depends on the
plan budget the bots before it in slot order spent that tick, not on
their draws. VERIFIED (`bot_match` and the `bots::` tests byte-identical
before and after the driver moved behind `BotWorld`, 2026-10-23).

CoD2's bots run the same driver in the same order. The route leaves out
what the trait's consts name: no yields, no crowd and no blocked nodes
(`YIELDS`), no plan round another body (`SHUNS_BODIES`, "Bodies in the
way" below), and none of the edge cues that step CoD1's pmove (lip, push
off, unpin; `PMOVE_PROBES`). Turned on, each made CoD2's bots stall
more (bot-combat.md 15). Between the route and the drop probe
`pre_think` walks a bot to a gun or a dropped gun. VERIFIED (`bot_match
DIGEST=100` over CoD2 tdm on three maps and dm on two, one 1.1 and one
UO run, byte-identical before and after CoD2 moved onto the driver,
2026-10-23). CoD2 used to hear its noises after the frame's objective
and gun reads, look up the hunt's vantage at the end of each view and
probe the lob before the goal; on CoD1's order its `bot_match` gates
(`DIGEST=250` included) stay byte-identical, once the noise pass reads
the level's clock: at the tick's top the frame's pass holds none, and a
smoke cloud aged against 0 was dropped the tick it burst. VERIFIED
(`bot_match` CoD2 tdm and dm gates, 2026-10-23).

The brain stays pure. Each tick the server asks `Bot::goal(&BotView)` for a
`Goal`: `Hold` (dead, spectating, mid-throw), `To(point)` (the enemy it sees,
else a spot it remembers or heard, section 4), `Roam`, or `Away(threat)`
(the hunted side of `bel`, `bot-objectives.md` section 5). A per-bot `nav::Follower` turns that into `BotView::waypoint`:

- A* (Euclidean cost and heuristic) from the node nearest the bot to the node
  nearest the goal. The bots of a tick share a budget of 4000 expanded
  nodes (`bots::driver::PLAN_BUDGET`). A search is resumable (`nav::Search`): each
  tick a follower's search runs at most 2000 of what is left
  (`PLAN_SLICE`), the bot wanders while it is unfinished, and the search
  resumes next tick where it stopped. A plan searches round the avoided
  edges only when there are some, then without them if that fails.
  VERIFIED (measured, `mp_ship`, 8 bots, background build, release, load
  average 30-40 from other builds): the tick the graph lands ran two
  plans, 2.0 and 1.3 ms, against 13.5 and 11.2 ms when one plan could be
  three full searches.
- Before any search, the component table rules out a goal the start does
  not reach: per strongly connected component, a bitset of the components
  it reaches over the condensation's edges (`NavGraph::reaches`). The stock
  graphs have 1 to 13 components (VERIFIED, measured 2026-10-08: 1 on
  `mp_carentan` and `mp_brecourt`, 3 on `mp_hurtgen`, 13 on `mp_ship`), so
  the table is a few words. VERIFIED (measured, release, loaded machine,
  2026-10-08): on `mp_hurtgen` a search from the main component toward a
  14-node island expanded all 27 394 nodes it reaches in 5.5 ms, one tick
  over a tenth of the frame; with the table the follower's worst tick
  toward the same island was 0.8 ms, and its path came on the second
  tick. With 6 shooting bots on `mp_brecourt` `bel` for 90 s, the bots'
  waypoint pass never took more than 1.6 ms in a tick.
- A `Roam` (and an `Away` flight) picks its destination among the nodes
  of the largest component the start reaches, its own included
  (`NavGraph::roam_pool`). VERIFIED (measured 2026-10-12, `mp_depot`
  `dm`, the detector below, seeds 1-15 odd, traced): two spawns,
  (-2326, -1436, 35) and (-2596, -1437, 32), stand on a 25-node platform
  at z 27 (x -2621 to -2304, y -1497 to -1384) whose only ways off are
  drops to the floor at -32, a component of its own. Picking in the
  start's own component, a bot spawned there ran the platform's length
  back and forth for the whole run: 642 stalled bot-ticks over the 8
  seeds, nearly all of them there, against 37 after. A pick in any
  reached component would let a bot on the main one roam into a pit it
  never leaves; the largest is the main one wherever the start is in it.
  A pick of a perch (section 2) is passed over (2026-10-13f, below:
  `nav::graph::tests::a_roam_never_ends_over_a_fall_that_kills`).
- A `To` point is re-planned only once it moves 128 units off the planned
  destination; at the end of the path the bot heads at the point itself.
  A point the graph does not reach is planned for as far as it goes: the
  path ends at the reachable node nearest it (`NavGraph::path_toward`; the
  component table picks the candidates, so finding it costs no search),
  and the bot heads at the point from there. Heading at the point off the graph
  can drop the body a floor; 48 units below where the path ended, the
  point is planned for again. VERIFIED (measured, `mp_depot` `re`, 2 bots,
  seed 7): before, the attacker climbed to the documents' floor, walked
  off its edge at them, and spent the rest of the round walking at them
  from the floor below.
- A waypoint is passed within 24 units horizontally, or once the bot is nearer
  the next node than the waypoint is, either only from 48 units above it to
  a step (18) below it: a ladder's head stands right above its foot, and
  from the rungs under the lip the next node is no way on. A node the next
  edge drops more than a step from is passed only within 8 of its height,
  a jump's top within 15: the drop was proved from the node, not from beside
  or under it. A jump's top is never passed by being nearer the next node:
  a body still in the air beside the top is that too, and falls back to
  the foot. A jump's top, and a node more than a step below the body, are
  passed only on the ground, and on a ladder a node below only from a step
  over its floor (2026-10-11, below). A pass also runs the walk on from
  where the body stands, onto the next node's floor, at the body's own
  velocity, not the graph walk's running start straight at the target
  (`Follower::edge_holds`; not on a climb steeper than a jump, nor from
  more than 8 under the waypoint's height, as on a ladder under its
  head): the graph proved the edge from the node, and a body up to 24
  units off it, or standing on a lip over its floor, or coming onto it at
  another heading, can meet what the node's walk did not. A drop deeper
  than a jump is walked on too when the graph's forward walk ran off it
  (`Follower::runs_off`; a drop that walk misses was backed down, and is
  taken as proved), and the bot then runs off it rather than backing onto
  it (`BotView::run_off`, 2026-10-12, below). Where a miss of such a drop
  can hurt (`nav::a_miss_hurts`: a point 32 to 96 units out from 48 over
  the landing, in the open, with no floor within 256 under the landing)
  the run has to land from 2 units either side of the body across its
  pace too, unless the body stands within 12 of the node and, turned
  round with no key held, would coast off a lip anyway
  (`nav::coasts_off`, 16 ticks) (2026-10-18, below). A run on that is
  neither a jump nor down a step, comes down off the ground under where
  it set off and lands where a miss can hurt holds only if neither walk
  2 units aside falls deeper than a jump; a jump edge whose walk on from
  the body arrives without the jump is run without it (2026-10-20, "The
  crest run and the stringer's jump").
  Where that walk fails the bot heads on at the waypoint, and within 12
  units of it flat takes the edge out of its plans as a stuck one, unless
  the plan took the edge while it was out of its plans (no way round it):
  then it is taken as it is, or the bot would drop it again every tick and
  stand without a waypoint (2026-10-12, below), but from at rest on the
  node: the walk on is not run again there (2026-10-13d, below). A
  waypoint four grid
  steps away means the bot left the path: plan again. Forty ticks without
  closing on a waypoint, height counted with the flat distance so a climb
  closes in, drop the path, and the edge the bot was on stays out of its
  plans for 200 ticks (10 s); when no path goes round it, the plan takes it
  anyway. Stuck before the first node, the bot is left 20 ticks to its own
  unstick. On the ground more than 48 under its waypoint, with no ladder
  leading there, the bot fell off the path: it plans again at once, round
  the edge it fell off. On the ground more than a jump over its waypoint,
  within 24 of it flat and more than a jump under the edge's top, it
  landed partway down a drop and plans again too, the edge kept
  (2026-10-18b, below; a jump, not a step, since 2026-10-18d). On the
  ground off the rungs, it holds still for up to 60 ticks while its step
  toward the waypoint would close within two half-widths and 6 flat of
  a climber rising under it whose top is less than 48 under its feet,
  unless the waypoint is more than a jump down; and of two bodies
  pressed together on the ground (within two half-widths and 2 flat,
  a step in z), both slower than 20 units/s for 10 ticks and within
  48 of the waypoint, the one farther from it steps 24 back from the
  other for 20 ticks (2026-10-18d, below). On the ground on a run-off drop's top, the
  waypoint more than a jump under it and more than 24 off flat, slower
  than 20 units/s, where the forward walk from the body at its pace no
  longer lands, it plans round the edge (2026-10-18c, below). That plan starts not at the node nearest the body
  (`NavGraph::nearest`) but at the first of the 8 nearest by that score a
  walk from the body reaches on its floor without a jump
  (`NavGraph::nearest_walkable`): a body off the graph can stand where the
  nearest node is a wall away (2026-10-11, below). Where none of those
  arrives, the 8 nearest flat among the nodes more than a jump below the
  body get the same walk. Any plan from a body whose nearest node stands
  more than a step (18) off its height starts the same way
  (`NavGraph::off_floor`; 2026-10-12c, below), and so does the plan
  after one the body never closed on the first node of (the follower's
  stuck arm before its first node): VERIFIED (measured,
  `uo_bots_fight_and_sprint_in_tdm` `SEED=1` with `vc_bot_vehicles 0`,
  2026-10-21) an unstick spell left a bot in a slot on mp_cassino at
  (945, -775, 64) whose nearest node, (1008, -767, 64), stands across
  its east wall; every plan started there and the bot pressed at the
  wall from tick 1572 to the 12 s gate. With the walked start it plans
  from (912, -719, 64) and is out at tick 1722
  (`nav::follower::tests::a_plan_stuck_short_of_its_first_node_starts_at_a_walked_node`
  since 2026-11-28, 3.13). So does every plan whose nearest node the
  body's standing capsule, swept from a step over the feet, does not
  reach (`nav::probe::straight_sweep`, 3.13.1): the stuck arm sets the
  walked start for one plan only, and a new goal's plan started across
  the slot's wall again. A plan begun on a
  ladder starts at the nearest, by the same score, of the nodes a climb
  of more than a jump leaves from or leads to within two columns
  (`NavGraph::nearest_ladder_end`): the node nearest a body on the rungs
  can be a floor behind the climber's back, which a ladder move does not
  reach (2026-10-12, below). Such a plan's first node over the feet, the
  head, is passed only on the ground, like any climb's (2026-10-13d,
  below). When such a plan, or a parked one taken up again, starts at
  the ladder's foot or head and its next node is the ladder's other
  end, a body on the rungs between them within a node spacing of the
  foot heads straight for the other end: the start is behind it on the
  same ladder (`Follower::follow`; bot-combat.md 17.2). A bot jumps only on a
  jump edge, never toward its first node. VERIFIED (measured, `mp_depot`
  `re`, 2 bots, seed 7): with jumped walks counted, a bot that fell off
  the leap to the documents' crate into the gap at z 84 planned from the
  step node (-1822.1, -608, 116.1) 32 over it and stood under it for the
  rest of the run; for every plan, not only after a fall, the attacker
  never reached the documents in 60 s either.
- A ladder's ends are passed by their own rules (`Follower::rising`,
  `Follower::climbing`). Its head, the node a climb of more than a jump
  leads to, is passed only standing on the ground: from the rungs, or in
  the air over the lip, a body that turns for the next node lets go of the
  ladder. Its foot is passed only within 8 units (the walk-on proof's
  `ARRIVE`), never by being nearer the next node, unless the foot stands
  square in front of the rungs (`NavGraph::face_ahead`: inside the
  face's span along it, within 48 across); such a foot is passed within
  the usual 24. From a square foot the waypoint handed out is the point
  on the face straight ahead of the foot, at the head's height, until the
  body is within a step of the head's floor: the climb that found the
  head ran from the foot square into the face (`rung`), and a run at the
  head itself from a few units aside grabs the rungs at their edge. A foot
  off to the side is a flood walk that met the ladder, and keeps the
  heading at the head its walk proved.
- VERIFIED (measured, `mp_rocket` `sd`, 2 bots, shoot off, seed 1): an
  attacker guarding the planted bomb stood at the foot of the stairs down to
  it, on the graph's edge, and the defender behind him gave up and planned
  the same edge again for about 11 s; the defuse came 1110 ticks after the
  plant. Planning round the edge takes the diagonal past him after one 2 s
  stall, and the defuse comes 886 ticks after the plant. A body in the
  way is planned round after 4 ticks held up now ("Bodies in the way",
  below).

The brain runs at the waypoint, looks 45 degrees up when it is more than 48
units above or the body is on a ladder (`BotView::on_ladder`, `ps.on_ladder`),
and backs toward it facing away when it is more than 64 below or below at all
while on a ladder (a ladder or ledge below, the way the graph proved it),
creeping inside 24 units with its heading held, as the ladder pass's walks
did. Off a ladder, a drop the graph's forward walk ran off is run off
(`BotView::run_off`). On the rungs with the waypoint a floor behind the
climber, 8 or more units out from the face and from a jump under to a
step over the body, the bot pushes off: it jumps facing the face, which
`PM_CheckJump` reflects straight out, then holds the forward key facing
the same way until it lands (`nav::push_off`, `BotView::push_off`). Until
2026-10-19 it jumped facing out and braked on the back key, the same
flight, but `bg_ladder_yawcap` turns a view more than 100 degrees off the
rungs back onto the cap on the jump's frame and the jump with it
(cod11-mantle.md, "The ladder yaw cap"). It pushes off only where that flight, run on
a copy of the body, lands on the waypoint's floor within 64 units of it.
A ladder move climbs and strafes along the face but never steps off it,
so the jump is the only way onto such a floor, and the jump alone, run on
at the floor, overshoots it (2026-10-12b, below). On the ground the move
keys are cut by the held weapon's `moveSpeedScale` (`nav::paced_key`),
so a light weapon follows at the 190 units/s the graph's walks ran at,
not its own 215 to 228; the tick a jump goes in, the air and the rungs
keep the whole key, as the wish there takes no weapon scale (pmove
`wish_air`, `cmd_scale`). The probes that run the body's own move
(`lip_ahead`, `unpin_yaw`) hold the same key, and the follower's
`move_scale` is the weapon's cut to 1 (2026-10-13c, below). With no
waypoint while the next plan is searched for, a bot on the ground comes
to rest on the last waypoint it was handed, within 48 units flat and a
step of its height, for up to 40 ticks, as on a leap's foot
(`Follower::rest_point`); a follower resting on purpose (stuck before its
first node) still leaves the bot to wander. On the ground, slower
than 20 units/s and short of a waypoint on its floor (or up or down a
stair from it, since 2026-10-15: a step plus 0.75 a unit across), a bot
whose run straight at the waypoint closes less than 2 units in 4 ticks
takes the heading, of those 10 to 90 degrees either side every 10 and
the compass axes within 90, whose 4-tick run closes most and by 8 or
more, staying on the ground between the two floors and off hazards, and
holds it 4 ticks (`nav::unpin_yaw`, `BotView::unpin`); the stall count
waits for it. A bot that
has not left a 15-unit circle in ten ticks takes a random heading for 15 ticks
whether it has a waypoint or not, unless it closed on its waypoint by 2
units in them (across plus height, since 2026-10-13b); a spell's end
starts the ten ticks afresh. The circle is the farthest the body went in
the ten ticks (since 2026-10-13d; the window's two ends before). On a
ladder it climbs down instead, as it does
with no waypoint: the heading is nothing to a body on a ladder, and the
level view of a wander climbs at a third of the rate. A spell that starts
within 10 ticks of the rungs climbs down on them and holds still off
them, and so does a body in the air within 10 ticks of the rungs with no
waypoint; a body on or within 10 ticks of the rungs, within 24 units
under a waypoint less than a jump over its feet, is not stuck at all: a
climb bobbing under a ladder's top (`Bot::topping`, 2026-10-13d, below). A leap's foot is slowed
onto only within 48 units of its height and off a ladder; one at a ladder's
head is climbed to at the full rate first. VERIFIED (measured, `mp_ship`
`dm`, 6 bots, shoot off, seeds 1-4, 4000 ticks): before, a bot pushed up
under a spar on the deck ladder at x 3696 at z 808.875 for the rest of the
run, and bots took 60 s up the hold ladder at 0.4 units a tick, slowed
onto the leap's foot at its head. With both rules, seeds 1-4 had 7 to 59
stalled bot-ticks, none on a ladder (`tests/bots.rs`,
`bots_on_mp_ships_ladders_keep_climbing`).

On a ladder with the waypoint more than a step above, the climb faces
square into the face (`nav::climb_yaw`, off `ps.ladder_normal`) and
strafes along it, up to move key 64, toward the climb's line: the foot's
place along the face when the path came up from a square foot
(`Follower::climb_line`), else the middle of the rungs
(`NavGraph::ladder_middle`). Level with the waypoint it heads at it, so a
ledge beside the rungs is stepped onto facing it. Backing down the rungs
it faces square into the face as well and strafes toward the waypoint
along it: on a ladder only the strafe moves a body across the face, and
only one facing it (`ladder_move`, the right vector projected onto the
face's plane), so a body backing away from a waypoint along the face
stays where it grabbed.

A random heading is never one with a hazard 64 units along it
(`BotView::hazard_ahead`, one flag per 45-degree octant), nor, standing
on the ground off a ladder, one with a drop deeper than a jump (39) within
64 units before a wall (`BotView::drop_ahead`, `nav::drop_ahead`). The
probe sweeps the standing capsule a step up along the octant, then feels
for the floor every 16 units with the capsule, each floor against the one
before, so a stair down is no drop and a body overhanging a lip is held by
it. It also feels half way between (a point trace, the capsule only where
that finds no floor) and where the sweep stops short of a wall
(2026-10-13d), and, against a wall less than 45 degrees off the heading
within the first 16 units, along the slide
(`nav::probe::tests::a_drop_ahead_is_felt_along_a_wall_it_slides_on`). The server
runs the probe only on the ticks the brain can read it
(`Bot::reads_drops`: no waypoint, a spell, guard, or a stall window's last
tick with the body still in its circle), under 1% of bot-ticks
(2026-10-13f). A heading is picked first with no drop in its octant or
either neighbour (a heading into a wall slides along it), then with none
in its own octant, then off hazards alone. In the first two tiers a
heading whose octant pins the body on a wall within 4 units comes after
every open one (`BotView::wall_ahead`, `nav::wall_ahead`: the capsule
swept a step up, the wall less than 45 degrees off square): the drop
probe reads such a heading as no drop, though it goes nowhere. A
wandering bot picks again when a drop turns up in its heading's octant or
in its velocity's. Two cases take the drop anyway: a waypoint more than a
jump below (the path drops there), and a bot cornered, its third unstick
spell in a row starting within 96 units of the one before (without it, a
bot on the 8-unit rim at (4223, 345, 276) beside the deck 220 below paced
it for 2 248 bot-ticks; VERIFIED, measured). A cornered bot still shuns a
drop past `bg_fallDamageMinHeight` (256): the probe reports the depth.
Engaging an enemy overrides all of it. The deck test
(`bots_on_mp_ship_unstick_without_walking_off_the_deck`) counts a fall
only where the graph's way back is longer than twice the flat distance
plus 128.

A stall inside a spell picks a new heading without restarting the spell,
so the waypoint gets its turn when the spell ends
(`bots::walk::tests::a_pinned_spell_hands_back_to_the_waypoint`), and a
spell's end starts the stall window afresh
(`bots::walk::tests::a_spell_end_starts_the_stall_window_afresh`). Each spell
drops the held creep heading.

**The `mp_ship` stall log.**

The detector is `ship_stalls` (described after the log). A bot-tick counts
as stalled when every position of the bot over the 12 s before lies within
150 units of the first; "falls" are unstick spells that start on the
ground off a ladder and end 48 or more below. A run diverges from its
first changed waypoint, so a seed's count moves by chance as well as by
cause, and a 32-seed total by tens. Each round below traced its stalls
tick by tick (`TRACE=`), fixed the cause, and re-measured on the same
settings (`mp_ship` `dm`, 6 bots, shoot off, 4000 ticks, release, unless
noted). Every row VERIFIED (measured). The current numbers are the
table at the top of section 3.

- 2026-10-09, the hull beam: a flood edge merged onto the beam's slope
  edge at -47.875 under the top node (2172.9, 418.2, -31.875) led bots
  there. Node floors within 8 and the drop pass (section 2, "The flood"):
  seeds 1-15 odd 160 to 153 stalled, the beam area (x 2080-2280, y
  350-560) 93 to 4.
- 2026-10-09, three pass rules: the jump from the deck at 616 to a ledge
  at 652 by (3360, -90) passed its top in the air and fell back; a bot on
  a hull beam's edge ledge slid back off the slope; bots passed the mast
  ladder's head at 992 from 25 under it and let go of the rungs. A jump's
  top and a ladder's head are passed only from the ground; seeds 1-15
  odd 375 to 133, 17-31 odd 172 to 27.
- 2026-10-09, the ladders (`climb_yaw`, the climb's line, the head passed
  on the ground): the mast hatch (plate x 3711-3712, y 43-69, z 760-992)
  dropped bots down the shaft to 760; a flood foot at (3814, 33, 304) 20
  south of the rungs at x 3792 pinned the climb under the deck; the
  ladder at x 3353-3354, y 496-520 (head (3323, 481) south-west of foot
  (3370, 508)) grabbed at the edge y 495 and pinned at z 281.9 under a
  spar; a climb strafing to the mast's middle (y 56) landed where the walk
  west falls, hence the foot's line. Seeds 1-63 odd 210 to 50, 65-127 odd
  274 to 265; `mp_depot` seeds 1-11 176 to 106, `mp_pavlov` 117 to 47.
- 2026-10-09, drops shunned: before, a bot tipped off the ladder at
  (3280, -460) took the unstick heading off the deck's lip to the hull.
  Drops never taken (no cornered case): stalled 2 284 and 3 974 on two
  seed sets; shipped: 44 and 58 (from 138 and 28), falls 40 to 19.
  Trap: a cornered bot at the ladder at x 2206-2230 ran west off the floor
  at 216 to the hull at -64, 280 down; hence the 256 bound.
- 2026-10-09, perched heads (section 2, "Ladders"), the hull corridor and
  the slide probe: 514 to 463 stalled over seeds 1-191 odd; mast spells 16
  to 0, hull 6 to 0, hold 0 to 4. The hull corridor (seed 95): hull beam
  patches 104 and 106 along y -800, 22 high; patch 106's end stands at x
  3840 for y -802 but clears a body at y -805. The bot passed the node
  (3837.1, -804.9) 3 north of it and pinned on the beam's end at x
  3824.9; from there the walk arrives only by jumping, and
  `Follower::edge_holds` took any arrival as proof. A walk that needed a
  jump proves only a jump edge
  (`nav::follower::reprove::tests::an_edge_that_needs_a_jump_from_aside_does_not_hold`).
  The slide (seed 5): a bot at (6095.8, -303.9, 97.1) against brush 316
  (normal (-0.98, 0.21)) slid off a ledge 41 to the deck at 56; the probe
  due south read nothing, now 41.
- 2026-10-10, the hold ladder's head (seed 149): the head (4332, -87.1,
  615.1) stands on the ladder brush's lip (y -80 to -72) over the shaft
  (down to 56 from y -80 to -130), the floor at 600 round it. The next
  edge, the leap to the ledge (4322.3, -158.1, 641.1), arrives from the
  head node but falls from where the climb tipped the bot, (4333.2,
  -91.5); backing down, a second bot's box on the floor at (4347.7,
  -110.5, 600) slid the creep south-west at 0.35 a tick; the spell's
  heading went into the wall and, restarted every 10 ticks, never ended.
  Fixes: a ladder's head is no leap's foot (section 2, "Jumps"), headings
  into a wall rank last, the spell change. Seeds 1-383 odd 798 to 684,
  hold spells 4 to 0. Trap: without the spell change seed 55's bot at
  (3360.1, 496.1, 352.1) spent 175 ticks in one chained spell.
- 2026-10-11, four mechanisms: the ladder at x 3808 (y 59-67, z 340-556,
  seed 357), a climb met a bot coming down at z 511 and its spells walked
  it down the rungs because the stall window straddled each spell's turn
  (climb rate 2.67 a tick both ways), hence the window reset at a spell's
  end; the ledge at (3347, 250, 616) (seed 341), the bot passed the jump
  top in the air 14.9 under and 22.7 off it (`JUMP_PASS` bounds only the
  height), hence `a_jumps_top_is_passed_only_on_the_ground`; the hold
  ladder's floor at 304 (seed 11, 2 292 bot-ticks), a back down passed the
  node (4318.5, -96, 304.1) from 42 over it and hung 0.6 under the lip at
  x 4328.5 where the strafe projects to nothing, hence
  `a_node_below_the_rungs_is_passed_only_from_its_floor` and
  `a_back_down_slides_along_the_face_onto_a_floor_beside_the_ladder`; the
  lip at (5424, -187, 344) (seed 59), a bot overshot the shelf node
  (5383.6, -161.1, 396.1) onto a slope lip (brush 2194) over the stair
  (brush 790) and `nearest` planned from a node it could not reach, hence
  a node more than a step below passed only on the ground,
  `edge_holds` from over a node's floor,
  `a_follower_that_fell_off_its_path_plans_again` and
  `a_plan_starts_at_a_node_the_body_walks_to`
  (`NavGraph::nearest_walkable`). Seeds 1-383 odd 684 to 620 (falls 376
  to 338), 385-767 odd 493 to 567 (falls 342 to 264); the x 3808, ledge
  and shelf spells 9 / 7 / 3 to 2 / 0 / 6 and 1 / 4 / 2 to 0 / 0 / 4.
- 2026-10-12, the shelf slot, the corner and the rungs: the drop from the
  shelf node (5402.6, -160.2, 396.1) to (5404.9, -192, 204.1) falls
  through a slot between the stair's top and the shelf; the forward walk
  arrives from within 8 of the node, the backward and creep walks fall, so
  a bot backing onto it missed onto the stair. The pass now re-proves the
  drop at the body's velocity and holds the node while that fails, and a
  drop the forward walk ran off is run off
  (`a_drop_is_proved_again_at_the_pace_the_bot_comes_onto_it`). At the
  corner (5375.1, -193.1, 352.1), against brush 2194 (normal (0, -1, 0)),
  the edge to (5344.4, -156.1, 352.1) moves a body at rest 0.003 a tick;
  avoided with no way round, the plan took it again and the pass dropped
  it again every tick, so an edge planned while avoided is now taken as
  it is. On the ladder at x 3354 (seed 643) and at (3369, -379) (seed 275,
  803 bot-ticks) the nearest node was a floor behind the climber's back,
  hence `a_plan_from_the_rungs_starts_at_a_ladders_end`. Seeds 1-767 odd
  1 187 to 1 004 stalled, spells 87 to 67, shelf spells 10 to 0. The
  roam pool (above) took `mp_depot` seeds 1-15 odd 642 to 37. Trap,
  backed out: the walk on at the bot's own weapon scale, a drop's walk 2
  either side, and a slow onto a node whose walk fails at pace took
  stalled 559 to 2 907, nearly all at the ladder at (2150, -214).
- 2026-10-12b, the push-off, the unpin and the slope: at the ladder at
  (2150, -214) (foot (2160, -215, 56), head (2160, -156.1, 216), rungs
  facing north), a back down from the head hung at z 102.8, 1.3 under the
  floor at 104 to the south and 16 in front of it, a body that no ladder
  move takes off the rungs; the push-off jump lands on it
  (`a_push_off_lands_on_the_floor_behind_the_rungs`; point traces at x
  2146.5 find 56 under y -230 to -250 and -64 from y -260: the floor holds
  the capsule by an edge). At the corners at x 5375.1 ((5375.1, 321.1) and
  (5375.1, -193.1), brush 2100, normal (0, 1, 0)) a body at rest moves
  under 0.02 in 4 ticks at every heading 195-240 or 90-170 and 30 due west;
  the pinned bot now runs aside (`a_body_pinned_in_a_crease_runs_aside`,
  the compass axes added to the 10-degree steps, which missed at 179.7).
  VERIFIED (retail, `client-probes/probe_shipcrease` on `cod_lnxded` 1.1d,
  `probe_fall` client with `--probe-fall-walk`, 2026-10-18): from rest in
  the north corner retail runs free at yaw 200 and 225 to (5343.12,
  227.13) and at 140 to (5343.12, 332.87); in the south one it stays at x
  5375.1 at 140 and runs at 200 and 225 to (5343.12, -204.87). The north
  pin was ours only through the BVH's order (the capsule stops at fraction
  0 on brushes 2100 and 2101 at once); since the leaf walk names 2101
  (bsp-ibsp59-format.md, "The leaf walk") ours matches all six runs. The
  south crease is retail's. The slope: an unstick spell ran down the
  hull's slope (49 in 75, no 16-unit sample a jump under the one before)
  into a wedge at (3752.1, 413.7, 303.4), so a floor more than a jump
  under the body anywhere within the look reads as a drop
  (`a_drop_ahead_is_felt_down_a_steep_slope`). Seeds 1-767 odd 1 004 to
  409 stalled, spells 67 to 40, corner falls 116 to 1. `mp_depot` seeds
  1-63 odd 2 620 to 62.
- 2026-10-12c, mp_hurtgen's crease, mp_ship's boat: on `mp_hurtgen` (seed
  43, 3 730 bot-ticks in one run) a bot came to rest in the air at
  (436.8, 2824.3, -97.2) (ground normal z 0.684, under `MIN_WALK_NORMAL`),
  touching terrain triangle 25398 0.05 under its feet, partitions 1005 and
  1007 4 to either side and brush 1747 (`clip_nosight`) 4 north; no key
  moves it. VERIFIED (retail, `client-probes/probe_wedge` on `cod_lnxded`
  1.1d, `probe_fall` client, 2026-10-12): respawned at rest there retail
  settles at (436.77, 2824.30, -97.26) (ours 436.769, 2824.3, -97.261) and
  stays 2 s standing and 2 s holding forward at yaw 45; respawned 17
  above, or at (430, 2810.4, -87.5) or (416.7, 2799, -60), it slides in
  and stays; with a running start it leaves at yaw 45. The crease is
  retail's; a player there has `kill`. A bot held off the ground, off the
  rungs and unlinked within a unit of one spot for 100 ticks sends `kill`
  as a client command (`Bot::wedged`), once per 100 ticks, not on an `sd`
  or `re` level (`bot-objectives.md` section 3;
  `bots::walk::tests::a_body_held_in_the_air_asks_for_a_kill`, `tests/bots.rs`
  `a_bot_held_in_mp_hurtgens_crease_kills_itself`). The boat (seed 297):
  a spell ran a bot off the deck at (5209, -352, 375) into a dish of
  patches 122 and 124 (floor z 5 to 29) between x 4995 and 5350, y -440
  and -590, walled from the deck at 56, its way out over the south rim to
  -64; every plan started at a deck node beyond the wall. A plan from a
  body whose nearest node is more than a step off its height walks the
  nodes below too (`NavGraph::off_floor`,
  `a_body_in_a_pit_off_the_graph_plans_from_the_floor_over_its_rim`,
  `tests/bots.rs` `a_bot_in_mp_ships_boat_drops_out_over_its_rim`).
  `mp_ship` 409 to 466 over seeds 1-767 odd, inside the divergence;
  `mp_hurtgen` seeds 1-63 odd 3 730 to 0. Trap, backed out: a yield for
  any climber within 96 on an edge rising or falling more than a jump,
  466 to 1 043.
- 2026-10-12d, the crease's way in and the head-on ladder: the follower
  passed (381.7, 2790.8) in the air 12 off and the body slid into the
  crease, so a node is passed only on the ground or on the rungs
  (`a_node_is_not_passed_sliding_past_it_in_the_air`), and a walk that
  slides (`PlayerState::sliding`) arrives only if no spot it slid over
  drains into a crease: a body left at rest there for 40 ticks never lands
  and then stays within a unit for 10
  (`a_slide_over_ground_that_drains_into_a_crease_does_not_hold`; 1 to 75
  edges on nine maps, census unchanged, `mp_hurtgen` 207 996 to 207 921
  edges). Trap, backed out: re-proving a slide with its run turned 45 or
  90 degrees sent bots into the crease on six seeds and its first version
  cut 2 of `mp_chateau`'s spawns. The head-on pair at (3369, -379) (seed
  313, bots 30 apart, `bots_meeting_head_on_at_a_ladder_take_turns`): a
  bot off the rungs within 64 flat of its edge's ladder at its end's
  height, with another player on those rungs within 64 of that height
  moving toward it or still, walks to the end's neighbour farthest from
  the ladder (at least 32 off) and rests there, at most 200 ticks (40 with
  the climber still), then not again for 200 (`Follower::ladder_yield`,
  `a_bot_at_a_ladders_end_waits_aside_for_a_climber`). Later additions:
  the ladder box nearest both ends; at a head taller than a fall that
  kills (480), a climber from 140 under counts, and with no neighbour 32
  clear the spot is two steps off; a bot backing down such a ladder with a
  climber within 140 under climbs back (`Follower::head_on_yield`,
  2026-10-13d); a wait lasts while another body bobs between the spot and
  the rungs, a climber within a jump under the head counts either way, and
  the spot stands 30 clear of every neighbour (2026-10-13f); a bot past the
  end over the lip steps back on first
  (`a_yield_from_over_the_lip_steps_back_onto_the_head_first`, 2026-10-18);
  at a head whose fall does not kill a body pressed on the waiter ends the
  wait (`a_climber_pressed_on_the_waiter_ends_the_wait`, 2026-10-18c); a
  creep off the head of a ladder whose fall kills faces the rungs square
  and strafes to their middle (`nav::Follower::back_face`,
  `BotView::back_face`). Seeds 1-767 odd 466 to 733 (the 294 over the pass
  rule from 10 seeds whose runs part after a wait, no stall with a bot
  within 100); trap: the wait for any climber however far down, 1 670.
  `mp_depot` seeds 1-191 odd 516 to 947, the corner trap at (-433, 1129,
  -26) off the edge to (-484, 1051, -32), fixed in 10-12e.
- 2026-10-12e, four fixes (bisected first: the pass rule raised
  `mp_depot`, the ladder wait `mp_ship`): `mp_depot`'s corner trap, the
  ladder foot (-417, 1130, -32) under the bracket (-459..-448,
  1106..1127, 12..23), whose edges south were proved by a walk that
  climbed the rungs to 135, crossed the roof and dropped back; a walk to a
  floor that holds the rungs more than a jump over the higher of its ends
  proves nothing (`walk_with`'s `rung_top`,
  `a_level_walk_over_a_ladders_top_proves_no_edge`; 2 edges each off
  `mp_depot` and `mp_ship`). The drain test's cmd splits: VERIFIED
  (retail, `client-probes/probe_wedge` on `cod_lnxded` 1.1d with a
  `--probe-fall` client, 2026-10-18) a body at rest at (385.42, 2813.30,
  -29.90) comes to rest in the air at (412.85, 2797.97, -65.12), one at
  (385.52, 2813.39, -29.87) slides into the crease at (436.76, 2824.27,
  -97.24); ours under one 50 ms cmd lets go of the first after
  `PM_SlideMove`'s 0.999 (cod11-mantle.md, "The slide's same-plane test")
  and holds each under a client's 16/17 ms splits, so `nav::drains` asks
  the bot's 50 ms cmds and the three phases of a 60 Hz client's and takes
  a hold under any (18 more of mp_hurtgen's 209 877 edges refused). A
  floor sample on a plane steeper than normal z 0.7 whose spot drains
  reads as a drop that hurts, cached per 8-unit cell (`nav::Creases`;
  1.7 ms where it drains, 9 us where it lands;
  `a_slope_draining_into_a_crease_reads_as_a_drop_that_hurts`). The pass
  no longer cuts past a node whose next node is more than a jump below
  (`a_drops_top_is_not_cut_past`; seed 693 at the head (3298, -380, 352)).
  A bot whose nearest node has no edge out for 200 ticks asks for a kill,
  not in a one-life round (`NavGraph::dead_end`, `BotView::stranded`,
  `a_body_stranded_off_the_graph_asks_for_a_kill`; `mp_ship`'s bow
  gutters at y -152 and 281, z 312, and (4058, -195, 800)). Stalled /
  deaths: `mp_depot` 947 / 8 to 158 / 9, `mp_ship` 733 / 332 to 304 /
  254, `mp_hurtgen` 0 / 6 to 0 / 4.
- 2026-10-12h: `mp_hurtgen`'s deaths at (5750-6030, -190 to 74, 128) were
  `_minefields.gsc`'s `istouching` reading minefield `*2`'s box; retail's
  `isTouching` runs `trap_EntityContact` against the brushes, and so does
  ours (`trigger::entity_contact`, `cod11-gsc-object-model.md` 22.2).
  `mp_depot`'s roof falls at the 1-unit ladder plate at x -2750 (y -1229
  to -1205, z 336-504): a creep over the plate's top at 0.7 a tick read as
  stuck and the spell ran off the roof, licensed by a waypoint more than
  a jump below; a creeping body is stuck only inside 2 units in ten ticks
  (`a_creep_is_not_stuck_until_it_stops`) and a path down licenses no
  hurting drop deeper than its own plus a jump
  (`a_path_down_licenses_no_deeper_fall`). The hold ladder's head
  (4332, -87, 615): a head a step below, across the face by less than a
  half-width, is climbed over (`a_head_across_the_face_is_climbed_over`,
  `tests/bots.rs` `a_bot_climbs_over_mp_ships_hold_ladder_top`); trap:
  any head across the face pinned two bots abreast at x 3792 (seed 193).
  Stalled / falls / deaths: `mp_depot` 158 / 18 / 9 to 161 / 4 / 1,
  `mp_ship` 304 / 414 / 254 to 296 / 74 / 235, `mp_hurtgen` deaths 4 to 0.
  Trap, dropped: re-proving a backed drop by a creep doubled `mp_ship`'s
  spells (18 seeds to 37).
- 2026-10-12i: `mp_depot`'s creep-only ledge drops (-2750, -1244, 508) to
  (-2749, -1281, 326) and its mirror (-2745, -1186, 508) to (-2755, -1150,
  326): a bot backing off a turn at 148 across tops the back key's 133,
  so a creep that misses off a turn at `nav::TURN_PACE` (150) either side
  and arrives from rest holds its top while the body is faster than
  `nav::CREEP_TOP_PACE` (100) (`Follower::creeps_off`,
  `a_creeps_top_is_passed_only_slow`). The roof peak (-2660, -1216, 552):
  a 1.16 `moveSpeedScale` weapon at 220 flew past the roof's edge where
  the graph's 190 lands; a body faster than the run on a walk down off a
  crest (more than a step, no more than a jump) takes the walk at its pace
  and weapon scale (`Follower::move_scale`, `Sim::scaled`), held if that
  falls, avoided if from rest falls too (`Follower::flings`,
  `a_run_over_a_crest_too_fast_for_the_weapon_is_held_at_the_top`). Two
  bodies abreast at the ladder at x 3792 (the hatch passes a body west
  only with its centre at y 58 to 72): the lower, or of two level the
  later in (y, x), climbs down until the other is off
  (`Follower::abreast_yield`, `of_two_climbers_abreast_one_gives_way`).
  `isTouching` takes a client's capsule. `mp_ship` 296 to 270 stalled, 33
  to 17 spells. Traps, each measured: the crest's scale in `edge_holds`
  for every miss (deaths 117 to 164); holding every creep top off a turn
  (`mp_ship` 296 to 493); dropping such creeps from the build (`mp_ship`
  lost two spawns).
- 2026-10-12j, retail's `pmove::ladder_move` (`cod11-mantle.md`,
  "Ladders"): the climb 32 to 59.4 units/s at a level view and about 53
  to 95 at 45 up, sideways motion bleeds only without a strafe key, the
  rungs let go 8 under a ladder's top. A climb in 50 ms frames bobs under
  a lip (the mast hatch: the step-up's slide at the wall glue's 500
  units/s came back and `PM_StepSlideMove` reverted it), so a body on the
  rungs off the ground sends five, four, three or six cmds a tick by
  turns and the graph's walks step the same way (`nav::tick_times`); the
  strafe toward the rungs' middle stops 36 under the waypoint
  (`bots::STRAFE_STOP`). The mast top moved to (3675, -95.1, 1147.1), the
  head at x 3354 to (3358.6, -384.2, 352.1). `mp_ship` 270 to 1 178
  stalled with the retail ladder alone, 570 with the three; `mp_depot` 158
  to 84.
- 2026-10-13, seven fixes: `mp_ship` 570 / 249 deaths to 121 / 61,
  `mp_depot` 84 / 3 to 33 / 0. The hold's pit: the edge (3647.9, -316.9,
  618.5) to the ledge (3685.5, -354.3, 400.1) was proved toward the ledge
  column's centre and lands in no gait node to node (dropped; section 2,
  "The flood"), and the way left from (3647, -352.9, 611.1) falls from 4
  south, so it is risky (`RISK_COST`); a backed drop is re-proved at pass
  time by the bot's own back down (`Gait::Creep`) at its pace and weapon
  scale, held if that falls, planned round if from rest falls too
  (`Follower::backs_short`,
  `a_backed_drop_is_proved_again_at_the_pace_the_bot_comes_onto_it`;
  deaths in the hold under (3700, -390, 92) 177 to 0, at the hold
  ladder's foot (4352, -94, 56) 21 to 0). The hold crates (beam top
  (2207.9, 511.5, -31.9), crease at (2234, 494, -42)): an unstick spell
  plans round the edge it began on (`Follower::stuck`, `Bot::take_stuck`,
  `a_spell_plans_round_the_edge_it_began_on`; spells 10 to 0). A jump's
  foot is never cut to (the pass's `past`; mast platform deaths 76 to
  15). `mp_depot`'s ladder foot at (-417, 1112): a strafe held under a
  full-rate climb keeps the grab's pace across, so the key comes up while
  the body slides away from the middle
  (`a_climber_sliding_away_from_the_middle_lets_the_strafe_go`). The mast:
  from the head (3675, -95.1, 1147.1) only the creep from rest (and up to
  100 units/s along the spar) lands at the foot (3675, -103, 896.1); the
  follower holds such a head until the body is under 100
  (`a_creep_down_proved_only_from_rest_is_passed_only_slow`,
  `ships_ladders_are_climbed_both_ways`, `tests/bots.rs`
  `a_bot_climbs_down_mp_ships_mast_from_the_spar`). Traps: the Backward
  gait away from ladders (ladder foot deaths 21 to 36); holding every such
  node until rest (stalled 121 to 240).
- 2026-10-13b, the crow's nest (head (4963.9, 64, 1219.1) on the plate
  in the hatch, exits at y 35.5 and 92.5 on the rim at 1219, the top
  floor at 1254 west; a body on the rim west of x 4954.1 pins on the
  top's face, one at y 57.9 to 72.9 there drops through the hatch): 20
  deaths traced (bobs under the lip, turns off the north exit, plans that
  began a floor up and pinned on the top's face). A body that closed on
  its waypoint by 2 units in the ten ticks, across plus height, is not
  stuck (`Bot::closes_in`, `a_back_down_sliding_along_a_rim_is_not_stuck`),
  and a plan whose first node is more than a step over the feet with an
  unproved start is planned again from a walked node
  (`Follower::proved_start`, `a_plan_that_starts_a_floor_up_is_planned_again`).
  `mp_ship` 121 / 61 to 0 / 34, crow's nest deaths 20 to 3.
- 2026-10-13c, the mast platform's ledges: 15 deaths, all one edge: a bot
  off the mast's foot ran off the platform's drop node (3564, -127, 896)
  at 210 to 228 for the ledge (3520, -162, 760) and flew over it; the
  forward walk lands only at the graph's 190
  (`the_run_off_the_mast_platform_lands_only_at_the_graphs_pace`). Keys
  on the ground are cut to the graph's pace (`nav::paced_key`), the
  no-gait drop is risky, the bot rests on the last waypoint while a plan
  is searched (`Follower::rest_point`), and a jump's tick keeps the whole
  key. Seeds 1-767 odd deaths 34 to 16, 769-1535 odd 38 to 5; ledge deaths
  19 to 1 and 23 to 1. Trap: re-proving runs off at the weapon's scale in
  the pass moved 8 deaths onto the roof slopes south of the platform.
- 2026-10-13d: the jump's cooldown (section 2, "Jumps"; `mp_depot` seed
  9's crate stack at (-2256, 149, 46)); an edge with no way round is taken
  from rest (`an_edge_with_no_way_round_is_taken_from_rest`; the drop from
  (4928.5, 60.8, 1254) to the spar (4888.3, 64.6, 1211.6)); a spell
  within 10 ticks of the rungs climbs down on them and holds still off
  them, and a climb bobbing under the top is not stuck
  (`a_spell_just_off_the_rungs_holds_still`,
  `a_climb_bobbing_under_the_top_is_not_stuck`); the drop probe's half-way
  samples (`the_drop_probe_feels_the_crows_nest_hatch`; the hatch about
  40 by 46 units, x 4940-4980, y 41-86); the ladder wait's nearest box,
  two-steps-off spot, 140 look-down at a deadly head and climb back
  (`the_crows_nest_head_has_a_spot_to_wait_at`,
  `a_bot_at_a_ladders_head_waits_for_a_climber_two_bodies_down`,
  `a_bot_backing_down_onto_a_climber_climbs_back_up`); a plan from the
  rungs passes its head only on the ground
  (`a_plan_from_the_rungs_passes_its_head_only_on_the_ground`); the stall
  circle is the farthest the body went (`out_and_back_is_no_stall`).
  `mp_ship` deaths 16 to 4 and 5 to 2, `mp_depot` stalled 30 to 0.
- 2026-10-13f: the wait at a deadly head lasts while a body off the rungs
  stands between the spot and the rungs, counts bodies in the air and a
  climber within a jump either way, and the spot stands 30 clear of the
  head's neighbours ((5021.2, 35.1) or (5021.2, 92.9);
  `a_wait_at_the_crows_nest_lasts_until_the_climber_is_off_the_head`; the
  plate holds a body only with its middle east of about x 4961); the
  hatch drops (the exits' back offs into the hatch, landing only on a
  grab of the rungs) and the mast top's and (4319, -133, 600)'s deep
  drops are risky (section 2); no roam picks a perch
  (`a_roam_never_ends_over_a_fall_that_kills`; a roam that ended on the
  rail corner (5023.8, 123.7, 1254.1) ran off it); the drop probe runs
  only when read. `mp_ship` deaths 4 / 2 to 2 / 0 on the two seed sets,
  stalled 11 / 35 to 0 / 1, no crow's nest death or stall left.
- 2026-10-15f, recheck on master 32eb3a4e over seeds 1-2303 odd: none of
  10-12b to 10-13f's places stalls or kills. The mast platform's roof
  (seeds 379, 457): a bot passed (3514, -283, 623) 24 short at 158 units/s
  9 up the slope, flew over the ridge node (3496, -318, 611) and fell to
  (3421, -419, 137); such walks down beside a deadly fall are risky
  (section 2). Trap: the walk on taking the slope's 9 units/s rise
  rerouted bots over the ridge, deaths 2 to 44. Deaths 4 to 0.
- 2026-10-15h: a wait aside holds at its spot however far it stands and
  at any head lasts while a body off the rungs stands between spot and
  rungs (`a_wait_aside_lasts_until_the_climber_is_past_the_spot`; seed
  1337, three bots at the doorway west of the head (3315, -380, 352), 35
  to 0); `edge_holds` fails a walk on within two edges of a climb that
  falls at the weapon's scale under 1
  (`a_walk_on_that_falls_at_the_weapons_scale_is_not_taken`; seed 2171 at
  the mast hatch, 0.9 weapon); the follower's deadly height is the lowest
  fall `PM_CrashLand` kills at the bot's current health
  (`nav::fall_that_kills`, `Follower::fall_kills`,
  `a_hurt_bot_waits_for_a_climber_further_down`; seed 1327 fell 296 with
  its health down; the graph's perches and risky drops keep 480).
  Seeds 1-2303 odd 48 to 24 stalled.
- 2026-10-15i, seed 471's shelf: a bot turning for a jump edge's top more
  than a jump below read as pinned while it slowed and jumped straight up
  off the shelf; under such a top the body reads pinned only on its second
  cmd in a row closing under `PINNED` (`Bot::pinned_ticks`,
  `a_bot_turning_for_a_top_below_is_not_pinned`; `mp_ship` has 212 such
  jump edges of 2 727). Seeds 1-2303 odd 24 to 4; fresh seeds 2305-4607
  odd 246 / 6 deaths to 201 / 6. Traps: the cue for every jump edge (203
  stalled, 3 deaths); `closing.abs() < PINNED` (31 and 5 deaths).
- 2026-10-16, fresh-seed deaths: the ledge over the hold at 400, reached
  only by the risky back down from (3647.0, -352.9, 611.1), lands or falls
  by a weapon scale's tenth and a few units of start, so no approach rule
  makes it safe; a roam from inside `NavGraph::safe` passes over a
  destination outside it
  (`a_roam_never_ends_where_only_a_risky_edge_leads`; 443 of 13 954
  nodes left out). Seeds 2305-4607 odd 201 / 6 to 79 / 3. Traps: a node
  whose walk on fails at pace held (deaths 6 to 14); at the crow's nest
  hatch (backed onto its rungs only from about x 4962-4965, y 56-70) a
  head passed only at rest (725 stalled), with a yield (601), with a
  10-tick fallback (404 and 8 deaths).
- 2026-10-18, master 0f3ce28e: the 896 deck (seeds 427, 2477, 4523) ran
  off (3564, 252, 896) for the ledge (3521, 289, 760), whose paced walk
  clips a slope's corner at 798 by 2 units; a run off a drop whose miss
  can hurt has to land from 2 units either side too
  (`a_drop_that_lands_only_on_a_corner_does_not_hold`, `nav::a_miss_hurts`,
  the coast exemption `nav::coasts_off` for the mast top (3301, 128,
  1030)); a hurt bot backing down over the x 3793 hatch's lip walks back
  onto the head first (seed 1795). Seeds 1-2303 odd 38 / 4 to 82 / 2,
  2305-4607 odd 130 / 2 to 130 / 0. Seed 981's overrun at (3392, -316,
  520): a body at 160 units/s heading south falls off the floor's edge
  with no key and with a full brake alike, so the pace has to go before
  the node.
- 2026-10-18b, master 33013a7f, seeds 1-4607 odd: the slot's run off
  landed on the ledge at 336 8 from over the waypoint and turned on the
  spot until a spell threw it off; a body landed partway down a drop
  plans again from where it stands
  (`a_drop_that_lands_partway_down_is_planned_again`). 161 / 25 falls to
  181 / 10. Trap, backed out: avoiding the drop as well (220; seed 1409
  bounced under the stair jump). The crow's nest back down from rest
  lands on the rungs only from a diamond, x 4960-4964 and |y - 64| <= x -
  4960; aiming the back down across the edge (164, 7 deaths) was backed
  out.
- 2026-10-18c, master 7256c89c: a climber pressed on the waiter ends the
  wait at a head whose fall does not kill (seed 761 at the x 3793 spot
  (3751, 2, 616), 26 to 0); the creep off a deadly head faces the rungs
  square and strafes to their middle, which grabs from every cell of x
  4958-4964, y 48-80 at rest, 30 and 80 units/s
  (`a_creep_off_a_deadly_head_faces_the_rungs_and_strafes_to_them`,
  `the_crows_nest_back_down_faces_the_rungs`; four deaths gone); a run
  off a drop stopped short of the lip plans round it, once per edge while
  avoided (`a_run_off_a_drop_stopped_short_of_the_lip_plans_round_it`; the
  hold floor's drop (3296, -419, 56) to (3264, -378, -64); without the
  "once" `mp_depot` read 6 900). 141 / 11 / 6 to 88 / 8 / 4.
- 2026-10-18d, master 1080e30d: `StuckInClient` (`game::stuck`,
  cod11-player-clip.md 6) shoved a bot on the crow's nest top west at 183
  when a climber's box met its feet (seed 1307), so a body on the ground
  holds still up to 60 ticks over a climber rising under it
  (`Follower::rising_hold`,
  `a_body_holds_still_over_a_climber_rising_under_it`); the partway rule
  needs the body more than a jump under the edge's top, not a step
  (`a_body_on_a_drops_own_slope_keeps_the_drop`; seed 2245 on the dome at
  (3648, -317, 618)); of two bodies pressed together on the ground one
  steps back (`Follower::pressed_yield`,
  `of_two_bodies_pressed_together_one_gives_way`; seed 3223, two climbers
  at x 3792 outside the hatch's lane; `unpin_yaw` traces the world only).
  88 / 8 / 4 to 40 / 8 / 1. Untraced by a fix: a level edge whose walk on
  leaves the ground over a fall that kills has no aside test (seed 4231,
  the dome node (3615, -345, 635)).
- 2026-10-19b, the ladder yaw cap and the push-off facing the rungs
  (cod11-mantle.md, "The ladder yaw cap"): 47171373 40 / 8 / 1 to master
  447d904f 55 / 7 / 0, every moved seed a run that parted, none at a
  push-off; `mp_depot`, `mp_hurtgen` and UO's four `tdm` maps unchanged
  to the bot-tick. `mp_ship`'s graph has a new digest (`nav::Sim::tick`'s
  walks rebase on `delta_angles`).

The detector is `crates/server/examples/ship_stalls.rs` (`MAP=`, `TICKS=`,
`TRACE=<slot,...>:<from>:<to>` prints those bots' every tick with their
waypoints and ladder waits; each stall line ends with the distance to the
nearest other bot). It counts every playing bot-tick 12 s within 150
units and leaves out only a body with a UO LMG's bipod down; with its
defaults (`dm`, fire off) nothing else holds a bot still. `tests/bots.rs`'s
`uo_tdm_games_that_stalled_or_never_sprinted` also skips engaged and
crew-wait ticks, which never enter its window. `bot_match` keeps the
window as `ship_stalls` has it and splits the count into `stalled` and
`held`, a window with a tick `BotBody::holds` names in it
(bot-combat.md section 1); `ship_stalls` prints the same `held` and,
on each stall line, the ticks since the bot last held (`ago`).

The probe costs 25 us a body (8 octants, up to five capsule traces
each) and 43 us with 10-13d's half-way samples. VERIFIED (measured
2026-10-13f, release, 2 000 `mp_ship` nodes, the least of 12 rounds;
1 868 and 1 905 drops of the 16 000). Since 10-13f it runs only when
`Bot::reads_drops` says the brain reads it: 528 of 71 964 bot-ticks on
`mp_ship` (seeds 5, 101, 1001), 176 of 23 988 on `mp_depot` and 61 of
23 988 on `mp_hurtgen` (seed 5), about 2 us a tick for six bots where it
was 0.26 ms of a 2.4 ms tick; the detector's logs over 48 `mp_ship`
seeds were byte-identical with it on every tick
(`bots::walk::tests::drops_are_felt_only_when_the_brain_reads_them`).
`tests/bots.rs`, `bots_on_mp_ship_unstick_without_walking_off_the_deck`,
replays seed 5 to tick 1800 and fails at tick 1671 without the probe. In S&D
the objective names the point and can hold the bot still
(`bot-objectives.md`); a bot standing at its objective or linked by the script
is never counted as stuck.

### 3.1 The lip walk

The 2026-10-20 round compared the bot with the walk that proved its edge,
tick by tick, at `mp_depot`'s roof by the ladder at x -2750, on master
180696ad (per-bot generators in). VERIFIED (measured, same detector and
settings, release; ours only):

| | seeds | stalled bot-ticks | falls | deaths |
|---|---|---|---|---|
| `mp_depot` master | 1-2047 odd | 2194 | 7 | 0 |
| `mp_ship` master | 1-1023 odd | 82 | 3 | 0 |

- The two drops 10-12h left are gone as creeps. VERIFIED (measured, the
  graph's edges and walks): the roof node (-2751, -1244.3, 508.1) drops
  to the ledge at (-2747.6, -1270.8, 326.1) by a forward run, marked
  risky, and nothing on the roof drops to the north ledge
  (-2754.6, -1150.3, 326.1). Bots reach both by backing down the ladder
  from its head (-2714.2, -1217, 527.4) to its foot (-2766, -1217,
  326.1). Every creep-only drop near a ladder on the graph also lands off
  a turn at `TURN_PACE`, or never from rest, so `Follower::creeps_off`
  holds none of them. `tests/bots.rs`
  `a_bot_gets_down_off_mp_depots_roof_onto_the_ledges` sends a bot from
  14 starts across the roof to each ledge; all 28 runs stand on it with
  the body never under 320.
- From rest on the head the bot and the walk's creep (`walk_with`, pace
  0) move alike: 5.78 units a tick backing at the first's -127, a grab of
  the rungs on the same tick past the lip, 6 units a tick down them.
  The creep on the roof is 0.754 units a tick to the walk's 0.785, the
  bot's weapon. VERIFIED (measured, both traces).
- With `RISK_COST` at 0 the plans take the forward drop: the bots come
  onto (-2751, -1244.3) running west off the turn at about 170 units/s,
  `Follower::edge_holds`' run from the body misses, and the follower
  goes round by the ladder. All 28 starts got down. VERIFIED (measured).
- The deaths are gone; the depot stalls are seed 663's 2118 (an unstick
  spell at (-1999, -470, 376) ran the bot down 32 into the gutter at
  (-2028, -451, 344), off the graph, which it never left) and seed 1145's
  76. The depot falls and seed 225's on `mp_ship` were unstick spells
  off a ledge beside another bot.
- Seed 1145 is a jump the bot makes and the walk did not. The bot stood
  in the pit at (-1569, 2087, 212) with the jump edge to the step at
  (-1533.2, 2112, 239.1) ahead; it jumped as soon as `jump_cue` read it
  pinned, carrying 5 units a tick from its last landing, fell back, and
  did it again. The flood proved the edge running at the column's centre
  (-1536, 2112): the run bobbed on the step and jumped at 1 unit a tick,
  landing at (-1540, 2112.8, 239.1) within the node's floor. Aimed at the
  node, the same run bobs on the step and never lands it. VERIFIED
  (measured, walk traces). On `mp_depot` 194 of the 963 jump edges do
  not land walked at their node: aimed at a column's centre, at a node
  made where a centre's walk came to rest, or 8 units aside
  (`walk_jobs`' sidestep).
- Tried and dropped: walking every jump edge again aimed at its node and
  keeping only those that land (`nav_census`, VERIFIED): `mp_dawnville`
  went from 178 spawns in one component to 176. Spawns 88 and 154 at
  (145, -15311, 7) are reached only by the jump from (-96, -15409, -13)
  to (-89, -15360, 19), proved 8 units aside; aimed at the node the run
  pins on the wall at y -15375 and `jump_clear` refuses the jump, while
  a bot sent there on master jumps on its cue and arrives from 2 of 3
  starts. The walk's jump and the bot's are not the same rule: the walk
  jumps after two pinned ticks and only where `jump_clear` passes, the
  bot whenever it closes under `PINNED`. Since aligned
  ("The jump cue and the re-proof" below).

### 3.2 The crest run and the stringer's jump

The 2026-10-20 round took the two `mp_ship` edge follow-ups of 10-18d
(seed 4231's dome crest, seed 2553's crate-top jumps). Neither seed
shows them on master 296bed66, so both were traced on 1080e30d, where
they reproduce, and checked on both. VERIFIED (measured, same detector
and settings, release, seeds 1-4607 odd; ours only):

| | stalled bot-ticks | falls | deaths |
|---|---|---|---|
| master 296bed66 | 230 | 6 | 0 |
| aside test on every run on that left the ground | 283 | 11 | 5 |
| and the walked jump, the aside test on a dip only (kept) | 151 | 2 | 1 |

`mp_depot` and `mp_hurtgen` (seeds 1-191 odd): 0 / 0 / 0 and 0 / 2 / 1
on master and the kept row alike, the same events. United Offensive
(`UO=1`, `tdm`, 2400 ticks, seeds 1-63 odd), stalled / falls / deaths,
master against the kept row: `mp_cassino` 25 / 3 / 0 both, `mp_foy`
0 / 0 / 0 both, `mp_italy` 179 / 0 / 0 both, `mp_uo_stanjel` 26 / 1 / 0
against 0 / 3 / 0 (two unstick spells off (276, 3388, -390)).

- The dome crest (seed 4231 on 1080e30d, traced, `edge_holds` logged):
  the bot passed the node (3615.5, -344.7, 635.3) at (3636.6, -336.8,
  628.8) climbing at (-122, -124, 31) units/s for (3584, -349, 640).
  The walk on from there lands, dipping 7 under its start onto the
  south face; the same walk 2 units either side across the pace falls
  214. Now a run on along an edge that is neither a jump nor down more
  than a step, that comes down off the ground under where it set off
  and onto a node where a miss can hurt (`a_miss_hurts`), holds only if
  neither walk 2 units aside falls deeper than a jump
  (`Follower::edge_holds`, `nav::follower::reprove::tests::a_run_on_that_leaves_the_ground_over_a_fall_lands_from_either_side`).
- Asked of every run on that left the ground (the second row), it
  turned down mp_ship's 32-unit step-downs at (3315, 508, 352) and
  (3359, -384, 352), the jump onto the crow's nest top from the rim at
  (4964, 36, 1219), and the level walk to the crow's nest ladder's foot
  at (4959, 64, 692), whose runs aside hop a lip and never arrive
  without falling (lowest 1.4 over the start). The routes that changed
  put bots on the crow's nest top in seeds 421, 525, 2369 and 2879,
  which ran off it (below). Hence the dip and the depth.
- The stringer (seed 2553 on 1080e30d, traced): the crate-top nodes
  are the stair stringer's end at (5812-5824, 567, 92), not a crate.
  The bot came onto the jump edge 7487 (5829, 544, 92) -> 6850 (5792,
  576, 76) at (5823.4, 567.1, 92.1), pace (22, 0); the walk on from
  there arrives without a jump, sliding off the stringer's end, where
  the graph proved the edge from its node with one. The bot, pinned on
  the stringer, jumped on its cue (`jump_cue`) and fell back: 155 of
  210 ticks near the stringer in the air. Now a jump edge whose walk on
  from the body arrives without the jump is run without it
  (`Follower::jump_cued`, `nav::follower::tests::a_jump_edge_walked_on_without_its_jump_cues_no_jump`):
  on 1080e30d seed 2553 goes from 49 stalled bot-ticks to 0 and 45 of
  115 ticks in the air; the bot stood 16 ticks pinned at (5814.4,
  567.1) and an unstick spell took it off. The 7289 -> 7291 jump to the
  stair at 132 from the stringer's top still needs its jump and keeps
  it. The bot's own pin there (the walk slides, the bot stands) is not
  traced.
- Left on the kept row: the death is seed 111, the crow's nest top.
  The drop off (4928.5, 60.8, 1254) to the spar at (4888, 65, 1212)
  fails `edge_holds` from a bot coming onto the node off the turn at
  196 units/s; within `ON_NODE` the follower avoids it and replans, the
  body coasts off the top onto the spar and walks off it heading back
  for the rim. Tried and dropped: holding the edge so the bot comes to
  rest on the node first. The body is already 6 units past the node and
  coasts off before it stops (seed 525, traced), and held on every
  failing edge the bots stopped on `mp_hurtgen`'s slope at (292, 2785,
  -52) and replanned into its crease (4 deaths in 96 seeds); held only
  where the body would coast off (`coasts_off`), the crow's nest deaths
  stayed.

### 3.3 The jump cue and the re-proof

The 2026-10-20 round took the lip walk's open divergence (above): the
bot's jump on a jump edge and the walk's were different rules, and the
walk proved its jumps aimed where no bot steers. VERIFIED (measured,
`ship_stalls`, `dm`, 6 bots, 4000 ticks, release, 1.1; ours only;
stalled bot-ticks / falls / deaths):

| | `mp_depot` 1-767 odd | `mp_ship` 1-1535 odd |
|---|---|---|
| master 8433f794 | 2186 / 2 / 0 | 76 / 1 / 0 |
| the walk's rule with its room test, no re-proof | 68 / 2 / 0 (1-383) | 129 / 5 / 0 (1-767) |
| the walk's rule with its room test, re-proof with it | 68 / 0 / 0 (1-383) | 341 / 6 / 2 (1-767) |
| the rule without the room test, re-proof as a bot | 131 / 1 / 0 | 126 / 1 / 1 |
| and no jump under a top while climbing a ramp, in every walk | 2 / 1 / 0 | 201 / 0 / 3 |

The last row was worse than master at `mp_ship`'s stairwell and mast
ladder, and the 2026-10-21 round traced it (master 4a427db7 after a
merge, the same detector; ship seeds in three blocks of 768):

| | `mp_depot` 1-767 | `mp_ship` 1-1535 | 1537-3071 | 3073-4607 |
|---|---|---|---|---|
| master | 2186 / 2 / 0 | 72 / 1 / 0 | 37 / 0 / 0 | 13 / 1 / 0 |
| the ramp wait in a bot's jump only | 131 / 1 / 0 | 104 / 2 / 0 | 123 / 1 / 1 | |
| and the bot pinned off its pace toward the top (kept) | 118 / 1 / 0 | 98 / 1 / 0 | 4 / 1 / 0 | 32 / 2 / 0 |
| the ramp wait in a bot's jump only, one jump an edge | 104 / 2 / 0 | 207 / 20 / 1 | | |
| kept, and one pinned tick under a top no deeper than a jump | 2186 / 2 / 0 | 28 / 1 / 1 | 9 / 3 / 1 | |

- The ramp wait (below) in every walk, the flood's too, turned 26 of
  `mp_ship`'s jump edges plain and dropped a node, and took the
  regression with it: on 11 traced seeds the last row's 201 / 0 / 3
  went to 0 / 0 / 0 with the flood's walks jumping under a top as
  master's do and the bot unchanged, and to 177 / 0 / 3 with the
  re-proof off and the wait kept. VERIFIED (measured, bisected with
  switches). It is now in a bot's jump only (`nav::as_a_bot`'s walks
  and `Bot::think`), and the flood's graph is master's again (same
  digest without the re-proof).
- The bot read pinned off the distance it moved. Sliding along the rail
  over the stair drop (5402, 321, 344) -> (5404, 354, 204), 140 down,
  it moved more than 2 units a tick and jumped only where it came to
  rest, past the drop, into the crease at (5445, 355, 292), where it
  hopped. Over seeds 1-79 odd the bots spent 153 ticks in that crease
  to master's 48; pinned off its pace toward the top, as master's bot
  was, 149, and they reached the floor at 204 88 times to master's 62.
  VERIFIED (measured, traces and tick counts). The two pinned ticks
  stay
  (`bots::walk::tests::a_bot_jumps_on_its_second_tick_not_closing_on_the_top`).
  On the ground the body has to move under the pinned pace as well since "The
  recheck's leftovers" (below):
  `bots::walk::tests::a_bot_sliding_along_a_ledges_face_jumps_where_it_comes_to_rest`.
- Tried and dropped, both measured in the table: one jump an edge, as
  the walk takes (bots stood pinned at that stair top and fell off it
  on unstick spells, 20 falls), and master's one pinned tick under a
  top no deeper than a jump (`mp_ship`'s stalls fall to 37 over 3072
  seeds, but 2 deaths and `mp_depot` seed 663's gutter spell back).
- The kept row against master over 4608 `mp_ship` seeds: 134 / 4 / 0 to
  122 / 2 / 0. Every fall is a single unstick spell somewhere new, and
  stalls come a seed at a time (a few at the mast ladder between
  (4960, 64, 1012) and its head at 1219, where two bots meet, which
  master shows at its other ladder at x 3808), so the two are within
  what reseeding moves. On `mp_depot` the kept row has seed 1145 at 0,
  seed 663's gutter spell gone, and seed 159 (36, the pit at
  (-1409, 2087, 212), below) and 221 (68, as master).

- The cue is the walk's own rule (`nav::PinJump`, run by `walk_sliding`
  and by `Bot::think`): jump on the ground after two pinned ticks, out
  of a bob (two such ticks sliding, then the next tick on the ground),
  or standing within 16 units flat under a top more than a step up. The
  walk is pinned moving under 2 units a tick (half one creeping); the
  bot closing on the top under 2 units a tick with its key held at it,
  which is the same for a walk run straight at the top. The bot used to
  jump on the first such tick, so landed short of `mp_depot`'s pit step
  at (-1533.2, 2112, 239.1) and carried back it jumped at once and fell
  back; the re-proof below drops that edge.
- The bot skips the walk's room test (`jump_clear`). With it, bots
  pinned on `mp_ship`'s stair at (5408, 333, 328) on the jump edge
  (5402, 321, 344) -> (5404, 354, 204), 6 units off the walk's line,
  where the box raised 41 meets the stair overhead toward the top, and
  fell off it on unstick spells (seeds 71, 231, 391), and on
  `mp_depot` a bot pinned under the 42-unit lip of (-1374, 2112, 254)
  fell the same way (seed 71); the old cue jumped there and the step-up
  took it over. VERIFIED (measured, traces).
- `NavGraph::reprove_jumps`, after the leaps, walks every other jump
  edge again from its node, aimed at its top (where a bot steers), with
  the bot's jump (`nav::as_a_bot`: the bob, no room test), then aimed
  8 units either side. An edge that lands only aside keeps that aim in
  `Edge::aim` and a bot on it steers there (`NavGraph::aim`,
  `Follower::jump_aim`); one that lands at none is dropped. The pit
  edge (-1569, 2087, 212) -> (-1533.2, 2112, 239.1) lands at none and is
  dropped (`nav::walk::tests::a_jump_edge_that_lands_only_off_where_a_bot_steers_is_dropped`);
  `mp_depot`'s (-1760, 71, -24) -> (-1731, 32, 11) lands only aside
  (`nav::follower::tests::a_jump_edge_that_lands_only_aimed_aside_keeps_its_aim`).
  `mp_dawnville`'s (-96, -15409, -13) -> (-89, -15360, 19), the one way
  to spawns 88 and 154, now lands at its node: the walk with the room
  test pins on the wall at y -15375 and refuses the jump, the bot's
  jump there lands (`nav::walk::tests::a_jump_edge_is_proved_again_by_the_bots_jump`).
  Aimed jumps after the pass, on the kept row (`examples/nav_build.rs`):
  `mp_brecourt` 44, `mp_carentan` 118, `mp_chateau` 88, `mp_dawnville`
  41, `mp_depot` 81, `mp_harbor` 15, `mp_hurtgen` 71, `mp_pavlov` 87,
  `mp_powcamp` 28, `mp_railyard` 109, `mp_rocket` 44, `mp_ship` 124;
  `mp_depot` has 91 515 edges to master's 91 525. Spawns in one component
  are unchanged on all twelve (`tests/nav_census.rs`; dawnville 178).
  VERIFIED (measured). A room-tested re-proof dropped 0 to 22 edges a map
  aimed at the node and both sides, 20 to 146 aimed at the node alone,
  where `mp_dawnville` fell to 176.
- Tried and dropped: the follower's walk on along a jump edge
  (`Follower::edge_holds`) with the bot's jump too. `mp_depot` seeds 159
  and 247 cleared, but bots then climbed `mp_ship`'s mast ladder for the
  crow's nest's rim at 1254 and bobbed under the head at
  (4964, 64, 1219): stalls in ten seeds of 1535 that the room-tested
  walk on has in none (205, 423, 463, 625, 965, 1369 at the head, 57,
  381, 929, 1003 on the stair above). VERIFIED (measured, the same seeds
  each way). Measured again on 2026-11-17 and kept out ("The leftovers,
  2026-11-17", below).
- A bot's jump right under a top waits for a tick that rose under a
  unit (`nav::jump_under`; the bot and the re-proof's `as_a_bot` walks,
  not the flood's). With the re-proof above, `nav_census` at United
  Offensive lost `mp_uo_dawnville`'s spawns 220 and 248 (193 < 195):
  their one way in is the jump edge (-241, -16802, 103) ->
  (-190, -16848, 176) up a ramp, and the floor-bound walk jumped under
  the top at (-195, -16833, 138) while it still rose 2 units a tick,
  flew past the floor and fell back to 151; the flood's walk, with no
  floor and no jump under it, ran on to the ramp's head, stalled and
  jumped onto it (`nav::walk::tests::a_jump_from_a_ramp_waits_for_its_head`;
  `nav::walk::tests::the_floods_walk_jumps_under_a_top_while_climbing` keeps
  the flood's jump). The re-proof also tries the top's column centre,
  where the flood aimed. VERIFIED (measured, walk traces, UO rules).
- Left: the mast ladder meetings above, and the pit at
  (-1409, 2087, 212) on `mp_depot` (seed 159: the plans dither between
  the pit's exits, a bot bobbing up the slope at (-1280, 2100) to
  (-1280, 2148, 227), a plain edge).

### 3.4 String-pulling

`Follower::pull` (`nav/follower.rs`) takes the waypoint one node further along
the plan a tick, so a bot crossing open floor heads straight for a node
up to `PULL_STEPS` (3) grid steps off instead of stepping the grid's 45
degree kinks (bot-combat.md section 11). A pull needs all of:

- The body on the ground, off the rungs, past the plan's first node
  (`proved_start` and `jump_start` keep their meaning), no point goal
  walked out, no edge held (`Follower::held`), and not the tick it
  lands (the landing replan reads the edge under way).
- The edge into the waypoint, the edge on and the one after that plain
  (`NavGraph::plain_edge`: no jump, leap, crouched jump or risky edge,
  ends within a step in height) and none of them avoided. So a jump, a
  ladder, a drop or a risky edge is still met along the edge the graph
  proved, from the node it leaves.
- The pulled node within a step of the body's height and the skipped
  node within `PULL_SLACK` (0.75) steps of the line to it: off the line
  the grid went round something.
- `straight_floor`: the standing capsule swept a step up from the body
  to the node clears, and every 16 units along the line a point trace
  a step either side meets ground a body stands on (normal z 0.7 and
  up). Then the walk from the body at its pace and move scale
  (`walk_sliding`, `Gait::Forward`) arrives on the node's floor
  without a jump, dipping no more than a step, never sliding.

While a pulled waypoint is ahead the line to it is checked again each
tick (`straight_floor` alone); a check that fails falls back to the
furthest node it skipped that the body still reaches, else the node it
was pulled from. A failed try or a fall back waits `PULL_RETRY` (4)
ticks. Stuck detection runs on the pulled waypoint as on any other: a
pull resets `best`, and a waypoint not closed on in 40 ticks avoids the
edge into it, which is the plan's own edge from the node before.
Reaching a node, by reach or by passing it, ends the pull
(`a_waypoint_is_pulled_along_a_clear_straight_line`).

VERIFIED (measured, release `ship_stalls`, master d3b03cb0 then this
change with the walking view's turn limit too; bot-combat.md 11.4's
hand-back moves no number here, as nothing fights with fire off): `mp_ship` at 1.1,
seeds 1 to 31 odd, stalled 0 / 0, falls 0 / 0. `mp_cassino` at a stock
UO install (`UO=1`), seeds 1 to 31 odd, stalled 1 / 174, falls 1 / 2;
seeds 33 to 63 odd, 196 / 34 and 0 / 0; together 197 / 208. Each total
is one spell or two. The 172 of seed 23 are a bot held off the ground
in a crease at (426, -958, 60), 5 units from the node (431, -964, 57),
on plain edges into it; no pull ran within 150 units of it all game
(VERIFIED, a temporary log), so the pull only changed which bot went
there. The crease is a parked tank's, fixed under "Parked vehicles"
below. `mp_depot`
without fire, seeds 1 to 31 odd: 0 / 0, and 0 with either half alone.
`nav_census` passes at 1.1 and at UO (both halves are the follower's;
the graph is untouched).

### 3.5 Parked vehicles

The graph is rebuilt only when the script's brush links change. Until
section 3.13.89 each build walked round the UO vehicles where they
stood at the build; since then it leaves them out (section 2). A
vehicle parked anywhere covers nodes the graph offers.

mp_cassino seed 23's crease. VERIFIED (measured, release `ship_stalls`
`UO=1`, dm, master 3135508b, the trace and position tests on the
server's world at tick 2972): bot 1 drove the Panzer IV (entity 181) to
(450.0, -1099.0, 10.5), yaw -79.6, was out of it by tick 2660 on the
terrace at (364, -962, 81), and walked the stair down to the street through the
nodes (431, -964, 57) and (482, -1011, 35). The tank's collmap,
`script_vehicle_collmap` *28 (brushes 8803-8810, x -136..124,
y -72..72, z 0..128), reaches the stair with its rear. From tick 2759
the body stepped up against the rear on every grounded tick and fell
back; the follower's stuck count avoided the edges one by one and,
with no way round left, took them again (a temporary log of its
plans). From tick 2968 it hung at
(425.69, -957.52, 60.13) with velocity 0, off the ground: its capsule
touches the stair's `wood@barnboard1rd` face, brush 8730 (normal z
0.65, under `MIN_WALK_NORMAL`), under and north of it and the collmap's
brush 8807 (`clip_nosight_metal`, normal (-0.18, 0.97, 0.14)) south of
it. Forward at every 45 degrees, or with the jump key, it moves 0.0 in
20 ticks. `Bot::wedged`'s kill took it at tick 3069. The same spot with
no tank there holds nothing: a body left at rest there lands, and the
walks from it to every neighbouring node arrive. Retail has no bots and
the wedge is not measured on a retail server.

`Server::park_vehicles` (`server/bot_vehicles.rs`) watches each live
vehicle's pose. One that holds it within a unit and a degree for 20
ticks (`PARK_TICKS`) is parked: the nodes within 192 units of its origin
(`PARK_REACH`) where a standing body no longer fits, one at a time
(`NavGraph::blocked_near`, the position test the flood's nodes passed),
are blocked. A parked vehicle shoved under 48 units (`PARK_SHOVE`) keeps
its nodes until it parks again; one moved further, or freed, lets them
go. VERIFIED (measured, seed 1, a temporary log): the tank at the
stair's foot parked again at (439.7, -1087.4), (436.7, -1088.1) and
(446.4, -1088.5); with the nodes let go at each move, seed 1 stalled
102 bot-ticks on the terrace and the stair, and 0 with them kept. The
union, sorted, goes to every follower each tick
(`Follower::blocked`):

- A plan runs through no blocked node but its own destination
  (`Search::blocking`). A destination that is blocked, as a boarding's
  (bot-objectives.md 10.2), becomes the clear node nearest it within six
  grid steps that the start reaches (`NavGraph::clear_near`), and a point
  goal then walks at its point from there. Without it, seeds 1 to 63
  odd stalled 281 bot-ticks against master's 208, and seeds 1, 11, 23,
  41, 47, 49, 55 and 57 went from 279 to 0 with it (VERIFIED, measured).
  INFERRED (the stall lines, bots with no waypoint near a parked
  vehicle): most were a boarding's plan that never found its way.
- A path with a blocked node ahead, short of its end, is planned again
  from a node the body walks to. A start node that is blocked plans from
  `walkable_start`.
- A plan that finds no way round tries again round the stuck edges'
  avoidance dropped (as before), then through the blocked nodes, unless
  the start reached fewer than 64 nodes round them (`PEN_NODES`): then
  the bot is hemmed in (`Follower::penned`), gets no plan, and reads as
  stranded, so `Bot::wedged` sends `kill` after 10 s as for a dead end
  (section 3, "mp_hurtgen's crease"). VERIFIED (measured, the test
  below): the terrace at (383, -916, 76) reaches 7 nodes with the tank
  parked as above, of the 7 676 it reaches without. VERIFIED (measured,
  the traces): planned through, seed 1 stalled 402 bot-ticks on that
  terrace and stair; with no plan and no kill, seed 9's bot, out of a
  vehicle at (1384, -2659, 5), had no waypoint for 14 s and stalled 84.
  With the kill, both 0.

`nav::follower::tests::a_plan_runs_round_the_nodes_a_parked_vehicle_covers`,
`nav::follower::tests::a_tank_parked_over_cassinos_stair_blocks_its_nodes` (the
collmap put at seed 23's pose, yaw only; the stair node (431, -964, 57)
blocked, the terrace not, hemmed in).

VERIFIED (measured, release `ship_stalls`, 6 bots, 4000 ticks, master
3135508b then this change; stalled bot-ticks / falls):

| map | gametype | seeds | master | parked vehicles |
|---|---|---|---|---|
| `mp_cassino` (UO) | dm | 1-31 odd | 174 / 2 | 22 / 0 |
| `mp_cassino` (UO) | dm | 33-63 odd | 34 / 0 | 7 / 0 |
| `mp_cassino` (UO) | tdm | 1-31 odd | 54 / 0 | 74 / 0 |
| `mp_ship` (1.1) | dm | 1-31 odd | 0 / 0 | 0 / 0 |

Seed 23 stalls 0. Of the dm stalls left, seed 59's 4 are a driver in
the seat (`ship_stalls` prints the seat since this change), seed 43's 3
a bot on foot, and seed 15's 22 a bot on foot that turned between two
nodes beside a crewed tank at (2545, -2020) for 10 s (VERIFIED, the
trace). INFERRED (the riders near): walking up to board it. Every tdm
stall is a driver in the seat,
which the driver's route owns, not the walk's follower. Deaths with fire
off over the 32 dm seeds went from 53 to 61, the hemmed-in kills among
them. The graph is untouched: no build or digest moves.

### 3.6 The 2026-10-21 recheck

The 1.1 tables above are tied to the commits they measured. This round
ran them again on master 028799bf (past botrng, shipedges, jumpcue and
the UO pins). VERIFIED (measured, release `ship_stalls`, `dm`, 6 bots,
4000 ticks, fire off; ours only; stalled bot-ticks / falls / deaths):

| map | seeds | master 028799bf | the fall off the path past its reach | the leftovers below |
|---|---|---|---|---|
| `mp_ship` | 1-1535 odd | 78 / 1 / 1 | 43 / 1 / 1 | 41 / 4 / 1 |
| `mp_dawnville` | 1-383 odd | 0 / 2 / 0 | 0 / 2 / 0 | 0 / 1 / 0 |
| `mp_depot` | 1-767 odd | 8 / 5 / 0 | 8 / 5 / 0 | 0 / 2 / 0 |
| `mp_cassino` (UO, `tdm`, 2400 ticks) | 1-63 odd | 31 / 0 / 22 | 31 / 0 / 22 | 70 / 0 / 18 |
| `mp_uo_stanjel` (UO, `tdm`, 2400 ticks) | 1-63 odd | 28 / 1 / 0 | 28 / 1 / 0 | 0 / 1 / 0 |

- The unstick falls the lip walk left are gone on master: `mp_depot`
  seed 663 and `mp_ship` seed 225 stall 0 with no fall, and no
  `mp_uo_stanjel` spell leaves (276, 3388, -390). No fall in the 384
  `mp_depot` seeds ends in the gutter at (-2028, -451, 344); its five
  are spells off the pit's rim at (-1252, 2096, 227) (seeds 529, 639)
  and (-1056, 2098, 227) (677) and off the roof at 372 (437, 483). So
  the unstick spell is unchanged. With fire on (`bot_match` `dm` seeds
  1..=8, 12 000 ticks) `mp_depot`'s `stalled` read 485 with `held` taken
  per tick and 0 with the window rule (bot-combat.md section 1): every
  one of the 485 came within 12 s of a fight or a cover hold, no nav
  stall among them. VERIFIED (measured, `ship_stalls` `SHOOT=1
  TICKS=12000` on the same matches, seeds 3-17 odd, its `ago` column).
- `mp_ship` seeds 125, 441 and 491 (21, 10 and 4): a bot up the ladder
  at x 7232 off the hull floor at 8 came onto its head (7232, 261, 142)
  and walked the edge to the ledge node (7260, 225, 166). It reached the
  ledge at (7249, 244, 166), left it at (7256, 237) onto the roof that
  slopes down to y 355, slid off it and fell to the hull floor at -64.
  Still in the air, more than `OFF_PATH_STEPS` grid steps from its
  waypoint, the follower dropped the plan but avoided nothing, so the
  next plan, from the ladder at (7287, 340) by the floor, took the same
  ladder and the same edge: four falls in 13 s in seed 125 (VERIFIED,
  `TRACE=1:1380:1800`). Now a body that far off its path and more than
  `FELL_BELOW` under its waypoint, off a climb, avoids the edge under way
  and plans from a node it walks to, as a landing under the edge already
  did (`Follower::waypoint`,
  `nav::follower::tests::a_fall_off_the_path_past_its_reach_plans_round_the_edge`).
  In seed 125 the next plan took the ledge node by its other edge, from
  (7225, 253, 150), fell off the same way onto the roof at 104, avoided
  that edge too on the landing, and went west along the hull floor
  (VERIFIED, the trace). The three seeds stall 0, and every other seed
  in the table keeps master's stall, fall and death counts. Why the
  bot's walk on leaves the ledge where the graph's walks from the head
  nodes did not is not traced.
- Left on `mp_ship` (seed: stalled bot-ticks): the mast ladder's head at
  (4954-4964, 35-64, 1219) with another bot 34 and 177 units off (1233:
  11, 307: 9), the meetings "The jump cue and the re-proof" lists; the
  head of the ladder at x 3696 from 883 to 992 (233: 5, 1031: 4, 1227:
  4); the stairwell over the drop to (5404, 354, 204), from (5451, 350,
  240) (1275: 10). Seed 661's fall is an unstick spell from (6198, -67,
  108) to 56; seed 969's death at (4973, -33, 616) is under the mast.
  `mp_dawnville`'s falls are spells off (-1200, -16934, 97) and (-1641,
  -18304, 94), about 50 down. Traced and fixed in "The recheck's
  leftovers" below, which the last column measures.

### 3.7 The recheck's leftovers

Each leftover above traced per tick (`ship_stalls` `TRACE=`, with a
temporary per-tick log of the bot's view and cmd), on the recheck's last
column, release, 1.1:

- The mast hatch at x 3696 (seeds 233, 1031, 1227). Off the rungs at
  (3704.9, 57.9, 992) bound for the exit node (3705, 85, 992) and on to
  (3648, 71, 994), the bot read the exit as passed 27 short of it: nearer
  the next node than the exit is (`Follower::follow`, the pass loop's
  `past`). Headed straight for (3648, 71), it crossed the hatch at
  (3687, 65), fell to the deck at 760 and climbed again (seed 1031, t2456
  to t2475, then again from t2540). `past` now needs floor all the way to
  the next node (`straight_floor`, the string-pull's probe). Seeds 233,
  1031 and 1227 stall 0;
  `nav::follower::tests::a_walk_on_that_falls_at_the_weapons_scale_is_not_taken`
  holds the exit from the same spot. VERIFIED (trace, seed 1031; the
  table below).
- The crow's nest's risky drops (seed 969's death; part of seeds 1233
  and 307). Its head nodes (4964, 36, 1219) and (4964, 93, 1219) each
  have a risky edge down the hatch to (4929, 68, 692). After a meeting
  at the head the ladder edge (4964, 64, 1219) -> (4959, 64, 692) was
  avoided, and the plan round it took the risky drop, which `RISK_COST`
  only made dear. In seed 969 bot 5, bound from (4964, 93) for (4964, 36)
  and the drop, took `unpin_yaw`'s heading of -126 degrees at t2623, crossed
  the hatch at (4957, 59), fell past the rungs to 616 and died. A plan
  that avoids stuck edges now takes no risky edge (`Search::run`); when
  none goes round, the plan through the stuck edge comes next, as before
  (`nav::follower::tests::a_plan_round_a_stuck_edge_takes_no_risky_drop`). Seed 969
  has no death. VERIFIED (traces, seeds 969 and 1233, whose bot turned for
  the drop at t3414; the graph's edges, `nav_build` `EDGES=1`).
- The stairwell's jump drop (seed 1275). (5402, 321, 344) -> (5404, 354,
  204) is a jump edge, 140 down, which only a forward walk proves
  (`walk_sliding` arms the jump for no other gait). `Bot::steer` backed
  every waypoint more than `BACK_DOWN_HEIGHT` under the feet that is no
  run off, so the bot crept backwards at it, the jump cue fired while it
  backed (cmd forward -15, up 127, t3045), and the jump put it on the
  stair at 378, down which it slid to (5514, 360, 204). Running back west
  for the node it hopped in the crease at (5451, 350, 240) until the stall
  (t2997 to t3093). A jump edge is now never backed. Seed 1275 stalls 0.
  VERIFIED (trace, seed 1275).
- The spar off the crow's nest (seed 307, and seed 1233's first trip).
  Bound for the spar at (4888, 65, 1212), the bot came onto the rim node
  (4929, 61, 1254) at the pace its jump up from the head left it; the walk
  on from there missed the spar (`edge_holds`), so the edge was avoided
  and the plan reset, and the reset dropped the roam's destination. The
  next roam went back down the ladder and met the next bot coming up
  (t312). Now a drop more than a step down whose walk on from rest on
  the node arrives is taken from rest there, as `Follower::flings` takes
  its drops; from rest the bot walks onto the spar (t316). Holding for
  any failed edge brought a bot to rest on the hull rib at (2214, -325,
  -48) and its next plan's jump edge, which the graph proved with a
  running start, slid it into the crease at (2189, -292, -45) (seed 603,
  22 stalled bot-ticks); holding for a run off a rim stopped bots at each
  of `mp_depot`'s pit drops at 212 in turn (seed 149, 36). Neither is
  held now. VERIFIED (traces, seeds 307, 603 and 149; 603 and 149
  measured with each change switched off in turn).
- The slope at (-1193, -16944, 102) on `mp_dawnville` (seeds 239, 313).
  Up the slope the body passed the node 12 under it, 4 units off the
  line, and `edge_holds` took the walk on as proved: it exempted any body
  more than `ARRIVE` under the node, meant for one on a ladder under its
  head. From there the walk on to (-1193, -16989, 119) pins
  (`Walked::Fell`, a test walk from the traced spots), as the bot did, at
  (-1199.6, -16934.8, 97.9) for 18 ticks; the unstick spell then walked it
  53 down the slope, which the detector counts as a fall. The exemption
  is now for a body on the rungs only (`edge_holds`' `on_rungs`). With
  this change alone on the recheck's tip, seeds 239 and 313 fall 0 and
  the bot plans round the edge from the node (t1071). VERIFIED (traces,
  seed 239 on the tip and with the change).
- The crate at (6207, -90, 80) (seed 661). Run into at 189 units/s on
  the jump edge (6207, -58, 56) -> (6207, -90, 80), the body slid west
  along the crate's face at 52 units/s. INFERRED (that slide): the face
  stands about 15 degrees off square to the edge. VERIFIED (trace, seed
  661): the
  bot read the tick as pinned (its pace toward the top was 0.8 a tick)
  and jumped at (6200, -60), where the walk, which reads a tick pinned off
  the distance moved (2.6), slid on to the corner. It came down on the
  80 crate's edge at (6189, -67), jumped again onto the 108 crate beside
  it, stalled there and the spell ran it off the far side to 56. On the
  ground a tick is now pinned only when the body also moved under the
  pinned pace (`Bot::think`); the bot slides to (6199, -61), jumps there
  and lands on the crate (t156). VERIFIED (measured, the seed sets, and
  traces of seeds 409 and 905): read off the distance moved in the air
  too, as the walk does everywhere, bots sliding on the hull's curve
  toward (2176, -319, -32) never jumped, and the hull crease at (2189,
  -292, -45) held bots in 2 to 16 of the 768 seeds (80 to 1683 stalled
  bot-ticks) as the other changes varied, in none on the recheck's tip.

VERIFIED (measured, the recheck's detector and seed sets, base the
recheck's tip; stalled bot-ticks / falls / deaths, `seated` the stalled
ticks in a UO vehicle's seat, which `ship_stalls` now prints):

| map | the recheck's tip | the leftovers fixed |
|---|---|---|
| `mp_ship` 1-1535 odd | 43 / 1 / 1 | 41 / 4 / 1 |
| `mp_dawnville` 1-383 odd | 0 / 2 / 0 | 0 / 1 / 0 |
| `mp_depot` 1-767 odd | 8 / 5 / 0 | 0 / 2 / 0 |
| `mp_cassino` (UO, `tdm`, 2400) 1-63 odd | 31 / 0 / 21, 31 seated | 70 / 0 / 18, 70 seated |
| `mp_uo_stanjel` (UO, `tdm`, 2400) 1-63 odd | 28 / 1 / 0 | 0 / 1 / 0 |

The recheck's tip gave 21 deaths on `mp_cassino` here, the table above
22. VERIFIED (the same runs): every leftover the recheck listed is gone: `mp_ship` seeds 233, 307,
661, 969, 1031, 1227, 1233's mast stall and 1275, `mp_dawnville` 239 and
313. So are `mp_depot` 641's 8 (the pit at (-1432, 2083, 212)) and its
falls in 437, 483, 639 and 677, and `mp_uo_stanjel` 21's 10 and 41's 18
at (-629, 956, 352) and (-767, 996, 352). INFERRED (the pin rule alone
among the changes, each switched off in turn, brings them back; not
traced): the stanjel bots jumped off their pace. Seeds that changed for
the worse:

- `mp_ship` 1233 (28) and 1521 (10, 2 falls): the stairwell. Two bots
  pressed at its top at (5343, 333, 352) for 100 ticks, then the forward
  run off the drop to (5404, 354, 204) jumped at the rail and came down
  in the crease at (5445, 355, 292) (1233, t2082 to t2148). VERIFIED
  (trace, seed 1233; 1521 not traced). INFERRED: the bot's run differs
  from the walk's, which starts on the node.
- `mp_ship` 1381's death: two bots met head-on on the spar at
  (4676, 64, 1172); the stall's unstick spell headed along the spar a few
  degrees off it and ran off its side to 535. VERIFIED (trace). INFERRED
  (the spar's traffic): more bots reach the spar since the rim's drop is
  taken from rest.
- `mp_ship` 991: a bot ran into another passing at (3789, -207, 352)
  and stood against it; the stall's spell walked 50 down the dome's
  slope to 303, which the detector counts as a fall. VERIFIED (trace).
  797 falls from the same spot, not traced. 1345 (3) at (4195, 504, 83),
  not traced.
- Not traced: `mp_dawnville` 243, a spell off (1208, -15099, -23) to
  -73; `mp_depot` 249, a spell off the pit's rim at (-1251, 2095, 227),
  where 529 already fell on the recheck's tip.
- `mp_cassino` 19 (61) and 31 (9) are drivers in the seat
  (`seated`); no seed has a stall on foot, as before. VERIFIED (the
  same runs).

VERIFIED (measured on the same sets): tried and dropped, pinned off
the distance moved in the air too (above), and the follower's walk on
along a jump edge run as a bot (`as_a_bot`: no room test, the bob) on
top of the kept rule, which cleared seed 1233's stairwell but trapped
seed 113 in the hull crease (`mp_ship` 97 / 2 / 1). VERIFIED (traces,
seeds 307 and 661): keeping the roam's destination when an edge is
avoided at the rim cleared seed 307, but seed 661's bot replanned for
the next drop at (2560, -127, 385) and fell off the hatch's lip there to
its death; dropped too.

### 3.8 Bodies in the way

Retail has no bots; this section is measured on vcod-server only.

Before, the graph knew nothing of bodies. A bot that met another player
on an edge ran into him until the follower's stall count gave the edge
up (40 ticks without closing, `STUCK_TICKS`), or its own 10-tick stall
circle sent it on an unstick spell, and the next plan took the edge
beside it past the same body: one 2 s stall per edge the body stood
on. VERIFIED (measured, `ship_stalls` with the edge tally below, master
55164194d, `dm`, 10 bots, shoot off, 4000 ticks, seeds 1-127 odd): of
the edges the followers gave up on, those with another body within 64
units were 458 of 527 on `mp_carentan`, 790 of 835 on `mp_harbor` and
814 of 1109 on `mp_ship`; on `mp_uo_stanjel` (UO `tdm`, 2400 ticks) 58 of
410.

Two rules now, in the follower, run by the driver for every game whose
`BotWorld::SHUNS_BODIES` is on (CoD1, 1.5 and UO; off for CoD2 and CoD4,
whose `PARTS_MATES` plans round a still teammate, bot-objectives.md
11.5 and 12.7):

- Held up (`Follower::bodies_in_way`). A bot on the ground, off the
  rungs, fighting nobody, slower than 60 units/s for `BODY_TICKS` (4)
  with another body off the rungs within 48 across and 64 up or down
  toward its next node, drops its plan. The next keeps off the nodes
  that body's box stands over (`NavGraph::nodes_in_box`, two
  half-widths, a step) and the node under way when he stands on its
  edge, for 60 ticks (`SHUN_TICKS`), and starts at a node the bot walks
  to: when every body it keeps off stands still and none, nor the bot,
  stands by a ladder, not one under them or whose leg from the bot runs
  into one (`Follower::starts_clear`, bot-objectives.md 4.2.3). A plan
  that finds no way round goes through them
  (`Search::shunning`, then the same search without them); so does one
  whose first two legs from the body pass within two half-widths of
  him, since the search never keeps off its start. No second plan round a
  body while the first's nodes are kept off. The tick it plans round,
  the bot's stall circle starts again (`BotView::detour`): the circle
  and the rule fired on the same tick, and the spell walked the bot off
  its new plan. Any team counts: a dm or shoot-off enemy blocks as a
  teammate does, and so does a human.
- Head-on (`Follower::stand_aside`). With no way round, a bot that meets
  head-on one it gives way to (any player not a bot, by his velocity;
  any bot in a lower slot, by its follower's waypoint,
  `bots::driver::oncoming`) heading at it within the same reach stands
  aside: on a node one or two level edges off across the line between
  them, two half-widths clear of it (`NavGraph::sidestep`), else 64
  straight back. It rests there (`BotView::stop`) until no such body is
  ahead of it within 96 along the way it came, for at most 60 ticks,
  then plans again; not again for 60. Of two bots exactly one gives way.

INFERRED (the traces, a temporary per-tick log of the follower): a
plan's start is the node nearest the body or one it walks to
(`walkable_start`, which walks the world with no bodies in it), and two
bots meeting on `mp_uo_stanjel`'s slope at (1, 2885, -154) both planned
from the node between them, round each other every 10 ticks, each plan
restarting the stall circle, for 12 s and more (seeds 7 and 105, 642
and 756 stalled bot-ticks); hence the first-two-legs rule and one plan
round per shun.

Measured with two tallies added for this (`Server::bot_edge_stalls`,
read by `ship_stalls` and `bot_match`): the edges the followers gave up
on and those with another body within 64 units, and in `ship_stalls`
the bot-ticks held up by a body (moving under 60 units/s with another
within 64 across and 64 up or down toward the waypoint, not holding on
purpose). `bot_match` adds the mean time from a round's start to its
first objective action (`to objective`).

VERIFIED (measured, `ship_stalls`, `dm` 10 bots shoot off 4000 ticks,
seeds 1-127 odd; `mp_uo_stanjel` UO `tdm` 2400 ticks; master 55164194d
then this change; stalled bot-ticks / falls / edges given up / those by a
body / bot-ticks held up by a body):

| map | master | bodies in the way |
|---|---|---|
| `mp_carentan` | 0 / 0 / 527 / 458 / 20 907 | 0 / 0 / 55 / 31 / 11 380 |
| `mp_harbor` | 0 / 0 / 835 / 790 / 41 341 | 0 / 0 / 79 / 67 / 23 555 |
| `mp_ship` | 47 / 1 / 1 109 / 814 / 33 713 | 0 / 2 / 385 / 99 / 19 428 |
| `mp_uo_stanjel` | 0 / 2 / 410 / 58 / 4 130 | 0 / 2 / 382 / 20 / 2 965 |

`mp_ship`'s second fall (seed 65, an unstick spell off (3744, -792, 27)
to -58) is not traced. With the plan round after 10 ticks held up
instead of 4, the same sets gave up 215 / 341 / 616 / 391 edges and held
17 326 / 35 406 / 27 422 / 3 836 bot-ticks: the 4-tick wait keeps most
meetings under half a second.

VERIFIED (measured, `bot_match`, shoot on, 12 000 ticks, seeds 1-6, the
same two commits; stalled bot-ticks, kills, mean seconds to a round's
first objective action):

| set | master | bodies in the way |
|---|---|---|
| 1.1 `sd` 6 bots, `mp_carentan`, `mp_harbor` | 72, 531, 38.5 s (113 rounds) | 0, 524, 38.0 s (115) |
| 1.1 `tdm` 10 bots, `mp_carentan`, `mp_harbor`, `mp_ship` | 1 658, 3 139 | 221, 3 167 |
| UO `sd` 6 bots, `mp_uo_stanjel`, `mp_cassino` | 55, 420, 35.8 s (97) | 23, 424, 36.4 s (95) |

`mp_ship` has no `sd`. `tdm`'s stalls were `mp_ship` seeds 1 (1 162), 2
and 4 and `mp_carentan` seed 3 on master; `mp_ship` seeds 2 to 6 on this
change (26, 6, 177, 12; not traced). Kills hold within the per-seed
noise. The time to the objective moves inside it too: the meetings this
removes cost a bot a second or two, against rounds of 25 to 45 s.
Ladder meetings keep their own rules (`ladder_yield`, `head_on_yield`,
`abreast_yield`, `rising_hold`, section 3 above): this applies on the
ground only, and the mast ladder's head meetings on `mp_ship` are
unchanged.

### 3.9 The ship's leftovers

Retail has no bots; this section is measured on vcod-server only. Each
leftover traced per tick (`ship_stalls` `TRACE=`, `bot_match`
`STALLS=1`, and a temporary per-tick log of the follower and the cmd),
release, 1.1, on "Bodies in the way"'s tip (ae407a223):

- The item's seeds (6 bots, `dm`, shoot off): 1233 and 1521 (the
  stairwell crease at (5445, 355, 292)), 991 and 797 (the dome slope at
  (3789, -207, 352)) and 1345 stall 0 with no fall or death on that tip.
  VERIFIED (measured).
- `mp_ship` 1381's death on the spar at (4676, 64, 1172). Held up by a
  bot coming the other way, the follower dropped its plan for one round
  him (t1573), and the search took 7 ticks. With no waypoint and its
  last 69 units off, past `WAIT_REACH`, the bot was not held and ran a
  random heading (`Bot::think`'s wander) east-south-east off the spar's
  side, fell to (4924, -18, 535) and died. VERIFIED (trace). The plan
  round a body is now waited for where the body stands
  (`Follower::rest_point`,
  `nav::follower::tests::a_body_waits_where_it_stands_for_the_plan_round_a_body`);
  the seed has no death.
- The deck pocket at (3527 to 3581, -165 to -7, 352) (`bot_match` `tdm`
  seeds 4 and 5, 6 and 177 stalled bot-ticks). Its one plain way north is
  the edge (3581, -7, 352) -> (3549, 33, 352) round the end of a block
  whose south face stands at y 8 for x 3549 and over: a standing box
  passes north only at x 3548 and under (box traces at x 3520 to 3596).
  VERIFIED (traces). The graph's walk proves the edge from the node at a
  run, and from rest at (3578, -7) too. VERIFIED (the walk). A bot
  failed it twice over: a remembered spot turned its keys to a back key
  and a strafe (forward -97, right -41), which retail scales by 0.7 and
  0.8 (`pmove::SCALE_BACK`, `SCALE_STRAFE`), and against the face its
  speed along it fell from 27 to 8 units/s until its stall circle fired
  (seed 5, t7613 to t7638); and goals flipping between noises replanned
  it to a stop at the corner (seed 4, t3850 to t3880). VERIFIED
  (traces). Avoided twice, the edge is dead, and the pocket's other way
  out is the risky drop (3496, -96, 352) -> (3450, -96, 272), which no
  plan with an edge avoided takes: every
  plan failed and the bot rested 20 ticks at a time until the dead edge
  ran out 200 ticks on (seed 5 bot 8, level ticks 7640 to 7955). VERIFIED (trace,
  the follower's avoid and dead lists; `nav_build` `EDGES=1`). Two
  changes: the last plan, round the dead edges only, may take a risky
  drop at `RISK_COST` (`Search::risking`,
  `nav::follower::tests::a_plan_round_a_dead_edge_takes_a_risky_drop`; the plan
  round a stuck edge still takes none, as seed 969 needs); and under
  `RECALL_PACE` (66 units/s) the keys keep the path's own run with no
  pre-aim (`Bot::think_wander`,
  `bots::walk::tests::a_slow_body_keeps_the_path_under_a_recall`).
- A health item on the ledge at (4603, -586, 52) (`tdm` seed 5 on the
  pre-aim change, 388 stalled). A hurt bot's heal goal kept the
  destination of its fight's plan, the hold floor node (4578, -576, -64)
  116 under the item: within `RETARGET` (128) of the point, the goal had
  not moved. Arrived there, it walked at the point under the ledge
  while the item lay. VERIFIED (trace: `view.survive.heal`, the
  follower's `dest`). A destination more than a jump off the height of
  the node a plan to the point ends at (`NavGraph::goal_node`) now
  reads as moved, for a parked plan too (`Follower::follow`,
  `nav::follower::tests::a_goal_a_floor_off_its_destination_is_planned_for_again`).
- Two health items a hurt bot flipped between (`tdm` seeds 11 and 24
  on the changes above, 210 and 741 stalled). The item was the nearest
  across, picked afresh each tick: between one on the hold floor at
  (4557, 631, -63) and one on the deck at (4418, 579, 56) the pick
  changed as the bot moved and it paced between their ways at (4450,
  700, -64) (seed 11); and the way to one at (5058, -319, 92) climbed the
  stairwell over (5402, 321, 344), more than `HEAL_HEIGHT` (200) over
  it, where the item dropped out, the bot's other goal took the jump drop
  back to 204, and the item came back (seed 24). VERIFIED (traces,
  `view.survive.heal` per tick). The item walked to is now kept while it
  lies within `HEAL_REACH` across, at any height
  (`retreat::nearest_pack`'s `held`, `Bot::heal_at`,
  `bots::retreat::tests::a_hurt_bot_keeps_to_the_health_item_it_walks_to`).
- `ship_stalls` seed 65's fall (10 bots). The roam ended at (3744, -794,
  27), at the foot of a slope the walk up to (3744, -767, 40) climbs only
  at a run: from rest the body hops in place, off the ground. VERIFIED
  (walks from the node at a run and from rest). The next plan, made while
  the body still came down onto the node at 137 units/s, started at
  (3744, -767, 40), nearest it then; the bot pressed at it from the foot
  until its unstick spell ran down the graph's own plain drop to
  (3714, -800, -64), which the detector counts as a fall. VERIFIED
  (trace). Not changed; the seed has no fall on this tip.
- `ship_stalls` seed 9's fall (10 bots): the spell's fall is from the
  mast deck at 480 to 352, where the plan was headed. Before it, the bot
  on the platform at (3461, -189, 798) went for the drop to (3423, -192,
  664) and fell past it to 480. VERIFIED (trace). Not traced further.
- Tried and dropped: steering a climb whose foot stands aside of the
  rungs (`NavGraph::face_ahead` finds none) at the rungs' middle on the
  foot's side, for the hold ladder (3264, 602, -64) -> (3297, 576, 56),
  where a bot run straight at the head from the east pinned on the wall's
  end north of the rungs at (3289, 596, -64) (`tdm` seed 12). Over the
  64 seeds below the edges given up rose from 385 to 687, bots ending off
  the graph at (3590, 198, 616); only on the foot's floor, 687.
  VERIFIED (measured).
- Left: that hold ladder; the mast ladder at x 3808 between 485 and 616
  and the shelf ladder at (5352, -70) between 352 and 448, each one
  bot on the rungs under a body at the head (`tdm` seeds 6 and 4 before
  the health item change: 4 and 11 stalled bot-ticks; VERIFIED,
  measured, positions only); the mast ladder's head meetings at (4954
  to 4964, 35 to 64, 1219) and the jump cue's routing leftover ("The
  jump cue and the re-proof"), which no run here showed.

VERIFIED (measured, ae407a223 then this change; `ship_stalls` `dm` 10
bots, shoot off, 4000 ticks, seeds 1-127 odd: stalled bot-ticks / falls /
deaths / edges given up / those by a body / bot-ticks held up by a body;
`bot_match` 1.1 `tdm` 10 bots, 12 000 ticks, `mp_carentan`, `mp_harbor`,
`mp_ship`, seeds 1-6: stalled bot-ticks, kills):

| set | ae407a223 | the leftovers |
|---|---|---|
| `ship_stalls` `mp_ship` | 0 / 2 / 0 / 385 / 99 / 19 428 | 0 / 1 / 0 / 384 / 107 / 19 337 |
| `bot_match` `tdm` | 221, 3 167 | 23, 3 092 |
| `bot_match` `tdm` `mp_ship` seeds 7-24 | 125 | 173 |

The 23 are `mp_ship` seed 1, a bot at (3459, 427, 352) bound down the
drop to (3423, 547, 129), not traced. Seeds 7-24 stall at the hold
ladder at (3280, 575), the mast ladder at x 3808, the hatch ladder at
(3359, 512) and the shelf slot at (5384, 289, 396) above the stairwell's
drop to 204; not traced.

Seeds 7-24 rose, so each of the five changes was switched off in turn
(a temporary environment switch per change, not kept), alone and
leaving the others on. A rerun of ae407a223 is the same to the bot-tick,
so its spread is the spread across seeds: one seed with a stall of
several hundred bot-ticks (a heal goal under a ledge, two items
flipped between, the dead-edge pocket) moves a block of 18 seeds by more
than any change. VERIFIED (measured; `bot_match` 1.1 `tdm` 10 bots,
12 000 ticks, `mp_ship` only; stalled bot-ticks for seeds 1-6 and 7-24,
kills over 1-24):

| build | 1-6 | 7-24 | kills |
|---|---|---|---|
| ae407a223 (and again) | 221 | 125 | 3 739 |
| all five | 23 | 173 | 3 711 |
| the wait round a body alone | 99 | 452 | 3 823 |
| the risky last plan alone | 24 | 411 | 3 749 |
| no pre-aim when slow alone | 1 319 | 1 183 | 3 644 |
| the floor-off retarget alone | 90 | 834 | 3 785 |
| the held health item alone | 85 | 305 | 3 663 |
| all but the wait | 0 | 371 | 3 782 |
| all but the risky last plan | 80 | 247 | 3 737 |
| all but no pre-aim when slow | 0 | 1 028 | 3 827 |
| all but the floor-off retarget | 172 | 177 | 3 761 |
| all but the held health item | 15 | 285 | 3 800 |

No change alone takes ae407a223's 7-24 under 125, and every build with
one change left out stalls more over 1-24 than all five (196). Over a
wider block, seeds 25-72, ae407a223 stalls 3 153 bot-ticks (seeds 48,
59, 31, 52 and 53 at 246 to 860 each) and all five 728 (none over 161);
kills 7 542 and 7 450. VERIFIED (measured, the same runs). Seeds 7-24
are a block where ae407a223 drew few long stalls, not a regression of
one change: over seeds 1-72 the stalls go from 3 499 to 924 and kills
from 11 281 to 11 161 (-1.1%).

### 3.10 A goal far off the graph, the ladders again, 2026-11-14

Retail has no bots; this section is measured on vcod-server only. Traced
per tick (a temporary per-tick log of the follower, the cmd and the
goal), release, on c6d7e1bd9.

- UO `tests/bots.rs` `uo_tdm_games_that_stalled_or_never_sprinted` seed
  43 (bot-objectives.md 10.8): a bot bound for a noise at (4146, -2366,
  212), 220 over the nearest node (4129, -2352, -8), turned at the foot
  of mp_cassino's roof jump (4851, -1296, 256) to (4896, -1337, 280)
  between the foot and the top every two to three ticks for 12 s. The
  follower read a point goal as moved when its destination node stood
  more than `RETARGET` (128) off the point, and for a point that far off
  the graph its own node does: every tick the plan was parked and the
  one parked the tick before taken up (`PARK_TICKS`), so the waypoint
  went back to the state of two ticks before. VERIFIED (trace: the
  follower's reset from the moved branch on 134 of 255 traced ticks,
  the goal constant). A point now moves when it lies more than
  `RETARGET` off its destination and the node it maps to does too, or a
  floor off it as before (`Follower::follow`,
  `nav::follower::tests::a_goal_far_off_the_graph_keeps_its_plan`). A point on
  the graph reads as before.
- mp_ship's ladder stalls, `bot_match` 1.1 `tdm` 10 bots, 12 000 ticks,
  seeds 1 to 72, `STALLS=1` (each 12 s window's start). VERIFIED
  (measured, positions only):
  - The shelf ladder at (5352, -70), 352 to 448, with no other body
    near: seeds 7, 16, 21, 26, 30, 41 and 55. Traced on seed 7 (bot 7,
    t5500 to t5745): up the ladder, along the shelf at 448 to (5343,
    -155), down to the slot at (5403, -160, 396), off the drop for the
    stairwell floor at (5405, -192, 204), landed on the floor at 352
    instead; the follower planned again from there without the edge
    (the drop onto a floor partway, section 3) and the plan went back
    up the ladder to the same drop, three times in 12 s. VERIFIED
    (trace). No meeting.
  - The hold ladder at (3280, -440), -64 to 56, its head (3337, -440,
    56): seeds 1, 4, 17, 20 and 21. Seed 4 (bot 4, t245 to t485): up
    the ladder, pinned by a teammate standing at (3376, -404) on its way
    on, then bound back down, it waited aside for two climbers in turn,
    the second of which stood fighting 11 units off the head for 35
    ticks (`ladder_yield`'s wait holds while a body off the rungs stands
    between the spot and the rungs). Seed 1 (bot 2, t11640 to t11890):
    two teammates held still at (3318, -415) and (3334, -441), and the
    bot pressed between them at the head, went down, came back up. Each
    a crowd at the head in a fight. VERIFIED (traces). INFERRED: a
    rule for these trades one wait for another; not changed.
  - The ladder at x 3354 (its head (3370, -380, 56), top 352): seeds 10
    and 44, positions only. The mast ladder at x 3808: no stall in the
    72 seeds. VERIFIED (measured).

VERIFIED (measured; c6d7e1bd9 then the two changes of bot-objectives.md
10.8 and this section; `bot_match` 1.1 `tdm` `mp_ship` 10 bots 12 000
ticks; stalled bot-ticks per seed block, kills over 1 to 72; `ship_stalls`
`dm` 10 bots shoot off 4000 ticks seeds 1 to 127 odd: stalled bot-ticks
/ falls / deaths / edges given up / those by a body / bot-ticks held up
by a body):

| set | c6d7e1bd9 | both changes |
|---|---|---|
| `bot_match` seeds 1-6 / 7-24 / 25-72 | 113 / 202 / 1 213 | 56 / 334 / 994 |
| `bot_match` seeds 1-72, kills | 1 528, 11 270 | 1 384, 11 398 |
| `ship_stalls` `mp_ship` | 0 / 1 / 0 / 364 / 101 / 21 060 | the same |

Inside the per-seed spread on `mp_ship`; the change closes the UO gate.
c6d7e1bd9's 1 528 over seeds 1-72 against the 924 above is the base's
own: the CoD1 script draws moved every spawn pick.

### 3.11 The pass on threads

The bots' pass works its costly per-bot parts out on worker threads
(docs/dev/server-tick.md, "The bots' threads") and moves every bot as it
did on one thread. VERIFIED (release `bot_match DIGEST=1`, 12 bots, 2000
ticks, seeds 1 and 2, on 1.1 mp_carentan `tdm`, UO mp_cassino `tdm`, CoD2
mp_toujane `tdm` and CoD4 mp_crash `war`: the same digests before the
threads, serial and on eight threads, 2026-11-14; `bot_threads::`, one
match per game serial against four threads, every tick's cmds and bodies).
The gate catches a plan that reads wrong: worked out from a bot's
generator with one bit flipped, the bots part at tick 5 on 1.1, 4 on CoD2
and 63 on CoD4. VERIFIED (`bot_threads::`, 2026-11-14). With the objective
tactics (bot-objectives.md 13) merged in, 1.1 mp_carentan `sd`, UO
mp_cassino `ctf`, CoD2 mp_toujane `sd` and CoD4 mp_crash `sd` give the
same digests serial, on four threads and on the tactics branch's own tip
(54db31752), seeds 1 and 2; `bot_threads::` covers `sd` (UO `ctf`) beside
`tdm`. VERIFIED (release `bot_match DIGEST=1`, 12 bots, 2000 ticks,
2026-11-14). The posts, the hot sites and `stand_room` are dealt or felt
before the plans and reach them in the views; the route's `SPREADS` reads
`Bot::tactics` through `RouteIn`. INFERRED (`driver::step`).

- The plan budget stays shared and spent in slot order. A route worked out
  on a worker searches from a full budget (4000), and the loop takes it only
  while its own budget left is at least `PLAN_SLICE` (2000), then spends
  what the worker's search spent. INFERRED (`Follower::plan`: a search
  runs the least of the budget and `PLAN_SLICE`, a follower plans at most
  once a tick, and from either budget the same slice stops at the same
  node). No budget is split, so no plan moves.
- A bot's route reads the followers of the bots before it twice: the way it
  gives a teammate queued behind it (`give_way`) and the bodies it stands
  aside for (`oncoming`, the lower slots' headings after their routes this
  tick). A plan reads them as pass 3 starts; the loop compares the way given
  through the view, and the bodies only when the plan read them
  (`Follower::stand_aside` reads them past its own tests). INFERRED
  (`driver::route`). Read for every route, the bodies sent 19 341 of 1.1's
  47 892 planned routes back to the ticking thread; read only when needed,
  `bots/route` fell from 0.43 to 0.03 ms a tick. VERIFIED (measured,
  mp_carentan `tdm`, 12 bots, 2000 ticks, seeds 1 and 2, 2026-11-14).
- A crease cell keeps the verdict felt from the first spot read in it, so a
  drop probe on a worker reads the level's cells and keeps those it felt
  aside; the loop keeps its probe only where no cell it felt was filled
  since with another verdict (`Creases::merge`), else probes again.
  INFERRED (`nav::CreaseRead`).
- The loop took 47 625 of CoD2's 47 940 routes and 12 505 of its 12 533
  drop probes from the plans, CoD4 47 592 of 47 940 and 4 948 of 4 962.
  VERIFIED (counted, the digest runs above).
- The cover looks come after every bot's sense, and on threads in each
  bot's plan, after the objective roles: a look writes only its own bot's
  spot and only `Bot::think` reads one. INFERRED (`driver::land_covers`;
  `BotView::cover`'s one reader is `cover_engage`).

| game, map, 12 bots | `head/bots` before: mean / p50 / p99 / max ms | after | tick before: p50 / p99 / max | after |
|---|---|---|---|---|
| 1.1 mp_carentan `tdm` | 2.31 / 1.75 / 8.94 / 14.5 | 1.54 / 1.01 / 6.65 / 9.4 | 3.55 / 11.10 / 16.0 | 2.39 / 8.20 / 10.9 |
| UO mp_cassino `tdm` | 2.13 / 1.77 / 9.10 / 12.3 | 1.50 / 1.06 / 8.30 / 12.7 | 3.82 / 11.33 / 14.9 | 3.44 / 10.96 / 15.7 |
| CoD2 mp_toujane `tdm` | 1.22 / 1.13 / 2.65 / 6.5 | 0.77 / 0.70 / 2.05 / 6.3 | 2.33 / 4.19 / 10.3 | 1.71 / 3.52 / 8.3 |
| CoD4 mp_crash `war` | 1.37 / 1.18 / 3.83 / 9.3 | 1.12 / 0.92 / 3.52 / 11.9 | 2.46 / 5.40 / 15.9 | 2.23 / 5.22 / 20.3 |

VERIFIED (release `bot_match TICKSTATS=1 JOBS=1`, seed 1, 2000 ticks,
the default four threads after; run at normal priority on a 30-core
machine whose other jobs ran at idle priority, 2026-11-14).

- A tick's plans take at least its slowest bot's plan: on CoD2 that
  averaged 0.25 ms of 0.8 ms of plans a tick, and four threads ran the
  pass as fast as eight (`head/bots` 0.95 against 0.98 ms on CoD2, 1.59
  against 1.67 on 1.1). The slowest ticks are one bot's long search or
  cover look, which no thread count splits. VERIFIED (measured, the runs
  above and their eight-thread twins).
- Threads started afresh each tick cost more than they saved (`bots/plans`
  0.94 ms against 0.70 ms of the same work on one thread: 0.22 ms
  starting them, 0.53 waiting on them); parked workers woken by the job
  joined it 0.1 to 0.4 ms late; woken after the nav tick and spinning
  until the plans are in, `bots/plans` takes 0.34 ms. VERIFIED (measured,
  CoD2 mp_toujane `tdm`, 12 bots, 2000 ticks).
- On a machine with more runnable threads than cores the pass on threads
  ran slower than serial (CoD2 `head/bots` 4.6 against 1.6 ms, threads
  started each tick, a load of 100 on 30 cores): its workers waited for a
  core. `VCOD_BOT_THREADS=1`
  runs it serial. VERIFIED (measured, 2026-11-14).
- What stays on the ticking thread: CoD2's 0.77 ms is `bots/moves` 0.26
  (the cmds through `ClientThink`), `bots/plans` 0.36 and `bots/sense`
  0.10 (the enemy sight: the games' levels are not `Sync`); 1.1's
  `bots/probes` keeps 0.26 ms (the lob probe and `pre_think` stay
  serial). VERIFIED
  (measured, the runs above).

### 3.12 The leftovers, 2026-11-17

Retail has no bots; everything here is measured on vcod-server. The
detector is `ship_stalls` (`dm`, 6 bots, 4000 ticks, shoot off, release,
1.1, `VCOD_BOT_THREADS=1`); a row is stalled bot-ticks / falls / deaths,
then the edges the followers gave up on (40 ticks without closing, or an
unstick spell). On master c65001bfe: `mp_ship` seeds 1-1535 odd 178 / 2 / 1,
2 142 given up (seed 113's 178 in the hull crease at (2189, -289, -48),
the death at the hold ladder's foot (4317, -148, 56)); `mp_depot` 1-767
odd 0 / 3 / 0, 384 given up (all three falls off the pit's rim at
(-1251, 2095, 227)). VERIFIED (measured).

- The walk on along a jump edge (`Follower::edge_holds`) keeps the
  walk's room test. Run with the bot's own jump (`as_a_bot`: the bob, no
  room test) for a third time: `mp_ship` 0 / 2 / 0 but 4 026 edges given
  up, `mp_depot` 0 / 3 / 0 (the same three seeds) and 403. No crow's nest
  stall either way, so the 2026-10-21 regression ("The jump cue and the
  re-proof", above) is gone, but the bot's jump in the walk on gave up on
  nearly twice the edges for one hull stall less. VERIFIED (measured,
  the seeds above each way).
- Drops a forward run misses. The flood proves a drop by a forward run,
  else a back down at a run, else (near a ladder) a creep (`walk_to`). A
  bot backs toward a waypoint only more than 64 under it
  (`bots::BACK_DOWN_HEIGHT`), and the follower takes a drop the run misses
  as backed (`edge_holds`, `backs_short`). `nav_build BACKED=1` lists the
  plain edges more than a step and no more than 64 down whose forward walk
  node to node does not arrive: `mp_ship` 134 (100 no deeper than a jump,
  22 of them within 96 of a ladder; 34 deeper, 19 of them near one),
  `mp_depot` 64 (56; 8, none near one), `mp_carentan` 19 (17; 2),
  `mp_hurtgen` 53 (43; 10), `mp_rocket` 25 (23; 2). VERIFIED (measured).
  Down no more than a jump, `edge_holds` walks the edge on forward from
  the body and plans round it on a miss. Deeper, the bot ran them unless
  they were more than 64 down; it now backs them as well
  (`Follower::backs_off`, `BotView::back_drop`), the gait that proved them
  and the one the follower already took them by. With that alone:
  `mp_ship` 178 / 2 / 0, 2 154 given up (658 of the 768 seeds ran
  otherwise; seed 489's death is gone), `mp_depot` 0 / 3 / 0, 387 (18
  seeds ran otherwise). VERIFIED (measured, the seeds above). No change
  either way past what reseeding moves: the rule is kept for agreeing
  with the graph. Those no deeper than a jump stay proved by a back down
  no bot runs: the bot plans round one whose walk on misses, and dropping
  them from the graph was not measured.
  With the climber's hold too (the branch tip): `mp_ship` 178 / 2 / 1,
  2 130 given up; `mp_depot` 0 / 3 / 0, 394. The stall is seed 113's
  crease again; the falls are seed 195 and seed 59's (3813, 66, 515) to
  367; the death, seed 1519's at (3263, -13, 480) on the deck under the
  mast, is a new seed where master's 489 was, not traced. VERIFIED
  (measured, the same seeds).
- `mp_streets`' room at (450..710, -3420..-3078, -24): the crouched jump
  (2026-10-17, section 2, "Other rules") took its 5 spawns out. `nav_build
  UO=1 GAMETYPE=tdm LOST=1` lists no lost spawn on the map (226 of 226
  reach the main component, in `tdm`, `sd` and `dm`), and `CROUCH=1` ten
  crouched jump edges from the room's floor at -24 through the south
  window onto the floor at 0, (480, -3392, -24) -> (537, -3444, 0) among
  them. VERIFIED (measured). `bots.rs`'s
  `uo_bots_leave_their_walled_in_spawns` places a bot at (580, -3250, -8).
- The tick that takes a finished graph: section 2, "Build times".
- A walk's body holds weapon 0 with a def built from `moveSpeedScale`
  alone (`Sim::scaled`). Off the sight button, the attack and the sprint,
  which no walk presses, the move reads no other field of the held
  weapon's def: the scale in `walk_move`; the rest goes through the sight
  flag, a grenade's cook or an LMG's deploy. INFERRED (`pmove::pmove`'s
  reads of the def). `nav::walk::tests::a_walk_at_a_weapons_scale_moves_as_the_weapon_held`
  runs every stock weapon held at its own index (owned, its clip full)
  and the scaled body over `mp_depot`'s roof peak at 220 units/s, down
  the far slope and a jump: 32 weapons under 1.1's rules and 63 under
  UO's walk tick for tick alike. VERIFIED (measured). Held at an index
  the body does not own, the run goes on at 190 from its second tick, so
  the test gives the weapon first.
- The climb back to a ladder's head off a climber
  (`Follower::head_on_yield`) bobs under `mp_ship`'s crow's nest plate on
  some starts: off the rungs 8 under the top at (4959.9, 64.5, 1213.5),
  up to 1217.6 short of the head at 1219.1, and back onto the rungs at
  1205, about 6 ticks. VERIFIED (measured: a bot placed on the rungs at
  (4959, y, 1150) backing for the deck, a climber rising from 960; it
  bobbed from y 56 and 71 of the starts at y 56, 59, 64, 68 and 71). The climber kept rising: from y 71
  the bot fell back onto his head at 1197 (`ground` on him), the boxes
  pushed apart and the climber went off the rungs at (4964, 86, 1141) to
  his death at 568. Now a body climbing toward a head holds still on the
  rungs (no key) while another body within 140 above, two half-widths
  flat, is not rising, for at most 60 ticks (`Follower::under_hold`,
  `BotView::rungs_hold`). The climber still under the bot then counts
  for the climb back as a rising one does: before, the bot backed down
  again onto the held climber and slid off him down the hatch (y 56).
  From all five starts the bot is back on the head in 27 to 39 ticks,
  the climber up after it in 95 to 107, and neither dies
  (`tests/bots.rs`
  `a_bot_backing_onto_a_climber_climbs_back_onto_the_crows_nest`, which
  fails with the hold off). VERIFIED (measured).

### 3.13 Open stalls, 2026-11-17

Stalls found by the behaviour pass (fix/bots-behaviour-leftovers) and left
for a nav pass:

- `tests/bots.rs` `uo_bots_fight_and_sprint_in_tdm` (mp_cassino, UO
  `tdm`, six shooting bots, 1800 ticks) fails its 12 s stall check on
  three of seeds 1 to 63 odd, on master 0ec5e3343: `SEED=41` bot 1 on
  foot at (964.9, -1599.6, 28.2), tick 1342; `SEED=45` bot 1 on foot at
  (1546.3, -1623.0, 74.0), tick 752; `SEED=61` bot 5 seated (entity 186,
  seat 1) at (1374.0, -1323.4, 108.3), tick 1510. The gate's default seed
  1 passes. VERIFIED (measured, release). Not traced.
- `re` with S&D's flank parts given to the attackers (tried, not kept,
  bot-objectives.md 9.1): bots of both sides held near (9900, 5800, 160)
  on mp_rocket, seeds 5 and 6, 479 stalled bot-ticks, 11 without the
  parts. VERIFIED (measured). Not traced. Traced 2026-11-26: guards
  posted in the document room's door and a corridor beside it held
  teammates in; no post closes a way since (bot-objectives.md 4.2.1).
  The parts are dealt in `re` again since 2026-11-27 (bot-objectives.md
  9.1.1).
- mp_carentan `re` seed 2's carrier held upstairs at (446, 1799, 160) was
  no nav fault: an escort stood on his next node (bot-objectives.md 4.2).

Rechecked 2026-11-28 on master 3700b7168: `bot_match GAMETYPE=re BOTS=10
TICKS=6000 STALLS=1`, bot-objectives.md 9.1.1's six maps, seeds 1 to 48,
with a control (each bot's start hold drawn off another constant).
VERIFIED (measured, ours, release, the runs of bot-objectives.md 4.2.5
and 4.2.6):

- mp_pavlov's drop by bot-objectives.md 4.2.2's wall came back, 1010
  stalled bot-ticks: a pickup side no body stands on. Fixed (4.2.5).
- mp_dawnville's spot at (335 to 466, -16210 to -16032) is a stair nook
  where a guard pinned a teammate. Fixed (4.2.6).
- mp_rocket: seeds 89 and 36, 9.1.1's parts-off stalls, stall 0 on master
  with the parts on. No window on any build here lies in the documents'
  room. The give way's control stalls 205 on seed 13 at (9499, 1955,
  280), a bot pressing at a node 13.5 units up the slope north of it, and
  36 on seed 23 on 3.16's upper floor. Not traced.
- mp_brecourt: no window at (624, 192, 33). Seed 22's 6 at (-3676, 1616,
  36) from tick 688, the same on every build. Not traced.
- mp_chateau seed 39: 28 on every build, 36 on every control, at (1016
  to 1063, 940 to 1042, 143 to 260). Not traced.
- mp_carentan seed 36 on 4.2.6's build, 57: bot 9, a defender bound for
  its post at (547.6, 1856.1, 8.1) north of a door in a wall at y 1776 to
  1784, paces south of it for 12 s while other bots run through the door
  at 190 units/s. VERIFIED (a temporary per-tick print of its follower and
  cmd). Over its ticks 1600 to 1654 the cmd's yaw holds still, its keys
  and `ps.velocity` point away from its waypoint and its origin creeps
  toward it at about 18 units/s. VERIFIED (the same print). The door's
  gap runs x 536.125 to 583.875. INFERRED (the origins it stops at, x
  551.13 and 568.88, a half-width off each side). Not traced further;
  master's control stalls by the same door on seeds 4, 12, 16, 28 and 30,
  each window starting at (540 to 560, 1793 to 1816, 8).

Rechecked on fix/bots-leftovers-1128, 2026-11-28, with temporary
per-tick prints of the stalled bot's goal, follower (plan, edges and
their `jump` flags) and cmd. VERIFIED (the prints, ours, release, the
knobs above):

- mp_carentan's door: a guard's outpost swapping sides of the door each
  tick, which its goal followed. Fixed (bot-objectives.md 4.2.7): over
  seeds 1 to 192 mp_carentan stalls 489 on master, 23 with the fix.
- mp_rocket seed 13, 205 on master's control: the allied carrier
  (`Deliver` to (8208.5, -430.9, 223.7)), running east off the ground,
  holds at (9499.24, 1955.04, 280.29) from its tick 5252 to 5639, off
  the ground with zero velocity, forward 127 at every yaw it turns to,
  its waypoint 4.2.6's node 10281 at (9499.3, 1968.6, 282.1) or none.
  INFERRED: the box is wedged between two faces too steep to stand on,
  where every move clips to nothing. Whether retail's pmove wedges a body
  there is not checked. Not fixed. The fix's control moves the match off
  it (0). Checked against retail and fixed in 3.13.3.
- mp_chateau seed 39, 28 on every build: bot 5, bound for its post at
  (643.5, 1024.1, 168.1), climbs a stair on a plan through node 4681
  (1056.0, 967.7, 172.1), 5712 (1027.7, 991.5, 274.1) and 6373 (996.8,
  959.8, 324.1), the last edge a jump 50 up. It slides along a wall at x
  1018.125 toward -y with the jump key never pressed, leaves the stair's
  open side at y 955.3 on its tick 963 and lands at 143. The follower
  avoids 5712 to 6373 and plans again through 5712, 5961 (1024.5, 964.0,
  289.1) and 4885 (984.9, 956.9, 294.1), that edge a jump too. On its
  tick 961 its velocity reads (-152.16, -113.78), the negation of a
  teammate's climbing the stair 63 under it. Traced in 3.13.5.
- mp_brecourt seed 22, 6: bot 2's plans toward (1106, -1118, -1), its
  destination node 674 at (1098.9, -1055.9, -35.9), end in
  `Plan::Failed` with no edge blocked; it rests and plans again from
  nodes 965, 579, 3297 and 1983 round (-3700, 1550). Traced and fixed
  in 3.13.4.
- On the fix, seeds 49 to 192 add mp_rocket seeds 124 (110) and 114
  (35), which master's own matches do not stall (its control's seed 114
  does, 49), and mp_carentan seed 87's
  (1142, 1546, -8); mp_brecourt seed 154 (21), mp_chateau seed 72 (38)
  and mp_pavlov seed 71 (44, 45 on master) stall on master too. Not
  traced. None stalls on master 1fe7b3b7c (3.13.13).

`uo_tdm_games_that_stalled_or_never_sprinted` seed 1, vehicles off, on
fix/cod1-fire-anim-draw-order-1128 (master 19641e85c with 1.5 and UO's
fire anim draw moved ahead of the recoil's four, cod15-movement.md 6.1):
bot 3 holds within 150 units of (1287, -808, 136) on mp_cassino from
tick 448 to the gate's 12 s at tick 688. Master 19641e85c passes, and so
does the branch's commit without master's merge (b5c8359dd). VERIFIED
(measured, ours, the gate's profile). The shifted draws reshuffle the
game; no rule of the branch's moves a bot. INFERRED.

- Two of its teammates stand still on the sights at (1153, -873, 136)
  and (1161, -917, 136), and their enemy stands still 1250 units off at
  (1579, -1996, 20) with them in sight, all three counted engaged,
  through the window. VERIFIED (a temporary per-tick print of every
  bot's origin, and of these four's goal, view and cmd).
- Bot 3, out of the fight, turns every 2 to 4 s inside the circle: a
  hunt for the enemy's lost spot planned north-east through the nodes at
  (1243, -816) to (1392, -672), a teammate's shot heard at (1161, -917,
  176), a roam whose destination is the node at (1152, -910) by that
  teammate, and a sight of the enemy past the teammate beside it with the
  line blocked and no sidestep. Twice it stands pressed on the teammate
  at (1153, -873) from (1183, -873) for about a second, its forward key
  down. VERIFIED (the same print, with its follower's path and shuns).
  Not fixed: no one rule holds it. Measured again in 3.13.2.
- Seed 1 replayed "a plan from across a wall" (section 3, the walked
  start after a stuck first node). It no longer reached that plan: with
  the stuck arm's `self.fell = true` (`Follower::waypoint`) removed, master
  19641e85c's eight games pass, and odd seeds 1 to 63 with vehicles off
  play the same games on the branch, seed 1 alone failing. A bot placed in
  the slot at (945, -775, 64) with a goal at (1008, -767, 64) reaches it by
  tick 100 with the arm and by tick 160 without. VERIFIED (measured). Seed
  1 left the gate's list; no seed in it covers the arm.
- The arm has a test of its own since 2026-11-28 on
  fix/bots-standoff-1128:
  `nav::follower::tests::a_plan_stuck_short_of_its_first_node_starts_at_a_walked_node`,
  a body 93 short of the nearest node across a pit 78 wide that its
  capsule's sweep crosses and a walk falls into, and a node 101 off on
  its own ledge. Stuck there, the plan after the rest starts at the node
  on its ledge; with `self.fell = true` removed it starts across the pit
  again. VERIFIED (the test, run with and without the line).

### 3.13.1 mp_cassino's slot: a new goal's plan from across its wall, 2026-11-28

The counts here are `bot_match`'s `gated` column (bot-combat.md 1): the
12 s windows the bot gates count, a tick engaged or holding a hull for
crew left out of the window. Runs: `bot_match UO=1 MAPS=mp_cassino
GAMETYPE=tdm TICKS=6000 SET=vc_bot_vehicles=0`, six bots, release;
`bot_match` seed s plays `uo_tdm_game`'s seed 2s + 1. A control row
seeds each bot's generator off its seed XOR `0x2545_f491_4f6c_dd1d`
(a temporary build). Master is 1b157990b.

- VERIFIED (measured, ours): over seeds 0 to 383, master's `gated` windows lie in eight matches;
  four of them (seeds 18, 108, 138, 178), and the control's one (seed
  91), start in a slot west of a wall at x about 960, round (877 to
  945, -677 to -817, 64). The others: seed 0 is 3.13's standoff
  (3.13.2), seeds 153, 275 and 277 lie at (-75, -1082, 1), (134, -1120,
  0) and (3037, -1898, 0).
- Traced on seed 18 with a temporary per-tick print of the bot's goal,
  waypoint, cmd and follower (first node, `next`, `idle`, `best`,
  `proved_start`, `fell`, `rest`). VERIFIED (the print): bot 1 spawns
  at (856, -656, 64) on server frame 2770 and runs into the slot. On frame 2831
  a new goal's plan starts at the node nearest the body, node 1738 at
  (1008, -767, 64), past the wall (`proved_start` false). The body
  presses east at x 945 and slides along the wall between y -760 and
  -817; the slide closes on the node now and then (`best` 78 to 63), so
  the stuck arm takes 54 ticks to fire. Its walked start (node 461 at
  (912, -719, 64), frame 2906) lasts one plan: on frame 2915 the next goal
  plans from node 1738 again, and the arm fires again on frame 2966. The
  bot leaves through (1008, -719, 64) on frame 3008. 3.13's walked start
  is set for the plan after a stuck one only.
- Over frames 2789 to 2829 of the same window the bot's keys run it
  south along the wall at x 945 while its waypoint is node 461, to the
  north-west (cmd forward 122 to 124, right 26 to 35). VERIFIED (the
  print). Not traced.

The fix (`nav::probe::straight_sweep`, `Follower::plan`): a plan starts
at the nearest node only where the body's standing capsule, swept from
a step over the feet, reaches it; otherwise at `walkable_start`'s node,
as after a stuck plan
(`nav::follower::tests::a_plan_starts_short_of_a_nearest_node_past_a_wall`).
With it on from frame 2765 alone, seed 18's plan on frame 2829 starts at
node 461 and the bot is through (1008, -719, 64) by frame 2861 and in a
fight on frame 2889. VERIFIED (the print).

| Build | seeds | gated | matches | in the slot | kills |
|---|---|---|---|---|---|
| master | 0-383 | 411 | 8 | 4 | 26528 |
| fix | 0-383 | 278 | 3 | 0 | 26387 |
| master, draws redrawn | 0-127 | 60 | 1 | 1 | 8935 |
| fix, draws redrawn | 0-127 | 0 | 0 | 0 | 8792 |

- VERIFIED (the runs): the fix's three are seed 0's standoff (3
  bot-ticks, the same as master's) and seeds 153 and 275, the same
  counts as master's (87 and 188): those matches part from master's
  after their windows. The slot holds none of the 512 matches with the
  fix, against five of master's 512.
- VERIFIED (the runs): kills move by 0.5% (141 of 26528); master and
  its control part by 171 over seeds 0 to 127 alone.
- At 1.1, `bot_match MAPS=mp_carentan,mp_harbor,mp_depot,mp_brecourt
  GAMETYPE=tdm TICKS=6000`, seeds 0 to 31 a map: master `gated` 13 in
  one match (mp_carentan seed 24, from (-799, 2038, -8)), the fix 0;
  kills 8210 and 8237. VERIFIED (the runs). Whether the sweep is what
  moved mp_carentan's window is not traced.
- CoD2's and CoD4's followers take the sweep too. INFERRED (the code).
  `bot_match GAME=cod2` (mp_toujane `dm`) seeds 1 to 12: `stalled` 0 on
  both builds, kills 1082 and 1100. VERIFIED (the runs).
- The sweep runs once per plan whose start is the nearest node, one box
  trace. INFERRED (the code).

### 3.13.2 The standoff that dropped seed 1, 2026-11-28

3.13's game, `uo_tdm_game(1, false)` (`bot_match` seed 0), on master
1b157990b. VERIFIED (a temporary per-tick print of each bot's goal,
enemy, target, waypoint, weapon, `friend_in_line`, sidestep, hunt,
noise and cmd):

- The three engaged bots: bot 5 (an automatic, weapon 38) at (1153,
  -873, 136) holds a cover spot on the sights with a teammate 44 ahead
  and 8 off its line to the enemy, `friend_in_line` set and no
  sidestep, and fires no round from frame 500 to the window's end. Bot 1
  (a scoped rifle) at (1161, -917, 136) fires now and then. Bot 0, a UO
  LMG at (1579, -1996, 21), presses the sights in short spells and fires
  few rounds. Its deploys refused (`Bot::bipod`'s rest): INFERRED (the
  spells).
- Bot 3's goals over the window: a wary hunt for the enemy's lost spot
  (`hunt::HUNT_TICKS`, 60 to 70 ticks from the loss) planned north-east
  through (1295, -768) and (1342, -720); then a teammate's shot heard
  from 50 to 250 units off, its plan back to that teammate; then `Roam`,
  whose follower keeps the shot's destination node (1152, -910) by the
  teammate (the follower keeps a point goal's destination when the goal
  turns to `Roam`); then
  the enemy in sight past a teammate again, and the next hunt.
- The window holds three ticks past the gate's 240: `bot_match` reads
  `gated` 3 for that match.

Tried, not kept: a teammate's shot is no noise to a bot within R of the
shooter. With it on from server frame 440 alone (R 256), bot 3's last
pull back comes from just past 256; it then roams north-east out of the
circle and fights from about (1440, -720, 13) on frame 570. VERIFIED
(the print). From the start the game parts on frame 124 (a shot bot 3
no longer hears), and seed 1 passes at R 256 and 400. VERIFIED (the gate's game, run alone).
Over seeds 0 to 127 (the knobs of 3.13.1), `packed` the share of
bot-ticks with two or more teammates within 400 (bot-combat.md 1).
VERIFIED (the runs):

| Build | gated | matches | kills | packed |
|---|---|---|---|---|
| master | 39 | 3 | 8764 | 13.5% |
| master, draws redrawn | 60 | 1 | 8935 | 14.2% |
| R 256 | 48 | 1 | 8994 | 13.8% |
| R 400 | 24 | 1 | 8866 | 13.2% |
| R 400, draws redrawn | 74 | 1 | 8904 | 13.4% |

No column moves past the controls. The same with the window cut to 6 s,
counted by a scratch copy of `uo_tdm_game` over its odd seeds 1 to 127
at 6000 ticks: master 67 windows, its control 53; R 256 48 and 46.
VERIFIED (the runs). Gate windows this rare (one to three in 128
matches) are too few to measure a rule for them at this size. INFERRED.

Seed 1 stays out of `uo_tdm_games_that_stalled_or_never_sprinted`: with
3.13.1's fix it fails the same way, on tick 688 with bot 3 at the same
spot.
VERIFIED (the gate's game, run alone). Left open: bot 5's hold (a friend
in the line, no sidestep, a cover spot) and the hunt's cut-off against a
route longer than its budget.

### 3.13.3 mp_rocket's crease, 2026-11-29

3.13's seed 13 hold at (9499.24, 1955.04, 280.29), ticks 5252 to 5639 of
4.2.6's control. On master b668b4159 neither seed 13 nor its control
stalls, and no stalled window of 3.13.6's 1 728 matches starts within 100
of the spot. VERIFIED (the runs).

Retail, `client-probes/probe_rocketwedge` on `cod_lnxded` 1.1d with a
`--probe-fall` client, 2026-11-29, and the same probe and client against
vcod-server. VERIFIED (the `PROBE f` lines and the client's `FALL`
lines):

- Respawned at rest in the crease and left alone, retail holds at
  (9499.24, 1955.04, 280.29) for 2 s, `groundEntityNum` 1023, velocity 0;
  ours the same. Respawned 17 above, both come to rest in the air at
  (9499.24, 1955.15, 280.31). On the node 13.5 north, (9499.3, 1968.6,
  284.1), retail stands at (9499.27, 1965.12, 281.66), ours at (9499.25,
  1965.00, 281.64).
- Forward held from rest in the crease (`--probe-fall-walk`): retail
  holds 2 s at yaws 0, 45, 90, 140, 180, 225, 270 and 315, and at 135 in
  two runs of three; in the third it lands after 0.8 s and runs out, and
  at 130 after 1.85 s. Ours holds at 0, 90, 135, 180, 225, 270 and 315
  and runs out at 45. The client's cmds come 16 to 82 ms apart (the
  `FALL` lines' `commandTime`), so each run splits its own way.
- The crease is retail's: a body at rest there stays, and only some cmd
  splits let it go. `Bot::wedged`'s kill (section 3, "mp_hurtgen's
  crease") is off on a one-life level, so an `re` carrier held there had
  no way out.

Ours, a body held there by 20 idle 50 ms ticks from rest, then 40 ticks
forward at each of 72 yaws 5 apart. VERIFIED (a temporary test, and
`nav::walk::tests::a_body_held_in_mp_rockets_crease_runs_free_on_split_cmds`):

- In 50 ms cmds, a bot's, no yaw frees it; forward with jump frees one,
  with crouch, prone or a strafe none.
- A 60 Hz client's 16/17 ms splits free none, a 10/20/20 split 10 of 72,
  `nav::tick_times`' climber split (three to six cmds a tick) 25 of 72,
  each within 4 ticks.

The fix (`Bot::held`): a bot at rest (under 1 unit/s) off the ground and
off the rungs, unlinked, for 4 ticks sends its tick as a climber's split
cmds. Placed in the crease, at yaw 90 a bot holds 90 ticks without it;
with it, it runs out by tick 26 at yaws 0, 90, 180 and 270 (`tests/bots.rs`
`a_bot_held_in_mp_rockets_crease_runs_out`). VERIFIED (the gate, with and
without the split). A first version counted 4 ticks within a unit of one
spot instead (`wedge_ticks`), which a slow slide on mp_rhinevalley's
slope at (1690, -2252, 1940) passed: split, the bot ran down the slope off
its way and never took the panzerschreck
(`bots::a_bas_bot_taps_mp_rhinevalleys_corridor_launcher`). VERIFIED (the
gate, both versions).

### 3.13.4 mp_brecourt's plans past the expansion cap, 2026-11-29

3.13's seed 22 on master b668b4159, with a temporary print at each
`Plan::Failed` of the search's start, destination, nodes reached and
expansions, a walk of the graph from the start, the same search without
noise and with the bot's, and a Dijkstra. VERIFIED (the print):

- 25 plans fail in the match. 21 run from round (-3700, 1550) to nodes
  674 and 675 at (1098.9, -1055.9, -35.9) and (1055.9, -1008.4, -35.9),
  and each spends the cap (`MAX_EXPANSIONS`, 40 000; the graph has 15 256
  nodes) on 1 041 to 1 111 nodes reached. Both destinations are reached
  from there: the Dijkstra's path is 5 103 to 6 187 long with no risky
  edge, and the search without noise finds it in 2 393 to 3 384
  expansions. The other four are a bot at (2065, -912) with three to five
  edges avoided, which reaches 2 or 3 nodes.
- `ROUTE_NOISE` costs an edge 0.75 to 1.25 of its length while the
  heuristic stays the straight line, so a node can be reached cheaper
  after its expansion and is opened again. INFERRED: the reopenings,
  compounding through the 1 100 nodes nearest the start, spent the cap.
- Over 3.13.6's master row (576 matches) the print counts 999 failed
  plans, 341 of them on the cap, 330 of those with a way the search
  without noise finds. VERIFIED (the runs).

The fix (`Search::closed`): an expanded node is never opened again, so a
search expands each node once at most; the cap can no longer be reached
and is gone. A 120 by 120 grid 32 apart, corner to corner under 32 noise
seeds: without it one search spends 16 624 expansions on 14 400 nodes
(`nav::search::tests::a_noisy_search_expands_each_node_once_at_most`).
VERIFIED (the test, with and without). Seed 22 stalls 0 with it, 6
without. VERIFIED (the runs).

### 3.13.5 mp_chateau's stair, 2026-11-29

3.13's seed 39, 28 stalled on master b668b4159, with temporary per-tick
prints of each bot's view, waypoint, cmd and give way, and of each
`StuckInClient` push (game.mp 0x40934, `game::stuck`), and the reproof
walk replayed tick by tick through a temporary test. VERIFIED (the
prints):

- The reproof walk (`NavGraph::reprove_jumps`, as a bot) from node 5712
  at (1027.7, 991.5, 274.1) toward the edge's aim (991.1, 965.4) climbs to
  297, strikes the wall at x 1018.125 and slides along it toward -y. The
  slide slows as the aim comes square across the wall (y velocity -53 to
  -13 over its ticks 4 to 8), the body is pinned two ticks and jumps on
  tick 9 at (1018.13, 966.74), and lands on the top at 324. Run from bot
  5's own state on its tick 953, (1029.64, 989.83, 267.12) moving (-34,
  30), the walk slides to y 963.55 and jumps on its tick 11. Aimed at
  node 6373 itself it falls off at y 957.
- Bot 5 slides the same way, at 48 to 84 units/s. On server time 49000,
  at (1018.13, 965.09, 297.13), two ticks short of the walk's jump,
  `StuckInClient` sets its velocity to (-152.16, -113.78) with 300 ms of
  knockback: bot 3, a teammate on the flight below at (1041.00, 984.12,
  234.13), stands 63 under it and 29.75 across, inside both 70-tall boxes
  and the 30 of the two radii, where their capsules clear. Bot 5 leaves
  the stair's open side at y 955.3.
- The stalled windows come after the fall: bot 5 lands at 143 under the
  stair, climbs back, stops at (1038.13, 991.5, 234.1) under node 5712,
  leaves the flight's north side, and presses for 100 ticks at y 1009.13
  against the stair's flank toward node 4681 at (1056.0, 967.7, 172.1), 29
  over its feet, until a rest and a plan through (1056, 1089, 143) take it
  away on its tick 1216. No give way fires near it.
- Not fixed: the jump cue reads as the walk's, and the push is retail's
  rule. Left open: a plan from under the stair whose first node lies over
  the flank. INFERRED: 3.13.1's sweep, a step over the feet, passes over
  the flank's 29.

### 3.13.6 3.13.3 and 3.13.4 measured, 2026-11-29

`bot_match GAMETYPE=re BOTS=10 TICKS=6000 STALLS=1`, bot-objectives.md
9.1.1's six maps, seeds 1 to 96, 576 matches a row, release: master
b668b4159, 3.13.4's closed search, and the closed search with 3.13.3's
split, each with a control (its start holds drawn off
`0x2545_f491_4f6c_dd1d`, bot-objectives.md 4.2.7). Wins by side; the
attackers are allies but on mp_dawnville. The last row is one standard
error of a row's total, from the spread of the per-match counts. VERIFIED
(the runs):

| Build | stalled | captures | pickups | carrier deaths | att W | def W | kills |
|---|---|---|---|---|---|---|---|
| master | 220 | 1233 | 4156 | 1868 | 1492 | 1170 | 20534 |
| master, holds redrawn | 313 | 1301 | 4176 | 1806 | 1568 | 1078 | 20310 |
| closed search | 187 | 1258 | 4231 | 1892 | 1511 | 1130 | 20416 |
| closed search, holds redrawn | 192 | 1274 | 4197 | 1818 | 1585 | 1089 | 20391 |
| closed search and split | 212 | 1266 | 4247 | 1902 | 1528 | 1127 | 20446 |
| closed search and split, holds redrawn | 191 | 1266 | 4207 | 1824 | 1580 | 1100 | 20408 |
| one standard error | 70 to 122 | 40 to 43 | 63 to 66 | 47 to 49 | 34 to 37 | 38 to 39 | |

Stalled bot-ticks by map, the same rows in order:

| Build | brecourt | carentan | chateau | dawnville | pavlov | rocket |
|---|---|---|---|---|---|---|
| master | 13 | 23 | 116 | 12 | 44 | 12 |
| master, holds redrawn | 16 | 0 | 48 | 0 | 164 | 85 |
| closed search | 0 | 0 | 40 | 0 | 89 | 58 |
| closed search, holds redrawn | 0 | 0 | 45 | 33 | 85 | 29 |
| closed search and split | 0 | 0 | 40 | 0 | 114 | 58 |
| closed search and split, holds redrawn | 0 | 0 | 45 | 33 | 84 | 29 |

- VERIFIED (the runs): the closed search takes the stall totals from 220
  and 313 to 187 and 192, and mp_brecourt's and mp_carentan's to 0 on all
  four of its rows. Captures, pickups and wins move under one standard
  error. It moves every match.
- VERIFIED (the runs): the split moves 81 of the closed search's 576
  matches, 20 of them on mp_dawnville and most of the rest on mp_pavlov.
  In mp_pavlov seed 19 and mp_dawnville seed 5 bots come to rest in the
  air on 23 ticks, 22 round (-8745, 10160, -123) and one at (341, -16135,
  5) (a temporary print of each held tick). The new stall in its row,
  mp_pavlov seed 19's 46 at (-7812, 10107, -43), lies elsewhere. INFERRED:
  the moved matches part after such a tick. Its totals stay inside the
  rows without it.
- VERIFIED (`bot_objectives::a_fallen_uo_ctf_carrier_leaves_the_flag_lying`'s
  game, two bots on mp_cassino UO `ctf`, seeds 1 to 120, 4000 ticks from
  the first pickup or until a flag lies): a carrier falls and leaves the
  flag lying in 41 games on master f678b03fd and 39 with the closed
  search; a flag is captured in 6 and 35, and the games count 112 and 248
  kills. The seeds that drop a flag reshuffle; the gate's seeds are now
  five that drop one on both.
- Both are kept: the closed search for its stalls and the cap's failures
  (3.13.4), the split for the crease no key leaves in 50 ms cmds, whose
  gate it passes (3.13.3).

### 3.13.7 mp_cassino's health item at the reach's edge, 2026-11-29

The runs of 3.13.11 on master bb3d454d0: two of its four `gated`
matches, seeds 144 (39) and 275 (188), hold a bot round (-75, -1082, 1)
and (134, -1120, 0), the two spots 3.13.1 left untraced; the control's
seeds 23 (397) and 41 (11) lie by them at (29, -1199, 1) and (127,
-1097, 8). VERIFIED (the runs). Traced on seeds 144 and 275 with a
temporary per-tick print of each bot's goal, waypoint, noise and cmd.
VERIFIED (the print):

- Seed 144, bot 5, frames 5338 to 5600: its goal swaps every two to four
  ticks between `To` (1129.5, -936.5, 136.6) and `To` (1310.8, -1064.7,
  67.5), the waypoint with it between nodes west of the body ((-143,
  -1009, 1), (-136, -1055, 1)) and east of it ((0, -1158, 1), (47, -1198,
  1)), and the body paces between them inside 100 units. The first is a
  health item: from (-58, -1095) it lies 1198 across, inside
  `nearest_pack`'s 1200 (`HEAL_REACH`), and the tick's step west toward
  its way takes the body to (-62, -1091), 1202 across, where it drops out
  and `heal_goal` gives way to the recall below it, a gunshot heard at
  (1310, -1064). The way back east brings the item inside 1200 again.
- Seed 275, bot 5, frames 1589 to 2113: the same at (134, -1120), the
  item at (1325.3, -975.6, 136.7), 1199 across.
- `nearest_pack` keeps the item walked to last tick (`held`) only within
  the same 1200 across, so the edge has no margin. INFERRED (the code).

The fix (`nearest_pack`): the item walked to stays picked while it lies
within `HEAL_PATH` (2400, the way's own search reach) across; a fresh
pick still takes 1200
(`bots::retreat::tests::a_hurt_bot_keeps_to_the_health_item_it_walks_to`).
Seeds 144 and 275 read `gated` 0 with it. VERIFIED (the runs). Over the
384 matches `gated` goes from 233 to 6 and `stalled` from 227 to 0, its
control's from 577 to 169 and 550 to 142, the control's seeds 23 and 41
to 0 (3.13.11). VERIFIED (the runs).

### 3.13.8 A line a teammate blocks, 2026-11-29

3.13.2's bot 5 held a cover spot with a teammate 44 ahead in its line and
no sidestep. On master bb3d454d0 seed 0's game is another: bot 3, an
automatic, holds the cover spot (1123, -920, 136) from server time 9.9
to 12.5 s with bot 5 standing in its line at (1162, -913, 136) and no
sidestep; bot 5 sees no enemy and holds its own spot, covering the lost
one, the whole time. VERIFIED (the print of 3.13.7).

`bot_match` counts the bot-ticks a teammate stands in the line of a bot
with its target in sight (`blocked`, `BotBody::line_blocked`, bot-combat.md
1). Over 3.13.11's 384 matches master reads 172640 of them, one standard
error of the total about 3200. VERIFIED (the runs).

Traced on seeds 0 and 144 with a temporary print, at each blocked tick
with no sidestep, of every graph node 24 to 128 off the body and within
18 up or down: whether the line from its eye clears the teammates
(`friend_in_line`) and the world (`shot_trace`). VERIFIED (the print):

- The two matches count 2185 blocked bot-ticks, 188 of them with no
  sidestep. On 5 of those no node's eye sees the target; on 143 a node
  clears both, and on 19 of those one lies more across the line than
  along it (beyond `NavGraph::sidestep`'s two level edges). On the rest
  the nodes that see out lie along the line.
- Bot 3 at (1133, -924, 136), server time 7.9 s: 17 of its 18 nodes trace
  into the wall (fraction 0.02 to 0.25); the one that clears, node 1329 at
  (1152, -958), lies 38 along the line and 5 across, so the sidestep's
  rule (more across than along) passes it over. INFERRED (the traces): it
  sees out of its room through one opening, where the teammate stands.

Tried, not kept, each measured on 3.13.7's fix over 3.13.11's set with
its control (rows "strafe" and "along"):

- With no sidestep, the bot strafes on its footwork's strafe at full key,
  off the sights, standing, and takes no cover spot behind the teammate.
  `blocked` falls 5.7% and 3.7% (174906 to 164933, 169173 to 162899),
  2.6 standard errors over both rows; rounds fired move 0.2% and kills
  +269 and -77, under two standard errors of a row (140 to 150).
  INFERRED (the print above): in a room seen out of through one opening a
  strafe takes the eye off the target as often as it clears the line.
- `NavGraph::sidestep` takes a node along the line when none across
  clears, nearest first (on 3.13.9's fix too). `blocked` falls 1.8% and
  1%, kills move -24 and +185, rounds fired -407 and +2291.

Neither rule moves the kills or the rounds fired past the controls. The
ticks with no sidestep are 9% of the blocked ones in the two traced
matches; the rest walk to a sidestep, which neither try changes.
INFERRED (the counts). Left open: what holds a bot blocked while it
walks to a sidestep, and the teammate in the line, in seed 0 a bot
holding its own spot with nothing in sight. The walk is traced in 3.13.14.

### 3.13.9 A cover spot kept over a death, 2026-11-29

3.13.1 left untraced the keys that ran seed 18's bot south along the
slot's wall at x 945 while its waypoint lay north-west (frames 2789 to
2829, 19 to 59 frames after its spawn). A temporary per-tick print of
every bot on the ground with no enemy in sight whose velocity ran more
than 120 degrees off its waypoint for 10 ticks and more, with its unstick
spell, view owner and cover hold, over seeds 0 to 31 of 3.13.11's set on
master. VERIFIED (the print):

- 22 such runs of 20 ticks and more outside an unstick spell; 18 of them
  hold a cover spot (`Bot::covering`), 16 of those 450 to 3700 units
  off, the view owned past the walk and the keys `cover_keys`' straight
  walk to the spot. Two are in the slot: at (945, -812, 64), its waypoint
  node (911, -719, 64) at 110 degrees, the keys run 15 degrees right of
  a view at -3, toward the spot held at (1534, -1005, 13), and the wall
  turns the body south.
- `Cover::end_life` cleared the peek and the pose but not the hold, so a
  spot held at a death outlived it: with nothing in sight the next life
  walked straight at it from its spawn for the hold's wait (60 ticks, a
  wary bot's own draw), and with an enemy in sight the server checked it
  again first, a wary bot's own spot (`CoverLook::find`, the spot's
  sight only, not its distance), so it stayed the spot and the bot walked
  at it under fire. INFERRED (the code), matching the print.

The fix (`Cover::end_life`): a death lets the spot go
(`bots::cover::tests::a_spot_held_at_a_death_is_let_go`, which fails
without it). Over seeds 0 to 31 the print finds 3 runs of 20 ticks, none
with a spot past 30 units. VERIFIED (the print). Over 3.13.11's set
cover-hold bot-ticks fall 20% (1985065 to 1582611, the control 1897554 to
1533085), and kills rise 438 and 406 (26493 to 26931, 26614 to 27020),
2.9 standard errors over both rows. VERIFIED (the runs).

`uo_tdm_game(1, false)` (`bot_match` seed 0) passes with it: `gated` 0
over its 1800 ticks, against 5 from tick 532 on master and on 3.13.7's
fix alone. VERIFIED (the runs). Seed 1 is back in
`uo_tdm_games_that_stalled_or_never_sprinted`.

### 3.13.10 The wary hunt's cut-off, 2026-11-29

3.13.2's bot 3 hunted a lost enemy's spot north-east, its hunt ran out
after 60 to 70 ticks (`hunt::HUNT_TICKS`) short of the spot, and a
teammate's shot pulled it back. On master's seed 0, at each hunt's last
tick with no enemy in sight, the goal turns to `Roam` and the waypoint
holds: four of four seen (bots 0, 4 and 5, server time 26.7 to 65.5 s)
walk the hunt's plan on. VERIFIED (the print of 3.13.7). The follower
keeps a point goal's plan when the goal turns to `Roam`
(`Follower::waypoint`). INFERRED (the code).

So the cut-off ends no walk. What it ends is the hunt's rank: a seen
enemy's recall outranks a noise while it is hunted, and once the cut-off
passes, `recall_goal` hands the tick's noise the goal (`Bot::remember`
keeps the seen recall, so the noise is not remembered either), and a
teammate's shot within reach turns the bot back. INFERRED (the code).
That is 3.13.2's noise rule, measured there and not kept. Not changed.

### 3.13.11 3.13.7 to 3.13.9 measured, 2026-11-29

`bot_match UO=1 MAPS=mp_cassino GAMETYPE=tdm TICKS=6000
SET=vc_bot_vehicles=0`, six bots, seeds 0 to 383, release, on master
bb3d454d0 and each build on it; each with its control, `REDRAW=1` (each
bot's own generator seeded off the seed xor `0x2545_f491_4f6c_dd1d`,
`Server::test_seed_bots`; 3.13.1's control as a knob). Builds add up
down the table: "heal" is 3.13.7's fix, "strafe" and "along" 3.13.8's
two tries on "heal" and "cover", "cover" 3.13.9's fix on "heal". Master's
control was run before `blocked` existed. One standard error of a row's
kills is 128 to 151, of its `blocked` 2800 to 3400. VERIFIED (the runs):

| Build | gated | matches | stalled | kills | rounds | blocked | cover hold |
|---|---|---|---|---|---|---|---|
| master | 233 | 4 | 227 | 26425 | 213524 | 172640 | 1957683 |
| master, redrawn | 577 | 4 | 550 | 26703 | 220248 | | 1912651 |
| heal | 6 | 2 | 0 | 26493 | 214308 | 174906 | 1985065 |
| heal, redrawn | 169 | 2 | 142 | 26614 | 219160 | 169173 | 1897554 |
| heal, strafe | 18 | 3 | 8 | 26762 | 213931 | 164933 | 1924985 |
| heal, strafe, redrawn | 0 | 0 | 0 | 26537 | 218945 | 162899 | 1874720 |
| heal, cover | 3 | 1 | 3 | 26931 | 215750 | 175063 | 1582611 |
| heal, cover, redrawn | 0 | 0 | 0 | 27020 | 221108 | 172429 | 1533085 |
| heal, cover, along | 0 | 0 | 0 | 26907 | 215343 | 171967 | 1622068 |
| heal, cover, along, redrawn | 0 | 0 | 0 | 27205 | 223399 | 170725 | 1586909 |

- VERIFIED (the runs): master's four matches are seed 0 (5, the gate's
  game), seeds 144 and 275 (3.13.7) and seed 312 (1, at (3222, -553,
  128)); the control's are seeds 23 and 41 (3.13.7), 210 (134, from
  (1669, -1587, 18)) and 275 (35, from (4893, -1326, 268)). With both
  fixes the four rows read 3 in one match (seed 215) and 0. The control's
  210 and 275 left with 3.13.9's fix; whether it or the reshuffle moved
  them is not traced.
- The instrumented build (`blocked`, `REDRAW`) reads master's 384
  matches to the count. VERIFIED (the runs).
- At 1.1, `bot_match MAPS=mp_carentan,mp_harbor,mp_depot,mp_brecourt
  GAMETYPE=tdm TICKS=6000`, seeds 0 to 31 a map: master and "heal, cover"
  both read `gated` and `stalled` 0; kills 8184 and 8263 (one standard
  error 134 to 136), cover hold 566982 and 415385. VERIFIED (the runs).
- Kept: 3.13.7's and 3.13.9's fixes. 3.13.8's two tries are recorded and
  not kept.

### 3.13.12 A burning hull's blast remembered as a goal, 2026-11-29

With 3.13.7's and 3.13.9's fixes `uo_tdm_games_that_stalled_or_never_sprinted`
failed on seed 17 (vehicles on): bot 4 12 s round (4247, -1409, 144) at
tick 1285. Master's game passes; the fixes reshuffle it. VERIFIED (the
gate, and `bot_match` seed 8 at 1800 ticks: `gated` 0 on master and on
3.13.7's fix alone, 17 with both). Traced with a temporary per-tick print
of the bot's goal before the hull rule (`Bot::goal_any`), its recall and
`BotView::wrecks`. VERIFIED (the print):

- From server time 55 s to 64.5 s bot 4's goal reads `Hold` with no
  waypoint while `goal_any` reads `To` (4013.6, -2464.7, 212.1): its
  recall, a noise heard there, `seen` false, its ticks running down from
  179 to 19. A burning hull stands at (4013.6, -2464.7, -7.9), 220 under
  the noise, and `Bot::goal` turns a point goal inside a hull's reach into
  a hold (bot-objectives.md 10.10). The body wanders on its unstick spells
  inside the circle, and the window fills.

The fix (`Bot::remember`): a noise inside a hull's reach is not
remembered, and a remembered spot inside one is let go, so the bot falls
through to its other goals; the follower already plans round the hull's
nodes (`bots::tests::a_noise_at_a_burning_hull_is_not_remembered`, which
fails without it). The gate passes. VERIFIED (the gate, the test).

`bot_match UO=1 MAPS=mp_cassino GAMETYPE=tdm TICKS=6000`, vehicles on,
seeds 0 to 191, each with its `REDRAW=1` control. VERIFIED (the runs):

| Build | gated | matches | stalled | kills | rounds |
|---|---|---|---|---|---|
| master | 2499 | 47 | 1184 | 8804 | 49389 |
| master, redrawn | 1496 | 44 | 171 | 8840 | 51847 |
| heal, cover | 2586 | 49 | 637 | 8995 | 50960 |
| heal, cover, redrawn | 1338 | 37 | 116 | 8995 | 53787 |
| heal, cover, hull | 1830 | 37 | 394 | 8982 | 49299 |
| heal, cover, hull, redrawn | 1634 | 45 | 57 | 9077 | 53221 |

- One standard error of a row's `gated` is 330 to 920 with vehicles on,
  of its kills 81 to 93. VERIFIED (the runs). No `gated` count moves past
  the controls' spread. Kills rise 191 and 155 from master with 3.13.7
  and 3.13.9, as with vehicles off (3.13.11); the hull rule moves them by
  -13 and +82. Kept for the gate's seed 17.

### 3.13.13 A point past a wall from a kept destination, 2026-11-29

3.13's last list of untraced seeds, run again on master 1fe7b3b7c with
the knobs of 3.13.6 (`bot_match GAMETYPE=re BOTS=10 TICKS=6000
STALLS=1`, 1.1). VERIFIED (the runs):

| Seed | 3.13's count | master | master, `REDRAW=1` | at UO |
|---|---|---|---|---|
| mp_rocket 124 | 110 | 0 | 0 | 0 |
| mp_rocket 114 | 35 | 0 | 0 | 0 |
| mp_carentan 87, (1142, 1546, -8) | 23 | 0 | | 0 |
| mp_brecourt 154 | 21 | 0 | | 0 |
| mp_chateau 72 | 38 | 0 | | 52, the stair of 3.13.5 |
| mp_pavlov 71 | 44 | 0 | | 21, at (-9486, 10167, 151) |

- VERIFIED (the runs): none of them stalls on master; 3.13.3 to 3.13.12
  moved every one. The last column is the same seeds with `UO=1`
  (`COD_DIR` the stock UO tree).
- VERIFIED (the runs, 3.13.11's knobs): mp_cassino seed 312 reads `gated`
  0 on master and on its control; seed 215 reads 3 on master, as in
  3.13.11's "heal, cover" row, and 0 on the control.

The six maps over seeds 0 to 383 on master, 2304 matches a row:
`stalled` 1693 in 32 matches (mp_rocket 749 in 10, mp_pavlov 597 in 9,
mp_dawnville 182 in 2, mp_chateau 130 in 8, mp_carentan 35 in 3,
mp_brecourt 0), the control 1737 in 28. Of master's 55 stalled windows
21 begin with the follower holding no path (`wp None` in the `STALLS`
line). VERIFIED (the runs).

Traced with a temporary per-tick print of the bot's goal, waypoint,
follower (destination, path, `arrived`) and cmd, and of the graph's
nodes round the goal. VERIFIED (the print):

- mp_rocket seed 126 (184), bot 2, an attacker: its goal follows the
  documents' carrier up the stair west of (9107, 5960) and, once the
  carrier is down, turns to the documents lying at (9024.1, 5952.6,
  351.2) (`ReObjView::pickup`). Their own node (`NavGraph::goal_node`) is
  node 4598 at (9024.5, 5954.4, 350.1). The follower keeps the
  destination it held for the carrier, node 1009 at (9116.0, 5999.9,
  320.1), 106 off the documents and 30 under them: inside `RETARGET`
  (128) and a jump's height, so the goal has not moved. The path ends at
  node 1009 on tick 1980; from there the follower hands out the point
  itself, and the body presses west against the stair's wall at x
  9107.1 and slides along it, y 5844 to 6053, through tick 2420. Node
  1009 reaches node 4598 by the stair's top and a floor at 379, nodes
  1367, 2688 and 3576.
- mp_rocket seed 334 (362), bot 8: the same, the documents at (9691.2,
  5869.5, 161.1), their node 3118 at (9697.3, 5861.1, 160.1), the kept
  destination node 1321 by (9703, 5808); the body holds at x 9703.1
  from tick 3140.
- mp_pavlov seed 188 (465), bot 2: the documents at (-9364.4, 9946.5,
  9.7), node 8627, the kept destination node 997; the body runs along a
  wall at y 10007.1 from tick 5040.

The fix (`Follower::walled_off`): where the path ends at a destination
that is not the point goal's own node, the destination reaches that
node, and the body's standing capsule swept a step over the feet
(`nav::probe::straight_sweep`, 3.13.1) does not reach it, the follower
plans on to the goal's node instead of walking at the point; the same
on each tick it stands arrived at the point
(`nav::follower::tests::a_point_past_a_wall_from_its_destination_is_planned_to`,
which fails without either half). With it on from tick 1975 alone, seed
126's bot plans to node 4598 on tick 1979, climbs the stair to node
3576 and is in a fight by tick 1995; seed 334's (from tick 3130)
plans round by nodes 966, 1671 and 2687 to node 3118, and seed 188's
(from tick 5030) round by the ramp at (-9504, 10142). Each match stalls
0. VERIFIED (the print, the runs).

Measured over seeds 0 to 383, the six maps at 1.1, each with its
`REDRAW=1` control (3.13.11); the attackers are allies but on
mp_dawnville. The last row is one standard error of a row's total.
VERIFIED (the runs):

| Build | stalled | captures | pickups | carrier deaths | att W | def W | kills |
|---|---|---|---|---|---|---|---|
| master | 1693 | 4873 | 16806 | 7599 | 6018 | 4604 | 82053 |
| master, redrawn | 1737 | 4900 | 16944 | 7679 | 6032 | 4546 | 81733 |
| fix | 573 | 5011 | 16823 | 7513 | 6058 | 4533 | 81918 |
| fix, redrawn | 1351 | 4966 | 17022 | 7741 | 6075 | 4550 | 81710 |
| one standard error | 228 to 983 | 83 to 85 | 128 to 131 | 95 to 98 | 69 to 70 | 78 to 79 | 380 to 385 |

- VERIFIED (the runs): stalled bot-ticks fall from 1693 to 573 (mp_rocket
  749 to 90, mp_pavlov 597 to 244, mp_dawnville 182 to 118, mp_chateau
  130 to 98, mp_carentan 35 to 23) and on the control from 1737 to 1351,
  whose largest match, mp_pavlov seed 100 (943 on master, 772 with the
  fix, two bots from (-9015 to -9046, 10007 to 10138, 160)), the fix does
  not reach. Stalled windows that begin with no path: 21 of 55 on
  master, 3 of 28 with the fix.
- VERIFIED (the runs): captures rise 138 and 66, the attackers' rounds
  40 and 43; kills move -135 and -23, pickups +17 and +78. No column
  loses past one standard error.
- UO, `UO=1` on the same six maps, seeds 0 to 95 (576 matches a row):
  master 2507 and 2541 stalled, the fix 2204 and 2334; captures 1578 and
  1576 against 1549 and 1615, kills 19107 and 19042 against 19140 and
  19103 (one standard error of a row's stalled 344 to 445, captures 43 to
  47, kills 165 to 171). VERIFIED (the runs).
- UO mp_cassino `tdm` with vehicles off over 3.13.11's 384 matches:
  master `gated` 3 in one match (seed 215), kills 26931, `blocked`
  175063 (3.13.11's "heal, cover" row to the count); the fix 14 in two
  (seed 215's 3, seed 315's 11), 26976 and 176083; the controls 0 and 0,
  kills 27020 and 26951 (one standard error 139 to 145). VERIFIED (the
  runs).
- CoD2's and CoD4's followers take the rule too. INFERRED (the code).
  `bot_match GAME=cod2` (mp_toujane `dm`) seeds 1 to 12: `stalled` 0 on
  both builds, kills 1112 and 1117. VERIFIED (the runs). Kept.

At UO the six maps stall far more than at 1.1, and two spots hold most
of it. VERIFIED (the runs above): of the 96 mp_chateau matches a row,
30 hold a window on 3.13.5's stair (x 990 to 1135, y 850 to 1090) on
master, 43 on its control, 33 and 39 with the fix; of the 96 mp_pavlov
matches, 22, 22, 19 and 16 hold one on a slope at (-8690 to -8850, 10080
to 10190, under 0). At 1.1 the stair holds 7 of master's 8 stalled
mp_chateau matches over 384 seeds.

mp_pavlov's slope, UO seed 1, bot 4, an attacker bound for (-9493,
10060, 188), traced with the print above. VERIFIED (the print):

- Its plan climbs the slope by nodes 7119 (-8806.5, 10143.9, -82.1),
  7761 (-8773.2, 10144.0, -62.4) and 8395 (-8740.0, 10144.0, -42.7),
  plain edges, and leaves the row at y 10144 for the one at y 10112 by
  jump edges: 8395 to 10284 (-8771.7, 10116.2, -16.2), aimed, and 8395,
  9010 (-8706.8, 10144.0, -23.0) and 9610 to 10847 (-8743.7, 10111.8,
  -20.3).
- On 9010 to 10847 (ticks 3195 to 3201) the body walks south-west on the
  ground into a dip, from z -25.7 to -35.4, loses the ground there and
  slides north-west down the slope; its jumps come from the slope's foot
  at z -44 to -62, crest at -5 to -7 short of the row and fall back.
  Its follower gives up 8395 to 10284, 8395 to 10847, 9010 to 10847 and
  9610 to 10847 in turn and plans the slope again from its foot through
  tick 3400.
- Not fixed: which of UO's moves the walk that proved those edges made
  and the bot does not, and why the walk did not slide, is not traced.
  mp_chateau's stair at UO is not traced past 3.13.5.

### 3.13.14 What holds a bot blocked on its way to a sidestep, 2026-11-29

3.13.8 left open what keeps a bot blocked while it walks to a sidestep.
Traced on master f22adedff over seeds 0 to 31 of 3.13.11's set with a
temporary print of every bot-tick a teammate stands in the line of a
bot with its target in sight: in `Server::bot_friend_in_line` the body,
its velocity, the target, the held sidestep and why it was let go, the
spot picked and every teammate's box; after `Bot::think` the cmd's keys
and which branch of `Bot::engage` set them; and on each tick with the
target in sight and the line clear, the eye, target and teammates
again. The 32 matches read `blocked` 13423 in `bot_match`; the print
counts 13550 blocked ticks with the bipod up, in 2403 runs (a bot's
consecutive blocked ticks). VERIFIED (the print, the runs).

By the branch that set the tick's keys. VERIFIED (the print):

| Ticks | Share | What the keys did |
|---|---|---|
| 6224 | 46% | walked to the sidestep (`Bot::engage`'s step) |
| 2931 | 22% | none: a sidestep picked, the reaction delay running (`Target::react`), `Bot::engage` returns before any keys |
| 2737 | 20% | no sidestep (3.13.8) |
| 1111 | 8% | the step's keys replaced by the retreat's, the path to its cover or still at it (`Bot::retreat_keys`) |
| 347 | 2.6% | an LMG not yet down deploying where it stands (`Bot::bipod`) |
| 200 | 1.5% | the rest: a flee from a frag (55), no engage on the tick (58), 87 others |

- The reaction delay sits at a run's start: 927 of its 998 stretches
  open a run, and 995 last 1 to 7 ticks, skill 1's `reaction_min` 4
  plus a draw under `reaction_spread` 4. VERIFIED (the print).
  No key moves a bot that has not reacted yet, so those ticks are
  `blocked` on any rule. INFERRED.
- With its bipod down a blocked LMG is not counted in `blocked` at all
  (`bot_match` skips a deployed body): 1915 more ticks in the 32
  matches, 1789 of them on `Bot::bipod`. VERIFIED (the print).
  `bot_match` counts them since in a column of their own, `down`.

How the 2209 runs with a sidestep picked end, by which of the three
moved between the run's last tick and the next one (the line traced
again with the body, the teammates or the target of the next tick
alone, the boxes grown by `FRIEND_MARGIN`). VERIFIED (the print):

| End | Runs | Ticks |
|---|---|---|
| the body's own move clears the line | 897 | 4397 |
| a teammate's move clears it | 373 | 2163 |
| both | 192 | 966 |
| the target's move clears it, alone or with another | 124 | 659 |
| none of the three alone | 147 | 969 |
| the target out of sight | 476 | 2749 |

The candidates, against the print:

- The spot does not clear the line from where the bot stands: a held
  spot is checked again each tick from its own eye, and dropped as
  reached (within `SIDESTEP_REACHED`, the line still blocked) on 123
  ticks, against 8015 kept. VERIFIED (the print).
- The teammate moves into the new line: a held spot dropped as no longer
  clear on 548 ticks; a teammate's move ends 373 runs alone. VERIFIED
  (the print).
- The walk is slow: picks lie a median 56 units off the body (2807
  picks). On the 6224 keyed ticks the body closes on the spot at a
  median 66 units/s (quartiles 0 and 123). 2066 of them close at under
  20 units/s, 1436 of those a pick's first tick (the velocity is read
  before the tick's move, the path's walk still in it) and 438 its
  second or third; 207 have the teammate within 80 units toward the
  spot, the walk into his box. VERIFIED (the print). The keys are
  `cos * 127` and `-sin * 127` of the spot's yaw off the aim, and
  `PM_CmdScale` scales a move by its largest key over its length
  (`pmove::walk::cmd_scale`). INFERRED (the code). The 6224 ticks'
  keys run at 0.905 of full speed on average, down to 0.71 on a step
  off the diagonal. VERIFIED (the print's keys).
- Fire held or the old aim kept after the spot: the trigger holds only
  on a tick whose own line is blocked (`Bot::trigger` reads
  `BotView::friend_in_line`, traced from the tick's eye), and the aim
  turns to the target through the walk. INFERRED (the code).
- A stale target: the enemy is cached for `ENEMY_REFRESH_MS` (100 ms,
  two ticks). INFERRED (the code). A target's move alone ends 52 runs.
  VERIFIED (the print).

So what keeps a bot blocked on its way is mostly the way itself, a
median 56 units to walk, and the reaction delay ahead of it. INFERRED
(the counts).

The fix (`walk::full_keys`): the sidestep's keys put the larger one at
127, so the step runs at full speed in any direction
(`bots::fight::tests::a_sidestep_off_the_diagonal_runs_at_full_speed`,
which fails without it). VERIFIED (the test).

Tried, not kept: an LMG not yet down steps aside as any gun does before
it deploys (`Bot::engage` skipping `Bot::bipod` while a sidestep is
picked, the bipod still up). Rows "LMG" below, on the fix.

`bot_match UO=1 MAPS=mp_cassino GAMETYPE=tdm TICKS=6000
SET=vc_bot_vehicles=0`, seeds 0 to 383, release, each build with its
`REDRAW=1` control (3.13.11); `down` is the blocked bot-ticks with the
bipod down. One standard error of a row's kills is 141 to 146, of its
`blocked` 2857 to 3412. VERIFIED (the runs):

| Build | gated | matches | stalled | kills | rounds | blocked | down | cover hold |
|---|---|---|---|---|---|---|---|---|
| master | 14 | 2 | 14 | 26976 | 217064 | 176083 | 26843 | 1596015 |
| master, redrawn | 0 | 0 | 0 | 26951 | 221712 | 174271 | 28275 | 1583716 |
| fix | 0 | 0 | 0 | 27033 | 216607 | 170112 | 26806 | 1610504 |
| fix, redrawn | 0 | 0 | 0 | 26974 | 221855 | 168473 | 27768 | 1563804 |
| fix, LMG | 1284 | 2 | 1275 | 26956 | 216697 | 171088 | 20628 | 1610145 |
| fix, LMG, redrawn | 0 | 0 | 0 | 26835 | 220537 | 169898 | 20578 | 1561052 |

- VERIFIED (the runs): master's row is 3.13.13's fix row to the count.
  The fix takes `blocked` down 3.4% and 3.3% (5971 and 5798), 1.9
  standard errors over both rows; kills move +57 and +23, rounds fired
  -457 and +143. Kept.
- VERIFIED (the runs): the LMG rule takes `down` from 26806 and 27768 to
  20628 and 20578 and raises `blocked` by 976 and 1425, the two together
  2.6% and 2.9% under the fix's; kills move -77 and -139 from the fix's
  rows, rounds fired +90 and -1318. Not kept: no win on `blocked`, and
  kills fall on both rows.
- The LMG row's 1275 stalled bot-ticks are seed 344's bot 3, not
  engaged and not holding an LMG: from server time 227.35 s it drops
  from (876, -784, 103) into 3.13.1's slot and stands at (875.6, -783.8,
  64) to the match's end, forward 110 at its waypoint, node (864.5,
  -719.5, 64), its velocity 0. VERIFIED (a temporary per-tick print of
  its goal, waypoint and cmd). Not traced further: the rule reshuffles
  the match, and no build kept here plays it.
- At 1.1, `MAPS=mp_carentan,mp_harbor,mp_depot,mp_brecourt GAMETYPE=tdm
  TICKS=6000`, seeds 0 to 31 a map: master `gated` 2 (mp_carentan seed
  5), kills 8301, rounds 58753, `blocked` 73602, cover hold 445071; the
  fix `gated` 2 (mp_carentan seed 16, `stalled` 0), 8207, 58487, 72096
  (-2.0%), 425129. One standard error of kills 137 to 139, of `blocked`
  3124 to 3279. VERIFIED (the runs). The kills move under one standard
  error.

Left open: the reaction delay's and the retreat's blocked ticks, which
no rule here moves; the rest of the walk, a median 56 units to a spot
that clears only near its end; `flee`, the recall look and
`cover_keys`, which key on the same circle of 127; and seed 344's slot.

### 3.13.15 mp_chateau's stair and mp_pavlov's slope at UO, 2026-11-29

3.13.5's stair, 3.13.13's slope and 3.13.13's 1.1 control seed 100, on
master e07bc1b94, with the knobs of 3.13.13 (`bot_match GAMETYPE=re
BOTS=10 TICKS=6000 STALLS=1`). VERIFIED (the runs):

- At UO, seeds 0 to 95: mp_chateau stalls 1151 bot-ticks in 45 of its 96
  matches, 44 of them with a window starting on the stair (x 990 to
  1135, y 850 to 1090); mp_pavlov 959 in 20, 15 of them on the slope (x
  -8850 to -8690, y 10080 to 10210, under 0).
- At 1.1, mp_pavlov's `REDRAW=1` control over seeds 0 to 383 stalls 32
  in five matches (seeds 5, 143, 272, 312 and 379), none over 12; seed
  100 stalls 0. 3.13.13's 943 there is gone on this master; which merge
  moved it is not traced.

Traced on mp_chateau seeds 24 (bot 5) and 1 (bot 3) and mp_pavlov seed 14
(bot 4) with a temporary per-tick print of the bot's origin, velocity,
waypoint, jump cue, stop, cmd and follower (the edge under way, its jump
flag, `idle`, the avoided edges), and the graph's walks replayed from the
traced spots through a temporary test under UO's rules. VERIFIED (the
print, the walks):

- The stair's first flight: node 4694 at (1056.0, 959.6, 172.1) stands
  on a landing's lip 29 over the floor at 143, and jump edges reach it
  from nodes 5222 (1060.3, 928.0), 5533 (1031.8, 928.0), 5378 (1088.0,
  927.5) and 4693. A jump from the floor strikes the landing's face at y
  956.87 to 957.87 and is held off it to z 182, the jump's top; the
  jumps traced that land drift onto the lip between x 1055 and 1061
  (seed 19, ticks 1406 to 1416, on the "wait" build below), the rest
  drift west to x 1028 or east to x 1076 and fall back. A walk can take a
  step at 159 instead: from (1066.50, 926.63, 143.12) at (151, -9) it
  steps onto (1060.13, 962.54, 159.12) and stands on the lip at
  (1056.64, 961.08, 172.12) on its sixth tick, with no jump.
- Seed 24's bot 5 turns onto 5222 to 4694 off a run south-west and jumps
  12 short of the top at (-89, 71), across the edge; it strikes the face
  at z 154, drifts west off the lip to x 1028 and falls back (ticks 3539
  to 3555).
- Landed under UO's jump penalty (36 ticks), it is held on the edge's
  foot for its jump (`Follower::jump_wait`) while the follower's stall
  count (`STUCK_TICKS`, 40 ticks without closing on the waypoint) runs
  on from the jump: 41 on tick 3586, 31 ticks after the landing, and the
  edge is avoided before the jump is ready. The next plan takes 5533 to
  4694 and the same follows (ticks 3592 to 3640). Seed 1's bot 3 the same
  at 5378, 5222 and 5533 (ticks 4655 to 4856), once held on a step at
  152 by `jump_wait`'s ledge rule.
- From where the bot passed node 5378, at (1066.50, 926.63) at (151,
  -9), the walk on (`Follower::edge_holds`) is the walk above: it
  arrives up the step without a jump, so the jump is not cued
  (`walked_jump`). The bot, slower and turning, comes to (1061.70,
  955.93), strikes the face at (1055.48, 956.87) west of the step and
  presses it at rest, forward key down and no jump, from tick 3653 to
  3675, when the plan gives up.
- 3.13.5's `StuckInClient` push was not traced again: none of the falls
  above needs one.
- mp_pavlov seed 14's bot 4 climbs the slope by nodes 7119, 7761 and
  8395 and jumps for the row at y 10112 by 8395 to 10284, 8395 to 10847
  and 9010 to 10847; each jump slides back and lands under the penalty,
  and the wait on the foot is cut as on the stair (8395 to 10847: landed
  tick 5176, avoided by tick 5198).
- 9010 to 10847: the bot comes to rest 5.5 short of node 9010 (-8706.8,
  10144.0, -23.0), at (-8712.32, 10143.42, -26.25), and sets off from
  there (tick 5212). The walk from that spot at rest falls: it leaves the
  ground in a dip at (-8735.97, 10117.55, -38.14) on its fifth tick, the
  slope turns it north-west, and it comes down at (-8766.80, 10136.73,
  -58.55), within 1.3 units of the bot's own path. From the node, at
  rest (where `Follower::rest_jump_fails` walks from) or at the graph's
  running start, the walk slides back the same way, then bobs, jumps from
  about (-8749, 10124, -38) and arrives at (-8741.9, 10108.7, -18.6).
- The bot jumps the tick it comes down, at (-8765.75, 10136.03, -57.93),
  still running (-133, 89) away from the top, and falls to the slope's
  foot at -120 (tick 5240).
- Each wait traced on a foot left the body at rest 5.2 to 5.9 units short
  of the foot's node (six waits, both maps). Why it stops there is not
  traced.

What the code makes of it. INFERRED (the code), each matching the print:

- `rest_jump_fails` walks the jump from the foot's node, and on the slope
  its verdict from there does not hold from where the body rests.
- In the air the bot reads a tick pinned off its pace toward the top
  (`Bot::think`, under `PINNED`), the walk off the distance moved; the
  bot counts the slide away as pinned, lands bobbing, and `PinJump`
  jumps at once.

The fix (`Follower::jump_cued`): a jump edge the walk on ran without its
jump stays uncued only while the body closes on the top; after 10 ticks
without (`WALKED_JUMP_IDLE`, the stall count's `idle`) the jump is cued
again (`nav::follower::tests::a_jump_edge_walked_on_without_its_jump_cues_it_once_the_body_stops`,
which fails without it). VERIFIED (the test, with and without).

Tried, not kept, each on mp_chateau and mp_pavlov at UO, seeds 0 to 95.
VERIFIED (the runs):

- "wait": a tick held for a jump edge's jump does not count toward the
  stall (`STUCK_TICKS`). Stalled 3696 against master's 2110 (mp_chateau
  2594 in 32 matches, 19 of them on the stair; mp_pavlov 1102 in 26);
  kills 7197 and 7155, rounds 943 and 939, captures 692 and 705. On seed
  19 the wait runs out, the bot sets off from rest 5 units off node 5378
  at (1087.63, 932.66), strikes the face at (1057.12, 957.87, 158.14),
  falls back, jumps again where it stands and lands on node 4694 on tick
  1416, inside its 150 circle the whole time; 13 windows lie at a new
  spot, (150 to 200, 1000 to 1160, 302 to 318), not traced. VERIFIED (the
  print, the runs).
- "carried", on the fix: off the ground a tick carried away from the top
  (pace toward it at -`PINNED` or less) is not pinned. Stalled 1906
  against the fix's 1570, mp_pavlov 964 against 634 (one standard error
  of a row 224 to 335); kills 7219 and 7251. No gain on the slope.

Measured over 3.13.13's six maps, each build with its `REDRAW=1`
control (3.13.11): at UO seeds 0 to 95, 576 matches a row; at 1.1 seeds
0 to 31, 192 a row. The attackers are allies but on mp_dawnville. The
last row of each is one standard error of a row's total. VERIFIED (the
runs):

| Build | stalled | mp_chateau | mp_pavlov | captures | pickups | att W | def W | kills |
|---|---|---|---|---|---|---|---|---|
| UO master | 2515 | 1151 | 959 | 1541 | 3964 | 1629 | 873 | 19117 |
| UO master, redrawn | 2561 | 1144 | 1017 | 1598 | 4052 | 1717 | 818 | 19069 |
| UO fix | 1975 | 936 | 634 | 1522 | 3988 | 1623 | 889 | 19216 |
| UO fix, redrawn | 1866 | 764 | 702 | 1596 | 4029 | 1697 | 842 | 19129 |
| one standard error | 298 to 497 | | | 42 to 45 | 68 to 69 | 33 to 35 | 31 to 33 | 168 to 170 |
| 1.1 master | 22 | 0 | 22 | 423 | 1395 | 512 | 386 | 6817 |
| 1.1 master, redrawn | 10 | 0 | 8 | 403 | 1347 | 482 | 404 | 6805 |
| 1.1 fix | 568 | 0 | 568 | 412 | 1396 | 503 | 391 | 6822 |
| 1.1 fix, redrawn | 2 | 0 | 0 | 404 | 1355 | 493 | 396 | 6785 |
| one standard error | 2 to 524 | | | 23 to 24 | 35 to 39 | 19 to 21 | 22 to 23 | 106 to 118 |

- VERIFIED (the runs): at UO the stall totals fall 540 and 695, the
  stair's and the slope's on both rows; matches with a window starting on
  the stair go from 44 and 36 to 39 and 30. The other four maps read the
  same within a draw (mp_rocket 405 and 88, mp_dawnville 0 and 301,
  mp_carentan 0 and 11).
- VERIFIED (the runs): rounds (att W plus def W) read 2502 and 2535 on
  master, 2512 and 2539 with the fix (one standard error 24), and at 1.1
  898 and 886 against 894 and 889 (15 to 18). Kills move +99, +60, +5 and
  -20, captures -19, -2, -11 and +1. No column loses past one standard
  error.
- VERIFIED (a temporary print of its follower): the 1.1 fix row's 568 is
  mp_pavlov seed 5 (522) and seed 16 (46), matches the fix reshuffles.
  Seed 5's bot 0 holds a point goal at (-8621.7, 10091.7, -86.6) with its
  plan walked out (no path, `arrived`) and presses a face north of it,
  its body at y 10127.13, from about tick 3000 to 3850. No jump edge is
  under way there. Not traced further.
- The committed build, without the temporary prints, reads the measured
  fix row's lines for mp_chateau seeds 1 and 24 to the count. VERIFIED
  (the runs). Kept.

Left open: the turn onto a jump edge across it, the wait cut by the
stall count, `rest_jump_fails` read from the node, and the bot's pinned
ticks in the air, each traced above; the stair and the slope still hold
most of the two maps' stalls at UO.

### 3.13.16 The other keys on a circle of 127, 2026-11-30

3.13.14 left `flee`, the recall look and `cover_keys` on the circle of
127 the sidestep left. The guard's careful look (`Bot::careful`, walked
in looking at the objective) builds its keys the same way, `cos * 127`
and `-sin * 127` of the path's heading off the view; `Bot::walk_turn`
already scales its keys so the larger is 127, and `rekey` turns keys
built elsewhere. INFERRED (the code).

The fix: the four take `walk::full_keys`, `cover_keys` then scaled by
its slow onto the spot. Measured as 3.13.14 measured, release, on master
0440ecd78 and the fix, each with its `REDRAW=1` control: UO mp_cassino
`tdm`, vehicles off, seeds 0 to 383 (one standard error of kills 136 to
147, of `blocked` 2965 to 3019), and 1.1's four maps, seeds 0 to 31 a map
(kills 136 to 155, `blocked` 2773 to 3554). VERIFIED (the runs):

| Build | gated | matches | stalled | kills | rounds | blocked | down | cover hold |
|---|---|---|---|---|---|---|---|---|
| UO master | 0 | 0 | 0 | 27154 | 217920 | 170476 | 27118 | 1609298 |
| UO master, redrawn | 0 | 0 | 0 | 27053 | 222403 | 167583 | 27783 | 1561334 |
| UO fix | 36 | 1 | 36 | 27495 | 220846 | 173180 | 26776 | 1610855 |
| UO fix, redrawn | 0 | 0 | 0 | 27275 | 223826 | 171390 | 26924 | 1598203 |
| 1.1 master | 2 | 1 | 0 | 8190 | 57934 | 71198 | 0 | 422758 |
| 1.1 master, redrawn | 0 | 0 | 0 | 8282 | 58607 | 66436 | 0 | 425550 |
| 1.1 fix | 0 | 0 | 0 | 8482 | 61398 | 76489 | 0 | 450733 |
| 1.1 fix, redrawn | 0 | 0 | 0 | 8394 | 60933 | 74625 | 0 | 458902 |

- VERIFIED (the runs): kills rise on all four pairs, +341 and +222 at
  UO, +292 and +112 at 1.1 (2.3, 1.6, 2.0 and 0.7 standard errors of the
  fix's row), and rounds fired by 0.6% to 6.0%. `blocked` rises with them, +1.6% and
  +2.3% at UO, +7.4% and +12.3% at 1.1; per round fired it reads 0.782,
  0.754, 0.784 and 0.766 at UO, 1.229, 1.134, 1.246 and 1.225 at 1.1.
  INFERRED: more fighting, the same share of it behind a teammate.
- VERIFIED (the runs, `STALLS=1`): the fix row's 36 are seed 6's bot 3
  round (3022 to 3117, -1336 to -1426, 0 to 51), four windows from t
  3850 to 3907 at four spots. Not traced.
- Kept.

### 3.13.17 mp_cassino's pit, 2026-11-30

3.13.14's seed 344, reproduced on that section's "fix, LMG" build:
`gated` and `stalled` 1275, bot 3 from t 4725 at (876, -784, 64), its
waypoint node (864, -720, 64). VERIFIED (the run). Read off that build's
per-tick print and a temporary test over the UO graph and collision.
VERIFIED (the print, the traces):

- Bot 3 roams along the ledge at 111 by node 1286 (871.8, -766.4,
  111.1), its keys off the waypoint (forward -73, right 110 at server
  time 227.05 s), leaves it at (876.5, -783.6, 103.1) and lands at
  (873.6, -789.2, 64.1). From there it stands between (867.7, -799.8)
  and (875.6, -783.8), forward key down, at rest, to the match's end.
- The floor at 64 there is a pit: a standing box at (875.6, -783.8,
  64.1) touches a wall in seven of eight directions and moves 10.6 in
  the eighth (225 degrees), a step up the same; the ledge it fell from
  stands 47 over it, past a jump. No node lies in it. Of the eleven
  nodes within 110, none is reached by a straight sweep, a walk
  (`walk_as`) or a bot's jump from rest; `walkable_start` falls back on
  the nearest, node 155 at (864.5, -719.5, 64.1), and every plan from
  it pressed north.
- `BotView::stranded` stays false, no `kill` in 75 s: node 155 has
  seven edges out, so `dead_end` does not read it. That it lies in the
  largest component, out of `pit`'s reach too, is INFERRED.

CoD1 has no mantle (cod11-mantle.md, "Search log"), so a player in the
pit has `kill` left. INFERRED.

The fix (`Follower::boxed_in`): a plan that starts on the ground from a
body no walk or jump took to a node (`walkable_start`'s fallback, now
`None` in its jump flag) marks where; within `BOXED_REACH` (32) of
there the bot reads stranded, and after `STRAND_TICKS` it asks for a
`kill` as for a dead end, not in a one-life round. The mark holds
through the resets of a goal that moves and goes at the next plan that
starts on a walk (`nav::build::tests::cassinos_pit_has_no_walk_out`).
On the "fix, LMG" build with it, seed 344's bot 3 kills itself at t 4747
and the match reads `stalled` 22. VERIFIED (the run).

### 3.13.18 The reaction delay behind a teammate, 2026-11-30

3.13.14's 22% of blocked ticks are the reaction delay (`Target::react`,
`Skill::reaction_min` plus a draw under `reaction_spread`). Retail has no
bots, so the delay is ours: bot-combat.md 3's table sets it per skill and
9.2 cut normal's to 4 + 4 ticks on the time to a first round. INFERRED
(the docs). What runs through it, by the code: the goal turns to the
enemy on the tick it is seen (`Bot::goal`, `Goal::To` its origin), the
delay counts down on every tick on the target whether or not the line is
clear, and only the aim, the trigger and `Bot::engage`'s keys wait on
it. INFERRED (the code). It is not drawn again while blocked: a new
target, a third of it for one let go within `forget_ticks`, half for one
who just hit the bot. INFERRED (the code); 927 of the 998 stretches open a
blocked run (3.13.14). VERIFIED (that section's print).

3.13.14's "none" was the engage's keys. Read again in that section's
print, 3483 of the 3537 reaction ticks with the bipod up carry move keys,
the walk's, toward the enemy along the path. VERIFIED (the print). So
the delay does not hold the bot still behind the teammate; it walks the
way it was going, often on through his line.

Tried and kept: through the delay, a bot not on an LMG with its target
behind a teammate and a sidestep picked walks to the sidestep at
`walk::full_keys` off the walk's view, standing; the aim and trigger
still wait (`bots::fight::tests::a_sidestep_starts_through_the_reaction_delay`,
which fails without it). On 3.13.16's fix, its sets, each with its
`REDRAW=1` control (one standard error of kills 136 to 155, of `blocked`
2865 to 3811). VERIFIED (the runs):

| Build | gated | matches | stalled | kills | rounds | blocked | down | cover hold |
|---|---|---|---|---|---|---|---|---|
| UO 3.13.16 | 36 | 1 | 36 | 27495 | 220846 | 173180 | 26776 | 1610855 |
| UO 3.13.16, redrawn | 0 | 0 | 0 | 27275 | 223826 | 171390 | 26924 | 1598203 |
| UO step in the delay | 39 | 4 | 37 | 27383 | 221884 | 167277 | 25534 | 1700811 |
| UO step in the delay, redrawn | 0 | 0 | 0 | 27582 | 227480 | 159688 | 27597 | 1624339 |
| 1.1 3.13.16 | 0 | 0 | 0 | 8482 | 61398 | 76489 | 0 | 450733 |
| 1.1 3.13.16, redrawn | 0 | 0 | 0 | 8394 | 60933 | 74625 | 0 | 458902 |
| 1.1 step in the delay | 0 | 0 | 0 | 8376 | 59495 | 70261 | 0 | 394548 |
| 1.1 step in the delay, redrawn | 0 | 0 | 0 | 8358 | 60108 | 65143 | 0 | 467029 |

- VERIFIED (the runs): `blocked` falls on all four pairs, 3.4% and 6.8%
  at UO, 8.1% and 12.7% at 1.1 (1.9, 3.9, 1.6 and 2.7 standard errors
  of the row);
  per round fired it reads 0.754 and 0.702 against 0.784 and 0.766 at UO,
  1.181 and 1.084 against 1.246 and 1.225 at 1.1. Kills move -112, +307,
  -106 and -36, under one standard error but the second (2.2).
- VERIFIED (the runs): the 39 `gated` lie in seeds 55 (23), 251 (9), 265
  (5) and 383 (2). Not traced.
- Not tried: a delay skipped or cut behind a teammate. Nothing in the
  counts says it fires where it should not; it stands as the skill's
  knob.
- CoD2's and CoD4's bots run the same keys (3.13.16) and the same step.
  INFERRED (the code). Master against the branch with 3.13.16 to 3.13.18:
  `bot_match GAME=cod2` (mp_toujane `dm`) seeds 1 to 12, `stalled` 0 and
  0, kills 1111 and 1146; `GAME=cod4` (mp_crash `war`) seeds 1 to 8,
  `stalled` 0 and 0, kills 550 and 556. VERIFIED (the runs).

### 3.13.19 The UO gate's seeds 17 and 19, 2026-11-30

With 3.13.16's keys `uo_tdm_games_that_stalled_or_never_sprinted` fails
on seed 17 (bot 3 12 s from (1715, -1814, 79), tick 776), and with
3.13.18's step on seed 19 too (bot 1, in a tank's driver's seat, from
(1661, -1742, 63), tick 763); master passes both. `bot_match` seeds 8
and 9 at 1800 ticks, vehicles on, read `gated` 0 and 0 on master, 6 and
2 on the branch. VERIFIED (the gate, the runs).

- Seed 9's bot 1, traced with a temporary per-tick print of its seat,
  the hull, goal, waypoint and enemy, drives the tank from tick 523 to
  763 round (1694 to 1807, -1621 to -1782). Its goal swaps between an
  enemy in sight, a remembered spot ((1831, -1584, 29), (1872, -1732,
  6)) and a roam, and for stretches the spot's goal has no waypoint
  and the hull stands. VERIFIED (the print). That `drive_waypoint` found
  no hull route there is INFERRED.
- Seed 8's bot 3 starts its window at z 79, a seat's height over the
  floor at -8, and is on foot at (1816, -1834, 45) falling to -8 from
  its follower's first tick back. VERIFIED (the print). That it rode the
  same tank is INFERRED.

So both games now play a dithering tank, as seed 45's did. The setting
of `uo_tdm_game` (vehicles on, 1800 ticks) over `bot_match` seeds 0 to
255 and each control: master `gated` 206 in 9 matches and 169 in 8, the
branch 90 in 11 and 166 in 11 (bot ticks of a gated window; seed s is
the test's 2s + 1). VERIFIED (the runs). No more of them on the branch.
The test takes seeds 21 and 23 (`bot_match` 10 and 11, `gated` 0 on
both builds) in their place. Not fixed: a driver held still where its
goal has no hull route.

### 3.13.20 The tanks of seeds 17 and 19, 2026-11-30

3.13.19's two games, traced on master e7b5e8b10 with a temporary
per-tick print of each driver's seat, goal, waypoint and the drive's
counters (`Rider::idle`, `unmade`, `stalls`, `leaving`), release, `bot_match` seeds 9 and 8
at 1800 ticks, vehicles on. Ticks are the match's, 50 ms each. VERIFIED
(the print):

- Seed 9 (the gate's 19), bot 1 driving: at tick 556 its route toward a
  lost enemy's spot (1831, -1584, 29) runs out with the hull at (1807,
  -1763), 180 off, and the waypoint goes `None`; at 644 a new spot,
  (1872, -1732, 6), has none from the first tick, the hull at (1794,
  -1751), 80 off. Neither route ends short (`DriveRoute::short`), so the
  driver idles. The spot stays its goal: `arrived`'s 64 units are a
  body's, and a hull's route passes its nodes from 110 (`PASS`). Idle
  wait runs to tick 596 and 724, under the 100 ticks (`IDLE_TICKS`)
  that get a driver out, each ended by a roam's swap, which turns the
  tank in place and resets the wait before it makes ground. The window
  is ticks 523 to 763.
- Seed 8 (the gate's 17), bot 3 in the gunner's seat of bot 1's tank:
  from tick 622 the tank turns in place toward a spot behind it and
  holds round yaw 90 against something, backs off at 678, and at 704
  its driver gets out, 8 s without 300 units (`PROGRESS_TICKS`). Bot 3
  takes the empty wheel (bot-objectives.md 10.14) with its own headway
  count at 154 of 160, the window a rider carries into the seat; 8
  ticks on it is leaving, and it is out of the hull at 769, past the
  seat change's 1.5 s hold. The window is ticks 536 to 776.

The fixes:

- A drive plan that finds no route ends short when the node the hull
  stands by is more than `PASS` off the goal (`ends_short`), as a run
  out route does, and the driver gets out at once (bot-objectives.md
  14.10). Before, a failed plan was never short
  (`server::bot_vehicles::tests::a_failed_plan_far_from_its_goal_ends_short`).
- A driver with no waypoint, not holding and not short is as near the
  goal as the hull goes. A remembered or heard spot that goal looks at
  is passed over (`Bot::hull_at_recall`), as a walk to one given up is,
  and the next goal drives
  (`bots::tests::a_driver_at_the_end_of_its_route_by_a_lost_enemys_spot_gives_it_up`).
- A rider takes the empty wheel only with more than a seat change's
  wait (`CYCLE_TICKS`, 2 s) of its headway window left; with less it
  gets out as a rider making no headway does
  (`bots::tests::a_gunner_with_its_rides_headway_spent_leaves_the_empty_wheel`).
  Measured below with half the window as the bound; 3.13.21's "final"
  row has this one.

The setting of `uo_tdm_game` over `bot_match` seeds 0 to 255, two runs
of 128 a row, each build with its `REDRAW=1` control. "Spot" is the
first two fixes, "wheel" the third on top. One standard error of kills
40 to 44, of `blocked` 326 to 610. VERIFIED (the runs):

| Build | gated | matches | stalled | kills | rounds | blocked | down | cover hold |
|---|---|---|---|---|---|---|---|---|
| master | 90 | 11 | 53 | 3049 | 13192 | 5486 | 764 | 85157 |
| master, redrawn | 166 | 11 | 80 | 3155 | 14789 | 4863 | 691 | 91756 |
| spot | 54 | 4 | 47 | 3075 | 13029 | 4884 | 592 | 85112 |
| spot, redrawn | 132 | 9 | 88 | 3120 | 13709 | 4096 | 605 | 83006 |
| wheel | 47 | 2 | 47 | 3089 | 13180 | 5286 | 564 | 91142 |
| wheel, redrawn | 89 | 4 | 88 | 3101 | 13439 | 4209 | 479 | 84066 |

- VERIFIED (the runs): gated matches fall 11 to 4 to 2 and 11 to 9 to
  4; seeds 8 and 9 read 0 on "wheel". Kills move +26, -35, +14 and -19,
  under one standard error. "Wheel"'s two are seeds 136 (43) and 172
  (4), both on master's list; seed 136's bot stands by mp_cassino's
  roof dent at (4938, -1410, 303). Not traced.
- Kept, all three. The gate takes seeds 17 and 19 back in place of 21
  and 23.

### 3.13.21 `rekey` at full speed, 2026-11-30

`rekey` turns keys built under one view onto another on their circle:
(127, 0) turned 45 degrees came out (90, 90), which `PM_CmdScale` runs
at 0.71 of the speed (3.13.16). Its callers: the hurt look
(`Bot::face_hurt`), the engage's keys while clearing a blast or a
wreck, a bot on foot laying a launcher with its muzzle blocked
(`Bot::think_armor`), the retreat's walk to cover, and CoD2's smoke
throw and gun fetch. None drives a vehicle. INFERRED (the code).

The change: the larger key out keeps the larger key in, so a full key
stays full and a slower one keeps its pace
(`bots::walk::tests::rekeyed_keys_keep_their_speed`). Measured on
3.13.20's "wheel" build and the change on it, release, each with its
`REDRAW=1` control: UO as 3.13.20 (one standard error of kills 39 to
44, of `blocked` 347 to 684), and 1.1's four maps as 3.13.16, seeds 0
to 31 a map (kills 140 to 147, `blocked` 2865 to 3811). VERIFIED (the
runs):

| Build | gated | matches | stalled | kills | rounds | blocked | down | cover hold |
|---|---|---|---|---|---|---|---|---|
| UO wheel | 47 | 2 | 47 | 3089 | 13180 | 5286 | 564 | 91142 |
| UO wheel, redrawn | 89 | 4 | 88 | 3101 | 13439 | 4209 | 479 | 84066 |
| UO rekey | 233 | 3 | 231 | 3093 | 13077 | 5034 | 474 | 85025 |
| UO rekey, redrawn | 4 | 2 | 3 | 3041 | 13539 | 5250 | 610 | 83416 |
| 1.1 wheel | 0 | 0 | 0 | 8376 | 59495 | 70261 | 0 | 394548 |
| 1.1 wheel, redrawn | 0 | 0 | 0 | 8358 | 60108 | 65143 | 0 | 467029 |
| 1.1 rekey | 0 | 0 | 0 | 8470 | 59614 | 68930 | 0 | 468363 |
| 1.1 rekey, redrawn | 0 | 0 | 0 | 8374 | 60758 | 67560 | 0 | 482258 |

- VERIFIED (the runs): kills move +4, -60, +94 and +16, all under 1.5
  standard errors; `blocked` within one. The 1.1 "wheel" rows read
  3.13.18's "step in the delay" rows to the count, as a build with no
  vehicle change should.
- VERIFIED (the runs, `STALLS=1`): "rekey"'s 188 `gated` are seed 122's
  bot 2 by mp_cassino's roof dent, (4870 to 4981, -1310 to -1438, 256
  to 303), the spot of seed 136's 43 on every build here. Not traced.
- CoD2, `bot_match GAME=cod2` (mp_toujane `dm`) seeds 1 to 44, "wheel"
  against the change: `stalled` 0 and 0, kills 4179 and 4221, smokes
  392 and 359, guns mounted 41 and 47. VERIFIED (the runs).
- No caller reads as depending on the slower keys. Kept.
- "Final" is "rekey" with 3.13.20's wheel bound moved from half the
  headway window to a change's wait left, so the third of a seat's
  three asks still goes in a hull that stands
  (`bots::tests::a_gunner_moves_to_an_empty_drivers_seat`). UO as
  above. VERIFIED (the runs):

  | Build | gated | matches | stalled | kills | rounds | blocked | down | cover hold |
  |---|---|---|---|---|---|---|---|---|
  | UO final | 233 | 3 | 231 | 3088 | 13105 | 4904 | 583 | 85368 |
  | UO final, redrawn | 6 | 3 | 3 | 3053 | 13429 | 5178 | 690 | 84390 |

  Seeds 122, 136 and 239 hold the plain row's windows, as on "rekey".

### 3.13.22 The jump edges' leftovers at UO, 2026-11-30

3.13.15's, 3.13.20's and 3.13.21's open items, on master 0c4dd6626,
release: 3.13.15's sets (`bot_match GAMETYPE=re BOTS=10 TICKS=6000`, its
six maps, UO seeds 0 to 95, 1.1 seeds 0 to 31) and 3.13.20's (UO
mp_cassino `tdm`, vehicles on, 1800 ticks, seeds 0 to 255), each with its
`REDRAW=1` control. Master's mp_cassino rows read 3.13.21's "final" rows
to the count. Traced with a temporary per-tick print of the bot's origin,
velocity, waypoint, cues, cmd, goal and follower (the edge under way,
`idle`, the avoided edges, the jump start) and of each `jump_wait` hold.
VERIFIED (the runs, the print):

- At UO master stalls 1235 and 2148 bot-ticks: mp_chateau 669 and 1080,
  mp_pavlov 482 and 997. Of master's 95 and 144 stalled windows, 52
  and 65 start on 3.13.5's stair (x 990 to 1135, y 850 to 1090), 28 and
  61 on 3.13.15's slope (x -8850 to -8690, y 10080 to 10210, under 0). mp_cassino's `gated` 233 and 6 are seeds
  122 (188) and 136 (43), both by the roof dent. At 1.1 mp_pavlov stalls
  16 and 0; seed 16 (3.13.19's 46) stalls 0.

#### The stop 5.5 short of the foot

A stop's waypoint within a climb of the feet (`Bot::think`'s `foot`) is
slowed onto at `flat / 48` of the key and let go inside half of
`LEAP_FOOT`, 6: the last key before the let-go is about 16, a unit a
tick, and friction stops the body within one more. INFERRED (the code).
On mp_pavlov seed 14 (bot 4) the waits on a foot ended 5.69, 5.02, 4.92
and 5.17 off the node. VERIFIED (the print). So 3.13.15's 5.2 to 5.9 and
its `rest_jump_fails` point share the cause: the walk from the node at
rest is not where the body rests.

The fix: a `jump_wait` hold sets `BotView::stop_on`; the body closes on
the node itself, at a key of at least 24, and is let go inside 1
(`bots::walk::tests::a_bot_held_for_a_jump_closes_on_the_foot`). Waits
on mp_pavlov seed 14 and mp_chateau seeds 11 and 26 end 0.02 to 0.72 off
the node, so `rest_jump_fails`' walk from the node is the jump from where
the body rests. VERIFIED (the print). A
leap's foot and the other stops keep the 6.

#### mp_cassino's roof dent

Seed 136's bot 4 and seed 122's bot 2. The roof at 303 east of the
trench at 256 is beams a standing box rests on; a box drops to 280 at
(4940 to 4950, -1410 to -1425), the dent. VERIFIED (box traces down,
UO's world in a lib test). Node numbers below are the server's graph.
VERIFIED (the print):

- Plain edges from 1411 (4938, -1393, 303) and from 1868 (4944, -1433,
  303) to 2356 (4991, -1440, 303) cross the roof by the dent. A bot that
  came onto 1411 or 1868 off the jump up crossed toward 2356, lost the
  ground at about (4954.5, -1406.5, 303.1) and fell into the dent (seed
  136 ticks 631 to 640, seed 122 ticks 1427 to 1432). 3.13.15's level-edge rule
  avoids the edge, as it should.
- From the dent's floor `walkable_start` gives node 973 (4896, -1384,
  280) with a jump. The bot jumped out onto the roof's rim at (4938.4,
  -1409.8, 303.1), and `jump_wait` held it there, a jump start's foot
  being where the body stands, for UO's penalty: 21 to 27 ticks. Then it
  dropped off the roof to 973, jumped up again by 973 to 1411 or 1868,
  crossed and fell into the dent again: seed 122's bot fell in five
  times between ticks 1428 and 1776.
- Seed 136 adds the 5.25-short rest by node 558 (4896, -1337, 280): set
  off from (4891.3, -1334.7) the bot ran along the roof's face without a
  jump into the corner at (4907, -1404, 280), where its goal swapped
  every tick between a teammate's give way (`give_way`) and its tank,
  from tick 503 to 547. The body did not move, but its velocity read
  about 51 units/s on the ticks it pressed toward the tank and 6 on the
  others, so it read still (`MATE_STILL`, 10) one tick in two. Not
  fixed here; 3.13.25 reads the give way's stillness off the origin.

The fix (`Follower::start_z`): a plan whose first node only a jump
reaches plans again once the body is on the ground more than a step over
where `walkable_start`'s walk set off
(`nav::follower::tests::a_jump_start_made_plans_again`). From the rim
`walkable_start` gives the node at (4938, -1393, 303) by a walk.
VERIFIED (a lib test over UO's world). On master with only this, seeds 122 and 136 read `gated` 0
and 27. VERIFIED (the runs).

Why the crossing loses the ground there is not traced: in the lib test's
world the walks from the bot's spots at its pace arrive, and that world's
graph numbers its nodes otherwise, so it is not the server's.

#### The stair: the walk that proves it jumps once

On the build with the stop and the jump start above, mp_chateau seed
11's bot 9 jumped from 5378
(1088.0, 927.5, 143.1) for 4694 (1056.0, 959.6, 172.1) at tick 1297,
struck the landing's face and drifted west to x 1015; the walk on from
the bot's own state that tick, the server's world, ran the same path to
the unit (ticks 1298 to 1306), landed on a ledge at 168 at (1015.6,
956.9), walked back east, came down to 143 at (1048.0, 956.9) and walked
up the step at 159 onto (1058.2, 961.1, 166.1): arrived, with its jump.
VERIFIED (the print, a temporary call of `walk_with` in the bot's pass).
The walk jumps once; one that does not arrive reports where it came to
(`walk_sliding`'s `armed`). INFERRED (the code). The bot jumped again off
the ledge (ticks 1312 to 1315), landed under the penalty and was held on
the foot, its stall count running on from the jump, until the edge was
avoided at tick 1360; then 5222 and 5533 to 4694 the same, each held
about 31 ticks (ticks 1379 to 1463). VERIFIED (the print).

The fixes:

- A bot jumps a jump edge once (`Follower::took_off`, off
  `ps.since_jump_ms` under a frame): after it no jump is cued and
  `jump_wait` holds nowhere, until the plan or the edge under way changes
  (`nav::follower::tests::a_jump_edge_is_jumped_once`). With it, the
  same bot, on 5533 to 4694, jumped from (1050.5, 955.4) at tick 1315,
  landed on 143 at (1086.7, 964.8), walked west and up the step at
  (1060.1, 960.2, 159.1) onto 4694 at tick 1334. VERIFIED (the print).
- A tick held for a jump edge's jump does not count toward the stall
  (`STUCK_TICKS`) until that many have on the edge
  (`Follower::held_for_jump`,
  `nav::follower::tests::a_jump_edge_held_for_its_jump_is_kept_through_the_hold`).
  3.13.15's "wait" spared every held tick; this spares 40 an edge, and
  with the jump once a hold comes only before it.

The pinned ticks in the air on mp_pavlov's slope (3.13.15) are second
jumps on the same edge: with the jump once there are none. The slope
does not get better for it: the jump edges onto 10847 (-8744, 10112,
-20) and 10284 (-8766, 10110, -16) fail from the bots' runs, each fall
now costs the stall count's 40 ticks, and on seed 15 the plan takes the
plain way by 9610 and 10744 after four of the slope's jump edges were
given up (ticks 322 to 577). VERIFIED (the print). Not traced further.

#### Measured

Builds add up: "stop" is the foot, "dent" the jump start on it, "once"
the jump once and the hold on it; "once, no hold" leaves the hold out.
The 1.1 rows of "once" and "once, no hold" read the same to the count.
One standard error of a row at UO: `stalled` 150 to 357, captures 45 to
49, pickups 68 to 73, wins 31 to 35, kills 166 to 176; at 1.1: 18 to 41,
23 to 25, 36 to 38, 20 to 24, 106 to 117. VERIFIED (the runs):

| Build | stalled | mp_chateau | mp_pavlov | captures | pickups | att W | def W | kills |
|---|---|---|---|---|---|---|---|---|
| UO master | 1235 | 669 | 482 | 1691 | 4021 | 1705 | 839 | 19396 |
| UO master, redrawn | 2148 | 1080 | 997 | 1620 | 4094 | 1707 | 855 | 19498 |
| UO stop | 1120 | 497 | 470 | 1674 | 4108 | 1728 | 840 | 19409 |
| UO stop, redrawn | 1847 | 924 | 887 | 1678 | 4092 | 1705 | 827 | 19371 |
| UO once, no hold | 1035 | 47 | 895 | 1623 | 4088 | 1723 | 819 | 19494 |
| UO once, no hold, redrawn | 863 | 181 | 658 | 1643 | 4069 | 1688 | 854 | 19341 |
| UO once | 944 | 104 | 709 | 1624 | 4064 | 1718 | 824 | 19442 |
| UO once, redrawn | 729 | 180 | 525 | 1655 | 4076 | 1695 | 846 | 19340 |
| 1.1 master | 38 | 0 | 16 | 440 | 1432 | 540 | 381 | 6981 |
| 1.1 master, redrawn | 25 | 0 | 0 | 436 | 1431 | 525 | 384 | 6966 |
| 1.1 stop | 44 | 6 | 16 | 447 | 1434 | 537 | 389 | 7015 |
| 1.1 stop, redrawn | 69 | 42 | 0 | 428 | 1441 | 534 | 384 | 6985 |
| 1.1 once | 64 | 0 | 0 | 455 | 1437 | 536 | 374 | 6932 |
| 1.1 once, redrawn | 32 | 0 | 0 | 456 | 1453 | 524 | 371 | 6904 |

mp_cassino, as 3.13.20 (one standard error of kills 39 to 45, of
`blocked` 489 to 666). VERIFIED (the runs):

| Build | gated | matches | stalled | kills | rounds | blocked | down | cover hold |
|---|---|---|---|---|---|---|---|---|
| master | 233 | 3 | 231 | 3088 | 13105 | 4904 | 583 | 85368 |
| master, redrawn | 6 | 3 | 3 | 3053 | 13429 | 5178 | 690 | 84390 |
| stop | 216 | 8 | 214 | 3074 | 13275 | 5278 | 966 | 86263 |
| stop, redrawn | 261 | 4 | 260 | 3093 | 13479 | 5014 | 719 | 80484 |
| dent | 2 | 1 | 0 | 3111 | 13290 | 5644 | 1090 | 83304 |
| dent, redrawn | 54 | 2 | 53 | 3101 | 13667 | 5166 | 766 | 84535 |
| once, no hold | 2 | 1 | 0 | 3060 | 13661 | 5345 | 653 | 88943 |
| once, no hold, redrawn | 37 | 3 | 29 | 3120 | 13637 | 5016 | 673 | 88350 |
| once | 2 | 1 | 0 | 3066 | 13720 | 5439 | 534 | 89385 |
| once, redrawn | 46 | 5 | 36 | 3129 | 13655 | 5215 | 829 | 87172 |

- VERIFIED (the runs): at UO "once" stalls 291 and 1419 under master
  (1.3 and 4.1 standard errors of master's rows), mp_chateau 565 and 900
  of it; windows starting on the stair go from 52 and 65 to 18 and 17,
  on the slope from 28 and 61 to 45 and 32.
  mp_pavlov moves +227 and -472. Captures move -67 and +35, pickups +43
  and -18, kills +46 and -158, each under 1.5 standard errors.
- VERIFIED (the runs): the hold on "once, no hold" moves `stalled` -91
  and -134, mp_pavlov -186 and -133, each under one standard error, the
  same way on both rows; nothing else past one. Kept.
- VERIFIED (the runs): "stop" alone puts more bots on mp_cassino's roof
  and into the dent's round (seeds 201, 43 and 116, and 74, 69 and 77
  redrawn, each window from the trench at (4938, -1317, 256)); "dent"
  takes them back. Seeds 122
  and 136 read 0 from "dent" on.
- VERIFIED (the runs): at 1.1 the 64 and 32 of "once" are mp_rocket's
  pit of 3.16 (seeds 26, 4 and 10; 15), where a jump from against the
  pit's south wall at (9264, 5930, 338) rises to 359 and the edge is
  given up after it. Under one standard error of the row. Not traced
  further.
- CoD2 (`GAME=cod2`, mp_toujane `dm`, seeds 1 to 12) and CoD4
  (`GAME=cod4`, mp_crash `war`, seeds 1 to 8), master against "once":
  `stalled` 0 and 0 on both; kills 1152 and 1122, 556 and 581. VERIFIED
  (the runs).
- The committed build reads "once"'s lines to the count on mp_cassino
  seeds 0 to 15 and mp_chateau and mp_pavlov seeds 0 to 7. VERIFIED (the
  runs). Kept, all four.

Tried, not kept: after the one jump, one more jump from rest on the
foot (a second `jump_wait` hold an edge). At UO, plain row only, 1289
against "once"'s 944, mp_chateau 268, mp_pavlov 896. The run's build
also kept the retry used across plans. VERIFIED (the runs).

Left open: mp_pavlov's slope edges onto 10847 and 10284, the roof
crossing's fall into the dent, the give way read off a pinned body's
velocity, and 3.16's pit jump from against its wall at 1.1.

### 3.13.23 A tank's turn in place judged while it still rolls, 2026-11-30

3.13.20's seed 8 (the gate's 17) on master cfc1fa3f4, release, the
3.13.20 setting, traced with a temporary per-tick print of each driver's
seat, goal, waypoint, keys and `Rider` counters, a print of each drive
plan's nodes and one of each back-off. Ticks below are the level's
(`level.time / 50`). VERIFIED (the print):

- Seed 8 reads `gated` 0. Its tank (bot 1) holds no turn near (1637,
  -1780): from tick 528 it turns in place at (1805, -1879) from yaw -46
  to 81 unhindered, toward a roam's first node behind it, and from 602
  back to 5 toward a remembered spot. 3.13.20's game is not this one
  since 3.13.20's own fixes and 3.13.22's.
- The same tank shows the back-off at (1982, -2173). At tick 794 its key
  goes from driving to a turn in place (`forward` 0, `rightmove` 127,
  the waypoint 79 degrees right) with the hull at 189 units/s and its
  yaw still swinging left off the drive's last steer. The yaw runs on
  up from 164 to 173 while the hull brakes to 1 unit/s at tick 811, then
  turns right at up to 2.5 degrees a tick. At tick 824 the window's 30
  ticks (`STALL_TICKS`) close 12.4 degrees off where they opened, under
  `STALL_TURN`'s 15, with `contact_ms` 0 throughout: a stall, and the
  tank backs off 1.5 s with `rightmove` held.
- Seed 31's tank (bot 2) at (3605, -2558) does it three times in a row,
  each window opening at speed (204 units/s braking from a drive, then
  -93 off the back-off before), each 1 to 9 degrees net, contact 0
  throughout; the third leaves `unmade` at 160 and the driver gets out.

So the turn is not blocked. A window opened at speed spends about half
its 30 ticks braking and swinging the spin round to the key's way (the
tank's yaw rate steps by its `rot_accel` toward `rot_rate`,
`physics::targets`), and the net turn reads as a wedge's shrug. The
back-off ends at speed with its own spin, so the next window opens the
same way. INFERRED (the code, `Bot::drive`, `physics::targets`).
Over seeds 0 to 127, a tank's turn in place backed off 182 times, 78 of
them with `contact_ms` 0. VERIFIED (the print).

The fix (`Bot::drive`'s `rolling`): out of contact, a turn-in-place
window opens again on every tick the hull rolls at `STALL_SPEED` or
more, so it is judged from where the hull stopped
(`bots::tests::a_tank_turning_in_place_from_a_drive_is_judged_once_it_stops`).
A hull in contact keeps the window it opened, as before. On the first
cut, which reopened in contact too, the turn-in-place back-offs over
seeds 0 to 127 went 182 to 57, 14 of them in no contact, and those
under 2.5 s of contact (`BACK_OFF_CONTACT_MS`) 41 to 73. VERIFIED (the
print).

Measured as 3.13.20 over seeds 0 to 511 in four runs of 128 a build,
each with its `REDRAW=1` control. "Open turn" is the first cut, "out of
contact" the one kept. One standard error of kills 41 to 46, of
`blocked` 431 to 758. VERIFIED (the runs):

| Build | seeds | gated | matches | stalled | kills | rounds | blocked | down | cover hold |
|---|---|---|---|---|---|---|---|---|---|
| master | 0-255 | 2 | 1 | 0 | 3066 | 13720 | 5439 | 534 | 89385 |
| master, redrawn | 0-255 | 46 | 5 | 36 | 3129 | 13655 | 5215 | 829 | 87172 |
| master | 256-511 | 40 | 5 | 23 | 3080 | 13955 | 4553 | 549 | 95884 |
| master, redrawn | 256-511 | 119 | 4 | 119 | 3071 | 13878 | 5025 | 1271 | 87215 |
| open turn | 0-255 | 435 | 2 | 428 | 3095 | 14098 | 5965 | 733 | 92660 |
| open turn, redrawn | 0-255 | 38 | 3 | 29 | 3102 | 14094 | 5102 | 989 | 86463 |
| open turn | 256-511 | 83 | 5 | 29 | 3092 | 14400 | 4794 | 686 | 94378 |
| open turn, redrawn | 256-511 | 479 | 6 | 431 | 3085 | 13724 | 5130 | 953 | 87547 |
| out of contact | 0-255 | 5 | 1 | 0 | 3146 | 14092 | 5940 | 697 | 96801 |
| out of contact, redrawn | 0-255 | 45 | 4 | 36 | 3142 | 14101 | 5127 | 983 | 88228 |
| out of contact | 256-511 | 93 | 5 | 23 | 3070 | 13755 | 4878 | 545 | 93870 |
| out of contact, redrawn | 256-511 | 116 | 3 | 116 | 3109 | 14120 | 5662 | 914 | 93116 |

Master's 0-255 rows read 3.13.22's "once" rows to the count.
`bot_vehicles` (`ON_ONLY=1`, mp_cassino `tdm`, 1800 ticks, seeds 0 to
127; one standard error of kills 27 to 28, of ground driven about
24 300). VERIFIED (the runs):

| Build | kills | vehicle kills | seated bot-ticks | driven | stuck kills |
|---|---|---|---|---|---|
| master | 1576 | 647 | 431 909 | 1 319 417 | 3 |
| open turn | 1612 | 655 | 427 745 | 1 306 217 | 6 |
| out of contact | 1610 | 661 | 427 831 | 1 301 523 | 5 |

- VERIFIED (the runs, `STALLS=1`): "open turn"'s plain 428 is seed 204's
  bot 4 on foot on mp_cassino's roof by the dent (3.13.22), and the
  redrawn 315 seed 325's bot 5 on foot by a tank wedged with contact at
  (1800, -940). Not kept: the more contact back-offs, and the stuck
  kills 3 to 6 (1.5 standard errors).
- VERIFIED (the runs): "out of contact" against master: gated matches
  15 to 13, `stalled` 178 to 175, kills +80, +13, -10 and +38 (the first
  1.8 standard errors up, the rest under one). `gated` 207 to 259: the
  52 are seed 444's tank (bot 1) in the lane round (1025 to 1160, -1400
  to -1500), in contact with its walls while its roam's waypoint swaps
  ends (ticks 564 to 570). On master the same tank's false stall at
  (933, -1403), tick 539, contact 0, sends it another way; the fix takes
  that stall out. VERIFIED (the print).
- Kept, "out of contact": the stall it takes out was traced and the
  outcomes hold; ground driven does not rise.

Left open: a driver's roam, drawn again on a replan, can turn the hull
round in a lane its length does not turn in (seed 444, 3.13.28); and a
tank that turns in place against a wall waits out 2.5 s of contact
(3.13.24).

### 3.13.24 A tank's turn in place against a wall, 2026-11-30

3.13.23's setting on master f4a1c71e9 (its "out of contact" build),
release, seeds 0 to 127, traced with a temporary per-tick print of each
tank driver's hull (origin, yaw, speed, `contact_ms`), keys and stall
window, and of each back-off with its cause. Ticks are the level's.
VERIFIED (the print):

- 207 back-offs, 59 of them by contact (`BACK_OFF_CONTACT_MS`), 42 of
  those in a turn in place.
- A turn that strikes a wall mid-swing. Seed 5's tank at (1042, -1134):
  its window opens at tick 980 at yaw -170.9 as the hull stops, the yaw
  swings 13 degrees free, and the hull strikes at tick 988. From there
  each strike bounces the yaw back 1 to 3 degrees and the next gains 3 to
  5. The window closes at tick 1009, 18 degrees on and past `STALL_TURN`,
  with 1100 ms of contact; the next is 10 degrees on when the contact
  reaches 2.5 s at tick 1037, and the contact backs it off. Seeds 0,
  striking at (-26, -155) on tick 984, and 2, at (1890, -1785) on tick
  1206, go the same way. 14 of the 42 turns began out of contact.
- A chain: 21 of the 42 come on the first tick after a back-off that
  ended in contact. The clock runs on through a back-off that grinds:
  seed 103's tank at (2732, -1273), stalled on its turn at tick 1326,
  backs 27 units and bounces off what stands behind it every 10 ticks
  of its back-off. That ends at 2.6 s of contact, so the hull backs off
  again at tick 1357 without trying its turn, and again, until its riders
  get out at 5 s.

The fix, two parts:

- In contact, a turn in place is judged over its own 30 ticks of contact
  too (`Rider::wall_turn`), from the yaw where the contact began: under
  15 degrees is a stall. The window it opened is still judged, so no
  stall comes later than before
  (`bots::tests::a_tank_whose_turn_a_wall_stops_backs_off_before_its_contact_runs_out`).
- The contact back-off counts the contact since the last back-off ended
  (`Rider::backed_contact`): one that ends in contact gets its turn tried
  and judged again
  (`bots::tests::a_tank_still_in_contact_after_a_back_off_tries_its_turn_again`).
  The riders still get out at 5 s of the hull's clock.

Traced as above. "Wall" is the first part alone, "chain" the second
alone, "both" the two, kept. A turning contact is one contact clock's run
with a turn in place in it. VERIFIED (the print):

| Build | back-offs | by contact | by contact, turning | first back-off of a turning contact, mean ms | turning contacts past 5 s |
|---|---|---|---|---|---|
| master | 207 | 59 | 42 | 1720 | 11 |
| wall | 220 | 61 | 45 | 1468 | 9 |
| chain | 187 | 35 | 22 | 1725 | 11 |
| both | 195 | 28 | 14 | 1479 | 8 |

"Wall" alone fed the chain: its back-offs, 1.5 s into a contact, end at
3 s, and 32 contact back-offs came on the first tick after one (21 on
master). "Chain" alone backs a blocked turn off no sooner.

Measured as 3.13.23 over seeds 0 to 511, each run with its `REDRAW=1`
control. One standard error of kills 42 to 45, of `blocked` 421 to 576.
VERIFIED (the runs):

| Build | seeds | gated | matches | stalled | kills | rounds | blocked | down | cover hold |
|---|---|---|---|---|---|---|---|---|---|
| master | 0-255 | 5 | 1 | 0 | 3146 | 14092 | 5940 | 697 | 96801 |
| master, redrawn | 0-255 | 45 | 4 | 36 | 3142 | 14101 | 5127 | 983 | 88228 |
| master | 256-511 | 93 | 5 | 23 | 3070 | 13755 | 4878 | 545 | 93870 |
| master, redrawn | 256-511 | 116 | 3 | 116 | 3109 | 14120 | 5662 | 914 | 93116 |
| both | 0-255 | 7 | 2 | 2 | 3112 | 14105 | 5788 | 723 | 96372 |
| both, redrawn | 0-255 | 44 | 4 | 29 | 3144 | 13782 | 4921 | 669 | 89549 |
| both | 256-511 | 93 | 5 | 23 | 3033 | 13685 | 4522 | 627 | 92562 |
| both, redrawn | 256-511 | 116 | 3 | 116 | 3092 | 13678 | 4802 | 919 | 86485 |

Master's rows read 3.13.23's "out of contact" rows to the count.
`bot_vehicles` as 3.13.23 (one standard error of kills 28 to 30, of
vehicle kills 24 to 25, of ground driven 24 200 to 26 000). VERIFIED (the
runs):

| Build | kills | vehicle kills | seated bot-ticks | driven | stuck kills |
|---|---|---|---|---|---|
| master | 1610 | 661 | 427 831 | 1 301 523 | 5 |
| both | 1617 | 642 | 430 181 | 1 315 809 | 3 |

- VERIFIED (the runs): against master, gated matches 13 to 14, `stalled`
  175 to 170, kills -34, +2, -37 and -17, each under one standard error;
  `blocked` falls in all four rows, the last 1.5 standard errors. Stuck
  kills 5 to 3: seeds 73 and 100 lose theirs, none gains one. Ground
  driven +14 300, under one standard error.
- VERIFIED (the runs, `STALLS=1`): "both"'s 2 new `gated` are seed 124's
  bot 0 on foot on mp_cassino's roof at (4698 to 4799, -1296 to -1300,
  256), by 3.13.21's dent. Not a hull.
- Kept, both parts: the contact back-offs of a turn fall 42 to 14 and a
  blocked turn backs off 0.25 s sooner on the mean, with fewer back-offs
  and stuck kills than master.

Left open: a hull wedged front and back (seed 103) neither backs out nor
turns, and its riders sit to the 5 s of contact that gets them out
(3.13.30).

### 3.13.25 The give way's stillness read off the origin, 2026-11-30

3.13.22 left the give way read off a pinned body's velocity: `give_way`
took a bot as still under `MATE_STILL` (10 units/s) of `ps.velocity`,
and seed 136's bot pressed into the corner by mp_cassino's roof dent read
about 51 and 6 by turns while its origin held, so its goal swapped every
tick between the give way and its tank. That window is gone on master
since 3.13.22's jump start fix (seed 136 `gated` 0). VERIFIED (3.13.22's
runs).

Counted on master f4a1c71e9, release, with a temporary count of each
bot's give way at the driver's serial call, a tick at a time: a flip is
a tick whose give way (`BotView::give_way` set or not) differs from the
last, a quick flip one that ends a state held two ticks or less. On
3.13.20's mp_cassino set, seeds 0 to 255, the bots give way on 1175
bot-ticks with 550 flips, 249 of them quick; on the 1.1 `re` set below,
7201 bot-ticks, 6442 flips, 3483 quick. VERIFIED (the count). So most
give ways at 1.1 last a tick or two, as seed 136's did.

The fix (`driver::Rest`): the driver keeps, per playing bot, the spot its
origin has stayed within `REST_REACH` (5 units, `MATE_STILL` over the
window) of and for how many ticks; the give way takes the bot as still
once that reaches `REST_TICKS` (10, 0.5 s)
(`bots::driver::tests::a_body_rests_by_where_it_stands_over_the_window`).
A rest lost takes 10 ticks to come back, so a give way set one tick and
dropped the next comes only from the rest of `give_way_among`'s tests:
the teammate's speed under `HELD_UP_SPEED`, his follower's shun or block
and the node nearest the bot. INFERRED (the code).

Measured on master and the fix, release, the same binaries with the
count in. UO mp_cassino as 3.13.20 (seeds 0 to 255, each with its
`REDRAW=1` control; one standard error of kills 43 to 44, of `blocked`
433 to 574) and 1.1's four maps as 3.13.16 (`tdm`, seeds 0 to 31 a map;
kills 135 to 153, `blocked` 2854 to 3277). "Quick" is the quick flips,
"gives" the give-way bot-ticks. VERIFIED (the runs):

| Build | gated | matches | stalled | kills | rounds | blocked | down | cover hold | quick | gives |
|---|---|---|---|---|---|---|---|---|---|---|
| UO master | 5 | 1 | 0 | 3146 | 14092 | 5940 | 697 | 96801 | 249 | 1175 |
| UO master, redrawn | 45 | 4 | 36 | 3142 | 14101 | 5127 | 983 | 88228 | 227 | 1026 |
| UO rest | 5 | 1 | 0 | 3150 | 14336 | 5667 | 744 | 95413 | 83 | 898 |
| UO rest, redrawn | 50 | 4 | 43 | 3120 | 14096 | 4927 | 937 | 88260 | 112 | 791 |
| 1.1 master | 0 | 0 | 0 | 8300 | 59016 | 66872 | 0 | 443351 | 1034 | 9134 |
| 1.1 master, redrawn | 0 | 0 | 0 | 8557 | 60998 | 67860 | 0 | 456776 | 1101 | 10035 |
| 1.1 rest | 0 | 0 | 0 | 8221 | 59223 | 67190 | 0 | 451172 | 483 | 8019 |
| 1.1 rest, redrawn | 3 | 1 | 3 | 8414 | 61887 | 64638 | 0 | 457525 | 485 | 8484 |

The UO master rows read 3.13.23's "out of contact" rows to the count.
`re` (`bot_match GAMETYPE=re BOTS=10 TICKS=6000 STALLS=1`, 3.13.15's six
maps), 1.1 seeds 1 to 48 and UO seeds 0 to 31, and 1.1 mp_dawnville
alone, seeds 49 to 192, bot-objectives.md 4.2.6's nook. Wins by side,
the attackers allies but on mp_dawnville. One standard error of kills
43 to 134, of `stalled` 0 to 166. VERIFIED (the runs):

| Build | stalled | captures | pickups | att W | def W | kills | quick | gives |
|---|---|---|---|---|---|---|---|---|
| 1.1 master | 64 | 659 | 2171 | 783 | 577 | 10426 | 3483 | 7201 |
| 1.1 rest | 64 | 648 | 2174 | 781 | 569 | 10443 | 1467 | 6143 |
| UO master | 498 | 560 | 1369 | 597 | 256 | 6539 | 2521 | 5688 |
| UO rest | 284 | 548 | 1380 | 583 | 266 | 6543 | 925 | 4003 |
| 1.1 mp_dawnville master | 0 | 317 | 1220 | 211 | 503 | 5522 | 2014 | 4361 |
| 1.1 mp_dawnville rest | 0 | 296 | 1213 | 220 | 490 | 5513 | 919 | 3773 |

- VERIFIED (the runs): quick flips fall by 51 to 67% on every row, the
  give-way bot-ticks by 12 to 30%. Kills move +4, -22, -79, -143, +17,
  +4 and -9, each one standard error or under.
- VERIFIED (the runs, `STALLS=1`): mp_cassino's redrawn rows part on one
  match each, seed 1 (7) on master, seed 104 (7) on the fix; seeds 9,
  177 and 191 read the same on both. 1.1's 3 are mp_depot seed 4, under
  one 12 s window. 1.1 `re`'s 64 are mp_rocket's pit of 3.16 on master;
  on the fix 33 there, 16 on 3.13.15's mp_pavlov slope at (-8712, 10111,
  -22) and 15 on mp_dawnville seed 4, bot 2 at (406, -16063, 10), 60 east
  of the nook. UO `re`'s pavlov reads 353 and 284, chateau 60 and 0,
  rocket 85 and 0.
- CoD2 (`GAME=cod2 GAMETYPE=tdm`, mp_toujane, seeds 1 to 16) and CoD4
  (`GAME=cod4`, mp_crash `war`, seeds 1 to 8): `stalled` 0 and 0 on
  both; kills 1456 and 1493, 581 and 573. VERIFIED (the runs).
- Kept: no stall count rises past one 12 s window, the give way's flips
  halve, and the mp_dawnville nook stalls 0 on both.

Left open: the quick flips the teammate's side makes (`HELD_UP_SPEED`
read off his velocity, the shun and the nearest node), and `mates_in_way`'s
still teammates, read off `MATE_STILL` of their velocity too.

### 3.13.26 mp_pavlov's slope: jump edges that land only from their node, 2026-12-01

3.13.22's slope, on master 28ffb43ef, release, 3.13.15's set
(`bot_match GAMETYPE=re BOTS=10 TICKS=6000`, UO seeds 0 to 95, each with
its `REDRAW=1` control). Master's mp_pavlov rows read 3.13.22's "once"
rows to the count: 709 and 525 stalled bot-ticks, 44 and 32 of master's
57 and 42 windows starting on the slope (x -8850 to -8690, y 10080 to
10210, under 0). Node numbers below are the server's graph. VERIFIED (the
runs).

The graph round the slope, dumped from the server's own (a temporary
hook in `bot_match` printing every edge in the box). VERIFIED (the dump):

- The slope climbs north from its foot at about -120 to a row at y 10080
  to 10116, z -16 to -22. Bots take it by the jump edges 6477 and 5836
  to 7119 (-8806.5, 10143.9, -82.1), then plain 7119 to 7761 (-8773.2,
  10144.0, -62.4) to 8395 (-8740.0, 10144.0, -42.7), climbing east.
- From 8395 four jump edges go up the face under the row: 8395 to 10284
  (-8771.7, 10116.2, -16.2) and to 10847 (-8743.7, 10111.8, -20.3), and
  9010 (-8706.8, 10144.0, -23.0) and 9610 (-8704.9, 10115.6, -21.8) to
  10847 across a gully at x -8735.
- Walked edges reach the row too: 8395 to 9010 and to 9610, then 9610 to
  10744 (-8732.2, 10080.9, -17.8) and 10182, and 10744 to 10847 and to
  10284. Three edges from 8395 to either top.

Each of the four jump edges, walked again as `reprove_jumps` walks it
(`as_a_bot`, aimed where a bot steers) from its node with the graph's
running start, arrives. From 2 units either side of the node or 4 short
of it, back from the top, each falls at least once: 8395 to 10284 from
one side and from back, 8395 to 10847 from back, 9010 to 10847 from one
side, 9610 to 10847 from back. The four jump edges up from the slope's
foot (6477 and 5836 to 6478 and to 7119) arrive from all three spots and
from rest. VERIFIED (a temporary walk over the server's graph).

Seed 15's bot 6, traced with a temporary per-tick print of origin,
velocity, waypoint, jump cue and follower (the edge under way, the nodes
ahead, `idle`, the avoided edges). Ticks are the match's. VERIFIED (the
print):

- From the foot's east end it plans west along the foot, up by 6477 to
  7119, back east by 7761 and 8395, then 8395 to 10284 (ticks 279 to
  319). It turns onto the jump edge at (-8756.9, 10139.8, -52.7) climbing
  at (169, -33, 98), runs up the face off the ground to (-8749.6,
  10120.1, -30.3) on tick 322, slides back to -55, jumps on the bob's cue
  still moving away from the top at (-107, 63), and falls to the slope at
  -95 (tick 346). The edge is avoided.
- The next plan takes 8395 to 10847: on tick 364 the body is off the
  ground at (-8736.9, 10110.6, -22.7), 7 units flat and 2.4 under the top,
  slides back down the face to -43, jumps away from the top at (-59, 57)
  and falls back; the stall count gives the edge up on tick 405. The next
  plan walks 8395 to 9010 and takes 9010 to 10847: it strikes the gully's
  face at (-8731.5, 10114.5, -32.1) on tick 432, slides to -58 and jumps
  away from the top again (tick 440). The window opened at the foot
  (tick 523) reads 12 s within 150 units of it.

`edge_holds` walks each of these on from the body when it passes the
foot, and every walk arrived. Run from the bot's own state on ticks 319,
360 and 427 the walk turns faster than the bot and stops under the face
before it jumps; with the body's vertical velocity kept in place of
`walk_sliding`'s `pace.truncate().extend(0.0)`, the walk runs the bot's
next ticks to a tenth of a unit, and from tick 360 it falls as the bot
did. VERIFIED (a temporary call of the walk in the bot's pass). On the
slope the edge's walk from the node, the bot's state and the walk on
from that state part within a tick or two; the face decides on the last
units. The paced walks' vertical velocity is not changed here.

The fix (`NavGraph::drop_shaky_jumps`, a build pass after
`reprove_jumps`): every jump edge but a leap or a crouched jump is walked
again as a bot's jump from `ASIDE_DROP` (2) either side of its foot and
from 4 units short of it (`SHAKY_BACK`); one that falls from any of the
three is dropped where walked edges (no jump, leap, crouched jump or
mantle) reach its top from its foot in three or fewer (`ROUND_HOPS`). An
edge with no way round is kept, so no node is cut off. On mp_pavlov at UO
it drops 98 of the 1503 jump edges neither leaps nor crouched, the
slope's four among them, and keeps 126
that fall from aside or back with no way round
(`nav::build::tests::the_shaky_jumps_up_pavlovs_slope_are_dropped`, which
fails without the pass). VERIFIED (the dump, the test).

`nav_build` over every stock graph, the pass on and off: it drops 4
(mp_harbor) to 99 (mp_pavlov) edges a map at 1.1 and 4 to 320
(mp_kharkov) at UO; node counts, spawns on the graph, the main component
and the spawns that reach it read the same on every map. Alternated three
times on mp_pavlov, mp_ship and mp_harbor at 1.1 the build takes 6524
against 5997 ms, 11601 against 11486 and 1850 against 2054 on the mean.
VERIFIED (the runs).

Measured over 3.13.15's six maps, each build with its `REDRAW=1`
control. "Master" is 28ffb43ef: its UO row re-run reads 3.13.22's "once"
row to the count, its redrawn UO row is 3.13.22's with mp_pavlov re-run
(525, to the count), and its 1.1 rows are 3.13.22's, not re-run. One
standard error as 3.13.22. VERIFIED (the runs):

| Build | stalled | mp_chateau | mp_pavlov | captures | pickups | att W | def W | kills |
|---|---|---|---|---|---|---|---|---|
| UO master | 944 | 104 | 709 | 1624 | 4064 | 1718 | 824 | 19442 |
| UO master, redrawn | 729 | 180 | 525 | 1655 | 4076 | 1695 | 846 | 19340 |
| UO fix | 336 | 110 | 181 | 1756 | 4095 | 1764 | 790 | 19429 |
| UO fix, redrawn | 363 | 266 | 11 | 1731 | 4173 | 1726 | 848 | 19500 |
| 1.1 master | 64 | 0 | 0 | 455 | 1437 | 536 | 374 | 6932 |
| 1.1 master, redrawn | 32 | 0 | 0 | 456 | 1453 | 524 | 371 | 6904 |
| 1.1 fix | 21 | 0 | 0 | 462 | 1459 | 530 | 378 | 6904 |
| 1.1 fix, redrawn | 5 | 0 | 0 | 425 | 1465 | 503 | 405 | 7022 |

- VERIFIED (the runs): at UO mp_pavlov falls 709 to 181 and 525 to 11, and
  no window starts on the slope (44 and 32 on master). The UO totals fall
  608 and 366. mp_chateau moves +6 and +86, under one standard error of a
  row; mp_rocket's plain row 130 to 45.
- VERIFIED (the runs): captures rise 132 and 76 at UO (2.7 and 1.6
  standard errors), 59 and 44 of them on mp_pavlov, where the attackers
  win 431 and 417 rounds against master's 388 and 393. Kills move -13 and
  +160, pickups +31 and +97, all under one. At 1.1 every column moves
  under 1.5 standard errors.
- VERIFIED (the runs, `STALLS=1`): the fix's mp_pavlov 181 is 165 of seed
  90's bot 0 at its point goal by (-7200, 10169, -104), east of the slope,
  moving round the point at up to about 200 units/s with no edge under way
  (the print), and 16 in four other matches; the redrawn 11 three windows
  at x -7303 to -7195. Master's seed 90 stalls 0: a match the fix reshuffles. Not
  traced further.
- VERIFIED (the runs): CoD2 (`GAME=cod2`, mp_toujane `dm`, seeds 1 to 12)
  and CoD4 (`GAME=cod4`, mp_crash `war`, seeds 1 to 8), whose builds run
  the pass too, off against on: `stalled` 0 and 0 on both; kills 1113 and
  1120, 581 and 542.
- Kept.

Left open: the paced walks' vertical velocity, and the 126 shaky jump
edges on mp_pavlov the pass keeps for want of a way round.

### 3.13.27 The give way's teammate side read off the origin, 2026-12-01

3.13.25 left the quick give-way flips the teammate's side of
`give_way_among` makes. Traced on master eb1cdd0ec, release, with a
temporary print of the give way's inputs on every tick it was set or had
been the tick before (the bot's origin, speed, rest window and nearest
node; per teammate within 160 his origin, distance, speed, `mate_block`,
shun and ladder), on 3.13.20's mp_cassino seeds 39, 36 and 9 and 1.1
mp_rocket `re` seeds 1 to 3 (`BOTS=10 TICKS=6000`). Times are the
server's. VERIFIED (the print):

- The teammate's held up, read off `HELD_UP_SPEED` (60) of his
  `velocity`: on mp_cassino seed 39 bot 2 presses into bot 0 at (2447,
  -2479, 17) from 30 to 39 units off, shunning its node, and from 71.0
  to 72.25 s reads 52, 69, 12, 45, 63, 44, 90 and 25 by turns; bot 0's
  give way is set and dropped with each. Seeds 36 and 9 do the same, and
  mp_rocket seed 3's bot 7 behind bot 1 (15, 82, 5 and 60, 235.45 to
  235.6 s).
- The give way undoing itself: mp_rocket seed 2's bot 1 at (9900, 5860,
  160) gives way the tick its rest fills, its first step takes it past
  `REST_REACH`, the give way drops, it walks back to its post and rests
  again: 11 times from 202.9 to 208.1 s, 7 units in all, bot 7 behind it
  shunning its node throughout. Each is a quick flip of one tick; most
  of the print's 1.1 `re` flips are these.
- No flip followed the nearest node or `mate_block`: the bot's node moved
  only after its rest was lost.

The fix (`driver::Rest::held`): `Rest` keeps a second window, the spot
the origin has stayed within `HELD_REACH` (30, `HELD_UP_SPEED` over
`REST_TICKS`) of, and a teammate shunning the bot's node holds it up once
that window reaches `REST_TICKS`, whatever his velocity reads
(`bots::driver::tests::a_still_bot_gives_way_to_a_teammate_shunning_its_node`,
`a_body_rests_by_where_it_stands_over_the_window`). His shun comes after
`BODY_TICKS` (4) under `BODY_HELD_SPEED` (60), so a give way may start up
to 6 ticks later than before. INFERRED (the code).

"Latch", a temporary build on top of it: a bot that gave way last tick
stays at rest for the give way, so its first step no longer ends it.

Measured on master eb1cdd0ec, the fix ("held") and the latch, release,
with 3.13.25's count. The sets are 3.13.25's. Master's 1.1 rows and its
`re` rows read 3.13.25's "rest" rows to the count; its UO rows moved with
the merges since. One standard error of kills 45 to 46 at UO, 135 to 153
at 1.1; of `blocked` 410 to 532 and 2660 to 3143. VERIFIED (the runs):

| Build | gated | matches | stalled | kills | rounds | blocked | down | cover hold | quick | gives |
|---|---|---|---|---|---|---|---|---|---|---|
| UO master | 5 | 1 | 0 | 3113 | 14285 | 5469 | 842 | 94544 | 85 | 954 |
| UO master, redrawn | 50 | 5 | 36 | 3106 | 13870 | 4692 | 677 | 88575 | 102 | 1006 |
| UO held | 5 | 1 | 0 | 3111 | 14206 | 5568 | 797 | 94951 | 51 | 816 |
| UO held, redrawn | 35 | 2 | 29 | 3132 | 14005 | 4802 | 656 | 89344 | 60 | 921 |
| UO latch | 5 | 1 | 0 | 3112 | 14152 | 5342 | 794 | 94076 | 24 | 1125 |
| UO latch, redrawn | 35 | 2 | 29 | 3123 | 13781 | 4786 | 592 | 89318 | 36 | 973 |
| 1.1 master | 0 | 0 | 0 | 8221 | 59223 | 67190 | 0 | 451172 | 483 | 8019 |
| 1.1 master, redrawn | 3 | 1 | 3 | 8414 | 61887 | 64638 | 0 | 457525 | 485 | 8484 |
| 1.1 held | 0 | 0 | 0 | 8264 | 59219 | 65620 | 0 | 423526 | 168 | 7652 |
| 1.1 held, redrawn | 0 | 0 | 0 | 8468 | 61729 | 66167 | 0 | 453544 | 183 | 8888 |
| 1.1 latch | 0 | 0 | 0 | 8352 | 59717 | 67338 | 0 | 422101 | 102 | 8914 |
| 1.1 latch, redrawn | 0 | 0 | 0 | 8400 | 60608 | 63358 | 0 | 438168 | 84 | 8540 |

`re` as 3.13.25. One standard error of kills 43 to 138, of `stalled` 0
to 122. VERIFIED (the runs):

| Build | stalled | captures | pickups | att W | def W | kills | quick | gives |
|---|---|---|---|---|---|---|---|---|
| 1.1 master | 64 | 648 | 2174 | 781 | 569 | 10443 | 1467 | 6143 |
| 1.1 held | 73 | 670 | 2167 | 781 | 584 | 10467 | 734 | 5652 |
| 1.1 latch | 82 | 669 | 2174 | 793 | 567 | 10443 | 345 | 7850 |
| UO master | 284 | 548 | 1380 | 583 | 266 | 6543 | 925 | 4003 |
| UO held | 270 | 544 | 1337 | 571 | 276 | 6521 | 623 | 4330 |
| UO latch | 323 | 575 | 1366 | 578 | 269 | 6540 | 249 | 6224 |
| 1.1 mp_dawnville master | 0 | 296 | 1213 | 220 | 490 | 5513 | 919 | 3773 |
| 1.1 mp_dawnville held | 20 | 305 | 1208 | 213 | 497 | 5548 | 612 | 3290 |
| 1.1 mp_dawnville latch | 95 | 307 | 1199 | 225 | 490 | 5543 | 306 | 4365 |

- VERIFIED (the runs): "held" cuts the quick flips by 33 to 65% on every
  row, the latch by 65 to 83%. Kills move -22 to +54 on "held", each
  under one standard error.
- VERIFIED (the runs, `STALLS=1`): "held"'s stalls are each under one
  12 s window and none in 4.2.6's nook: 1.1 `re`'s 73 are mp_rocket's pit
  of 3.16 (seeds 5, 34 and 41: 18, 10, 23) and mp_pavlov seed 16 (22) at
  (-9542, 10231, 145), where master's 15 on mp_dawnville seed 4 are gone;
  UO `re`'s are mp_pavlov (241, against master's 284), mp_dawnville seed
  25 (26) at (92, -15873, 19) and mp_chateau seed 28 (3) on 3.13.15's
  stair; mp_dawnville's 20 are seed 130 at (-2465, -19080, 0).
- VERIFIED (the runs, a print of the latch's build on seeds 102 and 32):
  the latch stalls in 4.2.6's nook, 1.1 mp_dawnville seed 102 (95, bot 0
  at (335, -16068, 19)) and `re` seed 32 (27, bot 0 at (343, -16088,
  5)). On seed 32 the guard, bot 8, gives way to bot 0 pinned in the nook
  and the latched walk takes it up the stair to 85 to 95 units off him,
  away from bot 0 but along bot 0's way out. Bot 0 stands where it is (its rest
  window runs on to 95 ticks), and bot 8 is back at the stair's foot
  1.15 to 3.25 s later (14.05 to 15.2 s, 15.6 to 18.85 s, 19.2 to 20.4 s)
  and gives way again. INFERRED: bot 0's shun of bot 8's node outlasts
  his walk. UO `re`'s other new stall, mp_dawnville seed 14 (50) at (209,
  -16971, 40), is not the nook; not traced.
- CoD2 (`GAME=cod2 GAMETYPE=tdm`, mp_toujane, seeds 1 to 16) and CoD4
  (`GAME=cod4`, mp_crash `war`, seeds 1 to 8) read the same on master
  and "held" to the count, `stalled` 0, kills 1493 and 573: neither game
  shuns bodies (`SHUNS_BODIES`), and the window touches only the shun's
  give way. INFERRED (the code) for why.
- Kept: "held". The latch is not: it puts stalls back into the nook the
  give way was made for.

Left open: the give way's way, straight away from the teammate, can run
along his own way out (the latch's nook); `mates_in_way`'s still
teammates, still read off `MATE_STILL` of their velocity; and the 1.1
`re` flips of the give way undoing itself, which the latch alone cut.

### 3.13.28 A tank turned round behind a route it drove beside, 2026-12-01

3.13.23's seed 444 (bot 1's tank in the lane round (1025 to 1160, -1400
to -1500)), on 3.13.24 and 3.13.25 together (branch base e33b2436d),
release, 1800 ticks, vehicles on: `gated` 54, windows closing at ticks
668 to 710. 3.13.24 did not take it out. Traced with a temporary
per-tick print of each driver's hull, keys, waypoint, goal and `Rider`
counters, and of each drive plan's nodes. Ticks are the level's.
VERIFIED (the print):

- The roam planned at tick 408 from (787, -1336) runs east along y -1292
  to -1348: (960, -1292), (1008, -1292), (1056, -1344), (1103, -1348),
  then (1199, -1392) on. A back-off at tick 500 left the hull at (933,
  -1403), and it drove east along y -1445 to -1450, 100 to 160 units
  south of those nodes. None came within `PASS` (110), so the route's
  next node stayed (960, -1292).
- The look-ahead takes the first node from the next one on that is 220
  (`LOOK_AHEAD`) or more off. While the hull was short of that, it skipped
  the nodes it had driven past and steered at (1343, -1393). At tick
  568, at (1127, -1445), (960, -1292) came 226 off: the waypoint swapped
  ends, and the tank, at yaw 14, turned in place toward a node at a
  bearing of about 140. It struck the lane's walls from tick 584 with the
  turn at yaw 48 to 57: the window's 54 bot-ticks.
- The route's headway ran out on the same node, and at tick 611 a new
  roam was drawn: (0, -93), behind the hull again. At tick 712 another
  went east.

The first fix ("pass", `gone_past`): a route node is passed too when the
hull is nearer a later node within a look-ahead's run (220) along the
route than the next one; the next node becomes the nearest of them
(`server::bot_vehicles::tests::a_hull_beside_its_route_steers_by_the_node_it_has_come_level_with`).
Seed 444 reads `gated` 0 on it. VERIFIED (the run).

On "pass" over 3.13.24's seeds, seed 402 (20) shows the case 3.13.23
left open. Bot 5's roam ran out at about (2544, -94) and was drawn again
behind the hull at tick 822: at (2594, -252), yaw 113, the waypoint went
to (2736, -429). The tank turned in place from yaw 94 to -6 and drove
into a wall at (2583, -223). VERIFIED (the print). A roam's draw took any
node 1200 off, ahead or behind. INFERRED (the code).

The second fix ("ahead", `roam_node`): the first 12 of a roam's 16 draws
(`ROAM_AHEAD_DRAWS`, `ROAM_DRAWS`) take only a node ahead of the hull,
its offset from the hull at a positive dot with the hull's facing; the
last four take any
(`server::bot_vehicles::tests::a_roam_is_drawn_ahead_of_the_hull`).

Measured as 3.13.23: `bot_match UO=1 MAPS=mp_cassino GAMETYPE=tdm
TICKS=1800`, seeds 0 to 511, each with its `REDRAW=1` control; "base" is
the branch base, "ahead" both fixes. One standard error of kills 40 to
46, of `blocked` 306 to 532. VERIFIED (the runs):

| Build | seeds | gated | matches | stalled | kills | rounds | blocked | down | cover hold |
|---|---|---|---|---|---|---|---|---|---|
| base | 0-255 | 5 | 1 | 0 | 3113 | 14285 | 5469 | 842 | 94544 |
| base, redrawn | 0-255 | 50 | 5 | 36 | 3106 | 13870 | 4692 | 677 | 88575 |
| base | 256-511 | 93 | 5 | 23 | 3063 | 13243 | 4238 | 487 | 89154 |
| base, redrawn | 256-511 | 4 | 1 | 4 | 3092 | 13222 | 4668 | 1051 | 81060 |
| pass | 0-255 | 5 | 1 | 0 | 3151 | 14306 | 5274 | 839 | 93925 |
| pass, redrawn | 0-255 | 50 | 5 | 36 | 3097 | 13835 | 4877 | 701 | 88639 |
| pass | 256-511 | 213 | 6 | 177 | 3058 | 13252 | 4378 | 564 | 89527 |
| pass, redrawn | 256-511 | 4 | 1 | 4 | 3085 | 13224 | 4753 | 968 | 84381 |
| ahead | 0-255 | 43 | 2 | 31 | 3247 | 13735 | 4918 | 1033 | 90246 |
| ahead, redrawn | 0-255 | 67 | 3 | 45 | 3167 | 13818 | 4216 | 555 | 94235 |
| ahead | 256-511 | 55 | 4 | 55 | 3187 | 14539 | 5319 | 524 | 95955 |
| ahead, redrawn | 256-511 | 4 | 1 | 4 | 3211 | 12601 | 3677 | 512 | 82045 |

`bot_vehicles` (`ON_ONLY=1`, mp_cassino `tdm`, 1800 ticks, seeds 0 to
127; one standard error of kills 30, of vehicle kills 26, of ground
driven 25 600). VERIFIED (the runs):

| Build | kills | vehicle kills | seated bot-ticks | driven | stuck kills |
|---|---|---|---|---|---|
| base | 1623 | 643 | 429 435 | 1 315 412 | 3 |
| pass | 1635 | 659 | 430 640 | 1 313 644 | 4 |
| ahead | 1664 | 702 | 433 652 | 1 347 654 | 3 |

- VERIFIED (the runs, `STALLS=1`): seed 444's 54 read 0 on both builds.
  "Pass"'s plain 256-511 adds seed 377's 154, a bot on foot at (120, 30,
  0) whose goal swaps every 20 to 40 ticks between a tank to board at
  (-257, -886) and a spot at (1349 to 1408, -960), no hull near, and seed
  402's 20 above; "ahead" reads 0 on both.
- VERIFIED (the runs, `STALLS=1`, the print): of "ahead"'s windows, two
  are hulls. Seed 229 (12): a roam's route ended at (2350, -521), a
  pocket whose only way out is back; the next roam's node, (4847, -2154),
  drew as ahead at a dot near 0 and its route turned the hull round
  there. Seed 204 redrawn (22): a roam ended at (4847, -2154), by the
  map's east edge; no draw ahead passed (the plan at tick 1185 found no
  node), the next tick's took one behind, and the turn ground on a wall
  at (4782, -2093). The rest are on foot: mp_cassino's roof dent (3.13.22;
  seeds 92, 379, 391, 405, 451, 191, 488, 119 bot-ticks against base's
  63) and seed 188's bot at (77, -151, 17). Seed 444's 54 and seed 214's 5,
  a hull in the same lane (not traced), read 0.
- VERIFIED (the runs): "ahead" against base, gated matches 12 to 10,
  `gated` 152 to 169, the roof dent's +56 the most of it. Kills +134,
  +61, +124 and +119 (1.4 to 2.9 standard errors, all four up); vehicle
  kills +59 (2.3), ground driven +32 200 (1.3); stuck kills 3 and 3.
- Kept, both: the window traced is gone, the redraw case the trace found
  is gone, and kills and vehicle kills rise on every row.

Left open: a roam whose route ends in a pocket or by the map's edge, where
every way on turns the hull round (seeds 229 and 204 above; 3.13.30);
seed 377's goal swapping between a tank to board and another spot
(bot-objectives.md 10.22).

### 3.13.29 A pen held through a plan out over a dead edge, 2026-12-01

Retail has no bots; measured on vcod-server only.

bot-objectives.md 10.20 left the UO `ctf` set's mp_kharkov and mp_foy
stalls untraced. Re-measured on master 2a2ea4122 (release, UO, 10 bots,
3600 ticks, seeds 0 to 39, `STALLS=1`): mp_kharkov 951, mp_foy 826,
mp_cassino 390 (10.20 read 31 there; not bisected). VERIFIED (the
runs). Where they stood, read off a temporary per-tick print of the
stalled bot (goal, waypoint, follower, seat, vehicles within 500 units).
VERIFIED (the traces) for the rows traced:

| Map | Seeds | stalled | Where | What |
|---|---|---|---|---|
| mp_kharkov | 6 | 907 | (-525..-446, 6083..6146, -92..-73) | penned in front of a parked tank's nose, below |
| mp_foy | 27, 5, 32 | 417, 49, 11 | (3217..3373, -4196..-4128, -45..-15) | by a spawn: walks at the nodes (3264, -4129, -15) and (3311, -4128, -18) climb to within 10 of them and slide back, for up to 30 s |
| mp_foy | 36 | 349 | (89..167, 334..507, 18..144) | a `Far` guard post at (180.4, 481.0, 176.9): the plan ends at (96, 390, 86), and the walk at the point climbs to z 140 and falls back to 20, every 70 ticks |
| mp_cassino | 27, 20 | 250, 47 | (5776..5815, -1941..-1903, 82) | the origin holds to the unit under every key and the unstick heading; no vehicle within 500 |
| mp_cassino | 18, 26, 32 | 68, 19, 6 | | not traced |
| mp_kharkov | 13 | 44 | (576, 5519, -14) | not traced |

mp_kharkov seed 6. VERIFIED (the trace): bot 1 rode tank 252 in seat 2
from tick 551 and was out by tick 715 at (-508, 6092, -60); the tank
held at (-399, 6230, -66), yaw -129, its nose toward the pocket the
body landed in, round the nodes at (-480, 6098, -87) and (-525, 6144,
-84). Its ways out run past the nose's corners, to (-429, 6045, -94)
and (-581, 6186, -82), and the body pressed the hull at (-446, 6083,
-87) on the one and at (-525, 6144, -73) on the other. VERIFIED (the
trace). INFERRED (the code, 3.5): the follower avoided each edge it
stuck on and took it for dead when it stuck on it again
(`AVOID_TICKS`, 200); with both dead the start reached fewer than 64
nodes round the parked hulls (`PEN_NODES`), so it read penned and
stranded. INFERRED (the plans through them): no blocked node covers
either edge, since a standing body fits at both ends
(`NavGraph::blocked_near`). VERIFIED (the trace): penned held 178 to
180 ticks at a time; then a plan out over an edge was found, `penned`
cleared, and with it `Bot::wedged`'s count toward the 200-tick `kill`.
Five times from tick 821 to 1838: 51 s, 907 stalled.

The rule: the pen (`Follower`'s `Pen`) keeps the failed search's
reached nodes and the blocked set it ran under. A found plan that starts
inside it keeps it; it is let go once the body passes a node outside
it, a plan starts outside it, the blocked set changes, or on a hold
(`nav::follower::tests::a_pen_holds_through_a_plan_out_over_a_dead_edge`).
Off UO no node is blocked and no pen is found, so 1.1, 1.5, CoD2 and
CoD4 walk as before. INFERRED (the code). VERIFIED (the trace of the
fix): the pen found at tick 821 was let go at 851, when another hull
parked and the blocked set grew from 87 nodes to 96; found again at
865, it held 200 ticks and the bot asked for its `kill` at 1064
(`MOD_SUICIDE`).

Measured, release, UO, 10 bots, 3600 ticks, seeds 0 to 39; `ctf` and
`dom` on mp_kharkov, mp_cassino and mp_foy, `bas` on mp_foy (10.20's
set). VERIFIED (the runs):

| Set | Build | stalled | captures | kills |
|---|---|---|---|---|
| `ctf` | master | 2167 | 46 | 1987 |
| `ctf` | pen | 1372 | 46 | 1988 |
| `dom` | master | 0 | 1534 | 1681 |
| `dom` | pen | 0 | 1534 | 1681 |
| `bas` | master | 1914 | | 313 |
| `bas` | pen | 1914 | | 313 |

- One match reads another line: `ctf` mp_kharkov seed 6, stalled 907
  to 112, kills 9 to 10 and the one suicide. The other 119 `ctf`
  matches and every `dom` and `bas` match read the same lines.
  VERIFIED (the runs).
- `ctf` per map: mp_kharkov 951 to 156, mp_foy 826 and mp_cassino 390
  stand. VERIFIED (the runs).
- Kept.

Left open: the other rows above, and a rider let out where its own
parked hull pens it; the `kill` is its only way out.

### 3.13.30 A roam's end with no room to turn, and a hull wedged front and back, 2026-12-01

Retail has no bots; measured on vcod-server only.

3.13.28 left a roam whose route ends in a pocket or by the map's edge,
and 3.13.24 a hull wedged front and back. Traced on master 9747fbbdd,
release, 3.13.23's setting (`bot_match UO=1 MAPS=mp_cassino
GAMETYPE=tdm TICKS=1800`), with a temporary per-tick print of each
driver's hull, keys, waypoint, goal and `Rider` counters, of each drive
plan's nodes, of each back-off in contact and of each contact clock that
reached 5 s. Ticks are the level's. VERIFIED (the print):

- Seed 229 (`gated` 32): bot 1's tank drives a roam up to its end at
  (2350, -521) from the south, in contact from tick 790. At tick 823, at
  (2252, -539) and yaw 58, the next roam's route runs back south
  ((2208, -572), (2160, -619) on). The tank turns in place from 52 to -35
  free, strikes there, grinds to -67, drives into the wall and stalls,
  backs off to (2208, -432) at tick 940 and turns again in contact to
  tick 990: 170 ticks round one pocket, its gunner (bot 3) gated.
- Seed 204 redrawn (`gated` 22): the roam planned at tick 1052 ends at
  (4847, -2154) by the map's east edge. At tick 1185 the next roam's
  plan finds no node, and the next tick's runs back west. Turning from
  yaw 0 toward (4556, -2069), the hull is in contact at once and stops
  at yaw 23; after a back-off its second turn, at (4641, -2088), grinds
  from yaw 1 to -38, and the driver gets out on its 8 s headway at tick
  1335.
- Seed 121 (seed 103's wedge of 3.13.24 does not come on master since
  the game diverged): bot 1's tank faces up the lane from (3024, -719)
  to (2784, -478), yaw 142. A replan at tick 792 runs its route back down
  the lane. The turn holds in contact from tick 801;
  the back-off at 831 swings the hull 85 units down the lane, and its
  next turn holds again until the contact reaches 5 s at tick 882. The
  back-off before (ticks 771 to 800) had ended in contact 19 units from
  where it set off, so "out" below gets the driver out at tick 830.

A roam's node (`roam_node`) needed only the hard fit, 0.75 of the half
width: ahead of the hull or not, its route could end where the hull's
length does not turn, and the next roam turned it round there. INFERRED
(the code).

The fixes:

- "Room": a roam's node is one the box of the hull's half length fits
  on (`HullSize::long`, the box `plan_route` already reads a node's room
  by), so the route ends where the hull turns round
  (`server::bot_vehicles::tests::a_roam_ends_where_the_hull_has_room_to_turn`).
- "Out": a turn in place judged blocked (its window or its contact
  ticks, 3.13.24) after a back-off that ended in contact less than
  `STALL_DIST` (45) from where it set off gets the driver out
  (`Rider::backed_nowhere`;
  `bots::tests::a_tank_wedged_front_and_back_gets_out_on_its_next_blocked_turn`).
  It backed off again before, and its riders sat to the 5 s of contact.
- "Keep" is bot-objectives.md 10.22's.

Tried and not kept, over seeds 0 to 127 or 0 to 255 as 3.13.23: a tank
back-off steered with its back on a waypoint behind it raised the
turning contacts past 5 s 7 to 16 (0 to 127). On seed 121 it backed the
hull down the lane, but the lane had no room for the next turn either,
and an arc back-off swings the hull part of the way round where a
straight one does not. Backing 200 units along the route before each new
turn read 15 against 12 on top of "room" and "keep" (0 to 255). VERIFIED
(the runs).

Measured as 3.13.23, seeds 0 to 511, each with its `REDRAW=1` control;
"fix" is the three together. "Turning 5 s" counts the contact clocks that
reached 5 s with a turn in place in them (3.13.24's last column), "outs"
the blocked turns after a back-off that made no ground (on master they
backed off again). One standard error of kills 39 to 42, of `blocked`
359 to 535. VERIFIED (the runs and the print):

| Build | seeds | gated | matches | stalled | kills | blocked | down | turning 5 s | outs |
|---|---|---|---|---|---|---|---|---|---|
| master | 0-255 | 102 | 3 | 31 | 3235 | 4738 | 1161 | 18 | 7 |
| master, redrawn | 0-255 | 44 | 3 | 17 | 3179 | 4820 | 612 | 10 | 3 |
| master | 256-511 | 251 | 3 | 251 | 3225 | 4961 | 531 | 15 | 5 |
| master, redrawn | 256-511 | 13 | 1 | 13 | 3200 | 4422 | 867 | 17 | 4 |
| fix | 0-255 | 17 | 2 | 17 | 3195 | 4923 | 968 | 9 | 6 |
| fix, redrawn | 0-255 | 0 | 0 | 0 | 3173 | 4712 | 818 | 9 | 4 |
| fix | 256-511 | 129 | 5 | 5 | 3214 | 4747 | 585 | 13 | 8 |
| fix, redrawn | 256-511 | 68 | 3 | 7 | 3177 | 4675 | 660 | 11 | 5 |

`bot_vehicles` (`ON_ONLY=1`, mp_cassino `tdm`, 1800 ticks, seeds 0 to
127; one standard error of kills 30, of vehicle kills 28, of ground
driven 28 500). VERIFIED (the runs):

| Build | kills | vehicle kills | boardings | seated bot-ticks | driven | stuck kills |
|---|---|---|---|---|---|---|
| master | 1657 | 696 | 807 | 428 773 | 1 325 958 | 1 |
| fix | 1604 | 717 | 816 | 453 771 | 1 410 805 | 3 |

- VERIFIED (the runs): the tickets' seeds. Seed 229's 32 and seed 204
  redrawn's 22 read 0; seed 92's 31 (10.22) reads 0; seed 377 reads 0 on
  both. Over the four rows turning contacts past 5 s fall 60 to 42 and
  `stalled` 312 to 29; `gated` 410 to 214.
- VERIFIED (the runs, `STALLS=1`, the print): of "fix"'s windows, seed
  412 (86) is a tank driving its roam into the wall at (1840 to 1930,
  -2250 to -2320) on forward keys, a route through a bend its hull
  scrapes, not a turn; seed 375 redrawn (35) and 328 redrawn (26) are
  tanks turning in place in contact at (2568, -1127) and (-297, -635).
  Not traced further.
- Kills fall in every row: -40, -6, -11 and -23 in `bot_match` (each
  under one standard error) and -53 in
  `bot_vehicles` (1.8). Vehicle kills +21, seated bot-ticks +25 000 and
  ground driven +84 800 (3 standard errors): riders ride longer, and
  fight less on foot. INFERRED (the counts).
- Kept, all three: the windows traced are gone, `stalled` falls in
  every row and the turning contacts over the four.

Left open: a tank whose route scrapes a bend on forward keys (seed 412
above); a hull still turning in place in contact (seeds 375 and 328
redrawn).

### 3.13.31 CoD4's jump cost, a ladder's ends and mp_bloc's radio room, 2026-12-01

Retail has no bots; measured on vcod-server only.

bot-objectives.md 12.19 left the CoD4 jump cost (`BotWorld::JUMP_COST`)
at 0 over a ladder plan on mp_crash, and mp_bloc's `koth` radio room
without a node; 12.18 put most `dom` and `koth` stalls on runs of jump
edges rising 31 to 38 a step. Rechecked on master 9747fbbdd.

**The ladder's ends.** `NavGraph::nearest_ladder_end`, where a plan made
on the rungs starts, took every node an edge climbs more than a jump from
or to. On mp_crash's graph, from the rungs at (-91, -884, 220), it
returned (-31, -868, 272): the foot of a mantle edge up 47 to (-63, -867,
319), off the ladder's top. Its rivals included (-102, -955, 151), the top
of a jump edge rising 42 from (-128, -923, 109). VERIFIED (the graph,
printed per node with its edges). That is 12.19's plan, which held the
bot climbing and sliding on the rungs. INFERRED (12.19's trace and this
start). `war` mp_crash seed 4 with the cost on no longer reaches that
ladder (0 stalled, `ladder 0`), so the bug was found in the code, not
the match. VERIFIED (the run). The rule now: only an edge that is
neither jump nor mantle marks a ladder's end
(`nav::graph::tests::a_mantle_or_a_jump_is_no_ladder_end`); from the
same spot the start is the ladder's foot at (-92, -885, 122). VERIFIED
(the graph). The 1.1 `tdm` digests (`DIGEST=1`, 12 stock maps, seeds 1
to 4) read the same before and after, 48 of 48. VERIFIED (the runs).

**mp_bloc's radio room.** The `radiotrigger` `*19` at (-1977, -4462,
116) spans x -2085..-1869, y -4647..-4277, z 51..181 (the submodel's
bounds about the origin). VERIFIED (the clip map). A standing body
dropped on a 12-unit grid over the room settles on its floor at 52
(desks at 86) and finds the walls at x -2100..-2076, x -1872..-1860, y
-4272..-4260 and y -4668..-4656, open in the east wall only at y -4344
and -4332. VERIFIED (`settle` per point). The graph's columns run at 48:
the lines at y -4320 and -4368 both meet the east wall, the room's
columns x -2064 to -1920 were never walked into, and no node stood in the
trigger. VERIFIED (`nav_build NEAR=`, the walks from (-2112, -4470, 52)
and (-1823, -4464, 52) to the next column, both blocked).
`link_pockets` runs only out of nodes cut off from the graph, and the
room had none. INFERRED (the code).

The rule: a CoD4 world carries its stock objective triggers' boxes
(`World::nav_goals`, `bots::cod4::goal_zones`: `radiotrigger`,
`flag_primary`, `bombzone`, `sab_bomb_axis`, `sab_bomb_allies`,
`sab_bomb_pickup_trig`; a brush trigger's submodel bounds about its
origin, a `trigger_radius` its cylinder). After the spawns' flood and its
mantles, `NavGraph::flood_goals` floods on from the middle of each box no
node stands in (`zone_stand`'s test), mantles are probed off what it
found, `link_pockets` joins it, and `walk_into` walks each one-way edge
out of it back in. On mp_bloc the room gains its nodes, joined both ways
((-1822, -4368, 52) to (-1920, -4322, 52) in; out from that node and
one more to (-1822, -4368, 52), (-1822, -4320, 52) and (-1824, -4277,
52)), 6049 to 6104 nodes; the other 20 stock maps build the same
digests. VERIFIED (`nav_build GAME=cod4`, the 21 maps). The
stand is inside the trigger and a spawn walks there and back
(`bots::cod4::tests::a_radio_room_off_the_lattice_holds_its_stand`).
A first cut seeded from every trigger's origin, whatever its box held:
mp_convoy's radio `*7` (z -209..-15 about (80, -320, -112)) already
holds nodes, and its origin settled at z -127 on a floor no path from a
spawn reaches or leaves, an island of 121 nodes. With the box test its
graph keeps its digest, and its 60 matches below read the same lines
either way. VERIFIED (the builds, the runs).

`koth` mp_bloc, seeds 1 to 12: master 21 stalled bot-ticks, 45
captures; the room's nodes alone 73 and 52 (the stalls at (2258, -6651),
not by the room); with the jump cost too 8 and 53. VERIFIED (the runs).

**The jump cost.** Set to 64 on CoD4. The census: `bot_match GAME=cod4`,
6 bots, `TICKS=6000`, 21 stock maps, `war`, `sd`, `koth`, `sab` and
`dom`, seeds 1 to 12 (1260 matches an arm), `STALLS=1`, release, master
9747fbbdd against the branch (the three changes). VERIFIED (the runs):

| gametype | kills master → branch | stalled bot-ticks |
|---|---|---|
| `war` | 16220 → 16308 | 187 → 50 |
| `sd` | 5535 → 5547 | 470 → 22 |
| `koth` | 12863 → 13035 | 466 → 31 |
| `sab` | 9815 → 9590 | 24 → 142 |
| `dom` | 14245 → 14299 | 413 → 21 |
| all | 58678 → 58779 | 1560 → 266 |

- Of 12.18's runs of jump edges only mp_broadcast's crates at (-1190,
  357, 208) still stall on master, 4 bot-ticks over 12 `dom` seeds: the
  jump-once and shaky-jump changes (3.13.22, 3.13.26) took the rest.
  Master's largest pairs are elsewhere: `koth` mp_creek seed 4, 433, an
  axis bot at rest at (-3324, 5612, 64); `dom` mp_overgrown seeds 5 and
  1, 195 and 186, bots mid-mantle at (410..420, -4500..-4420, -205).
  VERIFIED (the stall lines). On the branch neither recurs. VERIFIED
  (the runs). That the cost removed them, and not only moved the
  matches' trajectories, is not shown: one match moves the census by
  hundreds (12.18). INFERRED.
- Stalls fall 83% and kills hold (+0.2%; the per-seed kill difference's
  mean 8, standard deviation 95); 8 of 12 seeds stall less. VERIFIED
  (the runs).
- `sab` alone loses kills, 225 over 14 of 21 maps, while its bombs
  explode 200 → 238 times and are defused 417 → 380. Its stalls are one
  match, mp_carentan seed 8, 130: an allies bot at (1038..1058,
  144..180) rising from -8 to 68 and falling back, `PMF_JUMPING`
  (0x4000) set; master's run of that match stalls 0. VERIFIED (the
  stall lines, the action counts). That it is 12.9's kind, a jump
  CoD1's walks proved and a CoD4 body does not make, is INFERRED.
- `war` on master with the cost alone, before the other two changes:
  187 → 124 stalled, 16220 → 16281 kills. VERIFIED (the runs).
- Kept. Left: jump edges a CoD4 body does not make from rest where no
  way round is within 64 (mp_carentan above, mp_broadcast's crates).

### 3.13.32 mp_ship rechecked: a plan begun in the air beside the rungs, 2026-12-01

Retail has no bots; measured on vcod-server only, release, 1.1.

3.12's `ship_stalls` set on master 9747fbbdd (`dm`, 6 bots, 4000 ticks,
shoot off, `VCOD_BOT_THREADS=1`, seeds 1-1535 odd): 15 / 4 / 1, 3 569
edges given up (312 by a body), 71 104 bot-ticks held up by a body.
VERIFIED (the run). 3.12 read 178 / 2 / 1 and 2 142 on c65001bfe.

- Seed 113's hull crease at (2189, -289, -48) and the death at the hold
  ladder's foot (4317, -148, 56) are gone: seed 113 reads 0 / 0 / 0, and
  the one death is seed 1431's at (3955, 246, 304), not traced. VERIFIED
  (the run).
- The 15 are seed 1409's bot 5 at the stairwell's jump edge (5402, 321,
  344) -> (5404, 354, 204) (3.3, 3.7). From the deck at 352 it came onto
  the top step at about 190 units/s and went on east off it down the
  stair to the step at 280 (t3761 to t3769), climbed back up toward the
  top's x and y, jumped against the rail at 328 (t3779), came down on
  the deck at (5394, 333, 352) and pressed the rail with its jump spent
  (`Follower::took_off`), until the edge was given up. VERIFIED (the
  detector's `TRACE`). The edge drops 140, so `edge_holds` read it in
  the branch for drops deeper than a jump and took it as backed down,
  whatever the pace. Walked on as a jump edge instead, from where the bot
  passed the node at its pace, it lands at (5397, 350, 204) without the
  jump, and with that change seed 1409 played the same 15. VERIFIED (a
  temporary test, the seed rerun). Not kept.
- The falls: seed 59 (3813, 66, 515) to 363, 135 (3289, 543, 56) to
  -64, 311 (5398, 331, 352) to (5520, 319, 204), the same stairwell, and
  363 (5785, -387, 204) to 56. VERIFIED (the run). Not traced.

3.10's ladder run on master 9747fbbdd (`bot_match` `tdm` `mp_ship` 10
bots 12 000 ticks, seeds 1 to 72, `STALLS=1`): 175 stalled bot-ticks,
236 gated, 12 943 kills; 3.10's own two changes read 1 384 stalled. No
stall at the ladder at x 3354 on seeds 10 and 44, nor at the shelf ladder
on 3.10's seeds. Seed 46 stalls 71 at the x 3354 ladder, 55 61 at (3469,
335, 413), 32 22 at the mirror ladder's head (3370, 508, 56); 71, 49, 42
and 54 under 10. VERIFIED (the run).

Seed 46, bot 4, traced (a temporary per-tick print of its waypoints,
keys and plan starts). VERIFIED (the traces):

- Bound for the drop (3399, -380, 320) -> (3429, -417, 137), it ran off
  the deck's 32-unit step at (3374, -386, 352) and came down on the
  ledge at 320 at x 3431, 31 past the node on the ledge's west lip. It
  ran back west past the node and off the lip (t3617) into the ladder
  shaft at x 3354.
- In the air at (3376, -386, 220) it planned again, starting at the
  crate at (3425, -448, 134), which a walk from there reached
  (`walkable_start`). The next tick it was on the rungs at 200. With the
  crate as the waypoint it climbed to about 140, let go of the rungs
  toward the crate 60 off them, fell back onto them, and climbed again,
  for 90 ticks (t3628 to t3717), until the follower gave up.
- At the ladder's foot it stood at (3369, -367, 56), in the corner of
  the rungs and the wall north of them, keys pressing away from each
  waypoint, for 60 more ticks. Not traced further.

The rule: a plan begun off the rungs whose first node is still ahead,
the body since caught on a ladder, is planned again from the rungs to
the same destination in the same tick, unless that first node is an end
of a climb there (`NavGraph::ladder_ends`; the plan from the rungs starts
at the nearest such end, `nearest_ladder_end`).
`nav::follower::tests::a_plan_begun_off_the_rungs_plans_again_once_on_them`
fails without it. VERIFIED (the test, run both ways).

- A first cut replanned unless the first node was the nearest end, and
  dropped the plan for a tick. On seed 46 the bot then climbed to the
  deck at 352 by t3692. VERIFIED (the trace). Its seed 5 stalled 25 at
  the hold ladder's foot (3280, 567, -58); traced, the rule never fired
  on that bot, so the stall is reseeding's. VERIFIED (the trace and a
  temporary print where the rule fires). Kept as above instead: a plan
  from the floor under a ladder can start at the ladder's head, which
  is an end of the climb but not the nearest, and a plan made at once
  leaves no tick without a waypoint. INFERRED (the code).

Measured, the runs above. VERIFIED (the runs):

| Set | master 9747fbbdd | the rule |
|---|---|---|
| `bot_match` 1-72: stalled / gated / kills | 175 / 236 / 12 943 | 174 / 310 / 12 963 |
| the first cut | | 157 / 336 / 12 950 |
| `ship_stalls` 1-1535 odd: stalled / falls / deaths / given up | 15 / 4 / 1 / 3 569 | 15 / 4 / 1 / 3 559 |
| the first cut | | 15 / 4 / 1 / 3 555 |

- `bot_match`: seed 46 reads 0 stalled (71 on master), 55 0 (61). New:
  seed 5 62 (bot 0 on the mirror ledge at (3445, 511, 320), its
  waypoint the lip node (3417, 511, 320) before the drop to (3423, 547,
  129), and bot 4 on the mirror ladder's rungs at (3369, 510, 271)), 64
  29 (the ladder at (3469, 341)), 41 25 (the hold ladder at (3280, 566)),
  42 18 (the deck at (3322..3377, 452..464, 352)). VERIFIED (the runs).
  INFERRED: within what reseeding moves on this set, where 28 of the 72
  matches play otherwise; the rule is kept for the traced fault.
- `ship_stalls`: 11 of the 768 seeds play otherwise, with the same
  stalls, falls and deaths. VERIFIED (the runs).

Left open: the ledges at 320 whose lip nodes, (3399, -380, 320) and
(3417, 511, 320), are a drop's foot that a bot coming back onto them
from the east at a run passes and runs off (seed 46) or paces (seed 5);
the corner at the x 3354 ladder's foot (seed 46); the stairwell's jump
edge (seed 1409, above).

### 3.13.33 3.13.29's mp_foy and mp_cassino rows again, 2026-12-01

Retail has no bots; measured on vcod-server only.

3.13.29's set (release, UO, `ctf`, 10 bots, 3600 ticks, seeds 0 to 39,
`STALLS=1`) on mp_foy and mp_cassino, by master merge. VERIFIED (the
runs):

| Build | mp_foy stalled | mp_cassino stalled |
|---|---|---|
| 8e190af1e | 826 (seeds 5, 27, 32, 36: 49, 417, 11, 349) | 390 (seeds 18, 20, 26, 27, 32: 68, 47, 19, 250, 6) |
| 6eaa2800b | 427 (4, 36, 37: 60, 349, 18) | 343 (18, 26, 27, 32: 68, 19, 250, 6) |
| daeffff73 | | 1432 (18, 22, 27, 30: 68, 47, 4, 1313) |
| 81fdb693b | 276 (4, 21, 36: 60, 23, 193) | 214 (0, 7, 18, 22, 27: 63, 32, 68, 47, 4) |

- mp_foy's slope by the spawn at (3270, -4140). On 8e190af1e seeds 5,
  27 and 32 stall there: seed 27's bot 2 at (3328, -4148, -30), its
  waypoint (3311, -4128, -18). From 6eaa2800b, the merge that drops jump
  edges landing only from their foot node (3.13.26), no seed stalls in
  (3217..3373, -4196..-4128). VERIFIED (the runs). INFERRED (3.13.26's
  rule): the walks that climbed to within 10 of the nodes and slid back
  were those jump edges' bots.
- mp_foy seed 36's `Far` guard post was a health item on a ledge the
  graph does not reach: bot-objectives.md 14.16.
- mp_cassino's ledge round (5776..5815, -1959..-1903, 82). Seed 27 leaves
  it at daeffff73 (250 to 4) and seed 30 takes it (1313), and from
  81fdb693b no seed stands there: the spot is not gone, the draws moved
  off it. VERIFIED (the runs). Traced on daeffff73 seed 30, bot 1 (a
  temporary per-tick print of the body's state, its cmd and box traces at
  the origin). VERIFIED (the trace):
  - Standing, under a move, the body goes from (5791.86, -1937.66,
    82.02) to (5790.69, -1936.86, 82.02) in one tick, and there the
    body's box 70, 50 or 30 tall (`MASK_PLAYERSOLID`, 1 over the feet)
    starts solid in patch 371. The same box 1 unit along +x, or 28 wide
    instead of 30, does not.
  - The bot holds the sight button for a fight with its UO LMG
    (`Bot::bipod`), and the deploy puts the body prone (`pmove::uo`). The
    button let go, `PM_CheckDuck`'s rise wants a standing or crouched box
    that fits (`pmove::stance`), so the body stays prone and crawls a few
    units a second where it moves at all. The follower gives up each edge
    it creeps along (`avoid`), and the body stays round (5776..5791,
    -1959..-1922, 82): 1313 stalled bot-ticks.
  - INFERRED (the trace): the sweep that took the standing box there and
    the stationary test the rise runs disagree on patch 371 by under a
    unit. Retail's verdict on that spot is not measured, so neither the
    collision nor the bot is changed here. Left open.

### 3.13.34 The give way latched off the teammate's way, the shun let go, and the paced walks' z, 2026-12-01

Retail has no bots; measured on vcod-server only, release. Four left-open
rows of 3.13.25 to 3.13.27 and their fixes.

**The paced walks' z.** 3.13.26 ran the walk from the bot's own state on
mp_pavlov's slope at UO (seed 15 bot 6, ticks 319, 360 and 427): with the
body's vertical velocity kept, the walk ran the bot's next ticks to a
tenth of a unit and from tick 360 fell as the bot did; flattened, it
turned faster, stopped under the face and arrived. VERIFIED (3.13.26's
temporary call). The fix: `Footing::pace` is the whole velocity on the
ground and the flat one in the air or on the rungs, and `walk_sliding`
sets off at it; `edge_holds`, `flings`, `backs_short`, the drop check and
the pull's walk read it. mp_ship's dome crest walk of
`reprove::tests::a_run_on_that_leaves_the_ground_over_a_fall_lands_from_either_side`
(pace (-122, -124, 31), the bot's) flies off at the whole pace as the bot
did and lands flattened. VERIFIED (the test). `memo::Key::walk` keys on
all three of the pace's components, so a walk with z is never answered
from one without. VERIFIED (the code). On master 81fdb693b alone it moved 1.1 `re` 33 to 17 stalled,
the nook set below 12 to 0 and UO `re` 133 to 262, 146 of them UO
mp_brecourt seed 5's bot 4 late in the match with no waypoint at (-3313,
1721, 39); not traced. VERIFIED (the runs).

**The latch.** 3.13.27's latch kept a bot at rest while it gave way, and
stepped straight away from the teammate, which in mp_dawnville's stair
nook ran up the pinned teammate's way out. The fix (`driver::Giving`):
the give way holds its spot past the bot's first step off its rest,
until the teammate is `GIVE_WAY_REACH` (96) from where the bot stood or
for `GIVE_WAY_TICKS` (80). The spot (`give_way_spot`) is the nearest node
a level step or two off (`NavGraph::sidestep`) across the leg of his way
nearest the bot, two half-widths clear of him and of every leg, else
`GIVE_WAY_STEP` on from him as before. His way is the path he was held up
on (`Follower::held_way`, set when `bodies_in_way` shuns or
`mates_in_way` blocks), not his plan round the bot: read off the plan
round, the spot of
`bots::driver::tests::a_give_way_keeps_off_the_way_the_teammate_was_held_up_on`
is node 3, on along the corridor past the bot. VERIFIED (the test). On
master 81fdb693b with 3.13.27's sets, the spot off his plan round stalled
the nook set 146 (master 12); off `held_way`, 32, all seed 133. VERIFIED
(the runs).

**The shun let go.** On that build, 1.1 mp_dawnville `re` seed 133 (32
stalled): bot 4 at (384, -16032, 5) shuns node 1045 under the guard,
bot 0, from 113.45 to 116.45 s and stands there through the guard's give
way, its plan on to 1055 not walked. VERIFIED (a temporary per-tick
print of the give way, the follower's next nodes and shun). The fix
(`Follower::bodies_in_way`): the shun and its plan are dropped once no
body stands within two half-widths of where each shunned body stood. The
nook set then read 0. VERIFIED (the run). `stand_aside`'s end clears the
shunned bodies with the shun; kept, their leaving later dropped the plan
made after the stand aside
(`a_body_met_head_on_in_a_corridor_is_stood_aside_for`). VERIFIED (the
test).

**The latch in a crowd.** Measured on the current base (e67c6a040, where
the seed reaches the script's `holdrand`) the latch moved mp_rocket's
stalls onto its upper floor round (9000 to 9250, 5900 to 6250, 338 to
380): 14 and 12 stall windows there at 1.1 and UO `re` against 1 and 2.
Traced on 1.1 seed 21 (a temporary print of each bot within 250 of the
floor: origin, speed, both rest windows, give way, next nodes, shun). At
133.0 s bot 2 gives way to bot 4 and bot 4 to bot 2: bot 4's began while
bot 2, already giving way, still stood with its shun. On seed 28, with the first fix below, bot 0 gives way three
times in a row for the whole 80 ticks, to bots 4, 6 and 8 (27.45 to
31.45 s, 34.25 to 38.25 s, 39.85 to 43.45 s), each held up in the same
crowd and none passing. VERIFIED (the print). Two fixes:

- A teammate giving way is not given way to (`give_way_among` skips the
  bots in `BotDriver::giving`).
- A latch that has run two rest windows ends once the bot is at rest and
  the teammate still held up (`Rest::held`): standing aside freed
  nothing (`a_give_way_holds_its_spot_off_the_bots_rest`).

On the mp_rocket sets alone (1.1 seeds 1 to 48, UO 0 to 31) and the nook
set, upper-floor windows and stalled bot-ticks. VERIFIED (the runs):

| Build | 1.1 windows | 1.1 stalled | UO windows | UO stalled | nook stalled |
|---|---|---|---|---|---|
| master e67c6a040 | 1 | 91 | 2 | 43 | 18 |
| latch, no crowd fix | 14 | 217 | 12 | 167 | 19 |
| and no give way to a giver | 10 | 375 | | | |
| and `GIVE_WAY_TICKS` 40 | 8 | 175 | 4 | 216 | 0 |
| the latch ends when it freed nothing (kept) | 4 | 53 | 4 | 101 | 0 |
| kept, `GIVE_WAY_TICKS` 40 | 5 | 53 | 7 | 191 | 0 |
| kept, and no give way while itself shunning | 11 | 151 | 7 | 159 | 0 |

Still open there: on the kept build UO mp_carentan seed 20 stalls 123 at
(1150 to 1300, 1550 to 1650, -16): bots 0, 2, 4, 6 and 8, all shunning,
give way along a chain (0 to 4, 2 to 8, 4 to 2, 6 to 0 at 34.0 s).
VERIFIED (the print). Not giving way while itself shunning cuts that
case and stalled more on mp_rocket; not kept.

**`mates_in_way`'s windows.** It took a teammate as still under
`MATE_STILL` (10) of his velocity and the bot as held up under
`HELD_UP_SPEED` (60) of its own; pressed into a body a velocity reads 51
and 6 by turns (3.13.25), and `mate_ticks` started over on each. The fix
reads a bot's `Rest::still` and `Rest::held` (the pass's copy of
`BotDriver::rests`), and a player no bot drives off his velocity
(`mates_in_way_reads_the_bots_windows`, velocities 61 and 51 over both
speeds). VERIFIED (the test). CoD1 does not part mates
(`PARTS_MATES`), so only the CoD2 and CoD4 rows read it.

Measured on master e67c6a040 and the branch, release, with 3.13.25's
count of quick give-way flips and give-way bot-ticks, 3.13.27's sets.
VERIFIED (the runs):

| Build | stalled | captures | pickups | allies W | axis W | kills | quick | gives |
|---|---|---|---|---|---|---|---|---|
| 1.1 `re` master | 103 | 659 | 2146 | 891 | 458 | 10353 | 817 | 5896 |
| 1.1 `re` master, redrawn | 130 | 605 | 2154 | 873 | 497 | 10494 | 881 | 6559 |
| 1.1 `re` fix | 112 | 665 | 2173 | 892 | 446 | 10327 | 102 | 30893 |
| 1.1 `re` fix, redrawn | 92 | 671 | 2172 | 875 | 463 | 10321 | 109 | 31514 |
| UO `re` master | 252 | 583 | 1347 | 613 | 252 | 6484 | 564 | 4861 |
| UO `re` master, redrawn | 186 | 541 | 1367 | 621 | 251 | 6634 | 534 | 3916 |
| UO `re` fix | 383 | 584 | 1387 | 622 | 232 | 6489 | 94 | 22690 |
| UO `re` fix, redrawn | 217 | 551 | 1363 | 614 | 242 | 6565 | 91 | 22626 |
| 1.1 mp_dawnville master | 18 | 364 | 1190 | 478 | 217 | 5513 | 637 | 2775 |
| 1.1 mp_dawnville master, redrawn | 225 | 344 | 1217 | 470 | 231 | 5463 | 557 | 2573 |
| 1.1 mp_dawnville fix | 0 | 325 | 1161 | 468 | 218 | 5472 | 43 | 18013 |
| 1.1 mp_dawnville fix, redrawn | 0 | 324 | 1161 | 478 | 200 | 5379 | 46 | 18741 |

- VERIFIED (the runs): the quick flips fall 83 to 93% on every row. The
  nook set's stalls go to 0 on both draws; master's redrawn 225 are seed
  92's. Give-way bot-ticks rise five- to sevenfold: the latch holds.
- VERIFIED (the runs, `STALLS=1`): 1.1 `re` moves +9 and -38. UO `re`
  moves +131 and +31: mp_carentan seed 20's chain above (123), and
  mp_rocket's upper floor, 4 and 6 windows against 2 and 0.
- VERIFIED (the runs): CoD2 (`GAME=cod2`, mp_toujane `tdm`, seeds 1 to
  16) reads 8 stalled on master (seed 14) and 0, kills 1467 and 1466, the
  mate block firing 18 and 24 times; CoD4 (`GAME=cod4`, mp_crash `war`,
  seeds 1 to 8) 0 and 17 (seed 7, bot 0 at (659, -1189, 116) mid-mantle,
  not traced), kills 563 and 552, the block 21 and 20.
- VERIFIED (the runs): 3.10's mp_ship run (`tdm`, 10 bots, 12 000 ticks,
  seeds 1 to 72) reads 406 stalled on master and 123, gated 465 and 488,
  kills 12910 and 12829.
- Kept.

Left open: a give way among teammates all held up in one crowd
(mp_carentan seed 20 at UO, mp_rocket's upper floor).

### 3.13.35 CoD4's jump edges walked again under 1.7's pmove, not kept, 2026-12-02

Retail has no bots; measured on vcod-server only.

3.13.31 left the jump edges a CoD4 body does not make from rest where no
way round is within the jump cost: `sab` mp_carentan seed 8, 130 stalled
bot-ticks, and mp_broadcast's crates. Measured on master 9a4937df2. Since
e67c6a040 the test seed reaches the script's `holdrand` (traps.md, Bots),
so 3.13.31's matches do not replay.

**mp_carentan's step.** At (1022..1056, 92..162) the floor at -8 rises to
a step at 27 and a top at 68 to 70. Only jump edges up 35 reach the step
from the floor, (1024, 161, -8) to (1055, 162, 27) and (1055, 92, -8) to
(1056, 134, 27) among them, and only mantle edges off the step reach the
top. VERIFIED (`nav_build GAME=cod4 NEAR=`, the edges per node).
3.13.31's stall lines put the bot at (1056, 180, -8) with a mantle's
state left over (`trans_index` 3), then at (1038, 171, 1) rising at 89
units/s mid-mantle (`trans_index` 4), at (1056, 168, 65), and back on
the floor. VERIFIED (the stall lines of 3.13.31's run). That its jump at
the step's riser became a mantle, as 12.11's at mp_cargoship's rail did,
is INFERRED. Under 1.7's pmove (`Cod4Walk`, jumping as a bot does,
`nav::as_a_bot`) both edges land from their node and miss from one of
the three starts `NavGraph::drop_shaky_jumps` tries (2 units either side,
4 back). VERIFIED (the walks). On the current seed the match does not
recur: `sab` mp_carentan, seeds 1 to 12, 0 stalled bot-ticks. VERIFIED
(the runs).

**The walk.** An experiment added a pass after `drop_shaky_jumps`: every
jump edge walked again from its node, aimed where the bot steers, the
body moving by 1.7's pmove over the clip map and the level's standing
brushes, the build memo off for it, and each edge that walk missed
dropped. VERIFIED (the experiment's code, not committed). Over the 21 stock maps 2739
of 26245 jump edges miss: 1616 down more than a step, 50 level, 1073 up
(1028 of them up 36 or more). mp_cargoship misses 707 of 1261,
mp_killhouse none of 454. Only 83 have a walked way round in three edges
(`walks_round`). With all of them dropped, every map's spawns stay in one
component. VERIFIED (`nav_build GAME=cod4`, the 21 maps). A second arm
also dropped the 2210 jump edges 1.7's walk lands from the node and
misses from one of `drop_shaky_jumps`'s three starts, the two step edges
above among them; the spawns again stay in one component. VERIFIED (the
builds).

The census: 6 bots, `TICKS=6000`, 21 stock maps, seeds 1 to 12 (252
matches a gametype), `STALLS=1`, release, master against each arm.
VERIFIED (the runs):

| gametype | kills master → missed → missed or shaky | stalled bot-ticks |
|---|---|---|
| `war` | 16672 → 16603 → 16537 | 161 → 125 → 47 |
| `sd` | 5556 → 5491 → 5510 | 12 → 217 → 51 |
| `koth` | 13151 → 13152 → 13136 | 44 → 239 → 859 |
| `sab` | 9769 → 9819 → 9622 | 1 → 106 → 2334 |
| `dom` | 14404 → 14437 → 14145 | 58 → 233 → 353 |
| all | 59552 → 59502 → 58950 | 276 → 920 → 3644 |

- Master's stalls are not on jump edges. Of its 13 stall samples one
  stands within 40 units across and 48 in height of a jump edge 1.7's
  walk misses (`dom` mp_broadcast seed 5) and one of a jump edge it lands
  (`koth` mp_overgrown seed 2 at (791, -1706)). mp_overgrown holds 186 of
  the 276; its other samples stand at (340..445, -4465..-4335) and
  (920..1005, -2310..-2280), where no node within 50 carries a jump or a
  mantle edge. VERIFIED (the stall lines against the graph).
- The dropped edges open stalls beside them. `sd` mp_crossfire seed 10
  under the first arm: 205, a bot at rest at (5549, -4249, -121) by the
  node at (5542, -4254, -117), the top of a dropped jump edge up 43 from
  (5534, -4286, -160); why it held still is not traced. `koth`
  mp_carentan seeds 2, 10 and 3 under the first arm (97, 42, 13), on the
  step above, by the
  dropped jump edge down from (1056, 89, 68) to (1022, 126, 27).
  `sab` mp_citystreets seed 10 under the first arm (97) and seed 2
  under the second (1281): a bot at rest off the ground at (4735, 613,
  -4) by the node at (4735, 608, -1), whose jump edge up 20 to (4733,
  646, 20) both arms dropped. VERIFIED (the stall lines, the graphs).
- The second arm's `koth` is mp_convoy seed 7's 730: two allies bots
  pressed together round the radio at (80, -320), where neither arm
  dropped an edge. VERIFIED (the stall lines, the dropped edges). One
  match moves a gametype by hundreds (bot-objectives.md 12.18), more than
  master's few jump-edge stalls could give back. INFERRED.
- Not kept: both arms stall more and kill less. The graph and the walks
  are master's.

### 3.13.36 A route that sets off behind a hull with no room to turn, and a tank wide on a bend at speed, 2026-12-02

Retail has no bots; measured on vcod-server only.

3.13.30 left two cases: seed 412's tank scraping a bend on forward keys,
and seeds 375 and 328 redrawn turning in place in contact. Since the test
seed reaches the script's `holdrand` (e67c6a040) none of the three plays
that game again. Found again on master 9a4937df2, release, 3.13.23's
setting (`bot_match UO=1 MAPS=mp_cassino GAMETYPE=tdm TICKS=1800`), seeds
0 to 511 each with its `REDRAW=1` control, with a temporary print of each
tank driver's contact clock reaching 5 s (`LEAVE_CONTACT_MS`) and whether
a turn in place or forward keys came in it, of each back-off and its
cause, and for the 52 matches with such a clock a per-tick print of the
driver's hull, keys, waypoint and route plans. Ticks are the level's.
VERIFIED (the print):

- 62 contact clocks reached 5 s: 40 with a turn in place in them, 8 with
  forward keys only, and 14 with neither, run up before the driver took
  the seat or under a hold.
- 23 of the 62 stand round mp_cassino's raised ground at (1280..1560,
  -1060..-880, z 35..50), beside the route that runs diagonally from
  (1344, -1150) to (1584, -913) at z 8..24; 8 in 3.13.30's lane (2750..3060,
  -740..-480); 5 on the raised road along x 2352 from y -1900 to -2290.
- Seed 51 redrawn, bot 5: the tank runs west along y -920 at 186 to 219
  units/s. The route turns south-west at (1584, -913); keyed left from tick
  870, the yaw comes round from 180 to -150 by tick 900 while the hull runs
  on to (1469, -948, 42), 75 north of the route and up on the raised
  ground, in contact from tick 904 to its 5 s at tick 1003.
- Seed 361 redrawn, bot 3, and seed 130 redrawn, bot 5: the hull's yaw
  still swings left off the last route's steer when a roam's look-ahead
  keys it right, and at 175 to 195 units/s it climbs onto the raised ground
  at (1353, -1002, 39) and (1348, -1030, 39). Seed 130's hull then stands
  dead from tick 390: speed 0 and yaw 65.4 for 96 ticks under the drive's
  keys and a back-off's alike, to its 5 s at tick 486.
- A tank's top speed in the print is 210 to 218 units/s. The Panzer IV
  turns at 50 degrees/s (`rotRate` 50, `vehicles/panzerIV_mp` in
  `pakuo03.pk3` and `pakuo07.pk3`). VERIFIED (the asset). Its turn's
  radius at full speed is about 240, and a 45-degree bend's outside takes
  it well off the route. INFERRED (the numbers).
- Of the 40 clocks with a turn in place, 17 begin with a turn of 100 to 180
  degrees off the nose on the tick a new route starts behind the hull,
  8 of them a roam's. Seed 180, bot 1, faces up the lane at yaw 134 when
  a new goal at tick 700 routes it back down; turning at (2853, -555) it
  is in contact from tick 711, backs off 85 units down the lane at 747,
  and turns in contact again to its 5 s at 810. Seed 193, bot 4, on the
  raised road at (2344, -2153), yaw 87: a roam at tick 1519 runs south,
  the turn is in contact by 1527, and the clock reaches 5 s at 1626 after
  two back-offs.
- On a later build's print (seed 383) the box of the hull's half length
  (`HullSize::long`) fits nowhere on the raised road from (2311, -1578) to
  (2368, -2036). VERIFIED (the print).

The fix, "ahead": where the box of the hull's half length does not fit at
the hull, `plan_route` first searches with every node behind the hull
within `LOOK_AHEAD` (220) shut out, and takes that route if it reaches the
goal; else it plans as before
(`server::bot_vehicles::tests::a_hull_with_no_room_to_turn_sets_off_ahead`).

Measured and not kept, "brake": a tank faster than 120 units/s with its
waypoint more than 20 degrees off the nose lets the throttle go and turns
until it has slowed. With "ahead" it cut the contact clocks the most of
any build below (62 to 37, the raised ground's 23 to 9). It moves the UO
bots gate's game, `bots::uo_tdm_games_that_stalled_or_never_sprinted`
seed 17 with vehicles: tank 191, driving near (-222, -968), stands 2 units
off master's at tick 212, and bot 1, on foot to the parked tank 186,
fails the 12 s window at tick 502 at (4904.7, -1328.0, 256.1). It loops
from about tick 262 between the trench at (4886, -1332, 256), the step at
(4920..4931, -1355, 280) and 3.13.22's dent, crossing from (4937, -1401,
303) toward (4991, -1440, 303) and falling in at (4952, -1414, 280) on
tick 492. On master the same bot runs the same loop from tick 264 to 408
and gets out by another plan. With "brake" alone the gate fails, with
"ahead" alone it passes. VERIFIED (the gate, a temporary per-tick print
in it). The fall into the dent is 3.13.22's, left untraced there; it
holds "brake" back until it is fixed.

Tried and not kept, each measured over the same seeds:

- "Line": the look-ahead takes the farthest node out to the first one 220
  off whose straight line from the hull a box of the hull's half width
  sweeps clear at the fit's height (`FIT_LIFT` to `FIT_HEIGHT` over the
  ground). Seeds 51, 55, 130 and 361 reach the same contacts on the same
  ticks. VERIFIED (the print). The raised ground rises from the route by a
  slope, and a box 18 over the ground does not meet it. INFERRED (the
  print's z).
- "Back": a tank with no room for its half length backs to a waypoint
  more than 90 degrees off its nose, steering by its back, on top of
  "line". The turning clocks fell 37 to 24, but forward ones rose 8 to 34
  and `gated` 129 to 258; three of the forward ones stand in the lane.
  VERIFIED (the runs and the print).
- "Corridor": the look-ahead takes the farthest node whose straight line
  from the hull passes within half a grid step of every route node short
  of it, on top of "brake" and "ahead". It cut no clocks (38 against 37)
  and kills fell in every row, 87 to 184 (1.7 to 3.7 standard errors).
  VERIFIED (the runs and the print).

Totals over the four runs (seeds 0 to 255 and 256 to 511, each plain and
redrawn) on master 9a4937df2 and builds on it, every one with "brake" or
"line" or both; "turning", "forward" and "other" split the contact clocks
that reached 5 s as above. One standard error of a run's kills is 46 to
53. VERIFIED (the runs and the print):

| Build | gated | matches | stalled | kills | blocked | down | turning | forward | other | back-offs |
|---|---|---|---|---|---|---|---|---|---|---|
| master | 132 | 9 | 124 | 13637 | 27264 | 3882 | 40 | 8 | 14 | 1222 |
| line | 129 | 8 | 124 | 13664 | 27764 | 3974 | 37 | 8 | 14 | 1235 |
| line, back | 258 | 16 | 124 | 13621 | 26562 | 4661 | 24 | 34 | 18 | 982 |
| line, brake | 199 | 13 | 107 | 13488 | 25281 | 3702 | 27 | 7 | 12 | 1097 |
| line, brake, ahead | 151 | 11 | 107 | 13500 | 25730 | 3527 | 20 | 13 | 10 | 1015 |
| brake, ahead | 126 | 12 | 107 | 13522 | 26687 | 3167 | 15 | 10 | 12 | 991 |
| brake, ahead, corridor | 139 | 10 | 129 | 13101 | 25077 | 3337 | 24 | 8 | 6 | 733 |

`bot_vehicles` on the same base (`ON_ONLY=1`, mp_cassino `tdm`, 1800
ticks, seeds 0 to 127; one standard error of kills 32 to 37, of vehicle
kills 29 to 30, of ground driven 29 000 to 30 600). VERIFIED (the runs):

| Build | kills | vehicle kills | boardings | seated bot-ticks | driven | stuck kills |
|---|---|---|---|---|---|---|
| master | 1749 | 697 | 806 | 409 463 | 1 309 767 | 2 |
| brake, ahead | 1739 | 705 | 802 | 404 277 | 1 250 231 | 0 |

"Ahead" alone, measured the same way on master be591124c, whose on-foot
follower changes since 9a4937df2 (3.13.34) move every game. One standard
error of a run's kills 47 to 51. VERIFIED (the runs and the print):

| Build | seeds | gated | matches | stalled | kills | blocked | down | turning 5 s | forward 5 s | other 5 s | back-offs |
|---|---|---|---|---|---|---|---|---|---|---|---|
| master | 0-255 | 29 | 3 | 29 | 3441 | 7232 | 538 | 11 | 3 | 2 | 285 |
| master, redrawn | 0-255 | 101 | 6 | 101 | 3356 | 8404 | 831 | 5 | 4 | 5 | 307 |
| master | 256-511 | 102 | 3 | 102 | 3398 | 7135 | 987 | 7 | 1 | 3 | 311 |
| master, redrawn | 256-511 | 158 | 4 | 150 | 3393 | 5922 | 440 | 14 | 2 | 3 | 313 |
| ahead | 0-255 | 29 | 3 | 29 | 3413 | 7462 | 672 | 11 | 6 | 4 | 272 |
| ahead, redrawn | 0-255 | 81 | 6 | 79 | 3374 | 6675 | 794 | 6 | 5 | 5 | 288 |
| ahead | 256-511 | 102 | 3 | 102 | 3427 | 7508 | 900 | 5 | 3 | 2 | 264 |
| ahead, redrawn | 256-511 | 150 | 3 | 150 | 3382 | 5737 | 504 | 10 | 4 | 1 | 266 |

`bot_vehicles` as above on be591124c (one standard error of kills 37 to
39, of vehicle kills 27 to 28, of ground driven 28 400 to 29 800).
VERIFIED (the runs):

| Build | kills | vehicle kills | boardings | seated bot-ticks | driven | stuck kills |
|---|---|---|---|---|---|---|
| master | 1781 | 685 | 810 | 405 826 | 1 304 322 | 3 |
| ahead | 1793 | 733 | 807 | 409 673 | 1 336 350 | 3 |

- VERIFIED (the runs, the print): with "ahead" alone the turning clocks
  fall 37 to 32 and the lane's 10 to 8, but the forward ones rise 10 to
  18, and the raised road's 5 to 13: a hull on the road leaves ahead into
  its south bend, where it strikes the road's side (below). All clocks 60
  to 62. Back-offs fall 1216 to 1090, `gated` 390 to 362.
- VERIFIED (the runs): kills -28, +29, +18 and -11 in `bot_match`, each
  under one standard error, +12 in `bot_vehicles`; vehicle kills +48 (1.7
  standard errors), ground driven +32 000 (1.1).
- Kept, "ahead": the turns round it was written for fall, and the UO bots
  gate passes with it. Its gain alone is small; most of the traced cases
  need "brake" too.

Left open: the raised road's south bend, (2352, -2210) to (2256, -2312),
where a hull steering at the look-ahead's node past the bend strikes the
road's side on forward keys (seeds 383, 486 and 509 traced on "line,
brake, ahead"); a hull running wide off a bend at speed onto
mp_cassino's raised ground, where it stands dead under every key (seed
130 redrawn; its probes' hit not traced), which "brake" cuts once
3.13.22's dent no longer catches the gate's seed 17.

### 3.13.37 mp_ship's 320 ledges, the x 3354 ladder and the stairwell's jump, 2026-12-02

Retail has no bots; measured on vcod-server only, release, 1.1. 3.13.32's
three open spots. Since e67c6a040 the test seed reaches the script's
`holdrand`, so its seeds 5, 46 and 1409 play otherwise; each spot was
found again on other seeds and traced there (a temporary per-tick print
of the bot's view, keys, plan nodes and goal). VERIFIED (the traces).

**The 320 ledge's lip.** `ship_stalls` seed 1, bot 1, master 9a4937df2:
bound for the drop (3399, -380, 320) -> (3429, -417, 137), the bot ran
off the deck's step at (3401, -383, 343) at 198 units/s, came down on
the ledge at (3428.5, -378.2, 320) (t671), 29 east of the lip node, ran
back west for it, at 180 units/s 3 units off it (t676), and left the
ground a unit past it (t677) into the ladder shaft at x 3354. The node
stands at the ledge's west lip. Within `REACH` the walk on from the body
missed and the follower closed in on the node (`edge_holds`, the pass
loop), but the stop came a tick before the lip. Over seeds 1-799 odd
bots left the ground westward over that lip, x 3382 to 3391 at 316, in 330 of the 400
seeds (627 seed and bot pairs), and over the north ledge's (3417, 511,
320) in 3. VERIFIED (a `ship_stalls` `TRACE` scan of all six bots on the
two 320 ledges, master).

**The x 3354 ladder.** `bot_match` `tdm` 10 bots, master 9a4937df2: seed
40 bot 7 (70 stalled bot-ticks, the south ladder) and seed 2 bot 9 (28,
the north one). Seed 2 at 182 000 ms level time: on the rungs at (3369, 508,
126) the bot's goal, a point in the hold at 96, moved, and the plan made
on the rungs started at the nearer end, the foot (3370, 508, 56), went on
to the foot beside it, (3392, 519, 56), and up the same ladder to the head
(3359, 512, 352). The bot climbed down, jumped off the rungs, walked to
(3392, 519) and climbed again. The goal flipped between hold points the
plan reaches up the ladder and over the ledge's drop and points it
reaches east along the floor at 56 (x 3600-3900 against 4000-4600), so
the bot went up and down between 56 and about 190 for 12 s and more; seed
40 is the same at y -380. 3.13.32's corner stand (forward -127 on the
rungs at the foot) is the climb down to the foot in this cycle; a 60-tick
stand there did not come back on 1-72. bot-combat.md 17.2 headed for the
far end only when the plan's first edge was the ladder.

**The stairwell's jump.** `ship_stalls` seed 861, bot 3 (a fall, t150):
the jump edge (5402, 321, 344) -> (5404, 354, 204), 140 down over the
rail, was walked by the graph with a running start straight at its top.
The bot came off the deck at 352 heading east at 186 units/s and passed
the node at (5402.7, 324.2) at 127 units/s, across the jump's line
(4 950 ms level time).
It slid on east down the stair to 280, climbed back, jumped against the
rail from (5408, 333, 328) (5 850 ms), came down on the deck at (5394, 333,
352), backed into the rail with the jump spent (keys forward -14) and
fell down the stair on its unstick spell. Walked again in a temporary
test: from the node at rest, at 1 or at the weapon's 0.906, the jump
lands at (5398, 351, 204); from where the bot passed it, at 1 it lands,
at 0.906 it falls; from (5393.7, 328.3) at 186 units/s it is blocked.
VERIFIED (the test). `edge_holds` takes a drop deeper than a jump that
the forward walk misses as backed, so the bot passed this one at any
pace.

The rules (`nav::Follower`):

- A plan made on the rungs heads for the far end of the climb it takes
  from the ends around the body, not only when the climb is its first
  edge.
  `nav::follower::tests::a_plan_from_the_rungs_up_the_same_ladder_heads_up`.
- A node the body comes onto on the ground faster than `CREEP_TOP_PACE`
  is held (`held`, `Follower::rest_top`) and passed only at rest on it
  when the way on is a jump edge more than a jump down whose jump, as the
  bot jumps (`as_a_bot`), lands from rest on the node (`jumps_down`; the
  body closes on the node itself, `stops_on` and `BotView::stop_on`), or
  a drop more than a jump deep the body runs at from the drop's own side
  (velocity against the drop's flat heading) that holds from rest on the
  node (`lip_rests`). Only on the node's floor, the body less than
  `STEPSIZE` under it; not on the head of a ladder whose fall kills,
  where `back_face` takes the back down. Seed 1's bot slows from 136 units/s at 17 east of
  the lip, passes at (3405.5, -380, 320) at 29 units/s and runs off the
  drop's south side onto the crates. Seed 861's comes to rest by the
  stair top and jumps from there.
  `nav::follower::tests::a_jump_down_is_taken_from_rest_on_its_foot`,
  `a_drops_top_run_at_from_its_own_side_is_taken_from_rest`,
  `a_drops_top_is_not_held_from_under_its_floor`,
  `a_deadly_ladders_head_is_no_drops_top`.
- A jump edge reads as a run off (`running_off`, `BotView::run_off`) at
  any depth, its jump spent too: `Bot::steer` backed every waypoint more
  than 64 under the feet once `took_off` had cleared the jump cue, so in
  the air off the stair top the bot held forward -15 facing away from
  the top where the walk holds its key at it, and fell short into the
  crease at (5451, 354, 240) beside the stair. Unstick spells from that
  crease gave up the edge 521 times over 1-1535 odd with the two rules
  above and this one off, 125 on master 3adeddcab, 2 with it.
  `nav::follower::tests::a_jump_edge_is_run_after_its_jump`.

Each test fails with its rule off. VERIFIED (the tests, run both ways).

Measured. `ship_stalls` is 3.12's set (`dm`, 6 bots, 4000 ticks, shoot
off, `VCOD_BOT_THREADS=1`, seeds 1-1535 odd): stalled / falls / deaths,
edges given up (by a body). `bot_match` is `tdm` `mp_ship` 10 bots 12 000
ticks, seeds 1-72, `STALLS=1`: stalled, gated, kills, edges given up (by
a body). VERIFIED (the runs):

| Base | Build | `ship_stalls` | `bot_match` |
|---|---|---|---|
| 9a4937df2 | master | 81 / 5 / 1, 3 618 (320) | 406, 465, 12 910, 27 999 (5 887) |
| | the first two rules | 85 / 1 / 0, 4 120 (310) | 38, 189, 12 739, 27 017 (5 245) |
| | all three | 81 / 1 / 0, 3 421 (304) | 26, 127, 12 766, 27 395 (5 354) |
| 3adeddcab | master | 11 151 / 3 / 0, 3 348 (192) | 123, 488, 12 829, 27 603 (6 032) |
| | the first two rules | 21 143 / 2 / 0, 3 778 (212) | 433, 919, 12 836, 28 473 (6 397) |
| | all three | 13 110 / 2 / 0, 3 111 (214) | 580, 949, 12 802, 28 293 (6 407) |

- On 9a4937df2 master's falls are seeds 861 and 889 off the stair top
  to 276 and 204, 1253, 1405 and 1491 elsewhere, and its death seed
  1431's at (3955, 246, 304). With all three rules the one fall is seed
  1405's from (2689, -315, 56), and the 81 stalled bot-ticks are seeds
  629 and 1303's bots with no waypoint at the start, as on master. On
  3adeddcab master falls at the stair top on seeds 861, 889 and 1303;
  the branch's two are seed 9 (2758, 230, 415) and 1145 (6694, -318,
  -8). Those three not traced. `bot_match` seeds 2 and 40 stall 0 with
  the rules on either base. VERIFIED (the runs).
- 3adeddcab, the give-way merge (3.13.34), moved `ship_stalls` from 81 to
  11 151 stalled bot-ticks on master: a few seeds hold two bots facing
  each other 30 apart for most of the run (1391, 761, 545, the hold
  corridor at y 544). The branch's large rows are such pairs on other
  seeds: seed 1111 (4 648), two bots at the x 3354 ladder's head on the
  deck at 352 swapping ways every 90 ticks from t1472. One of them holds
  the head (3315, -380, 352) by `lip_rests` (its back down to (3370,
  -380, 56)); with drops onto a climb's end left out of that rule the
  loop ran the same, tick for tick (traced both ways; not kept). VERIFIED (the runs, the trace).
  `bot_match` on that base stalls at the hold ladder's foot (3280, 570
  to 640, -64; seeds 19, 31, 59), the hull crease at (2290, -430, -64)
  (8, 11, 16), the ladder at (3469, 340) (33, 44) and on the deck at 352
  by the north 320 ledge (seed 15: traced, the bot's goal and give way
  turned it about on the deck, and it took the lip's drop after the
  hold; 15),
  seeds 44 and 49 by the x 3354 ladder (30 and 2, not traced). VERIFIED
  (the runs, the trace). INFERRED: the stalled column on that base
  measures where those pairs and turns form, not these rules; the edges
  given up and the falls do.
- On 3adeddcab the first two rules gave up 430 more edges than master,
  396 of them from the crease above. VERIFIED (a temporary print of each
  edge given up, with the body's spot and the waypoint). INFERRED: the
  502 more on 9a4937df2 are the same crease.

On 9cfb2c128, 3.13.38's fix, the same sets and 3.13.38's: `bot_match`
`tdm` 1-72, its `REDRAW=1` control and 73-144, two more draws (145-216,
217-288), and the nook set (1.1 mp_dawnville `re`, 10 bots, 6000 ticks,
`STALLS=1`, seeds 49-192, redrawn, and 193-336). The master rows read
3.13.38's fix rows to the count. "Unfloored" is the three rules as first
merged, the lip hold taken from any height under the node; "no ladder
heads" the floored hold with the back down of every ladder left out.
VERIFIED (the runs):

| Build | `ship_stalls` |
|---|---|
| master | 112 / 2 / 0, 3 576 (290) |
| unfloored | 81 / 3 / 0, 3 412 (263) |
| no lip hold | 81 / 0 / 0, 3 000 (290) |
| lip hold only past 64 down | 81 / 1 / 0, 2 998 (282) |
| no ladder heads | 81 / 3 / 1, 3 076 (292) |
| kept | 149 / 2 / 0, 3 195 (273) |

| Set | master | unfloored | no lip hold | past 64 | no ladder heads | kept |
|---|---|---|---|---|---|---|
| `tdm` 1-72 | 298, 519 | 200, 259 | 416, 485 | 173, 367 | 320, 620 | 81, 115 |
| `tdm` 1-72 redrawn | 220, 402 | 299, 342 | 247, 460 | 884, 1149 | 189, 195 | 605, 653 |
| `tdm` 73-144 | 214, 597 | 242, 371 | 264, 685 | 502, 581 | 224, 300 | 231, 299 |
| `tdm` 145-216 | 402, 619 | 208, 755 | 232, 440 | 190, 228 | 508, 974 | 182, 263 |
| `tdm` 217-288 | 258, 300 | 263, 394 | 750, 1071 | 361, 462 | 633, 702 | 162, 458 |
| `tdm`, the five | 1 392, 2 437 | 1 212, 2 121 | 1 909, 3 141 | 2 110, 2 787 | 1 874, 2 791 | 1 261, 1 788 |
| nook 49-192 | 13 | 5 | 13 | 13 | 13 | 13 |
| nook redrawn | 9 | 292 | 9 | 9 | 9 | 9 |
| nook 193-336 | 48 | 94 | 48 | 48 | 48 | 48 |

`tdm` cells are stalled, gated; nook cells stalled. Kills move by less
than 2% from master's on every `tdm` draw (12 568 to 12 955), and by
about 1% at most on the nook draws (5 383 to 5 450).

- VERIFIED (the runs): each `tdm` draw is led by one to three seeds of 80
  to 600 stalled bot-ticks, in every build. Over the five draws the
  stall lines at the rules' spots, the x 3354 ladder with its 320 lips
  and the stairwell, read 18 on master, 6 unfloored and 7 kept. The
  kept build's large seeds stall at the ladder at (3469, 340) (redrawn
  68: 168, 8: 82), as master's 26, 22 and 106 do; seed 223 at 217-288
  (111) and redrawn 25 at (6057, -291, 56) are not traced. Its
  `ship_stalls` rise over master is seed 157 (68), bot 2 under a stair
  at (2820, 41, 480) with its waypoint at (2820, 32, 504), no drop on its
  way; not traced. Its two falls are seeds 9 and 183, at (2758, 230, 415)
  and (6695, -319, -8), 63 and 56 down, as unfloored. Master's two are
  the stair top's (861, 889).
- The unfloored hold is the one rule that moves the nook sets: with the
  ladder rule, the jump-down hold or the run-off rule off alone the
  redrawn nook set reads 292 as with all three. Every stall it adds is at
  mp_dawnville's drop (-1631, -18295, 92) -> (-1631, -18240, 44), 48 deep.
  Traced on 193-336's seed 315 (a temporary print in the pass loop): the
  node was held with the body on the floor at 61, 31 under it, and
  the bot stood still there, 40 flat from the node, for 12 s, jumping in
  place. Taken only from the node's floor, the nook sets read master's to
  the count. VERIFIED (the runs, the print).
- The floored hold also held the crow's nest head (4963.9, 64, 1219) for
  the back down its ladder to the deck at 692, a fall that kills, and
  failed `bots::a_bot_backing_onto_a_climber_climbs_back_onto_the_crows_nest`
  from y 59. Traced (a temporary print in `rest_top` and the test): the
  bot backing onto the climber climbed back onto the plate, came onto it
  at 181 units/s and was held, went up onto the rim at 1254 and walked off it
  to the deck at 535 (t149). With such ladders left out the test passes
  from all five starts. VERIFIED (the test, the print). The floored hold
  without that exclusion read `ship_stalls` 149 / 2 / 0, 3 206 (276) and
  the five draws 1 274, 1 828, within a few of kept. VERIFIED (the runs).
- Not kept, VERIFIED (the runs): the lip hold dropped, kept only for drops
  more than 64 deep, or kept off every ladder's head. Each leaves the
  nook sets at master's and stalls more than master on the five `tdm`
  draws. Off every ladder's head the stalls at the ladder at (3469, 340)
  and the hold ladder's foot rise as with the hold dropped, and
  `ship_stalls` seed 147's bot, its unstick spell under the crow's nest
  rim's jump at (4920, 61, 1218), walks off the spar and dies (not on any
  rule's edge; not traced further).
- INFERRED (the runs): kept over master on the five draws, the stalls
  fall by 9% and the gated by 27%, the nook sets are master's, and
  `ship_stalls` gives up 381 fewer edges. On the three draws 3.13.38 used
  the stalls read 917 against master's 732, the redrawn draw's seed 68 at
  the (3469, 340) ladder alone 168.

Left open: the give-way pairs (3.13.38); the bot's jump down
from the stair top lands at (5516, 360, 204), 110 east of the top's
node, on seed 861, where the walk lands at (5398, 351): it comes to rest
3.4 off the node at (5399.5, 323.5) before the jump, the pass taking a
body at rest within `LEAP_FOOT`. Not measured further.

### 3.13.38 Two bots met head-on let go of each other together, 2026-12-02

Retail has no bots; measured on vcod-server only, release, 1.1.
3.13.34's merge moved `ship_stalls` (`dm`, 6 bots, 4000 ticks, seeds 1
to 1535 odd) from 81 stalled bot-ticks to 11 151, 32 seeds, most of it a
pair of bots 30 apart: seed 761 (2760) in the corridor at (6081..6111,
-447, 56), 1391 (3582), 545, 1331 on the mast deck. VERIFIED (the runs).

Traced on seed 761 (a temporary print in `Follower::bodies_in_way`):
bot 4 at (6075, -447) shuns bot 1 after 4 ticks held up (its follower's
clock 94), bot 1 at (6106, -449) shuns bot 4 a tick later; each plans
round the other and backs off along the corridor. Six ticks on each
stands 30 from where the other shunned it, so both lets go of 3.13.34
fire on the same tick: both
plans go through the other again, they meet at 30 apart and shun again,
a 17-tick loop for the rest of the match. VERIFIED (the print and
`ship_stalls` `TRACE=1,4`). The let go read only whether the shunned body
had left its spot; here it had left because it was walking its own plan
round this bot, and comes back once it lets go too. INFERRED (the trace).

The fix: a shun is not let go while another bot's plan keeps off where
this one stood when it was held up (`Follower::shun_from` against the
others' `shunned` spots, read as the pass starts: `Shared::rounding`).
A head-on pair keeps its shuns for `SHUN_TICKS`, as before 3.13.34; a
body that left for any other reason, a guard giving way or a teammate
walking on, is let go as 3.13.34 made it
(`a_body_met_head_on_is_not_let_go_while_it_walks_round_this_one`).
VERIFIED (the test). The digest of `bot_match` mp_ship `tdm` seed 26,
3000 ticks, reads the same serial and threaded. VERIFIED (the run).

Three other rules were measured and not kept. VERIFIED (the runs):

- Keep the shun while any body stands on the way held up on
  (`Follower::held_way`, to 192 on): `ship_stalls` 88, but a body on a
  crowded ladder's foot kept it for its whole ticks, and the `tdm` set
  read 487 and, redrawn, 377.
- Let go only while the bot still stands within a half-width of where it
  was held up: `ship_stalls` 82, the nook set redrawn 237, 225 of them
  seed 92's, the case 3.13.34 had fixed, and a bot on seed 180 kept a
  shun after walking round and stopping behind another body.
- Either of the two: `tdm` 333, 689 and 466.

`ship_stalls`, the full seed set. VERIFIED (the runs):

| Build | stalled | falls | deaths | edges given up | by a body | held by a body |
|---|---|---|---|---|---|---|
| master 9a4937df2 (before 3.13.34) | 81 | 5 | 1 | 3618 | 320 | 67 232 |
| master 4e4c05eab | 11 151 | 3 | 0 | 3348 | 192 | 81 166 |
| fix | 112 | 2 | 0 | 3576 | 290 | 69 728 |

The fix's stalls are seeds 1303 (62) and 629 (19), a bot alone on the
upper deck at (3550..3581, -129..97, 352) with no waypoint, and 527 and
571 at the x 3354 ladder and the stairwell's jump edge (5402, 321, 344)
of 3.13.32's open rows; none with another bot within 30. VERIFIED (the
stall lines).

3.13.34's sets on master 4e4c05eab and the fix: 3.10's mp_ship `tdm` run
(10 bots, 12 000 ticks, seeds 1 to 72, its `REDRAW=1` control, and seeds
73 to 144) and the nook set (1.1 mp_dawnville `re`, seeds 49 to 192, and
redrawn), with 3.13.25's count of give-way bot-ticks and quick flips. The
master rows read 3.13.34's to the count. VERIFIED (the runs):

| Set | Build | stalled | gated | kills | gives | quick |
|---|---|---|---|---|---|---|
| `tdm` 1-72 | master | 123 | 488 | 12 829 | 47 288 | 526 |
| `tdm` 1-72 | fix | 298 | 519 | 12 821 | 42 203 | 486 |
| `tdm` 1-72 redrawn | master | 181 | 218 | 12 726 | 43 299 | 464 |
| `tdm` 1-72 redrawn | fix | 220 | 402 | 12 764 | 47 753 | 517 |
| `tdm` 73-144 | master | 511 | 653 | 12 793 | 47 893 | 516 |
| `tdm` 73-144 | fix | 214 | 597 | 12 811 | 46 090 | 510 |
| nook | master | 0 | | 5472 | 18 013 | 43 |
| nook | fix | 13 | | 5439 | 18 721 | 33 |
| nook redrawn | master | 0 | | 5379 | 18 741 | 46 |
| nook redrawn | fix | 9 | | 5425 | 17 965 | 41 |

- VERIFIED (the runs): the `tdm` stalls sum 815 on master and 732 on the
  fix over the three draws, each draw led by one to three seeds of 80 to
  150 (master's 128 and 114, the fix's 26 and 70). Quick flips stay at
  3.13.34's level.
- VERIFIED (the runs, `STALLS=1`): the nook set's 13 and 9 are seeds 111
  and 147, bot 9 at (-1632..-1624, -18257..-18221, 40..67), not
  bot-objectives.md 4.2.6's nook, each under one 12 s window. Not traced.
- Kept.

### 3.13.39 A plan from the rungs started at a ledge beside the ladder, 2026-12-02

Retail has no bots; measured on vcod-server only, release, 1.1, master
39d3fed2f. 3.13.37 left the ladder at (3469, 340) leading the stalled
column of each `tdm` draw. Traced with a temporary per-tick print of the
bot's origin, velocity, keys, goal, waypoint and the follower's state
(plan index, hold, yield, shun, give way, idle count), and a dump of the
graph and the ladder boxes there (`nav_build` `NEAR=`, `EDGES=1`).
VERIFIED (the prints):

- The ladder's box is (3453..3454, 328..352, 358..480), climbed on its
  east side at x 3469. Its foot node is (3470, 340, 352), its heads
  (3412, 340, 480) and (3419, 352, 480). A ledge node at (3491, 288, 424)
  has a plain edge up to (3461, 292, 480), 56 up and 40 south of the
  ladder's box, so `ladder_ends` counted both as a climb's ends.
- `tdm` `REDRAW=1` seed 68, bot 0: climbing at 424 (182 650 ms level
  time), its goal, a heard spot, moved. The plan made on the rungs
  started at `nearest_ladder_end`'s pick, the ledge: its score (flat
  distance plus four times the height apart) reads 52 from the nodes,
  the head's 281 and the foot's 293. The bot pressed for the ledge on
  the rungs between 416 and 432, keys forward -127 and right -64 by turns
  with a climb, and never left the rungs. Each goal move made a new plan
  from the same ledge and reset the idle count, so the edge was given up
  only at 199 200 ms, 16.5 s on. `tdm` seed 8, bot 2 is the same from
  151 900 ms; its stall line's head waypoint is a plan between two goal
  moves.

The fix: `NavGraph::ladder_ends` keeps only the ends of the climbs whose
foot the body stands over, within a column across and with the body
between the two ends' heights, when there are any; else every end round
it, as before. `nearest_ladder_end`, the replan of a plan begun off the
rungs and the far end rule (3.13.37) all read it
(`nav::graph::tests::a_plan_from_the_rungs_starts_on_the_climb_it_is_on`,
which fails without the rule). VERIFIED (the test, run both ways).

Measured, master against the fix over the same draws, `VCOD_BOT_THREADS=1`.
`tdm` is `bot_match` mp_ship 10 bots 12 000 ticks `STALLS=1`: stalled,
gated, kills, edges given up (by a body). `ship_stalls` is 3.12's set
(seeds 1-1535 odd): stalled / falls / deaths, edges given up (by a body).
The master rows read 3.13.37's kept rows to the count. VERIFIED (the
runs):

| Set | master | fix |
|---|---|---|
| `tdm` 1-72 | 81, 115, 12 831, 26 854 (5 951) | 48, 76, 12 876, 27 119 (5 768) |
| `tdm` 1-72 redrawn | 605, 653, 12 620, 26 466 (5 520) | 255, 310, 12 657, 27 066 (5 841) |
| `tdm` 73-144 | 231, 299, 12 653, 27 008 (5 798) | 72, 133, 12 715, 26 467 (6 044) |
| `tdm`, the three | 917, 1 067, 38 104 | 375, 519, 38 248 |
| `ship_stalls` | 149 / 2 / 0, 3 195 (273) | 230 / 2 / 0, 3 183 (274) |

- VERIFIED (the runs, `STALLS=1`): master's stall lines at the ladder,
  (3440..3510, 280..450, 352..480), number 10 over the three draws
  (seed 8 of 1-72; 8, 40, 52, 58 and 68 redrawn; 78 of 73-144); the
  fix's none. The falls are the same two on both builds, seeds 9 and
  183.
- VERIFIED (the run, the print): `ship_stalls`' rise is seed 699 (81,
  0 on master). Its bot 3 runs tick for tick as on master to 79 850 ms,
  in the air at the foot of the x 3354 ladder at (3369, -367, 79), its
  plan's first node (3392, -391, 56). That node is a foot of the same
  ladder 33 across, 1 past the fix's reach of a column, so the plan begun
  off the rungs plans again from the rungs where master kept it. Both
  builds then bounce at the foot as below; on the fix bot 5 waits for
  bot 3 to come off the rungs, and both stall.

Traced, not fixed. VERIFIED (the prints):

- The x 3354 ladder's foot at (3369, -367..-380, 60..84), seed 699 bot 3
  on master and the fix alike: on the rungs 4 to 28 over the floor at 56
  with its waypoint on the floor east, (3392, -391, 56) or (3420, -385,
  56), the bot backs down (forward -127, right -64), jumps off the rungs
  (up 127) and in the air holds forward 127 facing the rungs, and
  grabs them again, from 77 000 to 88 000 ms, the idle count giving the
  edge up twice. 3.13.32's corner stand is this.
- The hold ladder's foot, `tdm` seed 44 bot 5 at (3249..3286, 489..640,
  -64) and seed 121 bot 5 at (3280, -440..-495): a crowd at the foot.
  The bot waits for a climber (`ladder_yield`, 2.4 s twice in 12 s), its
  goal moves between points in the hold and a roam, and seed 121's,
  on a flight, leaves the rungs and walks at the head 120 over it
  from 41 beside the ladder. No one cause.
- The ladder at (4245, 225), `tdm` redrawn seed 35 bot 0 (52 on both
  builds): the goal is `Bot::recall_goal`'s heard spot, which flips every
  1.5 to 4 s between two spots heard, (3660, -240, 392) up the ladder and
  (4500, -640, -24) down it. Each flip turns the climb round on the
  rungs. The follower does what each plan asks; the flip is the brain's.
  Fixed in 3.13.41.
- `ship_stalls` seed 157 bot 2, under the stair at (2820, 41, 480): the
  jump edge (2820, 64, 480) -> (2820, 32, 504) is taken from its foot's
  north side, the body runs south past the step's node to (2849, -19,
  480), turns, jumps at (2825, 40) heading north, overshoots to (2819,
  86, 505) and comes down on the floor at 480 again. Not traced
  further.

Kept: the stall lines at (3469, 340) are gone from all three draws and
the stalled sum falls by 59%. INFERRED (the runs, the print):
`ship_stalls`' rise is one seed's bounce at the x 3354 ladder's foot,
which master reaches on the same seed and leaves by another chain.

### 3.13.40 A push-off at the x 3354 ladder's foot run into a body, not kept, 2026-12-02

Retail has no bots; measured on vcod-server only, release, 1.1, master
292c2632e. 3.13.39's bounce at the x 3354 ladder's foot, `ship_stalls`
seed 699 bot 3, traced with a temporary per-tick print of the branch of
`Bot::think` and `Bot::steer` that set the keys, the keys, the push-off,
the brake and the other bodies in the box round the foot. VERIFIED (the
prints):

- From t1534 to t1719 (`ship_stalls` ticks) the bot hangs on the rungs at
  (3369, -367..-384, 58..62), 2 to 6 over the floor at 56, with its
  waypoint on the floor east, (3420, -385, 56) or (3392, -391, 56), 23 to
  51 out from the face. `nav::push_off` returns the yaw 180, facing the
  rungs (ladder normal (1, 0, 0)), so the bot jumps (up 127), the jump
  leaves the rungs at 128 units/s east, and the brake (`pushed_off`)
  holds forward 127 facing the rungs until the body lands.
- Each of the 16 flights stops at x 3374 to 3387, 21 to 27 (the larger of
  the x and y gaps) from bot 5's origin, under the 30 two half-widths
  keep apart: bot 5 stands at (3385..3415, -387..-398, 56) on the floor
  east of the rungs. With its pace east spent against him and the key
  still facing the rungs, the body drifts back west, grabs the rungs 7
  ticks after the jump, backs down for 5 more (forward -127, right -64,
  the `on_ladder` back down) and pushes off again: a 12-tick cycle.
- Bot 5's waypoint turns between the ladder's head (3354, -391, 352) and
  (3420, -385, 56), at rest (`stop`), each few ticks: it waits for the
  climber (`ladder_yield`). INFERRED (the waypoints and the stop flag; its
  follower was not printed). It leaves for the rungs at y -398 at t1725,
  and bot 3 backs down onto the floor at t1732.

`push_off` proves the flight on a copy of the body in a world without
bodies (`MoveWorld::bare`). INFERRED (the code). Two fixes were measured.
VERIFIED (the runs):

- **The bodies clipped**: `push_off`'s flight clips the other players
  as standing boxes. Seed 699's bot backs down onto the floor at t1536,
  walks east, and bot 5 steps aside; the seed stalls 0.
- **The push-off spent**: a flight that grabs the rungs again before it
  lands makes no other push-off until the body stands on the ground; the
  bot backs down the rungs instead. Seed 699 stalls 0, the latch holding
  one tick.

Each has a test that fails without it. VERIFIED (the tests, run both
ways).

`ship_stalls` is 3.12's set (`dm`, 6 bots, 4000 ticks, seeds 1-1535 odd):
stalled / falls / deaths, edges given up (by a body). `tdm` is `bot_match`
mp_ship 10 bots 12 000 ticks `STALLS=1`: stalled, gated, kills, edges
given up (by a body). Both `VCOD_BOT_THREADS=1`. The master rows read
3.13.39's fix rows to the count. VERIFIED (the runs):

| Set | master 292c2632e | bodies clipped | push-off spent |
|---|---|---|---|
| `ship_stalls` | 230 / 2 / 0, 3 183 (274) | 149 / 2 / 0, 3 182 (269) | 149 / 2 / 0, 3 180 (270) |
| `tdm` 1-72 | 48, 76, 12 876, 27 119 (5 768) | 21, 48, 12 839, 27 331 (5 689) | 30, 55, 12 892, 27 788 (5 973) |
| `tdm` 1-72 redrawn | 255, 310, 12 657, 27 066 (5 841) | 241, 296, 12 665, 26 931 (5 806) | 335, 394, 12 652, 26 801 (5 764) |
| `tdm` 73-144 | 72, 133, 12 715, 26 467 (6 044) | 322, 480, 12 625, 26 510 (5 963) | 80, 109, 12 723, 26 565 (5 871) |
| `tdm`, the three | 375, 519, 38 248 | 584, 824, 38 129 | 445, 558, 38 267 |
| `tdm` 145-216 | 320, 729, 12 681, 27 753 (5 877) | 304, 766, 12 643, 27 791 (5 858) | 318, 790, 12 747, 28 062 (6 077) |
| `tdm` 217-288 | 388, 457, 12 623, 26 556 (5 837) | 536, 881, 12 617, 26 581 (5 976) | 388, 457, 12 554, 26 738 (5 916) |
| `tdm`, the five | 1 083, 1 705 | 1 424, 2 471 | 1 151, 1 805 |

- VERIFIED (the runs): on `ship_stalls` both fixes change seed 699 alone
  (81 to 0), with the same two falls as master, seeds 9 and 183. On `tdm`
  25 to 30 of the first three draws' 72 matches each play otherwise with
  the bodies clipped, 18 to 28 of each draw's with the push-off spent.
- VERIFIED (the runs): the bodies clipped add stalls at the hold ladder's
  foot (3257..3290, ±(370..680), -64..32): seeds 92 (119), 113 (82), 133
  (43) and 119 (16) of 73-144, 165 and 239 later. A temporary print where
  the clip turned a push-off down, over seeds 92, 113, 119 and 133,
  printed 22 bot-ticks: the hold ladder's foot (3279, 570, -60) toward
  (3264, 544, -63), the x 3354 ladders' feet, (4245, 231, 66) and (5239,
  424, 93). Not traced further.
- VERIFIED (the runs): the push-off spent leaves 217-288 at master's
  stalls and gated; its rise on the redrawn draw is seed 55 (83, 10 on
  master), bot 4 off the rungs (`lad 0`) at (2237..2385, 476..650,
  -64..-57), its waypoints on the hull floor's steps at -64 to -32. A temporary print on each tick the latch turned a push-off
  down read 173, 351 and 333 bot-ticks over the three draws, at the hold
  ladder's foot (3280, ±(440..600), -80..-40), both x 3354 ladders' feet
  (3370, -400 and 520, 40..80), (3470, -200, 360), (4240, 240, 80) and
  (3810, 80, 320). INFERRED (the counts): push-off flights come back onto
  the rungs at most of mp_ship's ladders, not only where a body stands in
  the way.
- Neither kept: the `tdm` stalls rise over master on the three draws
  (375 to 584 and 445) and on the five. INFERRED (the runs): the spent
  push-off's rise is reseeding's, but the rule here keeps a change only
  where the stalls fall.

Left open: seed 699's bounce; the push-off flights that come back onto the
rungs with no body in the way, which the latch's count finds at the hold
ladder's foot most of all. Not traced.

### 3.13.41 Two fights heard in turns from the rungs, 2026-12-02

Retail has no bots; measured on vcod-server only, release, 1.1, master
292c2632e. 3.13.39 left the ladder at (4245, 225) to `Bot::recall_goal`'s
heard spot. Traced with a temporary per-tick print of every noise the
server recorded that tick (spot, shooter, range, whether `team::answers`
let the bot hear it), the one `bots::loudest` handed the bot, its `Recall`
and its goal. VERIFIED (the prints):

- `tdm` redrawn seed 35, bot 0, 23 600 to 41 300 ms level time: two
  fights shot in turns, one on the deck at 392 round (3590..3720,
  -220..-270), slots 1, 3, 5, 7 and 9, and one on the floor at -24 round
  (4330..4570, -590..-860), slots 4, 6 and 8, 740 to 820 and 870 to 1 120
  units from the climber. A bot hears one noise a tick, the loudest of
  that tick's, and `Bot::remember` let any noise replace a heard spot, so
  the spot went to whichever fight fired last: 21 swaps between the two
  in 18 s, 50 ms to 2.6 s apart, each a plan from the rungs up or down.
- Redrawn seed 50, bot 3, 515 900 to 529 600 ms: three fights in turns,
  at (4090..4310, -100..-160, 344..367), (3660..3930, -200..-250, 392)
  and (4980..5090, -340..-370, 96). Redrawn seed 58, bot 5, 392 900 to
  402 300 ms: (3880..3940, -200..-215, 391), (4030..4200, -360..-450, 96)
  and (5230..5270, -365, 96), the spot flipping every 50 to 150 ms from
  401 150 ms.

The fix: on the rungs a heard spot keeps against a noise unless the
noise is from its own fight (within `SAME_FIGHT`, 400, of the spot, which
it moves), nearer the bot, or the spot has gone `QUIET_TICKS` (40, 2 s)
unheard (`Bot::retunes`). Off the rungs any noise replaces it, as before
(`bots::sight::tests::on_the_rungs_a_heard_fight_holds_against_a_farther_ones_shots`,
which fails without the rule). VERIFIED (the test, run both ways).

Measured, master against the fix and against the same rule off the rungs
too ("everywhere"), over the same draws, `VCOD_BOT_THREADS=1`. The rows
read as in 3.13.39; `carentan` and `arnhem` are `bot_match` `tdm` 10 bots
6 000 ticks seeds 1-32 on mp_carentan (1.1) and mp_arnhem (UO). The master
rows read 3.13.39's fix rows to the count. VERIFIED (the runs):

| Set | master | fix | everywhere |
|---|---|---|---|
| `tdm` 1-72 | 48, 76, 12 876, 27 119 (5 768) | 2, 103, 12 832, 28 208 (6 296) | 33, 183, 12 663, 28 348 (6 533) |
| `tdm` 1-72 redrawn | 255, 310, 12 657, 27 066 (5 841) | 114, 174, 12 660, 27 338 (6 353) | 288, 505, 12 524, 28 722 (6 360) |
| `tdm` 73-144 | 72, 133, 12 715, 26 467 (6 044) | 27, 192, 12 775, 26 737 (5 913) | 48, 120, 12 623, 28 109 (6 203) |
| `tdm`, the three | 375, 519, 38 248 | 143, 469, 38 267 | 369, 808, 37 810 |
| `ship_stalls` | 230 / 2 / 0, 3 183 (274) | the same | 230 / 2 / 0, 3 183 (274) |
| `carentan` | 3, 55, 4 134, 7 969 (2 157) | the same | 113, 113, 4 136, 8 397 (2 391) |
| `arnhem` | 99, 101, 2 959, 7 609 (1 807) | the same | 68, 68, 2 966, 8 204 (2 019) |

- VERIFIED (the runs, `STALLS=1`): master's stall lines at the ladder,
  (4200..4310, 200..240), are redrawn seeds 35 (52), 50 (4) and 58 (21);
  the fix's one is seed 118 bot 4 (5). In its trace the heard spot does
  not swap back and forth: at 480 100 ms, the kept one 2 s unheard, it
  went to (3459, 380, 392), whose plan led down the ladder from 162, and
  the bot climbed down and up again.
- VERIFIED (the runs): `ship_stalls` plays with fire off, so no bot hears
  anything and every build reads the same. `carentan` and `arnhem` read
  the same on master and the fix to every count.
- Everywhere, the stalled sum is flat and the kills fall in all three
  draws, 438 together; `carentan` seed 20 stalls 113 on mp_carentan's
  (818..890, 377..489, 112..144) against none. Not kept. INFERRED (the
  runs): off the rungs the newest noise is mostly the live fight.

Kept: the stall lines at (4245, 225) are gone but one 5-tick line, and
the stalled sum of the three `tdm` draws falls by 62% with kills level.

### 3.13.42 A jump held on its foot, mp_ship's stair step, and the hold ladder's crowd, 2026-12-02

Retail has no bots; measured on vcod-server only, release, 1.1, master
292c2632e. 3.13.39 left two spots traced but not fixed: the stair jump
of `ship_stalls` seed 157 and the hold ladder's foot. Traced with a
temporary per-tick print of the bot's origin, velocity, keys, view yaw,
waypoint, goal and the follower's state (plan index, edge under way, idle
count, `jumped`, `walked_jump`, the jump hold, the yield counters), with
the slots and origins of the bodies within 160, and a temporary test that
printed the floor a point ray down meets on a 4-unit grid over the stair.
Ticks are `ship_stalls`' and `bot_match`'s.

**The stair step.** The rays read the floor at 480 east of x 2808, a
rail 4 to 8 units thick at x 2800..2804 topped at 520, nothing down to
440 west of it (the stairwell), and two blocks at 504 on the x 2808
samples against the rail's east face, y 4..24 and 108..128. VERIFIED
(the grid). The nodes (2820, 0, 504) and (2820, 32, 504) stand on the
south block's corner, (2816, 63, 520) on the rail top by a few units of
the body's box; the edges (2848, -39, 480) -> (2820, 0, 504), (2820, 64,
480) -> (2820, 32, 504) and (2820, 32, 504) -> (2816, 63, 520) are jump
edges (`nav_build` `NEAR=2820,40,40 EDGES=1`). VERIFIED (the dump).
INFERRED: a hop over the rail into the stairwell, on footholds a few
units wide.

Seed 157, bot 2, master. VERIFIED (the prints):

- t3219 it jumps onto the south block and passes (2820, 32, 504) at
  (2823.1, 15.6, 504) at 147 units/s. The walk on to (2816, 63, 520)
  from there arrives without the jump, so `walked_jump` holds the cue
  off. `jump_wait` then holds the body on the foot 7 ticks, the 500 ms
  `PM_CheckJump` keeps after the jump onto the block, and from rest at
  (2820.3, 32.3, 504), still uncued, it walks north off the block at y
  39 to the floor at 480. At (2819, 63, 480), 40 under the top and 3
  flat from it, it presses the rail's face until `WALKED_JUMP_IDLE`
  cues the jump, which goes straight up and falls back.
- The loop the ticket names follows. The edge is given up; the plan made
  in the air at (2830, 29, 500) starts at (2820, 32, 504), and the body
  lands 24 under that node and presses the block's face from the floor.
  INFERRED (the code): the start came from `walkable_start`, so
  `proved_start` is set and the landing more than a step under the
  first node plans nothing again. VERIFIED (the prints): two chained
  unstick spells run it north to (2819, 93) and then south. On that run south the follower
  passes (2820, 64, 480), the foot of the jump edge to (2820, 32, 504),
  19 short of it, and when the spell ends at (2854, -23) the bot runs at
  the top from the south with the jump cued: it jumps at (2825.1, 24.4),
  8 short of the top, heading north, away from the edge's foot, flies to
  (2819, 93, 504) and falls back to 480. 68 stalled bot-ticks.

The fix: a tick `jump_wait` holds the body on a jump edge's foot clears
that edge's `walked_jump` (`Follower::held_for_jump`). The walk on ran
without the jump from where the body passed the foot at its pace; the
hold leaves it at rest on the foot, where the graph proved the jump.
Seed 157's bot jumps from rest at (2820.3, 32.3, 504) onto the rail top
at (2818.9, 42.4, 520) and walks on north along it
(`nav::follower::tests::a_jump_edge_walked_on_is_cued_once_the_body_is_held_for_its_jump`,
which fails without the rule). VERIFIED (the test, run both ways; the
print).

Tried and not kept: no hold at all while `walked_jump` keeps the cue off,
the body running on at its pace as the walk on did. The bot ran off the
block's end north at 169 units/s and fell under the top as on master;
the walk on's arrival is not the bot's run there. Seed 157 read 0
stalled by another chain. VERIFIED (the print).

Measured, master against the fix over the same draws,
`VCOD_BOT_THREADS=1`. `ship_stalls` is 3.12's set (seeds 1-1535 odd):
stalled / falls / deaths, edges given up (by a body). `tdm` is
`bot_match` mp_ship 10 bots 12 000 ticks `STALLS=1`: stalled, gated,
kills, edges given up (by a body). The master rows read 3.13.39's fix
rows to the count. VERIFIED (the runs):

| Set | master | fix |
|---|---|---|
| `ship_stalls` | 230 / 2 / 0, 3 183 (274) | 162 / 2 / 0, 3 065 (271) |
| `tdm` 1-72 | 48, 76, 12 876, 27 119 (5 768) | 94, 121, 12 908, 27 241 (5 831) |
| `tdm` 73-144 | 72, 133, 12 715, 26 467 (6 044) | 62, 101, 12 694, 26 463 (6 038) |
| `tdm` 1-72 redrawn | 255, 310, 12 657, 27 066 (5 841) | 283, 340, 12 682, 27 326 (5 976) |
| `tdm` 145-216 | 320, 729, 12 681, 27 753 (5 877) | 341, 747, 12 687, 27 915 (6 105) |
| `tdm` 217-288 | 388, 457, 12 623, 26 556 (5 837) | 79, 147, 12 599, 26 580 (5 618) |

- VERIFIED (the runs): `ship_stalls` moves only on seed 157 (68 to 0);
  108 of the 768 seeds play otherwise. The falls are seeds 9 and 183 on
  both builds.
- VERIFIED (the runs, a temporary print where the rule fires): of the
  360 `tdm` matches 13 stall otherwise. On the eight of them run with the
  print (seeds 26, 46, 55, 61, 68, 222, 239, 275) the rule fired 18
  times, every one on (2820, 32, 504) -> (2816, 63, 520) with the body
  at (2820..2824, 8..25, 504). The stalls those matches add or lose
  later stand elsewhere: the hull crease at (2190..2314, ±(290..520),
  -64..-32), the hold ladder's foot, the ladders at (4245, 225) and
  (3469, 340), the deck at (3803, -207, 352), the upper deck at (5307,
  160, 448). Neither build
  has a stall line by the stair.
- INFERRED (the runs): over the first three draws the `tdm` stalls read
  375 on master and 439 with the fix, over all five 1 083 and 859, the
  difference made by the few matches the step sends otherwise; the set
  that has the traced stall falls by its 68.

Measured again on master aadb9ede9, which holds 3.13.41's fix, against
the fix merged onto it, the same columns. VERIFIED (the runs):

| Set | master | fix |
|---|---|---|
| `ship_stalls` | 230 / 2 / 0, 3 183 (274) | 162 / 2 / 0, 3 065 (271) |
| `tdm` 1-72 | 2, 103, 12 832, 28 208 (6 296) | 2, 60, 12 834, 28 109 (6 262) |
| `tdm` 73-144 | 27, 192, 12 775, 26 737 (5 913) | 23, 204, 12 825, 26 849 (5 920) |
| `tdm` 1-72 redrawn | 114, 174, 12 660, 27 338 (6 353) | 124, 199, 12 688, 27 543 (6 414) |

- VERIFIED (the runs): four `tdm` matches stall otherwise: seed 118
  (5 to 0, on the ladder at (4245, 233)), seed 75 (0 to 1, at (3510,
  540, 56)), redrawn seed 35 (0 to 6, on the ladder at (5240, 424)) and
  redrawn seed 66 (0 to 4, at (2267, 535, -48)). None stands by the
  stair. `ship_stalls` reads as on 292c2632e, and the falls are the same
  two seeds.
- VERIFIED (the runs): the four sets sum to 373 stalled on master and
  311 with the fix, the three `tdm` draws to 143 and 149.

Kept.

Left open, traced above: a plan begun in the air whose start no walk
reached keeps `proved_start`, so a body that lands more than a step
under that node presses toward it; and the follower passes the nodes
of its plan while an unstick spell runs the body, so the spell can
leave it on a jump edge's far side with the jump cued. Neither shows on
these draws with the fix.

**The hold ladder's foot.** `tdm` seed 121 stalls 0 on master 292c2632e
(3.13.39's fix moved it). Seed 44, bot 5, stalls 30 on both builds, the
window from t8088 at (3249, 489, -64). VERIFIED (the runs, the prints):

- t8083 to t8167: bot 7 is on the rungs at (3280, 566), 0 then -19, 45
  over the foot floor, keys 0 with its goal, a seen or heard spot, moving
  every tick: fighting on the ladder. Bot 5 closes on the foot node
  (3279, 568, -64), bumps bot 7's body, and waits at the yield spot (3264,
  640, -64) for 59 ticks (`ladder_yield`, 32 of them with the climber
  still), until bot 7 drops off.
- t8167 to t8213: bot 7's goal is a hold, and it stands on the foot at
  (3280, 576, -64). Bot 5's goal moves between a spot by the foot at
  (3246, 512, -24), a roam and points in the hold east at 96, and each
  move plans again from the foot's floor; it climbs to -8 on one plan
  and drops back off for the next.
- t8236 to t8344: bots 1, 3 and 7 climb in turn. Bot 7 holds on the
  rungs at -61, stopped with keys 0 under bot 3 at 28, and bot 5 waits
  for it again, 22 ticks, then 5 more for its climb. INFERRED (the
  code): bot 7's stop is `under_hold`.

No single cause: a crowd of five at one ladder, a climber fighting on
the rungs, a goal that moves under a plan from the floor, and the holds
chained behind each other. Not fixed. On the fix's `tdm` 145-288 the
foot still holds stall lines (seeds 182, 207, 216, 232).

### 3.13.43 mp_cassino's roof dent from off the node, 2026-12-02

Retail has no bots; measured on vcod-server only.

3.13.22 left the roof crossing's fall into the dent untraced. Found
again on master 292c2632e, release, `VCOD_BOT_THREADS=1`, `bot_match
UO=1 MAPS=mp_cassino GAMETYPE=tdm TICKS=1800 STALLS=1`, seeds 1 to 400
with a `REDRAW=1` control. Traced with a temporary per-tick print of the
follower (origin, velocity, ground, waypoint, the edge under way, the
avoided edges) and a dump of the server's graph round the dent; node
numbers below are that graph's. VERIFIED (the runs, the print):

- 115 of master's 126 `gated` windows, and all its 115 `stalled` ones,
  are by the dent: seeds 133, 168, 201, 235, 278 and 300, each window
  from the trench at 256 or the roof.
- Seeds 300, 168 and 133: the bot passes node 1411 (4938, -1393, 303)
  within `REACH` and crosses toward node 2356 (4991, -1440, 303). Seed
  300 passes it at (4935.3, -1383.0) at (40, -136) units/s and leaves
  the ground at (4954.3, -1406.2); seed 168 passes it at (4923.5,
  -1397.1) and leaves the ground at (4950.7, -1410.3). In the next tick
  the speed falls from about 160 to 60 against the roof's beams, and the
  body comes down in the dent at about (4949, -1419, 280).
- The UO bots gate's seed 17, vehicles on, does not reach the dent on
  this master: its bot crosses from 1411 to 2356 by (4945.7, -1390.4),
  north-east of where the others left the ground, and arrives; another
  loops on the trench's jump onto the step at 280 and gets out.
- The graph round it: 1411 has plain edges to 2356 and to 1412 (4895,
  -1433, 303) and a jump edge across the dent to 1868 (4944, -1433, 303);
  1412 and 1868, and 1868 and 2356, are joined by plain edges both
  ways. Three walked edges go round the dent's west and south sides.

Under UO's rules in a lib test over UO's world (the server's world,
`tdm` brushes unlinked), VERIFIED (the walks, the traces):

- A standing box traced a step down every 3 units from (4936, -1390,
  303): it finds no ground from x 4939 to 4951 at y -1411 to -1423, and
  out to x 4954 at y -1408. The edge's line from 1411 to 2356 crosses y
  -1408 at x 4954.9, a unit from that corner.
- The edge's walk from 1411 arrives. From 4 units aside of the node on
  the dent's side it drops in and gets out only by a jump; from 2 units
  either side and from 4 short of it, it arrives. The way back, 2356 to
  1411, is the level edge the walk out stands in for (`LEVEL`); its walk
  from 2356 drops in and jumps out.
- The walk on from seed 300's pass point at its pace arrives without a
  jump at scales 1, 0.9 and 0.875, its track 2 to 4 units south of the
  bot's; from seed 168's pass point the same walk drops in at 0.875 and
  not at 0.9. Which side of the corner a body passes turns on a few
  units, so the follower's walk on (`edge_holds`) does not see it.

The fix (`NavGraph::drop_shaky_walks`, a build pass after
`drop_shaky_jumps`): every walked edge (no jump, leap, crouched jump,
mantle or risky drop) whose ends lie within a step of each other, with a
gap in the floor within 4 units of its line (`SHAKY_ASIDE`; no ground a
step under a standing box at a probe every 8 units, `SHAKY_PROBE`, along
the line and 4 units either side of it), is walked again as a bot from
its foot, from 4 units either side of it and from 4 short of it, each
start settled and on the foot's floor. One whose walk comes off the
floor, falls no more than a step (`STEPSIZE`) and arrives only by a
jump, a pocket, is dropped where walked edges
other than itself reach its top in three or fewer (`ROUND_HOPS`); one
with no way round stays. `walks_round` now leaves the edge itself out,
which a jump edge never was. Both dent edges go
(`nav::build::tests::the_walks_past_cassinos_roof_dent_are_dropped_for_the_way_round`,
which also keeps them with no way round). VERIFIED (the test).

`nav_build` (release, the pass's own clock). "First cut" is the pass
without the step bound, as first measured; "dropped" is the pass as
kept. VERIFIED (the runs):

| Map | edges tried | first cut: gap and pocket | first cut: dropped | dropped | pass | build |
|---|---|---|---|---|---|---|
| mp_cassino (UO, `tdm`) | 51 463 | 17 | 9 | 7 | 0.62 s | 3.3 s |
| mp_carentan (1.1) | 69 977 | 11 | 6 | 0 | 0.18 s | 1.0 s |
| mp_ship (1.1) | 85 040 | 23 | 20 | 7 | 0.30 s | 3.0 s |

- mp_cassino's 7: the two dent edges, three by 3.13.17's pit ((814,
  -766, 88) to (813, -816, 88), and (872, -766, 111) and (864, -813,
  111) both ways), (1963, -2836, 120) to (2016, -2886, 133) and (4568,
  -1009, 303) to (4567, -1055, 303). Each walk that drops them falls 16
  to 16.5. The first cut's other two fell 36 and 25. VERIFIED (a
  temporary print).
- Without the gap probe the walks alone took 6.0, 2.3 and 2.5 s of the
  same builds. Counting any walk that comes off the floor and does not
  arrive without a jump, ledges included, reads 58, 28 and 259 edges
  (mp_ship's beams); not kept, as it reaches edges whose falls the
  follower's own rules handle. VERIFIED (the runs).

`bot_match` as above, master against the first cut, totals over seeds
1 to 400. "Dent" counts the windows that start or stand within (4850..5010,
-1470..-1280). VERIFIED (the runs):

| Build | gated | dent | dent seeds | stalled | kills | deaths | suicides |
|---|---|---|---|---|---|---|---|
| master | 126 | 115 | 6 | 115 | 5370 | 5398 | 7 |
| master, redrawn | 571 | 523 | 7 | 500 | 5274 | 5315 | 13 |
| first cut | 78 | 62 | 4 | 62 | 5431 | 5472 | 16 |
| first cut, redrawn | 408 | 299 | 8 | 299 | 5309 | 5351 | 10 |

- Every `stalled` window of all four runs is by the dent. The other
  `gated` windows (11 and 48 on master, 16 and 109 with the fix) are
  holds by the stall count's rule (`stalled` 0 in those seeds), in games
  the change moved: seeds 8 at (-353, -990), 78, 332 at (564, -1330).
  VERIFIED (the runs).
- The suicides of seeds 45, 77, 130 and 135 with the fix are a burning
  Panzer IV's blast (`panzeriv_turret_mp`, `MOD_EXPLOSIVE`, by the
  world), none a fall. VERIFIED (`VERBOSE=1`).
- The dent's windows fall 46% and 43%; the games that meet the dent do
  not (6 and 7 against 4 and 8).

The first cut on 1.1, master b7e6db33f against it merged (e9bb01666),
release, `VCOD_BOT_THREADS=1`, `STALLS=1`: `bot_match MAPS=mp_ship
GAMETYPE=tdm BOTS=10 TICKS=12000` on 3.13.40's three draws, `MAPS=
mp_carentan GAMETYPE=tdm TICKS=6000` seeds 1 to 32, and `ship_stalls`
on the odd seeds 1 to 1535 (`dm`, 6 bots, 4000 ticks). mp_ship's
`tdm` stalls rise in every draw. VERIFIED (the runs):

| Run | master: stalled, gated, kills, deaths, suicides | first cut: the same |
|---|---|---|
| mp_ship 1-72 | 2, 60, 12834, 12846, 12 | 155, 424, 12742, 12753, 11 |
| mp_ship 73-144 | 23, 204, 12825, 12840, 15 | 254, 412, 12749, 12769, 20 |
| mp_ship 1-72, redrawn | 124, 199, 12688, 12703, 15 | 198, 284, 12695, 12710, 15 |
| mp_carentan 1-32 | 3, 55, 4158, 4158, 0 | 3, 55, 4179, 4179, 0 |

`ship_stalls` reads stalled 162, falls 2, deaths 0, edges 3065 (by a
body 271) on master, 167, 2, 0, 3061 (275) on the first cut.

- No stall line stands within 150 units of a dropped edge. The new ones
  are at the hold ladders' feet (x 3264 to 3290, y -520 to -440 and 565
  to 637), the ladders at x 2250 to 2320, y 465 to 625, and the x 3808
  ladder: routes moved, not falls at an edge. VERIFIED (the runs).
- 13 of the 20 ship edges drop for a walk that falls 18 to 37 off a
  plate's edge and jumps back up (the deck plates at z 240 to 255 over
  the deck at 204, and the like); the other 7 fall 4.5 to 16. Seed 28's
  bot held about 19 s (145 `gated` ticks past the 12 s window) at
  (5653..5686, 445..473, 204), beside the plate the dropped edge (5735,
  448, 240) to (5696, 420, 255) crossed; master's seed 159 holds on the
  same plate at (5683, 445, 255). VERIFIED (the runs, a temporary
  print).

So the pass drops only pockets no deeper than a step. A deeper fall is a
ledge, which the follower's drop and jump rules already take, and its
edge was a way across a plate. VERIFIED (the runs) for the drops below;
INFERRED for why routes through the hold ladders grew.

The pass as kept, same runs, master b7e6db33f against it (8a32888c7).
VERIFIED (the runs):

| Run | master: stalled, gated, kills, deaths, suicides | kept: the same |
|---|---|---|
| mp_ship 1-72 | 2, 60, 12834, 12846, 12 | 2, 67, 12799, 12811, 12 |
| mp_ship 73-144 | 23, 204, 12825, 12840, 15 | 214, 383, 12763, 12777, 14 |
| mp_ship 1-72, redrawn | 124, 199, 12688, 12703, 15 | 124, 185, 12685, 12700, 15 |
| mp_ship 73-144, redrawn | 154, 382, 12755, 12780, 25 | 154, 360, 12752, 12779, 27 |
| mp_ship 145-216 | 183, 287, 12653, 12673, 20 | 172, 276, 12659, 12681, 22 |
| mp_cassino (UO) 1-400 | 170, 181, 5372, 5403, 11 | 51, 67, 5427, 5469, 16 |
| mp_cassino (UO) 1-400, redrawn | 476, 547, 5238, 5273, 11 | 311, 420, 5326, 5368, 10 |

`ship_stalls` reads 162, 2, 0, 3063 (274): master's stalls and falls,
2 fewer edges given up. mp_carentan drops no edge, so its graph is master's.
INFERRED (the code: the branch adds this pass only).

- mp_ship's 73-144 rise is seed 77: 139 of the 214 stalled windows, one
  bot at (3264, 635, -64), the hold ladder's foot where 3.13.42 left the
  crowd. Seeds 110 (6592..6641, -315..-266, 56), 124 (3379, 455, 352)
  and 138 (the x 3808 ladder) add the rest. None stands within 150 of
  a dropped edge. The other four draws sit within 11 of master's stalls.
  VERIFIED (the runs).
- mp_cassino's dent windows: 170 to 51, and 499 to 311 redrawn. Every
  `stalled` window of the kept runs is by the dent. VERIFIED (the runs).

Kept: the dent's windows fall in both draws, and mp_ship stalls as
master but in one draw, whose stalls are at the hold ladder. Left open,
traced on the first cut's seeds 61, 116 and 136 (VERIFIED, the print):

- The jump from node 973 (4896, -1384, 280) up to 1868 lands at (4907,
  -1404, 303); the bot passes 1868 within `REACH` from the north-west
  (seed 61 at (4929.9, -1422.2), 17.8 off) and turns for 2356, which
  takes it over the dent's south-east corner: off the ground at (4943.3,
  -1428.1) and into the dent. The walk of 1868 to 2356 from its node,
  from 4 either side and from 4 short arrives.
- The jump edge 1411 to 1868 across the dent, taken from rest on 1411,
  comes down in it; seed 116's bot did five times. `drop_shaky_jumps`
  keeps it: its walks from 2 either side and from 4 short land.
- 3.13.36's "brake" was not measured again here.

### 3.13.44 mp_overgrown's slope: whole keys off a turned view, held, 2026-12-02

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, master 65eac1b03.

Neither change measured here is on master. The whole keys (this
section) and the aside pass (3.13.44.1) were measured together and
held, because the census's stalls rose (3.13.44.3). The names below
that only the held code has are marked held. 3.13.44.4 and 3.13.44.5
trace the held code's two new stall spots, and 3.13.44.6 measures a
stuck respawn for CoD4 with and without it. That respawn is held too.

3.13.35 left mp_overgrown with 186 of the census's 276 stalled
bot-ticks, at (340..445, -4465..-4335) and (920..1005, -2310..-2280),
no jump or mantle edge near. On 65eac1b03, mp_overgrown's five
gametypes over seeds 1 to 12 (6 bots, 6000 ticks, `STALLS=1`) stall
142: `war` seed 6 105 and seed 7 1, `dom` seed 5 11 and seed 9 25,
`koth`, `sd` and `sab` none. `war` seed 6's and `dom` seed 9's samples
stand on one slope, (350..440, -4470..-4330, -250..-180); none at
(920..1005, -2310..-2280). VERIFIED (the runs).

**The slope.** Down a 10-unit grid over x 380..450, y -4440..-4360, the
floor rises east about one unit a unit across (z -234 at x 380 to -175
at x 450 on y -4440) and gently north, and its planes read normal z
0.70 to 0.79, a few 0.55 west of x 390. VERIFIED (point traces down
per point over the clip map). Graph nodes run up it, among them
(382, -4413, -221), (427, -4419, -181), (427, -4373, -172) and (428,
-4326, -165), joined by plain edges. VERIFIED (`nav_build GAME=cod4
NEAR=400,-4400,70 EDGES=1`). Both CoD1's proving walk under 1.5's rules
and 1.7's pmove (`Cod4Walk`) walk (427, -4419, -181) to (427, -4373)
from rest and arrive on the ground. VERIFIED (`walk_sliding`, both
steps).

**The trace.** `war` seed 6, slot 0, with a per-tick trace added to
`bot_match` for this (held), `TRACE=6:0:4300:5200` (origin, velocity, `pm_flags`, ground entity, mantle state and the
follower's waypoints each tick) and a temporary print of the brain's
cmd against the one sent. VERIFIED (the prints):

- From tick 4460 the bot runs up the slope, slides back below (343,
  -4367, -256), replans and climbs again, over and over until tick 4990.
  The mantle state in every line is the same leftover (`timer` 1433,
  `trans_index` 1) with no `PMF_MANTLE` (0x4) in `pm_flags`: no mantle
  runs. The stall lines' `trans_index` 1 to 4 are such leftovers.
- Tick 4561: on the ground at (427.9, -4416.3, -180.3), the waypoint
  (427, -4373, -172), view yaw 91.2. Tick 4562 at (427.9, -4410.1,
  -179.0), velocity (0, 123, 25): the brain's recall look turns the view
  to 78.1 and keys (127, -30), which run the body along the path's 91.3
  from that view. `to_cmd4` sends each key's sign, (127, -127): the body
  runs at 78.1 + 45 = 123.1, 32 degrees west of the path, down the
  slope's fall line side. By tick 4565 it is off the ground at (421.3,
  -4389.9, -180.0); by 4578 it lands at (319.9, -4298.3, -271.4), 90
  below.
- 1.7's pmove (`Cod4Walk`'s step, the clip map) from tick 4562's state
  for 12 ticks: the keys sent, (127, -127) at 78.1, leave the ground on
  the third tick and come down at (349, -4312, -245); (127, 0) at 91.3,
  (127, -127) at 46.3 and (127, 127) at 136.3, all running 91.3, keep
  the ground every tick on one track, to (427, -4298, -162). VERIFIED
  (the steps).

The cause: the shared brain holds a heading off its view with keys
mixed in any ratio (`full_keys`, `walk_turn`), CoD1's and CoD2's wires
carry them, and 1.7's carries only each key's sign (`move_mask`,
`cod4_lnxded` 0x8139601). A key mix off the view runs 45 degrees from
it whatever the mix. INFERRED (the code and the trace). On flat ground
the miss is a swerve; on a slope at the walkable limit with steeper
ground below, it is a slide off the graph's way.

**The whole keys (held).** A `BotView::whole_keys` flag (held), set by
CoD4's view only. Under it the walk's turning view (`Bot::walk_turn`), its recall look and its
careful look put the view a multiple of 45 degrees off the path's
heading, nearest the look each wanted, and send the whole keys that run
the heading from it (`walk::heading_keys`, held). The turning view takes the
nearest such view that is nearer the heading than the last, so it still
comes round. The fight's, the retreat's and the sidestep's mixes are
left as they were. CoD1, UO and CoD2 take the old keys unchanged
(`whole_keys` false). The held test
`whole_keys_run_the_path_under_a_turned_view` fails without the rule
(whole keys off the recall look) and passes with it. VERIFIED (the
test, run both ways).

Measured, master 65eac1b03 against the whole keys, 6 bots, `TICKS=6000`,
`STALLS=1`. The census is 21 stock maps by `war`, `sd`, `koth`, `sab`
and `dom` by seeds 1 to 12, 1260 matches an arm; mp_overgrown 13-36 is
its five gametypes again over seeds 13 to 36, 120 matches an arm. Slope
samples are stall samples within (300..460, -4530..-4290). VERIFIED (the
runs):

| Set | kills | suicides | stalled bot-ticks | matches stalled | slope samples |
|---|---|---|---|---|---|
| census, master | 58 960 | 426 | 440 | 14 | 6 |
| census, whole keys | 59 324 | 399 | 1 105 | 13 | 1 |
| mp_overgrown 13-36, master | 3 975 | 14 | 468 | 11 | 19 |
| mp_overgrown 13-36, whole keys | 4 122 | 17 | 165 | 4 | 5 |

Per gametype over the census, master → whole keys: `war` kills 16 573 →
16 994, stalled 271 → 820; `sd` 5 478 → 5 591, 63 → 11; `koth` 12 928 →
13 169, 40 → 151; `sab` 9 780 → 9 744, 0 → 0; `dom` 14 201 → 13 826,
66 → 123. VERIFIED (the runs).

- mp_overgrown in the census: master 142 (`war` 6 105, `dom` 9 25,
  `dom` 5 11, `war` 7 1), the whole keys 768 (`war` 8 730, `dom` 9 38).
  VERIFIED (the runs).
- The whole keys' `war` mp_overgrown seed 8 is not the slope. Traced (`TRACE`
  and the cmd print): at tick 1505 a bot at rest at (921, -2356, -160)
  after a fight starts an unstick spell (`Bot::pick_heading`, 15 ticks,
  keys (127, 0), view 76 the whole spell), runs north out from under the
  floor at -32 and up a switchback stair, (910..960, -2310..-2240) from -160 to a
  landing at -112, then (970..1010, -2230..-2310) up to -32. VERIFIED
  (the prints, point traces down per point). The floor at -32 spans
  (910..1010, -2420..-2320) and east at least to x 1372 on the bot's
  track; the graph holds no
  node on it, the stairs or the landing, the nearest (962, -2352, -160)
  and (1009, -2352, -160) under it. VERIFIED (`nav_build NEAR=`). The bot
  wanders over its waypoints 128 below until tick 6000. CoD1's walk from
  the stair's foot (935, -2310, -160) to the landing and from the landing
  down the upper flight arrives; from the node (962, -2304) it is
  blocked. VERIFIED (`walk_sliding`). This is 3.13.35's second spot,
  (920..1005, -2310..-2280, -160), the stair's foot. Why the flood never
  reaches the stair: 3.13.44.1.
- The whole keys' `koth` mp_carentan seed 8, 115: the step at (1056, 180) with
  `PMF_JUMPING` set, 3.13.35's. VERIFIED (the stall lines).
- The slope's leftover, `dom` seed 9 under the whole keys, 38: traced, the keys
  are (127, 0) on the path's heading every tick. The bot comes up from
  (343, -4318, -257) at 150 units/s, leaves the ground at the crest by
  (365, -4350, -235), overshoots the node (380, -4375, -217) south to
  (369, -4406, -237) and turns back; at tick 2443 it hangs off the
  ground at rest at (371, -4392, -232) for five ticks, a crease, before
  it slides down. VERIFIED (the prints). Not fixed.
- The slope's samples fall from 25 to 6 over the two sets, and kills
  rise 0.6% over the census and 3.7% over mp_overgrown 13-36. The
  census's stall rise is two matches, one a floor the graph does not
  hold and one a jump edge, as 3.13.31 found one match moving a gametype
  by hundreds. INFERRED (the runs, the traces). Measured again with the
  aside pass, the census's stalls rose further, and both were held
  (3.13.44.3).

#### 3.13.44.1 mp_overgrown's stair: a way narrower than the pitch

**The stair.** The room under mp_overgrown's floor at -32 opens north
through a door with jambs at x 904 and about 964, at y -2326. The lower
flight runs x 912..960 from y -2294 at -160 up to a landing at -112 (x
912..1016, y -2246..-2198). The upper flight runs x 968..1016 back south
to -32 at y -2318. The floor at -32 spans x 912..1024 south of y -2318.
VERIFIED (point traces down and across per point over the clip map).
A body's centre fits the door only within x 919..949. The pitch is 48,
so the column centres are at x 912 and 960, both outside that band.
A body set at (912, -2352) does not settle. The walks from the nodes
(962, -2352, -160) to (960, -2304) and from (1009, -2352, -160) to
(1008, -2304) are blocked. VERIFIED (`settle` and `walk_sliding`, both
moves).

The flood's walk always aims at the next column's centre (2.2) and
arrives within `ARRIVE` (8) of it. A door or a flight narrower than the
pitch with no column centre inside its open band is therefore never
walked, and every floor behind it is missing from the graph. INFERRED
(the code, `NavGraph::step`).

On master the graph still holds no node on the stair, the landing or
the floor at -32. VERIFIED (`nav_build NEAR=`, 3.13.44).

**The aside pass (held).** `NavGraph::step_aside` (held) walks again when the run at a
column's centre is blocked and the column holds no node on the walker's
floor. It aims a quarter or three eighths of a pitch to either side of
the centre, across the way. An aim within a pitch of another node on
that floor is skipped, and only a rest inside the column counts. It runs
in a pass of its own, `link_aside` (held), after the flood and the mantle
rounds. That pass then floods on, with the aside walks on, from the
nodes it adds, and the mantle rounds run again if it added any. A rest
beside the centre never links to a node another walk put in the column.
In the flood itself, the aside walks took columns before the centre
walks reached them, and mp_chateau's spawn at (-55, 1179) lost its way
back to the rest. INFERRED (the code). VERIFIED (the spawn counts below).

The held test `the_flood_goes_up_a_corridor_no_centre_fits` builds a
44-wide corridor between x 58 and 102, whose band holds no centre of
the 48 pitch. It fails without the pass (no node past the corridor) and
passes with it (more than 100 nodes past it, and the start and the far
room in one component). VERIFIED (the test, run both ways). With the
pass, mp_overgrown's graph holds the flights, the landing and the floor,
among them (953, -2255, -112), (1008, -2244, -88), (1008, -2303, -32),
(960, -2298, -32) and (919, -2352, -32). VERIFIED (`nav_build
NEAR=`).

**The graphs.** `nav_build` without and with the pass, release, over the
21 CoD4 census maps, 12 1.1 maps and 4 UO maps. VERIFIED (the runs):

| Set | nodes | build ms |
|---|---|---|
| CoD4 | 183 369 → 185 147 (+1.0%) | 34 203 → 38 362 (+12%) |
| 1.1 | 150 296 → 151 439 (+0.8%) | 14 400 → 14 361 |
| UO | 162 634 → 163 248 (+0.4%) | 13 440 → 14 884 (+11%) |

mp_overgrown goes from 9 643 to 9 768 nodes. Spawns in one component
rise on 1.1's mp_rocket (148 → 153 of 153) and mp_powcamp (157 → 159 of
161) and change on no other map. VERIFIED (the runs). The build times
vary by about 10% run to run on this host. INFERRED (repeat runs).

#### 3.13.44.2 The whole keys' census rise, traced

The whole keys alone (3.13.44's first census, before 3.13.44.1) moved
`koth` from 40 to 151 stalled bot-ticks and `dom` from 66 to 123. The
largest new matches are traced here with `bot_match`'s `TRACE` and a
temporary print of the brain's cmd against the one sent, on the whole
keys' build. VERIFIED (the prints), unless a bullet says otherwise.

- `koth` mp_carentan seed 8, 115, reproduced alone. The bot runs the
  mantle edge (1055, 162, 27) → (1056, 155, 68), a rise of 41 whose top
  lies 7 across from its foot, and also the edge (1022, 126, 27) →
  (1056, 127, 68). The keys are (127, 0) every tick, with the mantle look
  on. The view's yaw flips between about 0 and 180 as the aim crosses the
  top. A forward-only key goes out the same with or without the whole
  keys, so they do not cause this stall. The match reaches the edge only
  because its flow moved. INFERRED (the keys, the code).
- `dom` mp_pipeline seed 8, 39, reproduced alone. A bot holds on a jump's
  foot with keys (0, 0). Then a jump's kept view (yaw 63.7, with the
  waypoint at -11 degrees) pins it on a wall at (-77.6, 3267.8, 32.1).
  The keys are whole, zero, or forward-only brakes such as 38 and 24.
  1.7's wire sends a brake as its sign at full speed. That loss is the
  same on master, and the whole keys do not touch the brake. INFERRED
  (the keys, the code).
- `dom` mp_broadcast seed 4, 39 in the census, stalls 0 when run alone
  (`JOBS=1`, one seed). It is not traced.

No jump-only or `dom`-only key path sends a mix the whole keys change.
The rises are matches whose flow moved onto spots where master sends the
same keys: the mantle top's aim, the jump foot's hold and the brake's
sign. INFERRED (the traces and the code). The mantle top's aim is open
as a follow-up.

#### 3.13.44.3 Measured with the aside pass, held

Master 2680d2f9c against the held code at 483e66453, which carries the
whole keys and the aside pass (3.13.44.1). The sets and the settings are
3.13.44's. Master's census stalls 302 here against 440 on 65eac1b03,
because master moved between the two runs. Slope samples are stall
samples within (300..460, -4530..-4290). VERIFIED (the runs):

| Set | kills | suicides | stalled bot-ticks | matches stalled | slope samples |
|---|---|---|---|---|---|
| census, master | 58 983 | 432 | 302 | 9 | 1 |
| census, held | 59 500 | 365 | 2 790 | 26 | 8 |
| mp_overgrown 13-36, master | 3 959 | 11 | 870 | 16 | 39 |
| mp_overgrown 13-36, held | 4 047 | 15 | 241 | 9 | 6 |

Per gametype over the census, master → held. VERIFIED (the runs):

| Gametype | kills | stalled bot-ticks |
|---|---|---|
| `war` | 16 483 → 16 740 | 165 → 25 |
| `sd` | 5 483 → 5 630 | 63 → 189 |
| `koth` | 12 914 → 13 383 | 32 → 1 325 |
| `sab` | 9 866 → 9 857 | 34 → 992 |
| `dom` | 14 237 → 13 890 | 8 → 259 |

- No stall sample on either build falls on mp_overgrown's stair
  (880..1040, -2470..-2180). mp_overgrown stalls 15 → 243 in the
  census and 870 → 241 over seeds 13 to 36. VERIFIED (the runs).
- `koth` mp_strike seed 10 (1 135) and `sab` mp_strike seed 11 (711)
  are 1 846 of the held code's 2 790, both at one spot. Traced (`koth`
  seed 10, slot 2): the bot runs south from (-1771, -858, 17) toward
  the waypoint (-1824, -915, 44). By tick 4263 it is off the ground at
  (-1768, -915, 23), and from tick 4277 it rests off the ground at
  (-1763.1, -905.7, 22.0) to the match's end. VERIFIED (the prints). A
  box traced down from there meets a plane with normal (0.84, -0.43,
  0.32) at fraction 0. Rays down around it meet the floor at 7 and the
  same plane at 11 to 40. VERIFIED (traces over the clip map). From rest
  there, 1.7's pmove (`Cod4Walk`) does not move the body in 20 ticks:
  forward at yaw 0, 90, 180 or 270, or forward with a jump at 45 or 225.
  The velocity stays 0, off the ground. VERIFIED (the steps). Master's
  graph and the held code's are the same within 160 of the spot. VERIFIED
  (`nav_build NEAR=`). Master's census never reached it. The match's
  flow moved onto a hold that is in master's pmove and clip too.
  INFERRED (the runs). Whether retail 1.7 holds a body there is not
  measured.
- mp_bloc stalls 382 bot-ticks in 10 of the held code's matches,
  against 90 in 1 on master. Ten of its samples lie at (1080..1155,
  -7130..-6900), on a floor at 144 or a top at 186 that the graph joins
  by mantle edges. Master has none there. VERIFIED (the stall lines).
  Nearby, the aside pass adds the edge (1055, -6962, 144) → (1023,
  -6919, 112) down to a node beside its column's centre. The mantle edges there are unchanged. VERIFIED
  (`nav_build NEAR= EDGES=1`, both builds). Not traced further.
- CoD1's `tdm` on mp_carentan and mp_harbor, seeds 1 to 8, 12 000
  ticks, master against the held code: kills 2 316 → 2 318, stalled 0 → 0,
  suicides 0 → 0. VERIFIED (the runs).

The census's stall sum rises from 302 to 2 790 while `war`'s falls and
mp_overgrown 13-36's falls from 870 to 241. Of the 2 790, 1 846 are the
mp_strike hold at one spot, and 382 are mp_bloc's. VERIFIED (the runs).
A bot change merges only when the stalls fall, so the whole keys and
the aside pass are held off master. The mp_strike hold is traced in
3.13.44.4 and mp_bloc's stalls in 3.13.44.5.

#### 3.13.44.4 mp_strike's crease: retail's hold, and the way out without cheats

**The spot.** The crease at (-1763.1, -905.7, 22.0) lies between a
piece of rubble's steep face, with normal (0.844, -0.430, 0.319), and a
slanted plank's vertical west face, with normal (-0.891, 0.454, 0). The
floor under it is at 7. The gap is narrower than the 30-wide capsule.
VERIFIED (traces over the clip map). The traced bot (3.13.44.3) comes
to rest there off the ground at (-1763.0786, -905.7203, 22.0177), with
velocity 0, and stays to the match's end. VERIFIED (the prints).

**Retail holds it too.** I ran retail 1.7's `cod4_lnxded` on loopback
inside `unshare -rn`, with a probe gametype that adds one test client.
Under gdb, a breakpoint at 0x80bd227 reads each `logPrint` line, and a
breakpoint at 0x8175460 rewrites the test client's cmd before
`ClientThink`. The cmd pointer is at esp+4 and the client number is in
ebx. The script's `PROBE keys` lines set the buttons (+4), clear the
angles (+8) and set the forward and right moves (+0x16, +0x17). Its
`PROBE place` lines write the origin and zero the velocity at the
client's playerstate: the pointer at 0x836f6c0, plus 0x3184 a client,
origin +0x1c, velocity +0x28. VERIFIED (the run: the script reads back
the origin it placed). That the pointer is the level's client array is
INFERRED. Placed exactly at the bot's rest, the body stays at
(-1763.08, -905.72, 22.0177) off the ground for 20 frames under forward
at yaw 63, 90, 215 and 243, and for 10 frames with no keys. Placed
0.0126 higher at (-1763.07, -905.713, 22.0303), forward at yaw 63 slides
it out along the crease to (-1757.22, -894.22, 22.03) in 20 frames.
VERIFIED (the run). vcod's pmove from the same starts gives the same
results to about four digits. The same holds for three other runs from
the 22.0303 rest: forward at 63 out to (-1748.99, -878.03, 17.13),
forward at 243 to the south-west end (-1770.88, -921.02, 22.07), and
the path's yaw 227 from (-1770.9, -860.4, 17.1) to (-1770.88, -1025.49,
7.125). VERIFIED (the runs on both). The hold is retail's, not a pmove
or clip gap in vcod.

**The way out.** A body held off the ground for 100 ticks
(`Bot::wedged`, mp_hurtgen's crease in section 3) asks for `kill`. 1.7's
`kill` wants `sv_cheats` (`Cod4Level::kill_command`, `Cmd_Kill_f`'s
`CheatsOk`, whose strings are in `cod4_lnxded`). The census runs without
cheats, so every CoD4 wedge stayed to the end of its match. VERIFIED
(the code, and the trace: the bot stayed past 100 ticks held). Without cheats,
a held player still has the team menu. The stock `menuSpectator`
(`maps/mp/gametypes/_globallogic.gsc`) calls `suicide()` on a living
player, and `menuAllies` and `menuAxis` set the team and open the class
menu (`beginClassChoice`). VERIFIED (the script, from `common_mp.ff`).
The menu thread waits on one `menuresponse` at a time, so a second `mr`
in the same frame is lost. VERIFIED (the test below: with both answers
in one frame, the bot stayed a spectator for the 700 ticks left).

`BotWorld::respawn` turns the brain's `kill` into these commands. The
kill carries its reason (`Respawn`): stuck (`Bot::wedged`, held or
stranded) or dry (nothing left to fire). CoD1 and CoD2 send `kill`, and
so does CoD4 under `sv_cheats`. Without cheats, a stuck CoD4 bot sends
the team menu's `spectator` and keeps its team (`Cod4Bots::rejoin`).
`take_orders` sends the team's answer once the level has the bot
spectating, and the class menu the script then opens is answered as at
a join. A dry bot's `kill` still goes out and is refused, as on master.
`sd` keeps no stuck respawn (`one_life`). With the dry respawn through
the menu too, master's `war` census arm went from 98 suicides to 173
and from 16 616 deaths to 16 738, with kills 16 518 → 16 565 and
stalls 165 → 165. VERIFIED (the runs). So only the stuck respawn
takes the menu.

The test `cod4_bot_held_in_a_crease_respawns_without_cheats` (mp_strike
`war`, no cheats) places a bot at the rest above. With the change it is
back in play on its own team 103 ticks later. Without it the bot is
still in the crease 800 ticks later, and the test fails. VERIFIED (the
test, run both ways).

**Why the held code reached it.** With the whole keys and the aside
pass both off, the held build's `koth` mp_strike seed 10 digest equals
master's. With only one of them off, the match has 0 stalls. VERIFIED
(the runs, `VC_WHOLE=0` and `VC_ASIDE=0` on a scratch build). Both
together move the match's flow onto a spot that master's graph and
pmove hold too. INFERRED (the runs).

#### 3.13.44.5 mp_bloc's stalls with the aside pass, traced

mp_bloc, all five census gametypes, seeds 1 to 12, on the held code
with the `respawn` change: 378 stalled bot-ticks. `sd` seeds 4, 5 and 11
give 147 and `dom` seed 9 gives 121. The same `sd` seeds stall 0 with
the aside pass off and 3 with the whole keys off. VERIFIED (the runs).
Neither spot is an aside edge a CoD4 body cannot walk. The aside pass
moves routes onto two spots that are in master's graph too. VERIFIED
(`nav_build NEAR= EDGES=1`, both builds, and the traces).

- The pit. A U of thin walls with tops at 186 rings a pit whose floor
  is at 8, around (1070..1140, -6980..-7100). VERIFIED (point traces
  down every 10 units). The graph has nodes on the wall tops, among
  them (1152, -7100, 186), (1105, -7104, 186) and (1056, -7009, 186),
  and mantle edges across the pit. They are the same with the pass on
  and off. The pass adds the stair (1060, -6864, 56) → (1023, -6919, 112)
  → (1055, -6962, 144), a shorter way out past the U. VERIFIED (the
  graphs). On `sd` seed 5 (slot 1, ticks 3300 to 3720), the bot runs
  from (1148.6, -7099.6, 186.1) toward (1056, -7009, 186). It falls off
  the top at (1111, -7062), mantles onto the west wall at (1073, -7028,
  186), and falls off again at (1053, -7064). It loops like this for
  the 12 s window. VERIFIED (the prints).
- The kerb. On `dom` seed 9 (slot 5, ticks 1900 to 2100), the bot
  stands at (663.0, -5310.7, 39.1), 3 across from the node (666, -5310,
  24) and 15 above it, on a kerb. The next edge drops to (724, -5376,
  -24). The node and its edges are the same with the pass on and off.
  The pass adds pool-rim nodes at y -5337, whose mantles land on the
  ledge at y -5315. VERIFIED (the graphs). The keys stay (0, 0) for
  40-tick spells. A node before a drop counts as reached only within
  `DROP_PASS` (8) of its height. INFERRED (the code, follower.rs).

The aside pass stays held. Both spots are open.

#### 3.13.44.6 Measured with the stuck respawn, held

Master d8af30042 (its baseline) against two builds on it. The first
adds the stuck respawn of 3.13.44.4 alone. The second adds it to the
held code (the whole keys and the aside pass). The census is
`cod4census` (21 maps, five gametypes, seeds 1 to 12, 6 bots, 6000
ticks, `VCOD_BOT_THREADS=1`, `STALLS=1`). VERIFIED (the runs,
`tmp/mg/compare.sh`):

| Gametype | master stalled | respawn stalled | held + respawn stalled | master kills / deaths | held + respawn kills / deaths |
|---|---|---|---|---|---|
| `war` | 165 | 165 | 2 | 16 518 / 16 616 | 16 711 / 16 790 |
| `sd` | 63 | 63 | 189 | 5 480 / 5 524 | 5 624 / 5 656 |
| `koth` | 32 | 32 | 186 | 12 931 / 13 044 | 13 398 / 13 499 |
| `sab` | 34 | 34 | 281 | 9 863 / 9 958 | 9 853 / 9 945 |
| `dom` | 78 | 78 | 259 | 14 206 / 14 292 | 13 885 / 13 953 |
| total | 372 | 372 | 917 | 58 998 / 59 434 | 59 471 / 59 843 |

The respawn alone gives kills 59 006 and deaths 59 443 (one more stuck
respawn in `war`). Gated and falls are 0 in every arm. Suicides are 436
on master, 437 with the respawn and 372 with the held code. VERIFIED
(the runs). No mp_strike sample is left in the held code's census.
mp_bloc stalls 110 in `koth` and 147 in `sd` (3.13.44.5), and
mp_pipeline `sab` seed 3 stalls 177. VERIFIED (the stall lines).

mp_overgrown's five gametypes over seeds 13 to 36, the same settings,
and CoD1 1.1 `tdm` on mp_carentan and mp_harbor, seeds 1 to 8, 10 bots,
12 000 ticks. Neither is a set of `tmp/mg/measure.sh`, so they ran
through `bot_match` alone. VERIFIED (the runs):

| Set | arm | stalled | kills | deaths | suicides |
|---|---|---|---|---|---|
| mp_overgrown 13-36 | master | 817 | 3 973 | 3 985 | 12 |
| mp_overgrown 13-36 | respawn | 817 | 3 973 | 3 985 | 12 |
| mp_overgrown 13-36 | held + respawn | 220 | 4 025 | 4 040 | 15 |
| CoD1 `tdm` | master | 2 | 2 989 | 2 989 | 0 |
| CoD1 `tdm` | respawn | 2 | 2 989 | 2 989 | 0 |
| CoD1 `tdm` | held + respawn | 0 | 2 936 | 2 936 | 0 |

`nav_build` over the stock maps, without and with the aside pass: 1.1's
12 maps go from 150 296 to 151 439 nodes. UO's 35 go from 835 069 to
841 010. More spawns share one component on 1.1's mp_powcamp (157 →
159) and mp_rocket (148 → 153), and on UO's mp_arnhem (243 → 260),
mp_berlin (202 → 203), mp_depot (156 → 158), mp_kursk (261 → 270),
mp_peaks (87 → 89), mp_powcamp (157 → 159), mp_rocket (148 → 153),
mp_sicily (236 → 239), mp_uo_dawnville (189 → 190) and mp_uo_powcamp
(226 → 230). No map loses any. VERIFIED (the runs).

A bot change merges only when the census's stalls fall, its falls do
not rise and its deaths do not outrun its kills. The respawn alone
leaves the stalls at 372, because no master match reaches a CoD4 wedge
that its stall window counts. The held code with it raises them to 917.
VERIFIED (the comparisons). So the stuck respawn is held with the whole
keys and the aside pass. Its names (`BotWorld::respawn`, `Respawn`,
`Cod4Bots::rejoin`, `take_orders` on CoD4) are held.

3.13.78 measures the respawn again, with a census match that reaches
mp_strike's crease, and holds it again.

### 3.13.45 Push-off flights back on the rungs: a body or the aim, 2026-12-03

Retail has no bots; measured on vcod-server only, release, 1.1, master
8dd46c22b. 3.13.40 left the push-off flights that come back onto the
rungs with no body in the way. Traced with a temporary per-tick print of
the bot's origin, velocity, keys, view, `push_off`, `pushed_off`, enemy
and the bodies within 120, a print of each `Pmove` step the server ran on
its cmds, and `push_off`'s copy run again from the same playerstate,
frame by frame. The sample: `tdm` mp_ship 10 bots 12 000 ticks seeds 1-40
and `ship_stalls` seeds 1-479 odd, 902 push-offs. VERIFIED (the prints):

- Where nothing touches the flight, it is the copy's: 787 of 821 such
  flights land where the copy lands, to the unit, on the same tick. The
  split cmds on the rungs (`nav::tick_times`) part the two by about a
  unit: the 500 ms jump cooldown can refuse the tick's first cmd, and the
  jump goes on the second. `tdm` seed 12, bot 1 at 283 950 ms: (3274.5,
  565.4, -33.4) after the jump tick against the copy's (3273.5, 565.3,
  -31.6), both landing at (3253, 565, -64). The brake flies as the
  copy's.
- 16 flights came back onto the rungs, 14 in `tdm` and 2 in
  `ship_stalls`, each 7 ticks after the jump, when the re-grab lock
  (`pm_ladderJumpTime`, 300 ms) has lifted and the air's 30-unit ladder
  trace along the view, which the brake keeps facing the rungs, reaches
  them.
- 12 of the 16 ran into a body. Most stood in the flight, and the jump
  tick's velocity already reads clipped off the copy's: `tdm` seed 5,
  bot 3 at (3808, 75, 307), (98, -54) against (128, 0), with bot 9 at
  (3823, 101, 304). Two walked into it: `tdm` seed 33, bot 2 at (3369,
  -392, 72), stopped at x 3392 by bot 4 walking west to (3422, -389,
  56).
- 4 were turned by the aim. With an enemy in sight `Bot::engage` took the
  view and the keys on the jump tick and through the brake, and the jump
  reflects off the view (cod11-mantle.md, "Off a ladder"), so it went
  along the face. `tdm` seed 12, bot 1 at the hold ladder's foot (3280,
  589, -50), view yaw 260 against the push-off's 0, keys right 127: the
  flight ran at (-24, -126) along the face and grabbed the rungs at
  (3280, 563, -30). Two of the four (seeds 12 and 34) had no body within
  69 of the flight.
- 64 of `tdm`'s 572 push-offs flew under the aim; in 34 of them the jump
  tick's velocity was off the copy's.

INFERRED (the prints): no flight came back onto the rungs on its own.
3.13.40's latch counted the ticks it held a push-off off, and at the hold
ladder's foot those are the crowd's bodies (3.13.42) and the fights.

Two fixes were measured, each with a test of the jump tick after ten
ticks of fighting on the rungs, where master sent forward 127, up -127
and the fight's aim. VERIFIED (the first fix's test, run both ways; the
second's makes the same first assertion):

- **The flight owned**: from the jump to the landing (`Bot::pushed_off`)
  the fight neither aims nor sets the keys, nor does a frag near; the
  push-off flies on what `push_off` proved.
- **The jump owned**: only the jump tick faces the rungs against the
  fight; through the brake the fight keeps the view and the brake's keys
  are turned under it (`rekey`), the same pace toward the rungs.

Measured, master against both over the same draws, `VCOD_BOT_THREADS=1`.
`ship_stalls` is 3.12's set (seeds 1-1535 odd): stalled / falls /
deaths, edges given up (by a body). `tdm` is `bot_match` mp_ship 10 bots
12 000 ticks `STALLS=1`: stalled, gated, kills, edges given up (by a
body). `carentan` and `arnhem` are `bot_match` `tdm` 10 bots 6 000 ticks
seeds 1-32 on mp_carentan (1.1) and mp_arnhem (UO). The master rows read
3.13.42's last fix rows to the count. VERIFIED (the runs):

| Set | master 8dd46c22b | flight owned | jump owned |
|---|---|---|---|
| `ship_stalls` | 162 / 2 / 0, 3 065 (271) | the same | the same |
| `tdm` 1-72 | 2, 60, 12 834, 28 109 (6 262) | 199, 489, 12 782, 27 914 (6 190) | 593, 796, 12 778, 27 896 (6 096) |
| `tdm` 73-144 | 23, 204, 12 825, 26 849 (5 920) | 74, 250, 12 735, 27 192 (5 944) | 54, 176, 12 737, 27 398 (5 936) |
| `tdm` 1-72 redrawn | 124, 199, 12 688, 27 543 (6 414) | 110, 199, 12 713, 27 696 (5 971) | 154, 353, 12 768, 27 336 (5 967) |
| `tdm`, the three | 149, 463, 38 347 | 383, 938, 38 230 | 801, 1 325, 38 283 |
| `carentan` | 3, 55, 4 158, 8 186 (2 314) | the same | the same |
| `arnhem` | 99, 101, 2 952, 7 612 (1 823) | the same | the same |

- VERIFIED (the runs): `ship_stalls` plays with fire off, so no bot
  fights and every build reads the same; `carentan` and `arnhem` read
  the same to every count. On `tdm` 50 to 57 of each draw's 72 matches
  play otherwise with either fix. The `tdm` suicides, falls among them,
  read 42 on master, 48 with the flight owned and 47 with the jump owned.
- VERIFIED (the runs, `STALLS=1`): the stalls either fix adds stand at
  the hold ladder's foot (the flight owned: seeds 62, 71 and 79, climbers
  on the rungs at (3280, ±(436..577), -61..-39) with the head waypoint;
  the jump owned: seeds 37 and 71, on the floor at (3257..3311, 613..682,
  -64)), at the ladder at (3469, 340) (seeds 1 and 19) and in the hull
  crease at (2189..2317, -293..-486, -64..-41) (seeds 50 and 54). Not
  traced.
- Neither kept: the `tdm` stalls rise over master on the three draws (149
  to 383 and 801) and so do the suicides. INFERRED (the counts): the
  fights' push-offs move most matches, and the stalls a few of them add
  outweigh the four flights a sample of 40 sent back onto the rungs.

Left open: the flights a body sends back onto the rungs, standing or
walking into them; 3.13.40 clipped the standing ones in `push_off`, and
that raised the stalls too. The crowd at the hold ladder's foot (3.13.42)
is still where most `tdm` stalls stand.

### 3.13.46 mp_cassino's road, hill and ditch under a tank, traced, not fixed, 2026-12-03

Retail has no bots; measured on vcod-server only.

3.13.30 and 3.13.36 left three of mp_cassino's tank spots open: a route
that scrapes a bend by (1840..1930, -2250..-2320), the raised road's
south bend at (2352, -2210), and a hull standing dead on the raised
ground by (1350, -1030). Measured again on master f18965a09, release,
`bot_match UO=1 MAPS=mp_cassino GAMETYPE=tdm TICKS=1800 STALLS=1`,
`VCOD_BOT_THREADS=1`, seeds 1 to 400 each with its `REDRAW=1` control,
with a temporary print of each driver's contact clock reaching 5 s
(`LEAVE_CONTACT_MS`) and the keys in it, of each back-off, and, for the
traced seeds, a per-tick print of the hull, keys, contact clock, the
route's next node, the look-ahead node and each plan's nodes, and of
each probe strike in `Physics::collide` (the probe, the normal, the
box's end, the hull's pose). A temporary dump read the ground (a point
trace down from z 400 under mask 0x201, then up from where it stopped)
every 6 to 8 units over the three spots, and each graph node's three
fits (`HullSize::radii`). Seeds are `bot_match`'s, ticks the level's.

All three spots still hold contact clocks, though none of the tickets'
own seeds plays its game again. VERIFIED (the print):

- 35 clocks reach 5 s over the 800 games: 13 plain, 22 redrawn. 21 have
  a turn in place in them, 8 forward keys only, 6 neither.
- 6 stand on the raised road (x 2250..2460, y -1880..-2420), 3 on the
  raised ground (x 1250..1620, y -1160..-860), 3 by the ditch
  (x 1740..1980, y -2560..-2180).

**The road is a corridor between two buildings.** VERIFIED (the dump):

- A building's face at x 2269 from y -1976 to -2132, a wall at x 2458
  from y -1948 to -2099, and the next building's corner face from
  (2448, -2168) to (2418, -2216), x 2408 and on south of it. Between them
  a rubble bump stands 10 to 15 over the road at (2298..2370,
  -2012..-2108).
- The graph's nodes along x 2352 have room for the hull's full half
  width (70) from y -1969 to -2118, the hard fit only (52.5) from -2165
  to -2307. Those along x 2304 fit nowhere north of y -2213. No node
  has room for the half length (136).

Two of the road's clocks traced. VERIFIED (the print):

- Seed 346, bot 1: the route runs down x 2352 and turns south-west at
  (2351, -2210) to (2304, -2256), (2303, -2302), (2351, -2351). At 179
  to 196 units/s, yaw -93.8, the hull holds x 2344 to 2365: it does not
  cut the bend. Contact from tick 1356 at (2350, -2023, 70) on the bump,
  the probes striking the face at x 2269 (normal +x), then the building
  at x 2408 (normal -x) and a parked tank (entity 186, normal (0.90,
  0.42, 0)) standing in the corridor's south-west mouth. The hull grinds
  at y -2156 to -2200 on forward keys, backs off at tick 1405, and the
  clock reaches 5 s at tick 1455.
- Seed 246, bot 4: at tick 1391 a goal at (1015, -48) routes the hull,
  at (2340, -2157) and yaw -95, back north up the road, and from tick
  1406 a roam leaves west through (2304, -2209) for (2111, -2165).
  Turning in place, the back-left probe (3) strikes the wall at x 2458
  from tick 1407; after a back-off to (2352, -2104) the turn strikes
  again, to 5 s at tick 1506.
- 3.13.36's "ahead" sets off behind when no route ahead reaches the goal,
  and shuts out only the nodes behind the hull, so a route that leaves
  sideways is planned whatever the room. INFERRED (the code).

So the raised road's hull strikes its sides on the route's own line:
the look-ahead does not take it off the road. INFERRED (the print).

**The raised ground is a hill under a building's overhang.** The hill
rises from z 23 by the route at (1438, -1053) to z 50 at (1346..1410,
-920..-952), smooth, no step. West and north of it the building's upper
storey reaches out over it: a trace down from z 400 meets its roof at
z 272 over (1250..1346, -872..-1000), and a ledge's top at z 136 over
(1362..1378, -888..-920). The route's nodes on the hill fit hard and
wide: the fit's box, 18 to 66 over the node, ends under the overhang. VERIFIED (the
dump).

- Seed 140, bot 1: the route climbs the hill along x 1391, (1344, -1104,
  20), (1391, -1055, 33), (1392, -1008, 39), (1393, -962, 46). From
  (1137, -1219), yaw 15, at 200 units/s, the hull steers at the
  look-ahead (1393, -962) from tick 342 and climbs the hill's west slope
  60 west of the route. Contact from tick 363 at (1327, -1037, 38),
  pitch -14, roll 9.7, yaw 66; a fight holds its keys at 0 from tick 366.
  On every think from then on probe 2 (front left) strikes the overhang's
  underside, normal (0, 0, -1), the box's end at (1331..1334,
  -926..-930, 118), its top 128. The hull stands at speed 0, yaw 66.4,
  until the clock reaches 5 s at tick 462. VERIFIED (the print).
- Seed 123, bot 5: a back-off steered right at tick 474 arcs the hull
  from (1456, -1098, 1) up the hill to (1400, -1027, 38). Its back probes
  (4, 5) strike the same underside, the box's end at (1327..1361,
  -936..-951, 118), and a sloped one, normal (0.89, 0, -0.45), at (1307,
  -1016, 108). Under a fight's hold the hull slides west at up to 20
  units/s and reaches 5 s at tick 592. VERIFIED (the print).
- Seed 272 redrawn, bot 3: probe 5 strikes the underside at (1305..1308,
  -958, 118) from a hull at (1373..1377, -1021..-1025, 40), pitch 16,
  roll -9.5, yaw -65.3, speed 0 from tick 1336 to its 5 s at tick 1408.
  VERIFIED (the print).
- The Panzer IV's `suspensionTravel` is 7, `stepsize` 42,
  `collisionFrontDist` 105, `collisionBackDist` 112, its box 70 to a
  side (`vehicles/panzerIV_mp` in `pakuo07.pk3`). VERIFIED (the asset).
- A probe is the box (-24, -24, -1)..(24, 24, 10) swept from 7 over the
  origin to 105 ahead or 112 behind and 46 to a side, lifted 44 (2 plus
  `stepsize`) along the hull's up axis (`physics::collide`, the port of
  0x827ab, coduo-vehicles.md 12). Level, its top reaches 61 over the
  origin; pitched 15 degrees, 105 forward, about 87. INFERRED (the
  port, the numbers).
- On a strike `collide` puts back the committed pose and velocity and
  sets a push along the normal, `(n.x, n.y, 0.5 n.z)`. Under an underside
  the push points down, with no part across, and from rest no key's
  first step clears the probe, so the hull never gains speed: it stands
  dead under every key, as 3.13.36's seed 130 redrawn did. `collide` is
  the port of 0x827ab, so retail's hull would stand the same way.
  INFERRED (the port; no retail capture on this spot).

**By the ditch the hull meets an embankment and a building.** A ditch at
z -8 runs at x 1866..1932 with a 9-unit step on its west side; west of
it the ground is flat at z 1 to x 1812, then an embankment rises to z 25
to 29 at x 1764..1776, and a building stands west of x 1752. VERIFIED
(the dump).

- Seed 213 redrawn, bot 0: after a back-off, keyed forward and left at
  up to 191 units/s, the hull swings from yaw 83 to 132 and runs nose
  first into the embankment at (1819, -2338, 29). Probe 2 strikes it at (1750..1757,
  -2302, 76), normals (0.85, 0, 0.53) and (0.34, -0.91, 0.22), steeper
  than the probe climbs (0.7). The roam runs out at tick 1287, and the
  next roam's plan finds no route on every tick after (no fitting
  neighbour of the nearest node), so the driver idles in contact, keys
  0, to 5 s at tick 1373. VERIFIED (the print).
- Seed 95, bot 1: the hull turns in place at (1847, -2451) from yaw -99
  to -73 toward a waypoint at (2056, -2448); its back-left probe strikes
  the building's face at x 1760 (the box's end at x 1784, normal +x).
  A back-off at tick 1307 makes about 20 units, and the clock reaches 5
  s at tick 1355. VERIFIED (the print).

None of the traced clocks comes from the look-ahead cutting a bend on
the road or by the ditch; one hull (seed 140) left its route at a bend
for the hill. INFERRED (the print).

Measured and not kept, each over the same 800 games:

- "Brake", 3.13.36's: a tank faster than 120 units/s with its waypoint
  more than 20 degrees off the nose lets the throttle go.
- "Tight": "brake", and the throttle let go past 120 units/s too while a
  route node short of the look-ahead's has no room for the full half
  width.
- "Cone": 3.13.36's "ahead" shuts out the nodes within `LOOK_AHEAD` more
  than 50 degrees (`TURN_IN_PLACE`) off the nose, not only those behind.

The runs. "Clocks" are the contact clocks that reached 5 s, split as
above and by spot. VERIFIED (the runs and the print):

| Build | run | kills | suicides | stalled | gated | clocks | turning | forward | other | road | hill | ditch | back-offs |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| master | plain | 5372 | 11 | 170 | 181 | 13 | 8 | 2 | 3 | 2 | 2 | 1 | 462 |
| master | redrawn | 5238 | 11 | 476 | 547 | 22 | 13 | 6 | 3 | 4 | 1 | 2 | 728 |
| brake | plain | 5318 | 12 | 130 | 133 | 15 | 11 | 3 | 1 | 6 | 4 | 0 | 465 |
| brake | redrawn | 5221 | 14 | 446 | 474 | 20 | 14 | 4 | 2 | 2 | 2 | 0 | 572 |
| tight | plain | 5278 | 10 | 184 | 193 | 15 | 9 | 3 | 3 | 5 | 2 | 0 | 596 |
| tight | redrawn | 5166 | 9 | 644 | 684 | 14 | 10 | 2 | 2 | 0 | 1 | 0 | 517 |
| cone | plain | 5369 | 12 | 123 | 204 | 15 | 9 | 4 | 2 | 4 | 2 | 1 | 455 |
| cone | redrawn | 5272 | 15 | 467 | 536 | 21 | 13 | 6 | 2 | 1 | 5 | 1 | 881 |

The same on mp_kharkov, seeds 1 to 400 plain. VERIFIED (the runs and
the print):

| Build | kills | suicides | stalled | gated | clocks | turning | forward | other | back-offs |
|---|---|---|---|---|---|---|---|---|---|
| master | 1246 | 6 | 304 | 304 | 21 | 1 | 18 | 2 | 1532 |
| brake | 1281 | 4 | 209 | 270 | 21 | 4 | 15 | 2 | 1403 |
| tight | 1281 | 5 | 209 | 282 | 21 | 2 | 19 | 0 | 1399 |
| cone | 1226 | 5 | 209 | 254 | 20 | 1 | 17 | 2 | 1450 |

`bot_vehicles` (`ON_ONLY=1`, mp_cassino `tdm`, 1800 ticks, seeds 0 to
127). VERIFIED (the runs):

| Build | kills | vehicle kills | boardings | seated bot-ticks | driven | stuck kills |
|---|---|---|---|---|---|---|
| master | 1758 | 668 | 799 | 398 339 | 1 327 835 | 2 |
| brake | 1740 | 669 | 807 | 403 220 | 1 246 398 | 2 |
| tight | 1728 | 688 | 807 | 407 705 | 1 264 582 | 1 |
| cone | 1740 | 660 | 777 | 401 818 | 1 361 463 | 2 |

- VERIFIED (the runs): the clocks read 35, 35, 29 and 36 over the two
  mp_cassino rows of each build, 21, 21, 21 and 20 on mp_kharkov. "Tight"
  is the only one under master's count, by 6, and its kills fall 166
  (about 2 standard errors over the two rows; one run's is about 60,
  3.13.36's 46 to 53 over 256 games scaled to 400, INFERRED), and
  `stalled` rises 646 to 828.
- VERIFIED (the runs): mp_kharkov's `stalled` 304 against 209 is one
  window chain, seed 287's, which each build's game no longer plays. A
  `DIGEST=1` run of seeds 130 and 287 on mp_kharkov and seed 130 redrawn
  on mp_cassino reads the same digests on master and on the measured
  binary with every build's switch off.
- Since 3.13.36's "ahead" landed the clocks are few, and each traced
  one is a spot where the hull has no room the route's fits can see. A
  rule on the driver's speed or the route's first heading moves the
  games but not the count. INFERRED (the runs, the print).
- None kept.

Left open:

- A node fit that reads what the probes reach: the overhang's underside
  stands about 78 over the hill's nodes, past the fit box's 66, and only
  a pitched hull's probes reach it there. The hill's nodes would need a
  taller box where the ground slopes, or the probes themselves swept at
  each node along its edges.
- The raised road's corridor, where no node has room for the full half
  width from y -2160 to -2310: a route down it scrapes on its own line,
  and one that turns off it sideways turns in place against its walls.
- A roam planned from a hull standing where its nearest node has no
  fitting neighbour finds no route, and plans again every tick while the
  driver idles in contact (seed 213 redrawn). 3.13.50 measures a fix for
  both, not kept.
- mp_kharkov's clocks are forward ones (18 of 21), four at (1944..1964,
  -5491..-5506) and three at (-1118..-918, -2093..-2025). Not traced
  here; 3.13.59 traces them.

### 3.13.47 Jumps spent on a body under mp_dawnville's window, not kept, 2026-12-03

Retail has no bots; measured on vcod-server only, release, 1.1 unless
named, `VCOD_BOT_THREADS=1`, master d69cd14e5. 3.13.38's nook stalls
(`bot_match` mp_dawnville `re`, 10 bots, 6000 ticks, seeds 49 to 192)
read the same there: 13 (seed 111) and, redrawn, 9 (seed 147), bot 9
each. VERIFIED (the runs).

**The window.** Node 1628 at (-1631, -18295, 92) stands in a window over
a wall whose face bodies on its south side touch at y -18335, 31 over
the floor at 61; jump edges reach it from 910 (-1576, -18337, 56), 1254
(-1633, -18337, 61) and 1629 (-1680, -18336, 62). VERIFIED (a temporary
dump of the graph's nodes and edges there). On seed 111 the jumps that
made it took off from x -1637 to -1626; those taken at x -1597, -1609,
-1656 and -1657 rose to z 97 to 102 and fell back to 61. VERIFIED (a
temporary per-tick print of the follower on bots 9, 5, 3 and 1: origin,
velocity, waypoint, the path's next nodes, shun, stand aside, give way,
the bodies within 120). That the window's frame stops a body rising
beside it: INFERRED (the heights).

**The cascade.** Seed 111, 10.5 to 22.7 s, four bots come at the window
along the wall from both sides. Each failed jump left from rest with
another bot 30 flat away along the wall, a step or less in z, nearer the
top (each time the first tick in the air): bot 5 at x -1597 on bot 7 at
-1627 (10.55 s), bot 9 at -1657 on bot 5 at -1627 (11.95 s), bot 3 at
-1609 on bot 9 at -1639 (13.15 s), bot 5 at -1656 on bot 3 at -1625
(14.2 s). VERIFIED (the print). The cue is the
walk's pin rule (`Bot::think`, `nav::PinJump`): pressed on the body the
run pins short of the face the graph's walk jumped at. The jump falls
back, the edge's one jump is spent (`Follower::took_off`, 3.13.22), and
the bot stands under the window uncued until the edge is given up: bot 5
from 11.2 to 12.4 s, bot 3 from 13.75 to 14.6 s, each in the next one's
way. Bot 9 met them in turn, gave up the edge 1629 to 1628, stood aside
for bot 1 onto node 1254 beside bot 5 (15.1 to 18.0 s), gave way to bot
5 (17.7 to 20.25 s) and took the window at 22.5 s. VERIFIED (the
print).

**The rules tried.** No jump cue while another body stands within two
half-widths and 2 flat, a step in z, of the bot (`Follower::jump_cued`
reading the bodies off the rungs, CoD1 and UO only, where
`bodies_in_way` plans round him), in three forms: any such body on the
top's side; one nearer the top flat; one nearer the top and slower than
`BODY_HELD_SPEED`. With the first, seed 111 read 0 and bot 9 took the
window at 14.75 s. VERIFIED (the run and the print). It also held a
bot under the window, its top 41 off, on a body 30 east of it and 46 off
the top: redrawn seed 95 stalled 70 there. VERIFIED (the print).

Stalled bot-ticks, and on mp_ship after the comma the suicides (a death
with no other killer, falls among them). VERIFIED (the runs, `bot_match` 10 bots,
`tdm` 12 000 ticks on mp_ship, 6000 elsewhere):

| Set | master | on the top's side | nearer the top | nearer, slow |
|---|---|---|---|---|
| nook, seeds 49-192 | 13 | 0 | 0 | 31 |
| nook redrawn | 9 | 70 | 0 | 0 |
| mp_ship 1-72 | 2, 12 | 183, 21 | 129, 19 | 73, 19 |
| mp_ship 1-72 redrawn | 124, 15 | | 176, 15 | 119, 15 |
| mp_ship 73-144 | 23, 15 | | 64, 14 | 26, 13 |
| mp_carentan 1-32 | 3 | 1 | 1 | 1 |
| UO mp_arnhem 1-32 | 51 | 39 | 323 | 345 |
| UO mp_arnhem 1-32 redrawn | 4 | | 4 | 4 |
| UO mp_arnhem 33-96 | 38 | | 33 | 33 |

- VERIFIED (the runs): kills move under 1.3% on every row.
- VERIFIED (the print): over mp_ship 1-72 the second rule held the cue
  2635 bot-ticks in 748 runs, 610 of them under 5 ticks. The new mp_ship
  windows traced (seeds 32 and 40 on the first rule, 8, 57 and 65 on the
  second) and UO seed 26's held no cue of the stalled bot in its window:
  those matches moved off master's, the rule did not stall them. UO seed
  23's 280 (master 51) are master's own spot at (-1968, 378 to 425, 48
  to 96), bot 7's waypoints going up the step to (-1968, 425, 96) and
  back down; the rule held its cue 12 ticks and bot 9's 10.
- VERIFIED (the runs): mp_ship's stalls over the three draws go 149 to
  369 under the nearer rule, up on each draw, and to 218 under the slow
  one; 1-72's suicides 12 to 19 under both. Not kept.

Left open: the window's cascade (the nook's 13 and 9). UO mp_arnhem seed
23's spot on master is not traced.

### 3.13.48 mp_cassino's roof dent from a jump's top and off its node, 2026-12-03

Retail has no bots; measured on vcod-server only.

3.13.43 left three of the dent's ways in open. Measured again on master
4735e83ac, release, `VCOD_BOT_THREADS=1`, `bot_match UO=1
MAPS=mp_cassino GAMETYPE=tdm TICKS=1800 STALLS=1`, seeds 1 to 400 with
a `REDRAW=1` control. "Dent" counts the windows that start or stand
within (4850..5010, -1470..-1280), as in 3.13.43. VERIFIED (the runs):

- Plain: stalled 51, gated 67, all 51 `stalled` windows by the dent, in
  seeds 61, 136 and 201. Redrawn: stalled 311, gated 420, all 311 by the
  dent, in seeds 6, 13, 42, 67, 70, 99, 169, 202 and 220. Both match
  3.13.43's kept rows.

Traced on seeds 61 and 136, and 13, 202 and 220 redrawn, with a
temporary per-tick print of the follower (origin, velocity, ground,
waypoint, the edge under way, the holds). Node numbers are the server
graph's: 973 (4896, -1384, 280), 1411 (4938, -1393, 303), 1868 (4944,
-1433, 303), 2356 (4991, -1440, 303) and 968 (4989, -1392, 256). 973 to
1868 and 1411 to 1868 are jump edges, 1868 to 968 a jump down, 1868 to
973 a walked drop of 23. VERIFIED (the runs, the print):

- Off the jump (seeds 61 and 136): the bot jumps from 973 onto 1868,
  passes 1868 within `REACH` 17.8 off it to the north-west (seed 61 at
  (4929.9, -1422.2), at (111, -89) units/s) and turns for 2356. The run
  takes it a unit off the dent's tail; it leaves the ground at (4943.3,
  -1428.1) and comes down in the dent.
- Across the dent (seed 136): on the jump edge 1411 to 1868, whose walk
  drops into the dent and jumps out, the next edge is the jump down to
  968. `rest_top` held 1868 for it while the body was still on 1411's
  side: the bot slowed to a creep toward the top from across the gap,
  dropped into the dent short of it, and jumped straight up with no
  forward key, again and again, until the window closed.
- Back from 2356 (seeds 13, 202 and 220 redrawn): the bot passes 1868 21
  off it to the east (seed 202 at (4965.2, -1436.0), at (-136, 18)) and
  turns for the drop to 973. The run crosses the dent's tail, and the
  bot falls in.
- Seed 13 redrawn has one window of another kind: back on the rim after
  a jump out, the replan tick leaves it no waypoint, and the body's own
  speed carries it back into the dent.

Under UO's rules in a lib test over UO's world (`tdm` brushes unlinked),
VERIFIED (the traces, the walks):

- A standing box traced a step down over the roof at z 303 finds no
  ground at x 4939 to 4951, y -1406 to -1427. The south-east corner narrows to
  a tail one or two units across at (4943 to 4944, -1426 to -1427), the
  ground the two passing runs cross.
- On the dent's floor at 280, a standing box raised a step meets a wall
  within 18 units along each of the eight headings: a body leaves only by
  a jump.
- The follower's walk on (`edge_holds`) from seed 61's pass point
  arrives, and so do walks from 2 and 4 units either side, with and
  without UO's jump penalty carried into the walk. Between weapon scales
  the same walk arrives or falls in: a body that passes a unit off the
  tail lands on either side of it by turns. No walk from the body can
  judge it.

The fix, in the follower only (`crates/server/src/nav/follower.rs`, the
graph unchanged):

- A jump edge's top is held for the next edge (`creep_top`, `rest_top`)
  only once the jump is made (`Follower::jump_made`: the body on the
  top's floor within a step and nearer the top than the foot; the test
  `jump_wait` already made). On the foot's side the body keeps its pace
  and the jump's cue
  (`nav::follower::tests::a_jump_edges_top_is_held_only_once_the_jump_is_made`).
- A node is passed early (`REACH`, or nearer the next node) only where
  no pocket lies beside the run on (`Follower::pocket_ahead`). The check
  covers a walked edge on, level or down no more than a jump, and probes
  the straight run from the body to the edge's end every 2 units, on the
  line and 2 units either side (`probe::pocket_beside`). A pocket is a
  spot with no ground a step under a standing box, ground no more than a
  jump under it, walls over a step high within 32 units every way of
  that floor (`walled_in`), and no straight walk from there to the
  edge's end (`straight_floor`). A pocket also beside the run from the
  edge's own foot does not count: the build proved that run. Short of
  such a node, the body closes on it until within `ARRIVE` and no longer
  closing on it
  (`nav::follower::tests::a_node_with_a_pocket_beside_the_run_on_is_come_onto_first`:
  seed 61's and seed 202's pass points keep 1868 as the waypoint; 18 off
  it to the south, with nothing beside the run, the bot passes it).

Both tests fail with the two checks taken out. The pocket test reads the
waypoint (4991, -1440, 303) off the jump, where (4944, -1433, 303) is
expected; with that assertion skipped, (4896, -1384, 280) back for the
drop. The jump test fails at its first assertion: the top is held from
the foot's side. VERIFIED (the tests).

Two versions of the pocket check came before. VERIFIED (the runs, a
temporary print):

- A gap 4 units either side of the run with no straight walk on to the
  edge's end, without the wall test, took the dent's windows to 7 and 0.
  On 1.1 mp_ship 1-72 it read 140 stalled against master's 2, and 326
  against 124 redrawn.
- The same at 2 units, with a gap beside the edge's own run not
  counted, fired on 36 130 ticks of mp_ship 1-72, at 883 waypoint and
  edge pairs: the ladder heads by (3359, -384, 352) and (3359, 512,
  352), the hold ladder's foot, stair runs. Ship 1-72 read 290 stalled.
  With the jump-top check off it read 302; with the pocket check off, 41.
- With the wall test, the check fires on 183 ticks of mp_ship 1-72, at
  19 pairs: 14 on the deck plates at x 5630 to 6120, none at the ladder
  heads or the hold ladder's foot.

`nav_build` digests are master's (mp_cassino UO `tdm`
`4b0fd228a5b3ab63`, mp_ship `b34462d6278da981`, mp_carentan
`2a9b22eed3a3a229`): no edge dropped or added. VERIFIED (the runs).

Master 4735e83ac against the fix on the same base, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`. 1.1: `bot_match MAPS=mp_ship
GAMETYPE=tdm BOTS=10 TICKS=12000`, `MAPS=mp_carentan GAMETYPE=tdm
TICKS=6000` (6 bots, and `BOTS=10`) seeds 1 to 32, and `ship_stalls` on
the odd seeds 1 to 1535. VERIFIED (the runs):

| Run | master: stalled, gated, kills, deaths, suicides | fix: the same |
|---|---|---|
| mp_cassino (UO) 1-400 | 51, 67, 5427, 5469, 16 | 0, 16, 5349, 5396, 17 |
| mp_cassino (UO) 1-400, redrawn | 311, 420, 5326, 5368, 10 | 2, 99, 5360, 5404, 11 |
| mp_ship 1-72 | 2, 67, 12799, 12811, 12 | 55, 93, 12898, 12914, 16 |
| mp_ship 73-144 | 214, 383, 12763, 12777, 14 | 225, 388, 12733, 12747, 14 |
| mp_ship 145-216 | 172, 276, 12659, 12681, 22 | 289, 463, 12671, 12691, 20 |
| mp_ship 1-72, redrawn | 124, 185, 12685, 12700, 15 | 129, 177, 12764, 12779, 15 |
| mp_carentan 1-32 | 0, 0, 2499, 2500, 1 | 0, 0, 2494, 2494, 0 |
| mp_carentan 1-32, 10 bots | 3, 55, 4158, 4158, 0 | 6, 58, 4144, 4144, 0 |

`ship_stalls` reads stalled 162, falls 2, deaths 0, edges given up 3063
(by a body 274) on master, and 162, 2, 0, 3077 (280) with the fix.

- mp_cassino's dent windows: 51 to 0, and 311 to 2 redrawn. The 2 are
  seed 28's one window from the trench at (4920, -1327, 256) to the
  roof's east end at (4984, -1444, 303), out of the dent. The other
  `gated` windows (16 and 97) are holds by the stall count's rule in
  games the change moved, seeds 205, 395, 8, 104, 230, 251 and 381.
  VERIFIED (the runs).
- UO's suicides, master's and the fix's, are tank blasts and crushes
  (`panzeriv_turret_mp` and `sherman_turret_mp` `MOD_EXPLOSIVE`,
  `MOD_CRUSH_TANK`, one `mp44_mp` `MOD_EXPLOSIVE` of 10000), none a
  fall. VERIFIED (`VERBOSE=1` over the seeds with a suicide).
- mp_ship 1-72's suicides with `VERBOSE=1`: 11 falls and one other on
  master, 15 falls and one `MOD_SUICIDE` with the fix. Seven of the falls
  are the same in both (seed and tick); the new ones are in seeds 15, 31,
  41, 45, 46, 47 and 53, in games the change moved. mp_carentan's 10-bot
  rise is the same two windows as master's, seeds 2 and 21. VERIFIED
  (the runs).
- mp_ship's rise is three seeds: 40 (53 of 1-72's 55) at the hold
  ladder's foot (3246..3270, 615..704, -64), 123 (51) at (3267, 564,
  -64) by the same foot, and 186 (120) on and under the ladder at (3359,
  -384..-420). Seed 77 (139 on both) is 3.13.42's hold-ladder crowd,
  the same on master and the fix. The pocket check fires at none of
  these spots (above). VERIFIED (the runs) for where; INFERRED that the
  jump-top check moved the routes there, as alone it read 41 on 1-72,
  seed 58 on the stair at (4512, -584, -24).

Measured again once master had moved to 859aeba52 (3.13.49's climb
keys on the rungs among it): master against the branch merged with it
(78bcedc17), same runs, with the falls (`MOD_FALLING` with `VERBOSE=1`
over the seeds with a suicide). VERIFIED (the runs):

| Run | master: stalled, gated, suicides, falls | fix: the same |
|---|---|---|
| mp_cassino (UO) 1-400 | 51, 67, 16, 0 | 0, 16, 17, 0 |
| mp_cassino (UO) 1-400, redrawn | 311, 420, 10, 0 | 2, 99, 11, 0 |
| mp_ship 1-72 | 128, 295, 21, 20 | 108, 264, 19, 18 |
| mp_ship 73-144 | 177, 248, 9, 9 | 118, 217, 11, 11 |
| mp_ship 145-216 | 76, 140, 13, 11 | 33, 72, 14, 13 |
| mp_ship 1-72, redrawn | 119, 219, 12, 12 | 59, 191, 18, 18 |
| mp_carentan 1-32 | 0, 0, 1, - | 0, 0, 0, - |
| mp_carentan 1-32, 10 bots | 3, 55, 0, - | 6, 58, 0, - |

`ship_stalls` reads 162, 2, 0, 3063 (274) on master and 162, 2, 0, 3077
(280) with the fix, as on the first base. The UO rows are the first
base's to the count.

- mp_ship's stalls fall in all four draws, 500 to 318; on the first
  base they rose 512 to 698. Seeds 40, 123 and 186, behind that rise,
  and seed 77 stall 0 on master and the fix here: the crowds sat where
  3.13.49 changed the climb.
- mp_ship's falls rise 52 to 60, 6 of them in the redrawn draw. A
  temporary print of each fall's landing over that draw: of master's 12
  and the fix's 18, 6 and 7 fall from full health (fall percent 100) and
  the rest are wounded bots on drops of 16 to 92 percent, from x 2631
  to 5078. Seven of the fix's land where master's do. None lands within
  450 units of a node pair the pocket check fired at on 1-72. VERIFIED
  (the runs, the print); INFERRED that they are games the change moved,
  not a fall either check makes.
- A version of the jump-top check that took a jump up as made on the
  top's floor alone, the foot more than a step under the top, read the
  same stalls and falls in every mp_ship draw (108, 118, 33, 59; 18, 11,
  13, 18) and the same UO rows.

Kept: the dent's windows fall from 362 to 2 over UO's two draws, and on
master 859aeba52 mp_ship's stalls fall in every draw. Against that,
mp_ship's falls rise by 8 of 52 there, and by 4 of 11 on the first
base's 1-72, scattered and in games the change moved, while
`ship_stalls`' falls and deaths stay at 2 and 0. Left open: seed 13
redrawn's window on master, where the replan tick on the rim left no
waypoint (the fix's game of that seed no longer meets it), and seed 28
redrawn's trench-to-roof window.

3.13.36's "brake" was held back for the UO bots gate's seed 17, whose
bot fell into the dent crossing from (4937, -1401) toward (4991, -1440).
That edge left the graph in 3.13.43, and this fix closes the other ways
in traced here, so a new measurement of the brake would no longer meet
that fall. INFERRED (the graph and the runs above); not measured here.

### 3.13.49 A climber fighting on the hold ladder's rungs, 2026-12-03

Retail has no bots; measured on vcod-server only, release, 1.1, master
2c797d847, `VCOD_BOT_THREADS=1`. On this master 3.13.42's seed 44 stalls
0, and so do the foot's seeds 182, 207, 216 and 232; the hold ladder's
biggest sample is 3.13.43's `tdm` seed 77, 139 stalled bot-ticks at
(3264, 635, -64). VERIFIED (the runs). Traced with a temporary per-tick
print of each bot's origin, velocity, keys, view, waypoint, goal, enemy,
cover spot held, the follower's plan and its yield and hold counters, and
the bodies within 160, and a temporary `nav_build` print of the ladder
boxes near (3280, 590).

The ladder: its rungs are the box (3295..3296, 556..580, -52..56), facing
-x, and a climber's origin stands at x 3279.9. The foot (3279, 568, -64)
climbs to (3337, 568, 56); the floor node (3264, 602, -64) climbs to the
head (3297, 576, 56) as well. VERIFIED (the box print, `nav_build`
`NEAR=3280,590,50 EDGES=1`, the climbers' origins). A body pressing
south-east comes to rest at (3288.9, 596.1, -64), 16 north of the box.
VERIFIED (the prints); INFERRED, a corner of the hull's wall and the
ladder's block.

Seed 77, bots 3, 5, 7 and 9. VERIFIED (the prints):

- t7672: bot 3 climbs from the foot. At t7686, 2 over 0, it sees bot 0 at
  (3755, 515, 83); the fight takes the keys (forward 0) and picks a cover
  spot. The body stops at (3280, 564, 26), 90 over the foot's floor and 30
  under the head, and stays to t7766, the spot held throughout; from
  t7720 nothing is in sight and `cover_unseen` keeps it.
- t7698: bot 9 grabs the rungs under it at -60 and holds there
  (`Follower::under_hold`) its 60 ticks. From t7758 it climbs; at t7764 it
  moves north along the face at 189 units/s, leaves the rungs by (3289,
  600, -14) and lands in the corner. Why it moved north is not traced.
  It comes to rest in the corner three times (from t7782, t7866 and
  t7956), up to 13 ticks each, forward 115 at a waypoint on the head; the
  third ends with the edge given up at t7974.
- t7860: bot 5, climbing, sees bot 0 at 21 and hangs at (3280, 563, 27)
  from t7864 to t7903, the footwork's strafe held (forward 0, right
  127), no cover spot. Bot 7 grabs under it at -61 and holds
  (`under_hold`); bot 9 waits at the yield spot (3264, 640, -64)
  (`Follower::ladder_yield`) from t7875 to t7905. Its 12 s window there
  stalls from t7897.

The rungs hold the hands empty: `ps.weapon` reads 0 for as long as the
body is on them (bot-combat.md 17.2, CoD1 and UO, VERIFIED there), and
CoD2's ladder puts the gun away (cod2-combat.md, the ladder arm of
`PM_Weapon`, VERIFIED there). INFERRED (the code): the fight's footwork
and the cover's keys there only hold the climb; neither can fire.

The fix: on the rungs off the ground (`view.on_ladder && !view.on_ground`,
`Bot::think_wander`) no fight, cover or look round (`think_armor`,
`engage`, the sidestep, `face_hurt`, `cover_unseen`) takes the climb's
keys or view, and a cover spot held is let go (`Cover::let_go`).
`Bot::track` still runs. Off the rungs the fight takes over again.
`bots::walk::tests::a_fight_seen_from_the_rungs_leaves_the_climb_its_keys`
(an enemy 600 off, a cover spot at hand, ten ticks on the rungs) fails
without the rule: forward 0, the view on the enemy. VERIFIED (the test,
run both ways).

Measured, master against the fix over the same draws, `STALLS=1`. `tdm`
is `bot_match` mp_ship 10 bots 12 000 ticks: stalled, gated, kills,
deaths, suicides, edges given up (by a body). `ship_stalls` is 3.12's set
(seeds 1-1535 odd): stalled / falls / deaths, edges given up (by a body).
`carentan` and `arnhem` are `bot_match` `tdm` 10 bots 6 000 ticks seeds
1-32 on mp_carentan (1.1) and mp_arnhem (UO). The master rows read
3.13.43's to the count where it ran them. VERIFIED (the runs):

| Set | master 2c797d847 | fix |
|---|---|---|
| `tdm` 1-72 | 2, 67, 12 799, 12 811, 12, 27 975 (6 177) | 128, 295, 12 744, 12 765, 21, 26 088 (5 335) |
| `tdm` 73-144 | 214, 383, 12 763, 12 777, 14, 26 686 (5 783) | 177, 248, 12 714, 12 723, 9, 26 209 (5 641) |
| `tdm` 145-216 | 172, 276, 12 659, 12 681, 22, 27 146 (5 915) | 76, 140, 12 672, 12 685, 13, 26 691 (5 859) |
| `tdm` 1-72 redrawn | 124, 185, 12 685, 12 700, 15, 27 710 (6 470) | 119, 219, 12 804, 12 816, 12, 26 309 (5 429) |
| `tdm` 217-288 | 321, 416, 12 789, 12 812, 23, 27 323 (5 914) | 57, 365, 12 796, 12 814, 18, 26 289 (5 589) |
| `tdm` 73-144 redrawn | 154, 360, 12 752, 12 779, 27, 27 166 (5 889) | 195, 284, 12 730, 12 755, 25, 25 732 (5 640) |
| `ship_stalls` | 162 / 2 / 0, 3 063 (274) | the same |
| `carentan` | 3, 55, 4 158, 4 158, 0, 8 186 (2 314) | the same |
| `arnhem` | 0, 0, 2 937, 2 947, 0, 7 726 (1 811) | the same |

- VERIFIED (the runs): every `tdm` match plays otherwise, all 72 of each
  draw. The first four draws sum to 512 stalled on master and 500 with
  the fix, all six to 987 and 752. The suicides, falls among them, read
  113 and 98 over the six, the deaths 76 560 and 76 558.
- VERIFIED (the runs, `STALLS=1`): the stalls at the hold ladders' feet
  and on their rungs (x 3230..3320, y ±(400..700), under z 60) read 419
  on master over the six draws and 20 with the fix. The 20 are seed 58's
  bot 6, whose goal moved between spots over the head and the floor
  under it: it climbed, came down and climbed again, no hang (the print).
  The other stalls stand where 3.13.42 and 3.13.45 left them: the hull
  crease at (2190..2330, ±(290..600), -64..-32), the x 3808 and (4245,
  230) ladders, the crates at (6170..6290, -240..420, 56..124).
- VERIFIED (the runs): `ship_stalls` plays with fire off and reads the
  same; `carentan` and `arnhem` read the same to every count.
- INFERRED (the code): a push-off from the rungs is now jumped on its own
  view: 3.13.45's four flights the aim turned along the face took the
  fight's view on the jump tick, on the rungs. The brake, in the air,
  stays the fight's, and the flights a body sends back are untouched.

Kept: the stalls at the hold ladders fall from 419 to 20, the sums drop on
the four draws asked and on all six, and the suicides and deaths do not
rise.

Left open: the corner at (3288.9, 596.1, -64) beside the ladder's block,
where a body that left the rungs presses at the head off the line the
climb from (3264, 602, -64) runs, not traced past the three rests above.

### 3.13.50 A roam planned again every tick and a driver with no route in contact, not kept, 2026-12-03

Retail has no bots; measured on vcod-server only.

3.13.46 left a hull whose roam plan failed on every tick while its
driver idled in contact (seed 213 redrawn). Measured again on master
4e1d2464c, release, `bot_match UO=1 GAMETYPE=tdm TICKS=1800 STALLS=1`,
`VCOD_BOT_THREADS=1`, one process a seed, seeds 1 to 400 on mp_cassino
plain and redrawn and on mp_kharkov plain, with a temporary print of
each failed plan (its start node, and on the fix build whether it was
kept and why a roam failed), of each contact clock reaching 5 s
(`LEAVE_CONTACT_MS`) with the keys and whether the driver had a
waypoint, and of each back-off. Seeds are `bot_match`'s, ticks the
level's.

**The sample.** VERIFIED (the print):

- Seed 213 redrawn, bot 0: from tick 1287 to 1376, 90 roam plans in a
  row fail at (1819, -2338, 29), yaw 133, from node 3708. The first
  finds the hull in contact 700 ms; keys stay 0 with no waypoint, and
  the clock reaches 5 s at tick 1373.
- It is the only one of the 54 clocks over the 1200 games reached with
  no waypoint and no hold. Seed 95's spot from 3.13.46 reaches no clock.

**Why a roam fails.** Roam plans failed 3966, 4299 and 2377 times over
the three sets, in runs of one tick (1982 runs), two to nine (1829), ten
to 49 (44) and 50 or more (22). VERIFIED (the print).

- On mp_cassino every failure is a draw that came up empty: no node
  `ROAM_MIN` off with room for the hull's length in `ROAM_DRAWS`, the
  first `ROAM_AHEAD_DRAWS` ahead only (`roam_node`). The fix build's
  print reads 3947 of 3947 plain and 4157 of 4157 redrawn so, seed
  213's among them, its start node hemmed in as well (below). On
  mp_kharkov 153 of 518 are. VERIFIED (the print). A draw is random,
  and the next tick's draws find one: most runs end within nine ticks.
  INFERRED (the runs).
- On mp_kharkov 21 of the 22 runs of 50 ticks or more are two spots
  where a ride begins and ends without the hull moving. At (3065, -6237,
  -60), 18 runs in 17 games, the nearest node is 31721 at (2970, -6284, -60), 106 off; its
  two neighbours, 32186 at (2972, -6236, -65) and 31162 at (2975, -6336,
  -55), fit neither the hard fit nor the full width (`HullSize::radii`).
  At (-1016, 8357, -128), 3 runs, no node is near enough to be the
  nearest (`NavGraph::nearest` `None`). Each run lasts about 102 ticks:
  the driver gets out on `IDLE_TICKS`, out of contact. VERIFIED (the
  print). That both are where the hull was placed at the level's start
  is INFERRED (every run starts at the same point to the unit, at ticks
  325 to 1786).

**The two parts.** INFERRED (the code):

- `BotDrives::keep` stores a failed plan only with the inputs it failed
  on, and `drive_waypoint` took those only for a goal; `stale` plans a
  roam whose route has run out, an empty one too. So a roam that finds
  nothing draws again the next tick, which is what a random draw needs,
  and from a node with no road off it (seed 213, mp_kharkov's first
  spot) it fails every tick until the hull moves.
- `Bot::drive` returns from the no-waypoint branch before the back-off
  rules, and a back-off under way stands still until a waypoint comes
  back.

**Measured and not kept.** The build:

- A roam's failure is kept, on its start node, fit key and link epoch
  (`PlanInputs` with no goal node), only when the hull's nearest node
  has no plain edge within a step to a node the hull fits on; `stale`
  leaves a kept failure alone. A draw that came up empty plans again
  next tick as before. A first version that kept every roam failure
  held drivers idle on draws the next tick would have found.
- A driver with no waypoint and no hold backs off, straight back for
  `REVERSE_TICKS`, once the contact since its last back-off reaches
  `BACK_OFF_CONTACT_MS`, the rule a driven hull backs off on; a back-off
  under way runs on through ticks with no waypoint.
- Its tests, dropped with it, failed before it and passed with it:
  `server::bot_vehicles::tests::a_failed_plan_stands_while_its_inputs_do`
  (a roam's kept failure planned 101 times in 101 ticks, now once),
  `bots::tests::a_driver_with_no_route_backs_off_a_hull_in_contact`, and
  `server::bot_vehicles::tests::a_hull_with_no_road_off_its_node_is_hemmed_in`.
  VERIFIED (the test runs).

The runs. "Clocks" are the contact clocks that reached 5 s, split by
the keys on that tick and by those with no waypoint; "back-offs" the
stall and contact back-offs of a driven hull, "idle" the new ones.
VERIFIED (the runs and the print):

| Build | run | kills | suicides | stalled | gated | clocks | turning | forward | other | no route | back-offs | idle | failed roams |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| master | mp_cassino plain | 5427 | 16 | 51 | 67 | 14 | 6 | 6 | 2 | 0 | 400 | - | 3966 |
| fix | mp_cassino plain | 5431 | 16 | 51 | 67 | 14 | 6 | 6 | 2 | 0 | 400 | 1 | 3947 |
| master | mp_cassino redrawn | 5326 | 10 | 311 | 420 | 20 | 3 | 11 | 6 | 1 | 422 | - | 4299 |
| fix | mp_cassino redrawn | 5316 | 10 | 311 | 420 | 22 | 5 | 11 | 6 | 1 | 416 | 2 | 4157 |
| master | mp_kharkov plain | 1247 | 6 | 304 | 304 | 20 | 1 | 18 | 1 | 0 | 1405 | - | 2377 |
| fix | mp_kharkov plain | 1252 | 5 | 304 | 304 | 20 | 1 | 18 | 1 | 0 | 1401 | 1 | 518 |

`bot_vehicles` (`ON_ONLY=1`, mp_cassino `tdm`, 1800 ticks, seeds 0 to
127, one process a seed). VERIFIED (the runs):

| Build | kills | vehicle kills | boardings | seated bot-ticks | driven | stuck kills |
|---|---|---|---|---|---|---|
| master | 1778 | 700 | 802 | 398 499 | 1 328 693 | 3 |
| fix | 1783 | 700 | 800 | 399 102 | 1 326 575 | 3 |

- Seed 213 redrawn on the fix: the roam fails once and is kept; the
  idle back-off starts at tick 1323 at contact 2500 ms, and at tick
  1373 the hull still stands at (1819, -2338, 29), the clock at 5 s as
  on master. VERIFIED (the print). The back-off moves nothing: nose
  first into the embankment the hull stands dead under every key, as
  3.13.46's hill hulls do. INFERRED (3.13.46's probe strikes on this
  spot, the unmoved origin).
- The other idle back-offs (seeds 259 plain, 366 redrawn, mp_kharkov
  371) start where master's games reach no clock. 76 of the 1200 games
  move, 62 of them with neither a kept roam failure nor an idle
  back-off: a back-off run on through a tick with no waypoint.
  VERIFIED (the runs and the print). The two clocks the redrawn row
  gains, seeds 108 and 361, come with a waypoint, at (-58, -178) turning
  and (2360, -1926) forward. VERIFIED (the print).
- Kills move +4, -10 and +5, stalls and `gated` not at all, and the
  clocks 34 to 36 on mp_cassino, 20 to 20 on mp_kharkov. The kept
  failure cuts mp_kharkov's failed roam plans 2377 to 518 (34 kept, 331
  with no nearest node, which nothing keeps), but
  each was a few draws over cached fits and an A* that stops at the
  start node's neighbours. VERIFIED (the runs). Neither part takes a
  clock away, so neither is kept. INFERRED (the runs).

Left open:

- A hull standing dead in contact (seed 213's embankment, 3.13.46's
  hill) has nothing a key does; only its riders' exit at 5 s ends it.
- mp_kharkov's two spots where a ride never moves: a plan from a node
  the hull fits on near it, rather than the nearest, would give those
  rides a route.
- Runs of empty roam draws, two to 26 ticks (seed 95 redrawn at (2139,
  -2243), 26), each a tick the driver has no waypoint.

### 3.13.51 A plan begun in the air, and a jump's foot passed on an unstick spell, 2026-12-03

Retail has no bots; measured on vcod-server only, release, 1.1, master
8d2ef2b23, `VCOD_BOT_THREADS=1`. 3.13.42 left two paths into `ship_stalls`
seed 157's loop open, both INFERRED from its trace: a plan begun in the
air keeps `proved_start` when `walkable_start` falls back to the nearest
node (`(node, None)`), so a body that lands more than a step under that
node walks at it; and the follower passes the nodes of its plan while an
unstick spell runs the body, so the spell can leave it on a jump edge's
far side with the jump cued. Counted with a temporary print where each
happens, over the sets of the table below; the print build reads master's
rows to the count. VERIFIED (the runs):

- **In the air.** A plan whose start `walkable_start` fell back to with
  the body in the air, and the body then on the ground more than a step
  under that start with the plan's first node still ahead: 1, 5, 7, 3, 7
  and 5 landings over the six `tdm` draws, none on `ship_stalls`,
  `carentan` or `arnhem`. The start stood 33 to 496 over the floor the
  body landed on: mp_ship's mast nodes (3930..3935, 68..96, 800) over the
  floor at 304 four times, the stair's nodes at (2720, -63..158, 396)
  over the floor at 352, (2752, -318, 398) over the hold floor at -64.
  11 of the 28 walked at the start until the follower gave the plan up
  (`STUCK_TICKS`, 40 ticks) and rested its 20 (`REST_TICKS`); the other
  plans ended sooner. No 12 s stall window holds one.
- **The spell.** A jump edge's foot passed while an unstick spell ran, and
  then the jump on that edge: 190, 190, 185, 195, 191 and 209 over the six
  `tdm` draws, 108 over `ship_stalls`, 26 on `carentan`, 28 on `arnhem`,
  one in 8 CoD4 `war` matches on mp_crash. Of the 760 over the first four
  draws, 88 jumped 48 units or more off the foot, 68 of them farther
  from it than the top is. Three stall windows hold one: `tdm` 1-72 seed
  44 bot 2 in the hull crease 3.13.42 names, which passed the foot (2209,
  445, -48) at (2217, 460) on a spell and was by (2259, 528) on its jump
  for the top (2212, 479, -32), its window begun 190 ticks before the
  pass; and `carentan` seeds 2 and 21, 2 and 1 stalled bot-ticks.

`ship_stalls` seed 157 itself stalls 0 on this master. Neither path
starts a stall window on these draws; the first costs the 11 walks at a
start the body cannot reach, up to 60 ticks each.

The fix kept: a start `walkable_start` falls back to with the body in the
air counts as unproved (`Follower::plan`), and the rule for a first node
more than a step over the feet plans again from a node the body walks to
once it lands. On the ground the fallback is a pit's (`Follower::boxed`)
and stays proved: planned again, it would fall back to the same node every
tick.
`nav::follower::tests::a_plan_begun_in_the_air_from_an_unwalked_start_plans_again_on_landing`
(a block 96 high, its top the only node in reach of the body in the air,
a floor node in reach of where it lands) fails without the rule: the
landed body heads for the top. VERIFIED (the test, run both ways).

Tried and not kept: no jump edge's foot passed while a spell runs, the
waypoint held on the foot until the spell ends. Its column below: the
`tdm` stalls fall, but the suicides rise from 98 to 110 over the six
draws (all but two of them deaths with no attacker, 96 on master), and
`carentan` stalls 41 and `arnhem` 133. VERIFIED (the runs). `arnhem`
seed 13 bot 2's 60 stand by the top (-1968, 378, 84) of three jump edges
from the floor at 48: the bot jumps for it from a few units under it,
two jumps fall back to 48, the third lands and the bot walks back off
the top, and the plans over it are given up and made again; the hold kept
one of those plans' waypoint on its foot (-2016, 376, 48) for a spell's
12 ticks. VERIFIED (a per-tick print of the follower's state). INFERRED:
the jump from under the top, not the hold, holds the bot there.

Measured, master against each, over the same draws. `tdm` is `bot_match`
mp_ship 10 bots 12 000 ticks `STALLS=1`: stalled, gated, kills, deaths,
suicides, edges given up (by a body). `ship_stalls` is 3.12's set (seeds
1-1535 odd): stalled / falls / deaths, edges given up (by a body).
`carentan` and `arnhem` are `bot_match` `tdm` 10 bots 6 000 ticks seeds
1-32 on mp_carentan (1.1) and mp_arnhem (UO). The master rows read
3.13.49's fix rows to the count. VERIFIED (the runs):

| Set | master 8d2ef2b23 | fix | spell hold, not kept |
|---|---|---|---|
| `tdm` 1-72 | 128, 295, 12 744, 12 765, 21, 26 088 (5 335) | the same | 134, 154, 12 841, 12 856, 15, 27 138 (5 939) |
| `tdm` 73-144 | 177, 248, 12 714, 12 723, 9, 26 209 (5 641) | 177, 248, 12 696, 12 705, 9, 26 359 (5 702) | 65, 84, 12 732, 12 745, 13, 26 343 (5 690) |
| `tdm` 145-216 | 76, 140, 12 672, 12 685, 13, 26 691 (5 859) | 68, 132, 12 683, 12 695, 12, 26 496 (5 821) | 131, 352, 12 729, 12 745, 16, 26 555 (5 912) |
| `tdm` 1-72 redrawn | 119, 219, 12 804, 12 816, 12, 26 309 (5 429) | 119, 219, 12 812, 12 825, 13, 26 416 (5 467) | 4, 75, 12 771, 12 794, 23, 27 124 (5 918) |
| `tdm` 217-288 | 57, 365, 12 796, 12 814, 18, 26 289 (5 589) | 57, 365, 12 802, 12 820, 18, 26 302 (5 506) | 39, 47, 12 692, 12 712, 20, 25 674 (5 539) |
| `tdm` 73-144 redrawn | 195, 284, 12 730, 12 755, 25, 25 732 (5 640) | 195, 284, 12 703, 12 728, 25, 25 667 (5 579) | 84, 119, 12 724, 12 747, 23, 27 082 (5 764) |
| `ship_stalls` | 162 / 2 / 0, 3 063 (274) | the same | 143 / 2 / 0, 3 061 (271) |
| `carentan` | 3, 55, 4 158, 4 158, 0, 8 186 (2 314) | the same | 41, 41, 4 044, 4 044, 0, 7 859 (2 039) |
| `arnhem` | 0, 0, 2 937, 2 947, 0, 7 726 (1 811) | the same | 133, 133, 2 965, 2 974, 1, 7 848 (2 008) |

- VERIFIED (the runs): the fix plays otherwise 22 of the 28 `tdm`
  matches with a landing under an in-air start and no other; every other
  match, `ship_stalls`, `carentan`, `arnhem` and 8 CoD4 `war` matches on
  mp_crash read master's to the line. The six draws sum to 744 stalled with the
  fix and 752 on master, the suicides to 98 on both, the deaths to 76 538
  and 76 558. The one stall it moves, `tdm` seed 147's 8 at the x 3808
  ladder, stands 1 100 ticks after that match's landing.
- VERIFIED (the runs): the spell hold's six draws sum to 457 stalled and
  110 suicides, and with `carentan` and `arnhem` 631 against master's 755.

Kept: the walks at a start no walk reached are gone (11 to 0, the fix's
print over the same draws), the stall sums fall by 8, a stall the changed
match plays elsewhere, and the suicides and deaths do not rise. The
spell's pass is left as it is: it costs no stall of its own on these
draws, and holding the foot raised the falls.

### 3.13.52 A crowd giving way along a chain, 2026-12-03

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`. 3.13.34 left a crowd of held-up
teammates giving way to each other along a chain: UO mp_carentan `re`
seed 20 stalled 123 there, and mp_rocket's upper floor (9000..9250,
5900..6250) read 4 to 6 stall windows on the `re` sets.

**Re-measured on master f722d9075.** mp_rocket `re` (`BOTS=10
TICKS=6000`, 1.1 seeds 1 to 48, UO 0 to 31) stalls 175 and 165, the nook
set (1.1 mp_dawnville `re`, seeds 49 to 192) 13 (seed 111) and, redrawn,
9 (seed 147), UO mp_carentan `re` seeds 1 to 32 1 (seed 20). VERIFIED (the
runs). With a temporary print of each give way's start and end (both
bots' origins, shuns, rest windows, who gives way to whom) and of each
link, a bot giving way to a teammate who gives way himself, over the
stalled mp_rocket seeds and UO's seed 29, UO mp_carentan 1 to 32, the nook set and three
mp_ship `tdm` seeds: 965 starts, 35 of them by a bot a teammate was
giving way to, and 626 link bot-ticks. 14 of the 19 mp_rocket stall
windows have no link in their 12 s, and six of those no give way of the
stalled bot either (1.1 seed 26, UO seeds 1 and 3, two windows each).
Four of the 14, 1.1 seed 17's two among them, stall on the waypoint
(9168, 5905, 371) with the next node (9168, 5852, 260). VERIFIED (the
print).

**Seed 20's crowd**, UO mp_carentan `re`, 26.0 to 38.6 s: bots 0, 2, 4, 6
and 8 round (1191..1313, 1535..1660, -24..-16). Bots 2 and 4 stand 30
apart at (1191.1, 1596.8, -15.8) and (1191.1, 1566.7, -15.8), each
shunning the other. In those 12.6 s 16 give ways start, nine of them by a
bot a teammate is giving way to, and the links run 162 bot-ticks.
VERIFIED (the print):

- 26.35 s: 4 gives way to 2. 27.50 s: 2, given way to by 4, gives way to
  6. 27.85 s: 6, given way to by 2, gives way to 4.
- 28.60 to 33.40 s: 2 gives way to 4 five times in a row, each ended 21
  ticks on by the latch's "freed nothing" (3.13.34); 2 stays within 6
  units of where it stood. Its spot four of those times is (1241.1,
  1599.4, -23.8), where bot 6 stands (at 28.55 s 6 reads (1242.8,
  1600.6, -23.8)).
- 30.80 s: 6, given way to by 4, gives way to 0; 31.05 s: 0, given way
  to by 6, gives way to 2. The last two latches, 4 to 0 and 8 to 4,
  end at 37.65 and 38.55 s with each teammate 96 on from where the
  giver stood.

The seed now stalls 1: the crowd parts inside the 12 s window. VERIFIED
(the run).

**Not kept: the spot kept clear of other bodies.** `give_way_spot`'s
`clear` also took every other playing body and every other give way's
spot as taken (two half-widths flat, a step in z). Seed 20 then stalls
12: 2's spots are now nodes two edges off a step up ((1119.9, 1598.3,
-7.8), (1144.8, 1535.5, -7.8)), and 2 still does not move. VERIFIED (the
print). INFERRED: the second is reached only past 4, the first past the
wall 2 stands against at x 1176. 1.1 mp_rocket read 281, UO 224, UO
mp_carentan 12, the nook set 33. VERIFIED (the runs).

**The fix.** A bot does not start a give way while a teammate gives way
to it (`give_way_among`: a `giving` entry whose mate is the bot). The
teammate makes room for it to walk on; given way itself, it stepped
aside for the next and the room went unused.
`bots::driver::tests::a_still_bot_gives_way_to_a_teammate_shunning_its_node`
(a third bot giving way to the guard) fails without the rule: the guard
steps to (96, 48, 0). VERIFIED (the test, run both ways). With the rule no link
starts: the traced runs (the ten mp_ship seeds below, UO mp_rocket seed
29, CoD4's eight) read none. VERIFIED (the print). 3.13.34's broader
rule, no give way while the bot itself shuns, cut 156 of the 965 starts
above; this one cuts the 35. The digest of `bot_match` mp_ship `tdm` seed 26, 3000 ticks,
reads the same serial and threaded. VERIFIED (the run).

Measured, master f722d9075 against the fix, the same draws: stalled,
gated, kills, deaths, suicides. `ship` is `bot_match` mp_ship `tdm` 10
bots 12 000 ticks; `carentan` and `arnhem` `tdm` 10 bots 6 000 ticks
seeds 1 to 32 on mp_carentan (1.1) and mp_arnhem (UO). The master `ship`,
`carentan` and `arnhem` rows read 3.13.49's fix rows to the count.
VERIFIED (the runs):

| Set | master | fix |
|---|---|---|
| 1.1 mp_rocket `re` 1-48 | 175, 305 358, 1103, 1103, 0 | 154, 314 088, 1103, 1103, 0 |
| UO mp_rocket `re` 0-31 | 165, 173 374, 790, 795, 1 | 164, 174 227, 780, 784, 0 |
| nook 49-192 | 13, 361 498, 5438, 5438, 0 | 0, 361 833, 5456, 5456, 0 |
| nook 49-192 redrawn | 9, 373 277, 5426, 5427, 1 | 0, 371 552, 5426, 5427, 1 |
| UO mp_carentan `re` 1-32 | 1, 14 927, 1247, 1252, 0 | 0, 14 501, 1248, 1254, 0 |
| `ship` 1-72 | 128, 295, 12 744, 12 765, 21 | 162, 237, 12 789, 12 810, 21 |
| `ship` 73-144 | 177, 248, 12 714, 12 723, 9 | 265, 371, 12 695, 12 702, 7 |
| `ship` 145-216 | 76, 140, 12 672, 12 685, 13 | 49, 120, 12 716, 12 727, 11 |
| `ship` 1-72 redrawn | 119, 219, 12 804, 12 816, 12 | 53, 133, 12 797, 12 811, 14 |
| `ship` 217-288 | 57, 365, 12 796, 12 814, 18 | 79, 314, 12 743, 12 761, 18 |
| `ship` 73-144 redrawn | 195, 284, 12 730, 12 755, 25 | 19, 63, 12 793, 12 818, 25 |
| `carentan` | 3, 55, 4158, 4158, 0 | 3, 3, 4111, 4111, 0 |
| `arnhem` | 0, 0, 2937, 2947, 0 | 0, 0, 2951, 2960, 0 |

- VERIFIED (the runs): the `re` sets sum 363 stalled on master and 318
  with the fix. Every `re` window with a link goes: 1.1 mp_rocket seed 44
  (21), UO mp_rocket seeds 6 (17) and 26 (16), the nook's 111 (13) and,
  redrawn, 147 (9), mp_carentan's 20 (1). The new one, UO mp_rocket seed
  29 (31, bot 2 at (9034, 6096, 342)), has no link in its match; the
  bot's one give way in the window, to bot 8 from 186.15 s, ran its 80
  ticks and walked it 79 units off.
- VERIFIED (the runs): the first two `ship` draws, the ones 3.13.34 and
  3.13.49 lead with, rise 305 to 427; all six fall 752 to 627. Of the
  fix's new or grown windows on the first two (seeds 8, 17, 32, 65, 86,
  99, 100, 115, 116 and 127, 22 windows), none has a link and 17 no give
  way of the stalled bot in their 12 s (the print); seeds 100 and 116
  stand at (2212..2334, 445..632, -64..-48), 3.13.49's hull crease.
- VERIFIED (the runs): suicides, falls among them, read 98 and 96 over
  the six `ship` draws and 32 and 29 over the sets asked (the `re` sets,
  the first two `ship` draws, `carentan`, `arnhem`); deaths 46 608 and
  46 607 there, and over all six `ship` draws 76 558 and 76 629 with
  kills 76 460 and 76 533.
- VERIFIED (the runs): CoD4 (`GAME=cod4`, mp_crash `war`, seeds 1 to 8)
  stalls 0 on both, kills 531 and 520, links 147 and 0; the 17 3.13.34
  saw on seed 7 do not come back on master. CoD2 (`GAME=cod2`, mp_toujane
  `tdm`, seeds 1 to 16) plays the same matches on both, 0 stalled, kills
  1446.
- Kept: the chain's windows go and the stall sum over every set falls
  (1118 to 948); on the sets asked alone it rises 671 to 748, all of it
  the first two `ship` draws.

Left open: mp_rocket's upper floor stalls with no link (1.1 seeds 5,
124 of the 175, 10, 17 and 26; UO seeds 1, 3, 11 and 16), not traced
past the print; seed 20's head-on pair, which parts only when a third
body moves.

### 3.13.53 A tank's wheel on an overhang's top, and routes that refuse what tilted probes strike, not kept, 2026-12-03

Retail has no bots; measured on vcod-server only.

3.13.46 left mp_cassino's hill under a building's overhang, where a tilted
hull's probes reach an underside the fit box misses. Measured on master
51df3b84a, release, `bot_match UO=1 GAMETYPE=tdm TICKS=1800 STALLS=1`,
`VCOD_BOT_THREADS=1`, one process a seed, seeds 1 to 400 on mp_cassino
plain and redrawn and on mp_kharkov plain, and `bot_vehicles`
(`ON_ONLY=1`, mp_cassino `tdm`, 1800 ticks, seeds 0 to 127), with a
temporary print of each driver's contact clock reaching 5 s
(`LEAVE_CONTACT_MS`) with its keys, of each back-off, and, for the traced
seeds, of each drive plan's nodes and each probe strike in
`Physics::collide`. "Clocks" count a driver's clock once, on the tick it
reaches 5 s. Seeds are `bot_match`'s, times the level's in ms.

**The samples.** VERIFIED (the print):

- 32 clocks on mp_cassino (14 plain, 18 redrawn) and 21 on mp_kharkov.
  Four stand on the hill: seeds 203 and 361 plain, 252 and 300 redrawn.
- Seed 252 redrawn: the route that brings the hull, planned at 43750 from
  (1087, -1362), runs past the hill's south-east foot: (1297, -1194),
  (1344, -1150), (1390, -1101), (1438, -1053), (1487, -1005). The hull
  climbs the slope beside it. Probe 2 strikes a sloped underside, normal
  (0.71, 0, -0.71), at 50450 from (1338, -1102), and from 51150 at (1352,
  -1038, 40), pitch -14.3 and roll 10.6, the underside (0, 0, -1), the
  box's end at z 118. The clock reaches 5 s at 55400 at (1358, -980, 46),
  pitch -12.1, roll 8.9.
- Seed 203 plain: the route planned at 72000 runs west along y -866 and
  turns south-west at (1632, -866) through (1584, -913), (1534, -960),
  (1487, -1005) and (1438, -1053). At 75450 the hull stands at (1440,
  -960, 42) on the hill's top, 65 north-west of that line. From 76900 its
  back right probe (5) strikes a face at y -862 and an underside whose
  bottom stands about 65 over the hull's origin, the hull almost level
  (pitch -1 to 0.1, roll -7.3 to -7.5), to the clock at 81850 at (1424, -987, 39) under
  backing keys.
- Seed 361 plain: the hull stands at (1313, -1059, 30) west of the hill
  from 68000; probe 5 strikes a sloped underside, normal (0.71, 0, -0.71),
  at pitch 11.6. The clock reaches 5 s at 76750 at (1330, -1027, 38)
  under a fight's hold.

**Why no key clears it.**

- The suspension (0x81331) traces a ray under each wheel from 100 over
  the wheel's point to 256 under it: `fld` of 100.0 (rodata 0xa6b1c) at
  0x814bc added to the start's z, of 256.0 (0xa6b20) at 0x814d0
  subtracted from the end's, `trap_Trace` at 0x81561, in
  `game.mp.uo.i386.so` (UO 1.51b). VERIFIED (the instructions).
  `Physics::suspension` does the same.
- At seed 252's clock pose the front left wheel's point, (1327, -896),
  stands under the overhang: its ray stops on the overhang's top at z 136,
  where one from 30 over it stops on the ground at 50. The other three
  wheels read 30 to 47. The plane through the four tilts the hull to
  pitch -19.8 and roll 23.4, past the -12.3 and 8.9 it holds. So do seed
  252's pose at 51150 (the front left wheel) and seed 361's (the back
  left), each ray on z 136. VERIFIED (a dump: `mp_vehicle_panzeriv`'s
  wheel tags, point traces under mask 0x10211).
- Each think the suspension eases pitch and roll toward that plane, so
  the probes on that wheel's side rise into the underside; `collide`
  puts back the committed pose, and the next think does the same. Seed
  203's is the other kind: a near level hull whose back probe reaches
  under a low underside. INFERRED (the port, the dump).
- That retail's hull stands the same way is INFERRED: the ray's
  constants are retail's, the rest is the port of 0x81331 and 0x827ab;
  no retail capture on this spot.

**The builds, measured and not kept.**

- "Refuse": a drive plan takes no edge where the hull, at rest at either
  end, heading along it and tilted to the plane its four corner wheels'
  rays find there, has a probe striking a face turned down (`normal.z`
  under 0, not a sweep begun in solid), over the static world under the
  vehicle's clipmask. An end whose plain edges all run within 2 degrees
  of level is not posed, a tilt within 4 degrees not swept, and the
  plan's start node's own edges are let through. The sweeps are a world
  only copy of `collide`'s, sharing its probe arithmetic; the results are
  cached and warmed beside the fits.
- From the logged poses the copy strikes with the probe `collide` struck
  with at all five poses tried: seed 252 at 51150 and at its clock, seed
  203, and 3.13.46's seeds 140 and 272.
  For a Panzer IV it refuses 1181 of mp_cassino's 51 506 plain edges, 289
  of them between nodes the hard fit passes, the hill's from (1299, -958)
  to (1488, -1144) among them, and 14 246 of mp_kharkov's 282 564 (4274).
  VERIFIED (the dump).
- "Cost": "refuse", and entering a node with a refused edge off it costs
  two grid steps more (as `TIGHT_STEPS`).
- Its test, dropped with it:
  `server::bot_vehicles::tests::a_route_keeps_off_a_slope_whose_tilted_probes_meet_an_overhang`,
  a ramp of 6-unit steps up to a flat top with an overhang 68 over the
  top past it. Master's plan climbs straight up under the overhang; with
  the Panzer IV's probes and wheels the route climbs where the overhang
  ends, and with no overhang straight up. VERIFIED (the test run).

The runs. "Clocks" split by the keys on that tick and by spot (3.13.46's
boxes; the hill's takes in one hull at z 1 at its south edge, seed 8
redrawn on both builds). VERIFIED (the runs and the print):

| Build | run | kills | suicides | stalled | gated | clocks | turning | forward | other | road | hill | ditch | back-offs |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| master | plain | 5427 | 16 | 51 | 67 | 14 | 6 | 6 | 2 | 1 | 2 | 0 | 400 |
| master | redrawn | 5326 | 10 | 311 | 420 | 18 | 3 | 9 | 6 | 4 | 2 | 2 | 422 |
| refuse | plain | 5406 | 17 | 51 | 67 | 13 | 4 | 6 | 3 | 1 | 2 | 0 | 405 |
| refuse | redrawn | 5339 | 10 | 311 | 386 | 20 | 7 | 8 | 5 | 4 | 3 | 2 | 424 |
| cost | plain | 5413 | 18 | 51 | 97 | 17 | 11 | 3 | 3 | 1 | 1 | 0 | 373 |
| cost | redrawn | 5354 | 10 | 232 | 286 | 21 | 6 | 11 | 4 | 2 | 2 | 1 | 418 |

The same on mp_kharkov, seeds 1 to 400 plain. VERIFIED (the runs and the
print):

| Build | kills | suicides | stalled | gated | clocks | turning | forward | other | back-offs |
|---|---|---|---|---|---|---|---|---|---|
| master | 1247 | 6 | 304 | 304 | 21 | 1 | 19 | 1 | 1405 |
| refuse | 1243 | 6 | 304 | 304 | 22 | 1 | 20 | 1 | 1394 |
| cost | 1237 | 5 | 346 | 426 | 21 | 1 | 17 | 3 | 1396 |

`bot_vehicles` (`ON_ONLY=1`, mp_cassino `tdm`, 1800 ticks, seeds 0 to
127, one process a seed). VERIFIED (the runs):

| Build | kills | vehicle kills | boardings | seated bot-ticks | driven | stuck kills |
|---|---|---|---|---|---|---|
| master | 1778 | 700 | 802 | 398 499 | 1 328 693 | 3 |
| refuse | 1757 | 690 | 803 | 397 148 | 1 313 832 | 2 |
| cost | 1771 | 684 | 808 | 400 122 | 1 331 623 | 4 |

- VERIFIED (the runs): "refuse" moves 145 of the 1200 games, "cost" 722.
  Under "refuse" seeds 203 and 361 plain and 252 redrawn print master's
  summary line and reach their hill clock on master's tick: no route in
  those games took a refused edge. Seed 300 redrawn moves and reaches
  none; seed 321 redrawn gains one at (1446, -966, 40).
- VERIFIED (the runs): the clocks read 32, 33 and 38 on mp_cassino and
  21, 22 and 21 on mp_kharkov. "Refuse" moves kills -21, +13 and -4 and
  `bot_vehicles`' 1778 to 1757; "cost" raises mp_kharkov's `gated` 304 to
  426 and cuts `bot_vehicles`' vehicle kills 700 to 684.
- The hulls reach the hill off their route: wide of a bend (seed 203, 65
  off), up the slope beside a route along its foot (seed 252), or held by
  a fight where a back-off left them (seed 361). A route that refuses the
  hill's edges changes nothing there, and one kept a node clear of them
  moves the games but not the count. INFERRED (the runs, the print).
- None kept.

Left open:

- A driver that keeps its hull off a spot where its rest pose strikes
  from above: the same pose and sweeps run on the point the hull steers
  through, braking or steering back to the route before a wheel passes
  under an overhang.
- Seed 203's spot at (1478, -885): an underside about 65 over the
  hull's origin, which a level hull's back probe reaches with 7 degrees of roll.

### 3.13.54 mp_cassino's ledge: an LMG laid down where it could not stand again, 2026-12-03

Retail has no bots; measured on vcod-server only.

3.13.33 left the ledge round (5776..5815, -1959..-1903, 82) open: from
81fdb693b no seed of 0 to 39 stood there. Measured again on master
2680d2f9c, release, `VCOD_BOT_THREADS=1`, `bot_match UO=1
MAPS=mp_cassino GAMETYPE=ctf BOTS=10 TICKS=3600 STALLS=1`. VERIFIED
(the runs):

- Seeds 27 and 20, the old repro: stalled 0 each, no window on the
  ledge. Seeds 1 to 64: stalled 640, none at z 82 on the ledge.
- Seeds 65 to 256: stalled 4768, of them seeds 207 (1544), 198 (849),
  223 (250) and 119 (76) with the origin held to a unit or two at x
  5776, z 82 ((5776, -1888), (5776, -1965), (5776, -1924), (5776,
  -2072)).

Traced on seed 207, bot 1, with a temporary per-tick print of the
body (stance, ground, sight, cmd, waypoints) and of a 30, 50 and 70
tall box (`MASK_PLAYERSOLID`, no bodies) traced in place at the origin.
VERIFIED (the trace):

- Tick 1242: the bot jumps from the step at 52 onto the ledge standing,
  and walks west at up to 182 units/s. From tick 1246, at (5784.65,
  -1919.45, 82.02), all three boxes start solid at its origin, as in
  3.13.33 and bot-objectives.md 13.9: the move let the standing box into
  the patch's edge.
- Tick 1246 it draws its LMG for a fight and holds the sight button
  (`Bot::bipod`). At tick 1254 the deploy lays it prone at (5778.39,
  -1919.11, 82.02) (`pmove::uo::ads_flag`, coduo-movement.md 7).
- After the fight it holds no stance key and stays prone: the rise finds
  no box that fits (`pmove::update_stance`). To tick 2700 it crawls a few
  units at most, under the follower's keys and the unstick heading.
- It is on the ground throughout, so `Bot::wedged` never counts it:
  that clock runs only for a body at rest off the ground. Its health
  stays 100 to tick 2700, so no `kill` came from the stranded clock
  either (`STRAND_TICKS`).

bot-objectives.md 13.9's rule keeps a standing bot with no stand room
(`BotView::stand_room`) off the crouch and prone keys. The LMG's deploy
goes prone through the sight button instead, so the rule never saw it.
The fix (`Bot::no_rise`, read by both): a standing bot on the ground
with no stand room presses no deploy either. `Bot::bipod` takes it as a
refused deploy and rests the button (`LMG_REST_TICKS`), so the pistol
comes out for the fight
(`bots::fight::tests::an_lmg_bot_does_not_deploy_where_it_could_not_stand_again`,
which fails with the rule taken out). VERIFIED (the test).

Master c03d18ca6 (3.13.51 merged) against the fix merged with it,
release, `VCOD_BOT_THREADS=1`, `STALLS=1 VERBOSE=1`. UO: mp_cassino
`ctf` as above, and `tdm` with 6 bots and `TICKS=1800`. 1.1:
`MAPS=mp_ship GAMETYPE=tdm BOTS=10 TICKS=12000`, `MAPS=mp_carentan
GAMETYPE=tdm TICKS=6000` with 6 and 10 bots. Falls count `MOD_FALLING`.
VERIFIED (the runs):

| Run | master: stalled, gated, deaths, suicides, falls | fix: the same |
|---|---|---|
| mp_cassino (UO) `ctf` 1-64 | 640, 336487, 1502, 5, 0 | 640, 336648, 1505, 5, 0 |
| mp_cassino (UO) `ctf` 65-256 | 4768, 1064498, 4468, 52, 0 | 2085, 1060081, 4483, 53, 0 |
| mp_cassino (UO) `tdm` 1-400 | 0, 16, 5396, 17, 0 | 0, 16, 5396, 17, 0 |
| mp_cassino (UO) `tdm` 1-400, redrawn | 2, 99, 5404, 11, 0 | 2, 99, 5404, 11, 0 |
| mp_ship 1-72 | 108, 264, 12771, 19, 18 | 108, 264, 12771, 19, 18 |
| mp_ship 73-144 | 118, 217, 12779, 11, 11 | 118, 217, 12779, 11, 11 |
| mp_ship 145-216 | 25, 64, 12740, 14, 13 | 25, 64, 12740, 14, 13 |
| mp_ship 1-72, redrawn | 59, 191, 12800, 20, 20 | 59, 191, 12800, 20, 20 |
| mp_carentan 1-32 | 0, 0, 2494, 0, 0 | 0, 0, 2494, 0, 0 |
| mp_carentan 1-32, 10 bots | 6, 58, 4144, 0, 0 | 6, 58, 4144, 0, 0 |

- The ledge seeds with the fix: 207 1544 to 36 (none on the ledge), 198
  849 to 0, 223 250 to 0, 119 76 to 0. No window stands on the ledge at
  z 82 in seeds 65 to 256 but seed 247's (52 on both), a bot that came up
  from the stair at z 22 inside the 12 s. VERIFIED (the runs).
- The `ctf` suicides are tank blasts and crushes (`MOD_EXPLOSIVE` of
  10000 from a turret, `MOD_CRUSH_TANK`), own frags and `MOD_SUICIDE`
  (2 on master, 1 with the fix in 65 to 256); none a fall. VERIFIED
  (`VERBOSE=1`).
- The rule reads only an LMG (`BotView::lmg`, UO's rules), so 1.1's runs
  read the same to the count. So does UO `tdm`. VERIFIED (the runs).
- On master 2680d2f9c, before 3.13.51, the UO rows and the fix's read
  the same as above, and mp_ship 1-72 read 108, 264, 12759, 19, 18 on
  both. VERIFIED (the runs).

Again once master had moved to 7b95861cd (3.13.52 and 3.13.55 merged):
master against the branch merged with it (0a4365c12), same runs. The
other mp_ship and mp_carentan rows were not run again: the rule never
reads a 1.1 body. VERIFIED (the runs):

| Run | master: stalled, gated, deaths, suicides, falls | fix: the same |
|---|---|---|
| mp_cassino (UO) `ctf` 1-64 | 703, 341081, 1504, 7, 0 | 703, 341260, 1505, 5, 0 |
| mp_cassino (UO) `ctf` 65-256 | 3040, 1057814, 4482, 53, 0 | 1865, 1056399, 4496, 54, 0 |
| mp_cassino (UO) `tdm` 1-400 | 0, 16, 5409, 17, 0 | 0, 16, 5409, 17, 0 |
| mp_cassino (UO) `tdm` 1-400, redrawn | 2, 99, 5404, 11, 0 | 2, 99, 5404, 11, 0 |
| mp_ship 1-72 | 170, 244, 12807, 17, 13 | 170, 244, 12807, 17, 13 |

- On that master seed 207 no longer stands on the ledge (31 stalled
  either way); 198 849 to 0, 223 250 to 0, 119 76 to 0. Seed 247's 52
  stay. The suicides are tank blasts and crushes, own frags and
  `MOD_SUICIDE` (2 on master, 1 with the fix in 65 to 256), none a fall.
  VERIFIED (the runs, `VERBOSE=1`).

Left open: a body already prone that crawls into such a spot (13.9's
first trace) still stays down. INFERRED (the code): `Bot::no_rise`
reads only a standing body, so it guards the way down and not the crawl.

### 3.13.55 Push-offs under fire, measured again, 2026-12-03

Retail has no bots; measured on vcod-server only, release, 1.1, master
c03d18ca6, `VCOD_BOT_THREADS=1`. 3.13.45 found the fight taking a
push-off's jump tick and its brake, the jump reflected off the fight's
view and flown along the face. 3.13.49 has since left the climb its view
and keys on the rungs. Counted again with a temporary per-flight print in
`Bot::think`: from the jump tick to the landing, the rungs grabbed again
or death, whether an enemy was in sight, whether the cmd left the
push-off's view or keys on the jump tick and on each brake tick, and the
velocity on the first tick off the rungs. The print build reads master's
rows below to the count. The sample: `tdm` mp_ship 10 bots 12 000 ticks,
seeds 1-72, 73-144, 145-216 and 1-72 redrawn. VERIFIED (the print):

- 4 521 push-offs: 4 317 landed, 107 grabbed the rungs again, 97 died in
  the air. Under fire (an enemy in sight on any tick of the flight): 566,
  of which 450 landed and 35 grabbed the rungs.
- Under fire the jump tick was taken on 6 flights, each from a body on
  the floor at a foot (`on_ground` with the rungs in reach, where
  3.13.49's rule does not hold); 16 more were taken with no enemy in
  sight. None of the 22 came back onto the rungs. 3.13.45's mechanism no
  longer sends a flight back.
- The fight still takes the brake: 582 flights, 29 back on the rungs.
- Split by the take-off: clean (out from the face 120 or more, along it
  under 10), along (more along the face than out), short (the rest),
  deaths left out:

| Take-off | calm: landed, rungs | under fire: landed, rungs |
|---|---|---|
| clean | 3 776, 48 (1.3%) | 419, 18 (4.1%) |
| short | 52, 7 | 13, 3 |
| along | 39, 17 | 18, 14 |

None of the along or short take-offs under fire had its jump tick taken:
the jump faced the rungs, and the velocity turned on the take-off itself.
VERIFIED (the print). INFERRED (the numbers): in `tdm` 1-144 a calm
flight from (3280, 569, -55), yaw 0 against the normal (-1, 0), left at
(-65, 64, 147): (-128, 0)
clipped on a plane at 45 degrees gives (-64, 64), the bevel at a box's
corner, a body standing behind the climber. A clean take-off came back
from 7 units out six ticks later: stopped, then the brake brought it in,
as 3.13.45 found for a body in the flight. More of both come back under
fire, where the bodies crowd the hold ladder's foot (3.13.42) and the
enemy can be one of them.

The stalls: of the `STALLS=1` samples within the push-off ladders' x
bands, none stands in a push-off. `tdm` 73-144 seed 141's bot 2, the
nearest, hangs on the x 3354 ladder 10 over the node at its foot (3370,
508, 56), and its 12 s window holds no push-off. VERIFIED (the print over
that seed). The others stand off the rungs, or hang on them with a
waypoint outside `nav::push_off`'s window of a jump under to a step over
(44 and 179 over, 112 under). VERIFIED (the samples).

The master rows, `STALLS=1`. `tdm` is `bot_match` mp_ship 10 bots 12 000
ticks: stalled, gated, kills, deaths, suicides, falls (`MOD_FALLING`
deaths, among the suicides). `ship_stalls` is 3.12's set (seeds 1-1535
odd): stalled / falls, edges given up (by a body). `carentan` and
`arnhem` are `bot_match` `tdm` 10 bots 6 000 ticks seeds 1-32 on
mp_carentan (1.1) and mp_arnhem (UO). VERIFIED (the runs):

| Set | master c03d18ca6 |
|---|---|
| `tdm` 1-72 | 108, 264, 12 752, 12 771, 19, 18 |
| `tdm` 73-144 | 118, 217, 12 768, 12 779, 11, 11 |
| `tdm` 145-216 | 25, 64, 12 726, 12 740, 14, 13 |
| `tdm` 1-72 redrawn | 59, 191, 12 780, 12 800, 20, 20 |
| `tdm`, the four | 310, 736, 51 026, 51 090, 64, 62 |
| `ship_stalls` | 162 / 2, 3 077 (280) |
| `carentan` | 6, 58, 4 144, 4 144, 0, 0 |
| `arnhem` | 0, 0, 2 937, 2 945, 0, 0 |

No fix: the fight's view no longer turns a push-off, and the 35 flights
under fire that came back in 288 matches took off as the calm ones that
came back did, and stand in no stall window. Left open: those take-offs, calm or
under fire.

### 3.13.56 mp_cassino's raised road as a corridor, a route cost measured and held, 2026-12-03

Retail has no bots; measured on vcod-server only.

3.13.46 left the raised road's corridor, where no node from y -2160 to
-2310 has room for a tank's full half width. Measured again as 3.13.53
was: release, `bot_match UO=1 GAMETYPE=tdm TICKS=1800 STALLS=1`,
`VCOD_BOT_THREADS=1`, one process a seed, seeds 1 to 400 on mp_cassino
plain and redrawn and on mp_kharkov plain, and `bot_vehicles`
(`ON_ONLY=1`, mp_cassino `tdm`, 1800 ticks, seeds 0 to 127), with a
temporary print of each driver's contact clock reaching 5 s
(`LEAVE_CONTACT_MS`) and of each back-off. "Road" counts the clocks in
3.13.46's box (x 2250..2460, y -1880..-2420), "corridor" those from y
-2160 to -2310 in it. Seeds are `bot_match`'s, times the level's in ms.

**The samples.** On master c03d18ca6 the road holds 6 of mp_cassino's
31 clocks, all plain (seeds 90, 113, 215, 293, 297, 311), two of them in
the corridor (90, 297); seed 355 stands just north of the box, at
(2314, -1853). Master d8af30042 reaches the same seven clocks on the same
ticks. VERIFIED (the print). A per-tick print of each driver's hull,
keys, waypoint and plans, and of each probe strike in `Physics::collide`,
over those seven games on c03d18ca6. VERIFIED (the print):

- Seeds 90, 297 and 311, northbound: the route runs up x 2256 and turns
  into the corridor's south mouth by the diagonal (2256, -2312), (2304,
  -2257), (2352, -2210), (2352, -2163). The hull leaves x 2231..2256 at
  yaw 45 to 65, steering at the look-ahead (2352, -2115..-2015), and
  enters at that angle. Seed 297's front right probe strikes the face at
  x 2408 at 53100 from (2282, -2248), yaw 42.6 (the box's end at (2384,
  -2216), normal -x); seed 311's the corner face at 50000 from (2286,
  -2241), yaw 48.1 (normal (-0.82, 0.58, 0)); seed 90's front left the
  west building's south side at 76650 from (2253, -2258), yaw 58.3 (the
  box's end at (2264, -2158, 108)). Each grinds there to its 5 s.
- Seeds 215 and 293, southbound from inside the road: the route runs
  down x 2352 and turns west at (2352, -2163) for (2256, -2259). From
  (2349..2370, -1950..-2060) the look-ahead already stands past the bend,
  at (2304, -2209) or (2256, -2259), and seed 215's front right probe
  strikes the face at x 2269 at 60350 from (2349, -2015), yaw -100.2 (the
  box's end at (2293, -2095), normal +x).
- Seed 113, southbound, enters at the north mouth from (2255, -1776) and
  runs wide of the bend: at 82300 from (2330, -1849), yaw -102.4, its
  front right probe strikes a face at the box's end (2278, -1912), normal
  (0.99, 0.11, 0).
- Seed 355: a hull at (2345, -2077) facing south plans north and turns in
  place; its probes strike the wall at x 2458 (the box's end at (2436,
  -1898)) and the face at x 2269.

**No x has room, and the tight cost picks the diagonal.**

- The face at x 2269 runs to y -2132, the corner face from (2448, -2168),
  x 2408 from y -2216 (3.13.46). A box of 70 at y -2160 reaches from y
  -2230 to -2090 and needs x - 70 >= 2269 and x + 70 <= 2408: no x
  passes. INFERRED (3.13.46's dump, the numbers).
- A dump of the graph's nodes and their three fits (`HullSize::radii`):
  x 2352 has the hard fit only from y -2160 to -2304, the full width at
  -2112 and -2352; x 2304 the hard fit only at -2208, the full width from
  -2256 south; x 2256 the full width from -2256 south. VERIFIED (the
  dump). A route from the south enters two such nodes by the diagonal and
  four straight up x 2352, so `TIGHT_STEPS` itself makes the bend at the
  mouth the cheaper way. INFERRED (the costs).
- Open ground west of the road (x 1680..2160) joins its north and south
  ends: x 1872 has room for the full width from y -2068 to -2211, and
  plans in the print run that way as well as down the road. VERIFIED (the
  dump, the plans).

**The build, measured and held.** A node with no room for the full half
width whose drivable neighbours (no jump or leap, no rise past a step)
include two or more the hull fits on with no room for it either costs
`CORRIDOR_STEPS` (held, 4) grid steps more on top of `TIGHT_STEPS`
(`search`). A single gap a wall's thickness deep costs as before. It
marks 434 of mp_cassino's 804 nodes with the hard fit only and 2408 of
mp_kharkov's 4061 under a Panzer IV. VERIFIED (the dump). Its test,
held with it,
`server::bot_vehicles::tests::a_route_keeps_out_of_a_corridor_with_no_room_for_the_full_width`
(held; a lane four nodes long between walls 35 off it, a way round ten
grid steps longer), fails with `CORRIDOR_STEPS` at 0: the route runs
down the lane. VERIFIED (the test, run both ways).

Screened first on c03d18ca6, mp_cassino plain only, against master's
20 clocks and 6 on the road: the cost 18 and 3; "line", the look-ahead
taken no farther than the first node whose straight line from the hull
passes more than half a grid step off a route node short of it with the
hard fit only (3.13.36's "corridor" kept to those nodes), 18 and 3 with
kills 5330 against 5349; both, 19 and 3. VERIFIED (the runs). "Line" is
not kept.

The runs, master d8af30042 against the cost on it. VERIFIED (the runs
and the print):

| Build | run | kills | deaths | suicides | falls | stalled | gated | clocks | turning | forward | other | road | corridor | back-offs |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| master | mp_cassino plain | 5362 | 5409 | 17 | 0 | 0 | 16 | 20 | 7 | 10 | 3 | 6 | 2 | 435 |
| cost | mp_cassino plain | 5373 | 5410 | 12 | 0 | 0 | 11 | 18 | 9 | 7 | 2 | 3 | 1 | 428 |
| master | mp_cassino redrawn | 5360 | 5404 | 11 | 0 | 2 | 99 | 11 | 3 | 4 | 4 | 0 | 0 | 412 |
| cost | mp_cassino redrawn | 5347 | 5387 | 12 | 0 | 2 | 99 | 10 | 2 | 5 | 3 | 1 | 1 | 406 |
| master | mp_kharkov plain | 1246 | 1266 | 6 | 0 | 304 | 304 | 21 | 1 | 19 | 1 | - | - | 1400 |
| cost | mp_kharkov plain | 1232 | 1255 | 7 | 0 | 304 | 304 | 18 | 0 | 16 | 2 | - | - | 1350 |

`bot_vehicles`. VERIFIED (the runs):

| Build | kills | vehicle kills | boardings | seated bot-ticks | driven | stuck kills |
|---|---|---|---|---|---|---|
| master | 1777 | 694 | 778 | 398 217 | 1 300 843 | 3 |
| cost | 1794 | 697 | 782 | 398 892 | 1 300 213 | 3 |

- VERIFIED (the runs): the cost moves 107, 96 and 63 of the 400 games of
  each run. Over the three the clocks read 52 against 46, the road's 6
  against 4, the corridor's 2 against 2; `stalled` 306 both, `gated` 419
  against 414, suicides 34 against 31, falls none, deaths 16 079 against
  16 052 (the plain run's 5409 against 5410), kills 11 968 against
  11 952. The same build on c03d18ca6 read 46 clocks to master's 52 and
  `stalled` 306 to 306.
- VERIFIED (the print): under the cost, of master's road clocks, seeds 215, 293, 297 and
  311 reach none; 90 and 113 reach theirs on master's tick. Seed 90's
  goal, (2352, -2115), stands on the road; seed 113's roam is still sent
  down it from the north mouth. Two are new. Seed 134 plain: a hull
  standing in the corridor at (2329, -2196) drives north, and its front
  probes strike a face at y -2126 (normal (0, -1, 0), the box's end at
  (2342, -2126, 71)), the rubble bump's south side, from 79300 to its 5 s
  at 84250. Seed 338 redrawn: a hull at (2340, -2173) facing south turns
  in place for a waypoint north, its back probes on the face at x 2269
  and the wall at x 2458, to its 5 s at 68650.
- INFERRED (the runs): each move is within a run's noise (one standard
  error of kills about 60, 3.13.46; of 52 clocks about 7). The cost takes
  away the clocks of routes that chose the road through its mouths'
  bends, and leaves those that start or end in it.
- Held, not merged: against the rule a bot fix is kept by (stalls and
  clocks down, falls and deaths not up), `stalled` does not move; the
  clocks and `gated` fall; the deaths fall over the three runs and rise
  by one in the plain one, and every move is within the noise. Master's
  routes still pay only `TIGHT_STEPS` in the corridor and take the
  diagonal into its mouth. INFERRED (the runs).

Left open:

- A hull in the corridor that has to turn round (seed 338, c03d18ca6's
  355, 3.13.46's 246): a departure that backs out along the corridor to
  where it has room.
- The rubble bump's south side at y -2126, struck head-on by a hull
  driving north up the corridor (seed 134, 3.13.46's 346).
- A goal on the road itself (seed 90): no route keeps out of where it
  ends.
- The held cost itself, should a measure with more games show the
  stalls fall.

### 3.13.57 A chest-high point goal mapped to a dead end beside it, 2026-12-03

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`, master 50a1b3920. 3.13.47 left UO
mp_arnhem's spot at (-1968, 378 to 425, 48 to 96) untraced, and 3.13.51
saw a bot there jump for the top (-1968, 378, 84) from under it and fall
back.

**Re-measured.** `bot_match UO=1 MAPS=mp_arnhem GAMETYPE=tdm BOTS=10
TICKS=6000`: seeds 1 to 32 stall 0 (3.13.47's seed 23 no longer stalls
there), redrawn 12, 33 to 96 147, 97 to 160 122. The spot stalls on the
wider draw: seed 57 (26, bot 7) and seed 151 (bot 2, its window begun at
(-2038, 347, 48)). VERIFIED (the runs).

**The goal.** A temporary per-tick print of the follower on both bots
(origin, velocity, goal, waypoint, the plan's next nodes, the jump cue
and holds, ticks of 50 ms). VERIFIED (the print):

- Seed 57, t1337 (66.85 s): bot 7 walks north up the floor along x -1872
  when its goal turns to the point (-1865.8, 484.4, 95.5), then (-1873.7,
  488.2, 95.6): a noise (`Bot::recall_goal`), heard chest high
  (`sight::gunfire`, 40 over the shooter's feet) over the floor at 54.
  `NavGraph::goal_node` maps it to node (-1968, 425, 96), 113 across and
  level with the point, not to (-1872, 477, 54), 11 across and 42 under:
  `nearest` weighs height four times, 115 against 177.
- The node at 96 is a dead end: its three edges go back down. The
  bot turns back west, jumps from (-1968, 334, 48) onto (-1968, 378, 84),
  walks to the node, is walked out (`Follower::arrival`) and heads at the
  point. It steps off onto a shelf at (-1943, 425, 84) and stands there
  pressed at the point (30 ticks at rest over the three rounds), slips
  back to 48 and plans to the same node, three rounds, until the noise is
  forgotten at t1555 and the goal turns to a roam.
- Seed 151, t2166 to t2334: a noise at (-1852.4, 400.9, 91.0) over the
  floor at 48 maps to the same node, and bot 2 loops the same way.
- No goal flip and no follower fault: the point held within 10 units, and
  every plan led to the node the point mapped to.

**The jumps onto (-1968, 378, 84).** Walked under UO's rules in a
temporary lib test as the build's re-proof walks them (`as_a_bot`,
`walk_as` aimed at `NavGraph::aim`). VERIFIED (the walks, point traces):

- From (-2016, 329, 48), (-1968, 334, 48) and (-2016, 376, 48) the walk
  lands from the node, from 2 to either side, 4 short, 8, 16 and 24 on,
  and from 8 to either side but one start, which is blocked.
- From (-2016, 425, 48), aimed (-1962.4, 384.2), the walk lands from the
  node and falls from 2 to one side, from 4 short and from 8 to that side:
  shaky by `NavGraph::drop_shaky_jumps`' rule. It stays because every edge
  into the top is a jump, so `walks_round` finds no walked way there.
- Point traces put the floor at 84 at x -1952 and over, y 384 and over;
  at the node's own spot they read 48. The node stands on a block's
  corner, its box over the block by a few units. INFERRED: a body that
  takes the (-2016, 425) edge off the line lands beside the corner and
  falls back, as 3.13.51's seed 13 did.

The walks set off at rest on the foot; a bot comes onto the edge at a run
and off a turn. Bots come here only for the dead end past the top: it
leads nowhere else. INFERRED (the graph's edges there and the print).

**The fix.** A point goal is mapped to a node from the floor under it:
`goal_floor` drops a point trace up to `VIEW_STAND` from the point
(`nav::probe::floor_under`) and maps that to a node, in `Follower::follow`,
`walled_off` and `arrival`. The point itself is still what a walked-out
plan heads at. A point already on a floor maps as before.
`nav::follower::tests::a_chest_high_point_goal_maps_to_the_node_on_the_floor_under_it`
(a point 40 over a floor node, a block's top 60 across and level with it)
fails without the rule: the destination is the top. VERIFIED (the test,
run both ways). The graph is unchanged: the build code is untouched, and
mp_arnhem UO `tdm`'s `nav_build` digest reads `5491b82227c148c0`.

**Measured**, master 50a1b3920 against the fix on it: stalled, gated,
kills, deaths, suicides, falls (`MOD_FALLING` among the suicides).
`arnhem` is the set above, `ship` `bot_match` mp_ship `tdm` 10 bots
12 000 ticks, `carentan` mp_carentan `tdm` 10 bots 6000 ticks, `cassino`
UO mp_cassino `tdm` 1800 ticks (6 bots, 3.13.48's set). `ship_stalls` is
3.12's set (seeds 1 to 1535 odd): stalled, falls, deaths, edges given up
(by a body). Master has since moved to d8af30042, which changes nothing
under `crates/server/src` (`bot_match` gained its fall count), so the
branch merged with it plays these matches. VERIFIED (the runs):

| Set | master | fix |
|---|---|---|
| UO `arnhem` 1-32 | 0, 0, 2942, 2950, 0, 0 | 5, 5, 2993, 3009, 1, 0 |
| UO `arnhem` 33-96 | 147, 151, 5827, 5852, 1, 0 | 45, 89, 5851, 5890, 3, 0 |
| UO `arnhem` 97-160 | 122, 126, 5850, 5884, 2, 0 | 8, 53, 5928, 5958, 3, 0 |
| `ship` 1-72 | 170, 244, 12 790, 12 807, 17, 13 | 122, 131, 12 994, 13 009, 15, 11 |
| `ship` 73-144 | 128, 163, 12 843, 12 852, 9, 9 | 58, 76, 12 929, 12 937, 8, 7 |
| `ship` 145-216 | 340, 346, 12 690, 12 704, 14, 13 | 41, 236, 12 917, 12 926, 9, 9 |
| `ship` 1-72 redrawn | 42, 157, 12 767, 12 791, 24, 24 | 112, 347, 12 908, 12 920, 12, 11 |
| `carentan` 1-32 | 6, 6, 4086, 4086, 0, 0 | 0, 0, 4034, 4034, 0, 0 |
| UO `cassino` 1-400 | 0, 16, 5362, 5409, 17, 0 | 0, 31, 5484, 5529, 14, 0 |
| Total | 955, 1209, 75 157, 75 335, 84, 59 | 391, 968, 76 038, 76 212, 65, 38 |
| `ship_stalls` | 162, 2, 0, 3074 (280) | 162, 2, 0, 3077 (281) |

- VERIFIED (the runs): stalls fall in every set but `ship` 1-72 redrawn
  (42 to 112) and `arnhem` 1-32 (0 to 5); the arnhem spot's windows go
  (seed 57 and 151 stall 0 there). The redrawn draw's new windows are in
  seeds 5, 12, 45, 57, 59, 60, 64 and 65, master's in 13, 15, 16, 43 and
  54: games the change moved, no shared spot.
- VERIFIED (the runs): falls 59 to 38, suicides 84 to 65. Kills rise 881
  and deaths 877 (1.2%): deaths less kills read 178 and 174. The fix's
  arnhem suicides are two `MOD_SUICIDE` respawns of a bot out of ammo
  (`Bot::dry`), one of a bot wedged in the air at (-744, 1728, 69), and
  two wounded bots finished by a `trigger_hurt` at (1965, 1120, 102);
  master's are three of its own grenades. VERIFIED (a temporary print of
  each `kill` asked for and of each death's spot).
- INFERRED: the kills rise because a bot heading for a noise now walks to
  the floor the shooter stands on, where it meets him.

Stalls fall 955 to 391, falls 59 to 38 and suicides 84 to 65, but
deaths rise with the kills: not merged on that count, the fix held on its
branch. Left open: the jump edge from (-2016, 425, 48), shaky and kept
for want of a walked way round, and mp_arnhem's other stall area round
(90 to 300, 1750 to 1970, 128 to 200), on master and the fix alike.

### 3.13.58 The corner beside the hold ladder's block, measured again, 2026-12-03

Retail has no bots; measured on vcod-server only, release, 1.1, master
7b95861cd, `VCOD_BOT_THREADS=1`, `STALLS=1`. 3.13.49 left open the
corner at (3288.9, 596.1, -64), 16 north of the hold ladder's rungs,
where a body that had left them pressed at the head (3297, 576, 56) off
the climb's line from the floor node (3264, 602, -64). Counted again over
`tdm` mp_ship 10 bots 12 000 ticks, seeds 1-72, 73-144, 145-216 and 1-72
with `REDRAW=1`, from each stalled window's first line. VERIFIED (the
runs):

- The corner (3270..3305, 575..615, under -40): no stalled window in the
  288 matches, and no gated sample.
- Both hold ladders' feet and rungs (x 3230..3320, y ±(400..700), under z
  60), 3.13.49's box: no stalled window. Four gated samples (every 20th
  gated bot-tick), seeds 51, 54 and 61, stand at the other hold ladder,
  y -406..-471, none at the corner. `ship_stalls`' five windows stand
  elsewhere.
- The 680 stalled bot-ticks of the four draws stand elsewhere, among them
  3.13.49's hull crease at (2212..2359, 417..593, -64..-48), the x 3354
  ladder (3369, 506, 66), the x 3808 ladder, the crates at (6142..6259,
  -173..416, 56..129) and the stern at (6622..6849, ±(303..434),
  -64..56).

The master rows. `tdm`: stalled, gated, kills, deaths, suicides, falls.
`ship_stalls` is 3.12's set (seeds 1-1535 odd): stalled / falls, edges
given up (by a body). `carentan` and `arnhem` are `bot_match` `tdm` 10
bots 6 000 ticks seeds 1-32 on mp_carentan (1.1) and mp_arnhem (UO).
VERIFIED (the runs):

| Set | master 7b95861cd |
|---|---|
| `tdm` 1-72 | 170, 244, 12 790, 12 807, 17, 13 |
| `tdm` 73-144 | 128, 163, 12 843, 12 852, 9, 9 |
| `tdm` 145-216 | 340, 346, 12 690, 12 704, 14, 13 |
| `tdm` 1-72 redrawn | 42, 157, 12 767, 12 791, 24, 24 |
| `tdm`, the four | 680, 910, 51 090, 51 154, 64, 59 |
| `ship_stalls` | 162 / 2, 3 074 (280) |
| `carentan` | 6, 6, 4 086, 4 086, 0, 0 |
| `arnhem` | 0, 0, 2 942, 2 950, 0, 0 |

No fix: the corner holds no stall to measure a change against. Why the
body in 3.13.49's seed 77 moved north off the rungs at t7764 stays
untraced; that seed (in 73-144) now stalls 0.

### 3.13.59 mp_kharkov's two clock spots: a building's corner and a bench, traced, 2026-12-04

Retail has no bots; measured on vcod-server only.

3.13.46 left mp_kharkov's forward-key contact clocks untraced: four at
(1944..1964, -5491..-5506) and three at (-1118..-918, -2093..-2025).
Measured on master 684f2bd20, release, `bot_match UO=1 GAMETYPE=tdm
TICKS=1800 STALLS=1`, `VCOD_BOT_THREADS=1`, seeds 1 to 400 on mp_kharkov
plain and on mp_cassino plain and redrawn, and `bot_vehicles`
(`ON_ONLY=1`, mp_cassino `tdm`, 1800 ticks, seeds 0 to 127), with a
temporary print of each driver's contact clock reaching 5 s
(`LEAVE_CONTACT_MS`) with its keys, the vehicle's kind and the back-offs
in it, and, for the traced seeds, a per-tick print of the hull, keys,
contact clock, the route's next node and look-ahead node and each plan's
nodes with their fits, and of each probe strike in `Physics::collide`
(the pass, the probe, the normal, the box's end, the hull's pose). A
temporary dump read the ground (a point trace down from z 400 under mask
0x201, and under 0x200 alone) every 8 units over both spots, and each
graph node's three fits (`HullSize::radii`), from the live collision
world once the level's script had run. Seeds are `bot_match`'s, ticks
the level's.

**The samples.** All seven clocks reach 5 s on master again. Spot A's
four (seeds 52, 61, 227, 254) are tanks; spot B's three
(12, 145, 154) are four-wheels. VERIFIED (the print).

**Spot A is a gap a tank's probes do not pass.** A building's east face
stands at x 1856 from y -5380 to its south face at y -5500..-5508. A
stoplight (`misc_model` `o_rs_prp_stoplight` at (1934, -5638, 7)) stands
in a vehicle clip (mask 0x200 only) over (1916..1950, -5612..-5660),
sloped (normal z 0.45) and up to 176 over the ground; the corner and the
clip are about 128 apart. A lamppost's clip runs from (2016, -5516) to
(2088, -5556). VERIFIED (the dump, the BSP's entity lump).

- Seed 52's roam, planned at tick 415, runs down to (2015, -5373), then
  (1967, -5421), (1967, -5468), (1920, -5516), (1872, -5572), (1823,
  -5615) and (1775, -5662), and west along y -5662. (1920, -5516) and
  (1872, -5572) have room for the hard fit only, (1824, -5616) for the
  full width; (1872, -5610), (1920, -5611) and (1968, -5611) for none.
  VERIFIED (the print, the dump).
- A probe reaches 105 ahead and 46 to a side, plus its box's 24
  (3.13.46). The line from the hull at (1990, -5457) to the look-ahead
  (1823, -5615) passes 61 from the corner, the route's own line from
  (1968, -5469) to (1920, -5516) 56. INFERRED (the port, the numbers).
- Seed 52, bot 5: contact from tick 515 at (2002, -5452), yaw -149, the
  front right probe (0) striking the building's face, normal (1, 0, 0),
  the box's end at (1880, -5467). The stall back-off at 543 (contact
  1450 ms) reverses steered (`rightmove` 127); its front left probe (2)
  strikes the lamppost's clip, normal (-0.86, 0.52, 0), at 562 and 569.
  It ends at 573 with the clock at 2950 ms. Driven again, the hull
  strikes the corner at 589 and the stoplight's slope, probe 1, normal
  (0, 0.85, 0.53), the box's end at (1929..1933, -5607), from 598 at yaw
  -112..-107, to the clock at 614. VERIFIED (the print).
- Seeds 61, 254 and 227 the same way. Their back-offs (61 at 719, 2000
  ms) swing the back right probe (5) into the building's face (the box's
  end at (1880, -5277..-5351)) at yaw -75..-85, and end at 3550 ms (61).
  VERIFIED (the print).

**Why forward does not move the hull, and why no back-off comes.**

- Every probe sweeps every think, whichever way the hull moves. On a
  strike `collide` puts back the committed pose, yaw with it, and pushes
  along the normal, so a tank keyed forward and steering into the face
  does not turn as keyed (seed 52, ticks 599 to 613: yaw -112 to -107
  while `rightmove` 127 keys it down) and creeps at -40 to 40 units/s. INFERRED (the port, the print).
- The contact back-off counts from where the last back-off ended
  (3.13.24), and the clock runs on through a back-off that strikes. A
  steered back-off swings the hull's far end into the walls beside it, so
  it ends past 2500 ms of contact and the next can come only past 5000,
  after the riders' exit. INFERRED (the code, the print).
- Over master's four sets 47 of 58 clocks have exactly one back-off in
  them, 24 of those begun at 2500 to 2999 ms. VERIFIED (the print).

**Spot B holds four-wheels pinned beside a bench.** A wall's face stands
at y -1964. A bench (`misc_model` `o_rs_prp_bench` at (-976, -2062,
-112)) and a stoplight at (-988, -2129, 7) stand in a vehicle clip (mask
0x200 only) from (-980, -2060) to (-950, -2140), 25 over the ground and
up to 174 at the stoplight; a lamppost's clip stands at x -1204 from y
-2052 to -2148. VERIFIED (the dump, the entity lump).

- Seed 145, bot 1, a four-wheel: at tick 1180 at (-710, -2072), yaw
  107, its waypoint (-864, -2259) stands 105 to 130 degrees off; on
  forward keys turning (a four-wheel does not turn in place) it swings
  west along the wall, probe 0 striking it (normal (0, -1, 0)), into the
  96-unit gap between the wall and the clip's north tip. From 1242 every
  think pass 1's probe 2 strikes the clip (normal (0.87, 0.5, 0), the
  box's end at (-948, -2040)) and pass 2's probe 0 the wall (the box's end
  at (-961, -1988)); the committed pose (-918.1, -2024.6), yaw 170.6,
  stands under forward, a back-off and forward again to the clock at 1304,
  the velocity at each strike the same every think. VERIFIED (the print).
- Seed 154, bot 3, the same from 1249. Seed 12, bot 2: a four-wheel
  between the clip's west face (x -1000, probe 2) and the lamppost's
  clip (x -1198, probe 3), two back-offs. VERIFIED (the print).
- Each pass's push sends the next into the other face, and `collide`
  undoes the keys' acceleration with the pose, so no key moves the hull.
  INFERRED (the port, the print).

**The builds.**

- "Straight": every back-off of a tank reverses straight
  (`reverse_right` 0); a four-wheel's still steers. Not kept.
- "Driven", kept on its branch and not merged (below): a tank's
  back-off from forward keys
  reverses straight; one from a turn in place, and a four-wheel's, still
  steer. Its test,
  `bots::tests::a_tank_driven_into_a_wall_backs_off_straight`, fails on
  master's driver (the tank's back-off keys `rightmove` -127) and passes
  with it. VERIFIED (the test, run both ways).
- "Run-on", screened only: "straight", and a back-off that ends in
  contact runs on, up to its length again. On master's clock and
  stalling seeds it read the clocks "straight" did, one swapped, and it
  undoes 3.13.24's turn tried after a back-off in contact. Not kept.
  VERIFIED (the runs).

The runs, master against "driven", each cell master > fix. VERIFIED
(the runs):

| set | n | stalled | gated | kills | deaths | falls | suicides |
|---|---|---|---|---|---|---|---|
| cassino | 400 | 0 > 10 | 16 > 13 | 5362 > 5338 | 5409 > 5383 | 0 > 0 | 17 > 19 |
| cassinor | 400 | 2 > 2 | 99 > 84 | 5360 > 5376 | 5404 > 5419 | 0 > 0 | 11 > 14 |
| kharkov | 400 | 304 > 209 | 304 > 218 | 1246 > 1258 | 1266 > 1277 | 0 > 0 | 6 > 6 |
| vehicles | 128 | 0 > 0 | 0 > 0 | 1777 > 1778 | 0 > 0 | 0 > 0 | 0 > 0 |
| total | 1328 | 306 > 221 | 419 > 315 | 13745 > 13750 | 12079 > 12079 | 0 > 0 | 34 > 39 |

The merge rule holds: `stalled` down, falls not up, deaths minus kills
-1666 to -1671. "Straight" read `stalled` 306 > 565, deaths minus kills
-1666 > -1675: it fails the rule.

The clocks, split by the keys in the clock (turning in place, forward
only, neither) and on the fix by the vehicle's kind. VERIFIED (the
print):

| set | master | turning | forward | neither | straight | driven | turning | forward | neither | tanks |
|---|---|---|---|---|---|---|---|---|---|---|
| kharkov | 21 | 1 | 19 | 1 | 24 | 20 | 1 | 17 | 2 | 6 |
| cassino | 20 | 11 | 5 | 4 | 19 | 20 | 14 | 2 | 4 | 20 |
| cassinor | 13 | 6 | 4 | 3 | 30 | 15 | 9 | 4 | 2 | 15 |
| vehicles | 4 | 2 | 0 | 2 | 7 | 7 | 4 | 1 | 2 | 7 |
| total | 58 | 20 | 28 | 10 | 80 | 62 | 28 | 24 | 10 | 48 |

- VERIFIED (the print): under "driven" spot A holds one clock of
  master's four, seed 227's; spot B its three. Seed 227's straight
  back-off still strikes the corner with its front right probe (the
  box's end at (1880..1882, -5526..-5528)) at ticks 1722 and 1732, and
  the drive after it strikes again at 1751, 0.95 s later, so the clock
  never breaks.
- VERIFIED (the runs): `stalled` falls on kharkov seed 287's window
  chain (95), which "driven"'s game does not play (3.13.46 saw the same
  chain go under every build); cassino seed 332 gains 10. The clocks
  rise 58 to 62: forward ones fall 28 to 24, turning ones rise 20 to 28.
  INFERRED (the runs): a tank backed straight off a face stands on the
  same line and turns in place there, where the steered one had turned
  as it backed.
- "Straight" cut the forward clocks too, but backed every turn in place
  out straight, and cassinor's turning clocks rose 6 to 23. VERIFIED (the
  print).

Measured again with master e2f0a5333 merged in (on-foot follower and LMG
changes from 3.13.54 and 3.13.57), master e2f0a5333 against the merged
"driven", both with the print. VERIFIED (the runs):

| set | n | stalled | gated | kills | deaths | falls | suicides |
|---|---|---|---|---|---|---|---|
| cassino | 400 | 0 > 0 | 31 > 72 | 5484 > 5463 | 5529 > 5510 | 0 > 0 | 14 > 18 |
| cassinor | 400 | 0 > 0 | 80 > 82 | 5228 > 5260 | 5277 > 5314 | 1 > 1 | 16 > 18 |
| kharkov | 400 | 209 > 209 | 209 > 242 | 1251 > 1245 | 1270 > 1264 | 0 > 0 | 6 > 7 |
| vehicles | 128 | 0 > 0 | 0 > 0 | 1790 > 1763 | 0 > 0 | 0 > 0 | 0 > 0 |
| total | 1328 | 209 > 209 | 320 > 396 | 13753 > 13731 | 12076 > 12088 | 1 > 1 | 36 > 43 |

The rule fails here: `stalled` stays at 209, and deaths minus kills
rises -1677 to -1643. The clocks, as above. VERIFIED (the print):

| set | master | turning | forward | neither | tanks | driven | turning | forward | neither | tanks |
|---|---|---|---|---|---|---|---|---|---|---|
| kharkov | 20 | 1 | 18 | 1 | 7 | 15 | 0 | 13 | 2 | 2 |
| cassino | 22 | 13 | 6 | 3 | 22 | 18 | 12 | 1 | 5 | 18 |
| cassinor | 14 | 8 | 5 | 1 | 14 | 14 | 10 | 2 | 2 | 14 |
| vehicles | 7 | 4 | 1 | 2 | 7 | 7 | 6 | 0 | 1 | 7 |
| total | 63 | 26 | 30 | 7 | 50 | 54 | 28 | 16 | 10 | 41 |

- VERIFIED (the print): spot A holds 3 clocks on master e2f0a5333 and
  none under "driven"; spot B 2 on both. Forward clocks fall 30 to 16,
  the tanks' 50 to 41.
- VERIFIED (the runs): the two measurements disagree on the rule. On
  684f2bd20 it holds through `stalled`, one chain's game no longer
  played; on e2f0a5333 `stalled` does not move and kills fall 22 while
  deaths rise 12. The build stays off master.

Left open:

- Spot A's route takes a gap about 128 wide, narrower than a tank's
  probes reach across (140 and more), on nodes with the hard fit only.
- Spot B: a four-wheel turning on forward keys toward a waypoint far
  behind sweeps into a gap about as wide as its probes reach across
  (90), where the two passes' strikes hold its pose under every key.
  3.13.84 takes it up.
- mp_kharkov's clocks are mostly four-wheels' (14 of "driven"'s 20).

### 3.13.60 mp_rocket's door under the upper floor: a walk proved aside, given up by every bot, 2026-12-04

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`, master eeec8aa59. 3.13.52 left
mp_rocket's upper-floor stalls (9000..9265, 5840..6250, 255..379)
untraced past a give-way print.

**Re-measured.** `re` 10 bots 6000 ticks: 1.1 mp_rocket seeds 1 to 48
stall 0 (175 on f722d9075), UO mp_rocket seeds 0 to 31 78, UO
mp_carentan seeds 1 to 32 30. All 78 of UO mp_rocket's stand on the upper
floor: seeds 9 (14), 16 (6) and 27 (58, three windows). VERIFIED (the
runs). 1.1 seeds 5 and 17 and UO seed 1, the ones first reported, stall 0 now, so
the trace takes UO seed 27.

**The trace.** A temporary per-tick print of each bot (origin, goal,
waypoint, the plan's next five nodes, shun and shunned bodies, give way,
both rest windows, the bodies within 200) and of each edge the follower
avoids, with the line that avoided it, ticks of 50 ms. VERIFIED (the
print):

- Bot 8, an attacker, heads for the objective (9875, 5791, 193), the
  `re` trigger at (9872, 5819, 182). Its plan runs down the stair from
  the upper floor, (9167, 5852, 260), (9215, 5850, 237), onto the node
  (9264, 5854, 208), then east along the level edge to (9317, 5861, 208).
- At 80.60 s, on that node, it gives the edge up: `Follower::follow`'s
  level branch, where `edge_holds` fails from the node. The plan round
  goes back up the stair and round the upper floor, (9119, 5905, 266),
  (9112, 6047, 338), (9077, 6095, 338), where it shuns a body at (9048,
  6083, 343) and gives way to bot 6 from 85.45 to 87.80 s. It comes back round by
  (9175, 6000, 371) and (9216, 5903, 371) to the drop onto the same node
  (the stall window ending at tick 1883 stands here), and at 96.40 s
  gives the same edge up again.
- In the first 100 s that edge is given up 8 times, by bots 0, 2, 4, 6
  (twice), 8 (twice) and 9, the most of any edge in the match; the next
  are (9024, 6136, 379) to (9077, 6095, 338) and the drop (9175, 5952,
  371) to (9216, 5903, 371), 5 each. Each of the 15 re-proofs of the edge
  reads `Walked::Blocked`, from where the bot stood and from the node at
  rest.
- No give-way chain: in the window bot 0 gives way to bot 8 from 91.20
  to 93.75 s, after bot 8's own give way ended; no two overlap.

**The edge.** Walked again in a temporary lib test on UO's mp_rocket with
the `re` script brushes unlinked, under UO's rules and 1.1's alike: from
the node (9264.0, 5853.9, 208.1) at the far node (9317.0, 5860.9, 208.1)
the walk reads `Blocked`, from 4 and 8 units north it arrives at (9313.3,
5860.7, 208.1), and the walk back from the far node arrives. VERIFIED
(the walks). No entity stands there: mp_rocket's submodels `*3` and `*4`
lie at x 10622 to 10724. VERIFIED (lump 27, the entity lump). The edge is
`NavGraph::link_back`'s: the flood walked east to west, and the walk back
arrives only aimed `SIDESTEP` (8) north of the far node (section 2.2).
The edge kept no aim, so the follower walked it again at the node, and a
bot steered at the node. INFERRED: the walk back's door corner of section
2.2, west of (11858, 4224, 262), is the same kind of edge.

The first report's waypoint, (9168, 5905, 371) with the next node (9168, 5852,
260), is the stair head above that node; INFERRED: 1.1 seed 17's windows
were the same loop.

**The fix.** `NavGraph::walk_jobs` keeps the sidestep's aim on a walk
edge it proves (`Edge::aim`; a jump's stays `reprove_jumps`'s), the
follower's `edge_holds` walks every edge at `NavGraph::aim`, and a bot on
an aimed walk edge steers at the aim when its waypoint is the far node
(`Follower::walk_aim`). `nav::build::tests::a_walk_linked_back_only_aside_of_its_far_node_keeps_the_aim`
and `nav::follower::reprove::tests::a_walk_edge_aimed_aside_holds_at_its_aim`
(a door jamb 4 units into the line, `door_jamb`) fail without it.
VERIFIED (the tests, run both ways). The edges are the same: UO
mp_rocket's `nav_build` digest reads `9b4c8da1db690f92` on master and the
fix. `nav_build` counts the aimed walks: 169 on UO mp_rocket, 127 UO
mp_arnhem, 172 1.1 mp_rocket, 297 mp_ship, 95 mp_carentan, 117
mp_dawnville. VERIFIED (the runs).

**Not kept: no pull across an aimed edge.** The same build with
`NavGraph::plain_edge` false on an aimed edge, so `Follower::pull`
never cuts across one, read 842 stalled over the sets below against 614
(1.1 mp_rocket 0 to 34, `ship` 1-72 redrawn 112 to 252, mp_arnhem 5 to
43); falls 40 to 39. VERIFIED (the runs). A pull is proved by its own
straight walk, so the fix leaves it as it was.

**Measured**, master eeec8aa59 against the fix on it, `tmp/mg/measure.sh`
sets `rocket_re`, `nook` and `default`: stalled, gated, kills, deaths,
falls, suicides. VERIFIED (the runs, `compare.sh`):

| Set | master | fix |
|---|---|---|
| `ship1` (mp_ship `tdm` 1-72) | 122, 131, 12 994, 13 009, 11, 15 | 73, 114, 13 001, 13 008, 7, 7 |
| `ship2` (73-144) | 58, 76, 12 929, 12 937, 7, 8 | 126, 172, 12 857, 12 868, 10, 11 |
| `ship3` (145-216) | 41, 236, 12 917, 12 926, 9, 9 | 44, 69, 12 867, 12 873, 6, 6 |
| `ship1r` (1-72 redrawn) | 112, 347, 12 908, 12 920, 11, 12 | 79, 117, 12 973, 12 983, 8, 10 |
| `stalls` (`ship_stalls`) | 162, 0, 0, 0, 2, 0 | 83, 0, 0, 1, 1, 0 |
| `carentan32` | 0, 0, 4034, 4034, 0, 0 | 0, 0, 4083, 4083, 0, 0 |
| `arnhem32` | 5, 5, 2993, 3009, 0, 1 | 0, 0, 2927, 2941, 0, 0 |
| `rocket11` (1.1 mp_rocket `re`) | 0, 305 857, 1075, 1075, 0, 0 | 0, 207 145, 1632, 1632, 0, 0 |
| `rocketuo` (UO mp_rocket `re`) | 78, 193 507, 776, 779, 0, 1 | 57, 132 182, 946, 955, 0, 1 |
| `carentanre` (UO mp_carentan `re`) | 30, 14 412, 1290, 1293, 0, 0 | 4, 12 165, 1250, 1258, 0, 0 |
| `nook49` (1.1 mp_dawnville `re`) | 0, 362 672, 5427, 5430, 0, 3 | 9, 361 408, 5448, 5450, 0, 2 |
| `nook49r` (redrawn) | 6, 373 647, 5423, 5426, 0, 3 | 0, 363 700, 5338, 5341, 0, 3 |
| Total | 614, 1 250 890, 72 766, 72 838, 40, 52 | 475, 1 077 072, 73 322, 73 393, 32, 40 |

- VERIFIED (the runs): stalled 614 to 475, falls 40 to 32, deaths less
  kills 72 to 71: the merge rule holds.
- VERIFIED (the runs): the `re` sets on mp_rocket read a third less
  gated, and 1.1's kills rise 1075 to 1632: the attackers walk through
  the door to the objective and meet the defenders there. INFERRED.
- VERIFIED (the runs): UO mp_rocket's 57 are seed 16's two windows, bots
  6 and 4 at (9024, 6074, 379) and (9082, 6090, 338) on the upper floor,
  not at the door. Not traced.

Left open: UO mp_rocket seed 16's upper-floor windows above.

### 3.13.61 A route set off from a near node with a road off it, and the roam's empty draws, measured and held, 2026-12-04

Retail has no bots; measured on vcod-server only.

3.13.50 left two things open: mp_kharkov rides that end without the
hull moving, where the hull's nearest node has no road off it or no node
is near, and runs of roam draws that come up empty. Measured on master
e2f0a5333 and again with master ffd90055b merged in, release, on the
measure sets `kharkov` (UO mp_kharkov `tdm`, 1800 ticks, seeds 1 to
400), `cassino` and `cassinor` (mp_cassino plain and redrawn) and
`vehicles` (`bot_vehicles` `ON_ONLY=1`, mp_cassino `tdm`, seeds 0 to
127). A temporary print named each plan that set off from another node
than the nearest, each failed plan and each empty roam draw; for the
traced seeds (`bot_match`, one seed a process) it added each plan's start
and length and the hull's pose on each think near the spots. Seeds are
`bot_match`'s, times the level's in ms.

**The start node.** `plan_route` began its A* at `NavGraph::nearest`,
which looks two grid columns round the hull. `search` never tests the
start, and leaves it only by plain steps (no jump or leap, no more than
`STEPSIZE` up or down) to nodes the hull's hard fit has room on. A start
whose every plain step leads to a node with no room yields a path of one
node, read as no route; no node near yields `None`. Either way the
driver has no waypoint and gets out on `IDLE_TICKS` (3.13.50). VERIFIED
(the code).

**The fix, held off master.** `start_node`: the nearest node, unless
none is near or no plain step off it reaches a node the hull fits on;
then the nearest by `nearest`'s score within `START_REACH` (256) across
and `START_RISE` (64) up or down that the hull fits on with such a step
off it. A plan whose nearest node has a road off it starts as before.
`server::bot_vehicles::tests::a_route_sets_off_from_a_node_with_a_road_off_it`
fails on master's start (no route for a hull on a hemmed-in node) and
passes with it. VERIFIED (the test, run both ways).

**Where it starts elsewhere.** On e2f0a5333 with the fix, VERIFIED (the
print):

- `kharkov`, 26 plans: 20 at (3065, -6237, -60), nearest node 31721 105
  off with no road, from node 29903, 105 off; 4 at (-1016, 8357, -128),
  no nearest node, from 29237, 251 off; one at (4957, 4180, -136), none
  near, from 29363, 164 off; one at (-1051, 5454) from 12014, 19 off.
- `cassino`, 2 at (2124..2126, -2059..-2051, 78): nearest 7578, 46 to 50
  off, from 7795, 227 to 230 off. `cassinor` and `vehicles` none.
- The failed plans left on `kharkov` are 13 plans toward a goal, none at
  those spots, and 148 empty roam draws.

**The rides move.** VERIFIED (the print):

- Seed 7, bot 4: the roam planned at 72000 at (3065, -6237, -60), yaw
  110, runs 324 nodes. The hull stands at (3046, -6170) at 72500 and
  (2722, -5692) at 75500; its next plan is at (2464, -3908) at 87050.
  Seeds 20, 27, 50 and 53 the same: the next plan from that seat is at
  (2156, -4762), (619, -6682), (563, -6806) and (2464, -3908).
- Seed 130, bot 5: the hull is not placed at (-1016, 8357). It drives
  north from (-1102, 7673) at 74850, is in contact from (-956, 8014) at
  75850, and is pushed round to (-1016, 8355) at 80650. The roam from
  node 29237 runs 132 nodes, and at 84050 the hull stands at (-713,
  8184), out of contact.
- That 3.13.50's runs at (-1016, 8357) all began at one point to the
  unit because hulls are pushed into a pocket there, not because one was
  placed there: INFERRED (this trace).

**The runs.** Each cell base > fix. VERIFIED (the runs):

| set | n | stalled | gated | kills | deaths | falls | suicides |
|---|---|---|---|---|---|---|---|
| cassino | 400 | 0 > 0 | 31 > 31 | 5484 > 5481 | 5529 > 5526 | 0 > 0 | 14 > 14 |
| cassinor | 400 | 0 > 0 | 80 > 80 | 5228 > 5228 | 5277 > 5277 | 1 > 1 | 16 > 16 |
| kharkov | 400 | 209 > 209 | 209 > 209 | 1251 > 1254 | 1270 > 1272 | 0 > 0 | 6 > 5 |
| vehicles | 128 | 0 > 0 | 0 > 0 | 1790 > 1790 | 0 > 0 | 0 > 0 | 0 > 0 |
| total | 1328 | 209 > 209 | 320 > 320 | 13753 > 13753 | 12076 > 12075 | 1 > 1 | 36 > 35 |

With master ffd90055b merged in, master ffd90055b against the merged
fix. VERIFIED (the runs):

| set | n | stalled | gated | kills | deaths | falls | suicides |
|---|---|---|---|---|---|---|---|
| cassino | 400 | 0 > 0 | 14 > 14 | 5379 > 5377 | 5424 > 5422 | 0 > 0 | 17 > 17 |
| cassinor | 400 | 5 > 5 | 5 > 5 | 5279 > 5279 | 5324 > 5324 | 0 > 0 | 17 > 17 |
| kharkov | 400 | 188 > 188 | 190 > 190 | 1221 > 1224 | 1239 > 1241 | 0 > 0 | 4 > 4 |
| vehicles | 128 | 0 > 0 | 0 > 0 | 1750 > 1750 | 0 > 0 | 0 > 0 | 0 > 0 |
| total | 1328 | 193 > 193 | 209 > 209 | 13629 > 13630 | 11987 > 11987 | 0 > 0 | 38 > 38 |

- VERIFIED (the runs): the fix moves 7 `kharkov` matches and one
  `cassino` match (seed 210) on e2f0a5333, 8 and the same one merged;
  no `vehicles` match. Deaths less kills go -1677 to -1678 and -1642 to
  -1643, falls do not move.
- VERIFIED (the runs): every stall is in a match the fix does not move.
  On e2f0a5333 they are seed 46, bot 0, 21 ticks at (-3659, -2115, -57),
  and seed 349, bot 2, 188 ticks at (-3190, -3446, -74) with no waypoint;
  on ffd90055b seed 349's again and `cassinor` seed 395's 5. Seed 349's
  bot 2 plans no drive in the traced run (the print).
- The merge rule fails on `stalled` alone, which does not move. The
  build stays off master.

**The empty roam draws.** With the fix's print, roam draws came up
empty 3908 times on `cassino`, 3875 on `cassinor`, 1252 on `vehicles`
and 148 on `kharkov`. Each is one tick with no waypoint; the next tick
draws again (3.13.50). VERIFIED (the print). Two draw builds over the
fix, screened on the full sets against e2f0a5333:

- "48": `ROAM_DRAWS` 48, the first 12 ahead as before. A roam the first
  16 draws found is the same roam. Not kept.
- "48 ahead": 48, the first 36 ahead. Not kept.

VERIFIED (the runs and the print):

| build | empty draws cassino / cassinor / vehicles / kharkov | matches moved | stalled | kills | deaths | `vehicles` kills | rule |
|---|---|---|---|---|---|---|---|
| fix | 3908 / 3875 / 1252 / 148 | 8 | 209 | 13753 | 12075 | 1790 | fails, `stalled` |
| "48" | 269 / 274 / 79 / 0 | 775 | 222 | 13658 | 12025 | 1742 | fails, `stalled` and deaths less kills -1633 |
| "48 ahead" | 705 / 675 / 230 / 1 | 857 | 228 | 13719 | 12080 | 1742 | fails, `stalled` and deaths less kills -1639 |

- More draws cut the empty ones by 82 to 94%, but move most matches. Both
  read 48 fewer kills on `vehicles` and new stalls on `cassinor` (seed
  393, bot 3 at (4951, -1343, 256), under both; seed 240 under "48
  ahead"). VERIFIED (the runs). Not traced.
- That a tick with no waypoint between two draws costs a hull nothing
  measurable here: INFERRED (the runs).

Left open:

- mp_kharkov seed 349, bot 2: 188 ticks at (-3190, -3446, -74) on foot
  with no waypoint, on both masters. Not traced.
- A start node up to 256 off, with no test that the hull drives straight
  to it: seed 130's does, but a wall between the hull and that node
  would hold it in contact.

### 3.13.62 UO mp_arnhem's one-wide stair: a plan round a still body started behind the stairwell's wall, measured and held, 2026-12-04

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`, master e2f0a5333. 3.13.57 left UO
mp_arnhem's stall area round (90 to 300, 1750 to 1970, 128 to 200)
untraced.

**Re-measured.** `bot_match UO=1 MAPS=mp_arnhem GAMETYPE=tdm BOTS=10
TICKS=6000`: seeds 1 to 32 stall 5 (seed 22), 33 to 160 53 (seeds 44:
31, 90: 14, 134: 8), every window in the area or on the stair's foot
at 72. VERIFIED (the runs). The
measuring tool's `arnhem160` set is that 33 to 160 draw.

**The place.** A temporary `nav_build` dump (`NEAR=200,1850,200
EDGES=1`, digest `5491b82227c148c0`). VERIFIED (the dump):

- A stair one node wide climbs west: 6837 (336, 1824, 72), 6832 (294,
  1824, 104), 6667 (246, 1824, 152), 6439 (191, 1824, 200). 6832 has
  three edges (6837, 6673 below, 6667 above), 6667 two (6832, 6439). Up
  top a landing at 200 (6165 (144, 1818, 200), 6440, 4979 (96, 1875,
  200)) runs north and down by 4556 and 4151 at 180, jump edges to 154
  and a risky drop to 128.
- North of the stair a floor at 128 holds 2123 (295, 1920, 128), 2482
  (247, 1920, 128) and 2877 (200, 1920, 128), none joined to the stair's
  nodes. A body on the stair moves only between y 1815.1 and 1832.9
  (the trace below): walls at y 1800 and 1848 for a body `HALF_WIDTH`
  (15) each side of its middle. INFERRED.

**The trace.** A temporary per-tick print of each bot in the area
(origin, velocity, goal, waypoint, keys, the plan's next five nodes, its
destination, the shun and the bodies shunned) and of each plan's start
(`Follower::plan`: the point, the start node, `NavGraph::nearest`, the
shun, and whether a walk or jump proved the start), level time in ms.
VERIFIED (the print):

- Seed 44, 152.30 s: bot 3 walks down the stair on a roam to (288, 1533,
  72), at (281.0, 1824.0, 116.1). Bot 7 stands still on the step below
  at (311.1, 1824.0, 92.1). `Follower::bodies_in_way` shuns 6832, the
  node under bot 7, and drops the plan.
- The new plan starts at `NavGraph::walkable_start` with
  `Follower::starts_clear` as its filter: not 6832 (shunned), not 6667
  (36 over the feet, past a step of 18), so only nodes within a step of
  116 that bot 7 does not stand over: the floor behind the north wall.
  No walk or jump reaches any of them, and the start falls back to the
  nearest kept, 2123. The plan heads north at (295, 1920, 128); bot 3
  stands pressed at y 1832.9, velocity 0, for 0.45 s until a noise turns
  its goal.
- The same fallback comes again, to 2123, 2482 (247, 1920, 128), 1398
  (246, 1775, 200) south of the stairwell or 4151 (144, 1928, 180): for
  bot 3 at 153.35 s (its waypoint behind the wall for 3.9 s while it
  slides up and down the stair), bot 7 at 156.40 s (2 s pressed at y
  1832.9), bot 1 at 159.50 s, seed 90's bot 2 at 85.95 s and seed 134's
  bot 2 at 126.10 s, outside the stalled windows. Nine plans in the
  three seeds start at a node no walk or jump proved; each has a still
  body shunned.
- The rest of the windows are bots meeting on the stair and the landing
  and shunning each other in turn (seed 90's bot 6, seed 134's bot 6),
  each plan proved.
- Seed 22's five ticks are a bot heading at a noise's point (134.1,
  1902.1, 154.1) off the graph on the north floor, its plans proved. Not
  traced further.

**The builds.**

- "Walked": `walkable_start` scores the nodes `keep` passes first, and
  when no walk or jump arrives at one of them, all the nodes, as when it
  passes none; only when nothing arrives does it take the nearest kept.
  `nav::graph::tests::a_kept_start_no_walk_reaches_gives_way_to_a_walked_one`
  (a node behind a wall kept, one beside the body turned down) fails
  without it: the start is the node behind the wall, unproved.
  VERIFIED (the test, run both ways).
- "Stair": "walked", and `starts_clear` keeps nodes at any height, not
  only within a step of the feet, so a plan round a body on the step
  below may start up the stair at 6667.
  `nav::follower::yields::tests::a_plan_round_a_body_may_start_up_a_stair`
  fails without it. VERIFIED (the test, run both ways).

**Measured** against master e2f0a5333's baseline, the default sets and
`arnhem160`: stalled, gated, kills, deaths, falls, suicides. Screened
first on master's 27 stalling matches, where both pass: "walked" 553 to
493 (`arnhem160` 53 to 0), "stair" 553 to 191. VERIFIED (the runs). The
full sets, VERIFIED (the runs):

| Set | master | walked | stair |
|---|---|---|---|
| `ship1` | 122, 131, 12994, 13009, 11, 15 | 127, 137, 12989, 13003, 11, 14 | 40, 59, 13016, 13030, 12, 14 |
| `ship2` | 58, 76, 12929, 12937, 7, 8 | 51, 64, 12951, 12960, 8, 9 | 109, 127, 12901, 12910, 8, 9 |
| `ship3` | 41, 236, 12917, 12926, 9, 9 | 41, 240, 12964, 12975, 11, 11 | 19, 159, 13034, 13046, 10, 12 |
| `ship1r` | 112, 347, 12908, 12920, 11, 12 | 112, 186, 12883, 12895, 11, 12 | 97, 122, 12824, 12836, 11, 12 |
| `stalls` | 162, 0, 0, 0, 2, 0 | 162, 0, 0, 0, 2, 0 | 162, 0, 0, 0, 2, 0 |
| `carentan32` | 0, 0, 4034, 4034, 0, 0 | 0, 0, 4054, 4054, 0, 0 | 0, 0, 4051, 4051, 0, 0 |
| `arnhem32` | 5, 5, 2993, 3009, 0, 1 | 7, 7, 2983, 2999, 0, 0 | 5, 5, 3002, 3017, 0, 0 |
| `arnhem160` | 53, 142, 11779, 11848, 0, 6 | 0, 0, 11794, 11865, 0, 6 | 90, 90, 11725, 11787, 0, 5 |
| Total | 553, 937, 70554, 70683, 40, 51 | 500, 634, 70618, 70751, 43, 52 | 522, 562, 70553, 70677, 43, 52 |

- VERIFIED (the runs): "walked" takes every `arnhem160` window and
  stalled falls 553 to 500, but falls rise 40 to 43 and deaths less
  kills 129 to 133: it fails the merge rule on both.
- VERIFIED (the runs): "stair" reads stalled 553 to 522 and deaths less
  kills 129 to 124, but falls rise 40 to 43: it fails the rule on
  falls. Its `arnhem160` 90 is one window, seed 83's bot 3 at (29, 2028,
  145) by the jump edges up to (48, 1928, 180), a spot master's seed 83
  does not stall at; its plans there are proved. VERIFIED (the print).
  INFERRED: a game the change moved.
- VERIFIED (the runs): the falls change in 39 `ship` matches under
  "stair", up in 21 and down in 18, and in 7 under "walked", up in 5.
  INFERRED: the rise is the moved games' spread, not a fall the change
  leads to; the rule counts it all the same.

Neither build passes; both are held on their branch and not merged.
Left open: the bots meeting on the one-wide stair and landing and
shunning each other in turn, seed 22's point goal off the north floor,
and seed 83's window by the jump edges up to 180 under "stair".

### 3.13.64 UO mp_rocket's crates on the upper floor: a drop's foot passed from the crate top, traced, held, 2026-12-04

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`, master ed08add40 (3.13.60's door fix).
3.13.60 left UO mp_rocket `re` seed 16's two windows untraced: bots 6
and 4 at (9024, 6074, 379) and (9082, 6090, 338), waypoints (9024, 6049,
379) and (9121, 6096, 338).

**Re-measured.** `tmp/mg/measure.sh` sets `rocket_re` and `nook` on
ed08add40 read 3.13.60's fix rows to the count: stalled 0, 57, 4, 9 and
0, all of UO mp_rocket's in seed 16. VERIFIED (the runs).

**The place.** Two crates stand on the upper floor west of the room at
338: a body settled at x 9020 to 9040 stands on their tops at 379.1 for
y 6100 to 6140 and 6030 to 6070, and on the floor at 340 to 344 in the
gap between them, y 6080 and 6090. VERIFIED (a temporary lib test settling a
body on a 10-unit grid, UO rules, the `re` script brushes unlinked as
3.13.60's). The gap's node (9030, 6096, 342) links east to (9077, 6096,
338); the north crate's top node (9024, 6137, 379) links to both. A bot
on the crate top stops at x 9046.9 heading east. VERIFIED (the print).

**The trace.** 3.13.60's temporary per-tick print, ticks of 50 ms, level
time. VERIFIED (the print):

- 77.70 s: bot 6, an attacker, jumps onto the north crate's top at
  (9013.3, 6132.3, 379.1), its plan on to (9077, 6096, 338). No body
  within 200.
- 78.05 to 78.25 s: its x stops at 9046.9, it slides south to y 6101.2,
  and the run-off check of `Follower::follow` (stopped short of a drop's
  lip, the run on from rest not landing) avoids the edge from the crate
  top. The plan round drops into the gap first: (9030, 6096, 342), then
  (9077, 6096, 338).
- 78.55 s: from (9034.0, 6116.7, 379.1), 21 across and 37 over the gap's
  node, the follower passes that node (a walk edge's node is passed
  within 48 of its height) and the bot heads for (9077, 6096, 338) from
  the crate top. No failing re-proof of the walk on is logged. By 79.00 s
  it stands pinned at (9046.9, 6096.2, 379.1).
- 79.30 s: its stall circle sends it on an unstick spell
  (`Follower::stuck`), which avoids the gap's edge east, one it never
  stood on. It falls into the gap at y 6074 and plans round by the north,
  (9022, 6151, 349).
- 80.00 to 89.60 s: bot 4, a teammate bound east through the gap, comes
  up; bot 6 shuns it (80.00 s), gives way to bot 8 (82.00 to 86.00 s) and
  shuns bot 4 again (86.70 s). Bot 8 comes west through the gap, back from
  an unstick spell at the door ((9274.9, 5841.1, 208.1) at 78.10 s, the
  door edge avoided), shunning bots 4 and 6 (82.00 s). Bot 6 leaves by
  the north at 89.60 s and bot 4 gets through the gap at 91.50 s: the
  windows end at ticks 1751 and 1819.
- No give-way chain: bots 4 and 6 give way to bot 8 together, and bot 4
  to bot 6 (87.00 s) while bot 6 gives way to no one. It is not 3.13.38's
  head-on pair either: bot 6 was pinned with no body near, and bot 8
  shuns both, neither shunning it back.

**The walk on from the crate top is a knife edge.** In the same lib
test, the walk from the crate-top node to (9077.2, 6095.9) arrives; from
(9034.0, 6116.7, 379.1) it arrives at four paces of five and falls at
rest; from (9036.3, 6113.6, 379.1) it arrives at one of five; from
(9046.9, 6103.3, 379.1) at none. VERIFIED (the walks). The bot's own run
stops a unit or two north of where the body would slide off into the
gap. INFERRED (the pinned origins against the settle grid).

**The door, not explained.** Bot 8's door spell started with the bot at
(9274.9, 5841.1, 208.1), steering at the edge's aim (9317, 5869), its
speed falling from 132 to 0 in a tick; in the lib test the walk at that
aim from there arrives. VERIFIED (the print, the walk). No entity is
solid there: the entity lump holds lights, models and spawns round the
door. VERIFIED (the entity lump). Not traced past that.

**Not kept: a drop's foot passed only off its top's floor.** In
`Follower::follow`, a node the edge into it drops more than a step onto
did not count as reached while the body stood more than a step over it
and within a step of that edge's top. Seed 16 then stalls 0: from the
crate top bot 6 drops into the gap at its node and walks east. VERIFIED
(the run, the print). A first version without the "more than a step
over it" held bots on a stair at UO mp_rocket (10032, 4560, 343) 8 over
the node and was dropped. VERIFIED (the print). The rule with it,
measured against ed08add40 (`rocket_re` and `nook` my runs at ed08add40,
`default` the controller's), stalled, gated, kills, deaths, falls,
suicides. VERIFIED (the runs, `compare.sh`):

| Set | ed08add40 | rule |
|---|---|---|
| `ship1` | 73, 114, 13 001, 13 008, 7, 7 | 98, 161, 13 039, 13 053, 14, 14 |
| `ship2` | 126, 172, 12 857, 12 868, 10, 11 | 1, 116, 13 008, 13 031, 20, 23 |
| `ship3` | 44, 69, 12 867, 12 873, 6, 6 | 123, 205, 12 863, 12 869, 5, 6 |
| `ship1r` | 79, 117, 12 973, 12 983, 8, 10 | 43, 62, 12 954, 12 968, 14, 14 |
| `stalls` | 83, 0, 0, 1, 1, 0 | 81, 0, 0, 0, 2, 0 |
| `carentan32` | 0, 0, 4083, 4083, 0, 0 | 18, 18, 4164, 4164, 0, 0 |
| `arnhem32` | 0, 0, 2927, 2941, 0, 0 | 93, 93, 2910, 2925, 0, 2 |
| `rocket11` | 0, 207 145, 1632, 1632, 0, 0 | 16, 199 859, 1625, 1625, 0, 0 |
| `rocketuo` | 57, 132 182, 946, 955, 0, 1 | 72, 126 522, 980, 992, 0, 1 |
| `carentanre` | 4, 12 165, 1250, 1258, 0, 0 | 185, 15 143, 1249, 1254, 0, 0 |
| `nook49` | 9, 361 408, 5448, 5450, 0, 2 | 0, 367 300, 5457, 5458, 0, 1 |
| `nook49r` | 0, 363 700, 5338, 5341, 0, 3 | 0, 361 678, 5348, 5351, 0, 3 |
| Total | 475, 1 077 072, 73 322, 73 393, 32, 40 | 730, 1 071 157, 73 597, 73 690, 55, 64 |

- VERIFIED (the runs): stalled 475 to 730, falls 32 to 55 (the `ship`
  draws), deaths less kills 71 to 93: the merge rule fails on all three.
- VERIFIED (the runs, `STALLS=1`): seed 16's windows go. The new ones:
  UO mp_carentan `re` seed 26, 185 of bot 0 running at a wall round
  (528..718, 1727..1761, 72..160), its goal the point (608.9, 1669.1,
  141.6) mapped to the node (608, 1728, 144) north of the wall; UO
  mp_rocket seeds 19 and 26 and 1.1 mp_rocket seed 28 in the room at 338
  east of the crates; mp_carentan `tdm` seed 18 and UO mp_arnhem seeds 11
  and 21. Seed 19's bot 6 fails the jumps up onto the room's 371 tops
  from (9217, 5950, 338) and (9260, 5948, 338) for 7 s, and the rule
  fires on none of them. VERIFIED (the print). INFERRED: they come with
  the matches the rule moved elsewhere, as do the `ship` draws' falls;
  not traced.
- Held: the code stays off this branch, on
  `hold/bots-uo-rocket-seed16-1204-code`.

Left open: the crate top's walk on east, a knife edge a bot pins on; the
stall circle's spell avoiding an edge whose node the bot passed from
another floor; bot 8's door spell; the jumps up in the room at 338; UO
mp_carentan seed 26's point goal mapped across a wall (3.13.67).

### 3.13.65 mp_kharkov's SU-152 past the graph's box: a walk to board it with no waypoint, 2026-12-04

Retail has no bots; measured on vcod-server only.

Measured on master ac16104a1, release, `bot_match UO=1 MAPS=mp_kharkov
GAMETYPE=tdm TICKS=1800 STALLS=1`, `VCOD_BOT_THREADS=1`, seed 349, with
a temporary per-tick print of bot 2's goal, waypoint and follower (its
destination node, path, rest, search, pen), of each plan's start node,
destination and search result, and, for a point goal, the node
`NavGraph::goal_node` maps it to and the graph's nearest node at any
range; and a one-off dump of the ground round the goal (a point trace
down under `MASK_PLAYERSOLID` and `build::stands`, every 24 units) and
of four box sweeps west along it. Seeds are `bot_match`'s, ticks the
level's.

**The stall.** Bot 2 stalls 188 ticks from tick 769 at (-3190, -3446,
-74), `wp None`, as on master e2f0a5333 and ffd90055b. From tick 493 to
893 its goal is `Goal::To((-3774, -2999, -127.875))`, the walk to board
(`Bot::vehicle_goal`) the SU-152 the entity lump places at (-3774,
-2999, -116) (`script_vehicle`, `vehicletype su152_mp`, `angles 0 290
0`). Every plan in those 400 ticks finds no destination node
(`goal_node` `None`), resets and rests `REST_TICKS`, so the bot holds no
waypoint, until the walk's `SEEK_TICKS` (400) give it up. VERIFIED (the
print, the lump).

**Why no node.** `goal_node` takes the nearest node in the 5x5 columns
round the point, at mp_kharkov's pitch of 48 about 120 units each way.
The graph's nearest node is 37030 at (-3600, -3019, -128), 175 off. The
flood keeps within 512 units of the box round the spawn points and
`World::nav_cover`'s points (2.2);
mp_kharkov's 402 spawns put that west edge at x -3604. VERIFIED (the print, the lump). The ground west of it is open: the
dump reads standing room with no node over most of x -3870..-3620, and
box sweeps from x -3560 along y -3191, -3023, -2903 and -2759 run to x
-3789, -3672, -3716 and -3764 before they strike, on faces whose
normals lie at yaw 290, 20, 20 and 345. No hazard brush holds the
point. VERIFIED (the dump). That the faces at yaw 290 and 20 are the
hull's (its yaw 290) is INFERRED.

- Off UO's stock entity lumps, the vehicles past their map's box (the
  spawns and the bas entities, 512 out) are three on mp_kharkov, the
  Elefant at (-1261, 8302, -120), the Panzer IV at (5383, 4723, -108)
  and the SU-152, and mp_ponyri's T-34 at (3496, -10146, 249). VERIFIED
  (the lumps).

**The builds.**

- "Box": `World::nav_cover` takes every `script_vehicle`'s origin as
  well, so the graph's box reaches each vehicle. Of the measured sets
  only mp_kharkov's graph changes; every other set's rows read the
  base's. Seed 349 no longer stalls, but the new graph moves the roam
  draws of 328 of the 400 games, and two others stall: seed 32's bot 0
  penned by parked vehicles at (49, -2877) (`Pen`, 287 ticks) and seed
  39's bot 0 pinned at (-1075, 6429) beside its waypoint (109). Not
  kept. VERIFIED (the runs, the print).
- "Listed", kept: `Server::bot_vehicle_views` leaves out of
  `BotView::vehicles` a vehicle whose origin `goal_node` maps to no
  node, so no bot walks to board one and none drives one from where no
  route starts. The graph stays as it was. Seed 349's bot 2 walks to the
  T-34 at (-2675, -2561) at tick 513 and stalls 0; 10 of the 400 games
  change. VERIFIED (the print, the runs).

The runs, base ac16104a1 against "listed", each cell base > build, on
the measure sets `kharkov400`, `bot_vehicles` and `default`. VERIFIED
(the runs):

| set | n | stalled | gated | kills | deaths | falls | suicides |
|---|---|---|---|---|---|---|---|
| ship1 | 72 | 73 > 73 | 114 > 114 | 13001 > 13001 | 13008 > 13008 | 7 > 7 | 7 > 7 |
| ship2 | 72 | 126 > 126 | 172 > 172 | 12857 > 12857 | 12868 > 12868 | 10 > 10 | 11 > 11 |
| ship3 | 72 | 44 > 44 | 69 > 69 | 12867 > 12867 | 12873 > 12873 | 6 > 6 | 6 > 6 |
| ship1r | 72 | 79 > 79 | 117 > 117 | 12973 > 12973 | 12983 > 12983 | 8 > 8 | 10 > 10 |
| stalls | 768 | 83 > 83 | 0 > 0 | 0 > 0 | 1 > 1 | 1 > 1 | 0 > 0 |
| carentan32 | 32 | 0 > 0 | 0 > 0 | 4083 > 4083 | 4083 > 4083 | 0 > 0 | 0 > 0 |
| arnhem32 | 32 | 0 > 0 | 0 > 0 | 2927 > 2927 | 2941 > 2941 | 0 > 0 | 0 > 0 |
| kharkov | 400 | 188 > 0 | 190 > 2 | 1221 > 1224 | 1239 > 1242 | 0 > 0 | 4 > 4 |
| vehicles | 128 | 0 > 0 | 0 > 0 | 1750 > 1750 | 0 > 0 | 0 > 0 | 0 > 0 |
| total | 1648 | 593 > 405 | 662 > 474 | 61679 > 61682 | 59996 > 59999 | 32 > 32 | 38 > 38 |

The merge rule holds: `stalled` down, falls not up, deaths minus kills
-1683 to -1683. "Box" read every row the same but mp_kharkov's: stalled
188 > 396, gated 190 > 406, kills 1221 > 1140, deaths 1239 > 1161,
suicides 4 > 9; in total `stalled` 593 > 801 and deaths minus kills
-1683 > -1680, so it fails the rule.

- Under "listed" a hull standing where no node is near, as at 3.13.50's
  (-1016, 8357, -128), is no longer offered to a bot to board, so no
  ride begins there; 3.13.61's start-node build, held, planned those
  rides from node 29237, 251 off, instead. INFERRED (the code).

Left open:

- No bot boards the four vehicles past their map's box. "Box" would let
  them; it failed the rule here on the draws it moved, not on those
  vehicles.
- "Box"'s seed 32 pen and seed 39 pinned body are untraced.

### 3.13.66 Two bots met on a one-wide stair, each planning round the other, measured and held, 2026-12-04

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`. 3.13.62 left open the bots meeting on
UO mp_arnhem's one-wide stair (6837, 6832, 6667, 6439) and its landing,
each shunning the other in turn.

**On master dc2304fe6.** The default sets and `arnhem160` read 412
stalled (the table below). VERIFIED (the runs). The windows 3.13.62
named are gone:

- mp_arnhem `tdm` seeds 90 and 134 stall 0; master e2f0a5333's binaries
  stall them 14 and 8. VERIFIED (the runs).
- `arnhem32` stalls 0 and `arnhem160` 7, all seed 105's bot 7 at (49,
  1962, 175) by the jump edges up to (48, 1928, 180), 3.13.62's seed 83
  row. VERIFIED (the stall lines).
- mp_ship `tdm` seed 49 stalls 16, all on the deck by the x 3439 ladder
  at (3310 to 3469, -379 to -227, 352 to 364), none on the stair at x
  4512. VERIFIED (the stall lines).
- The one commit under `crates/server/src/bots` or `crates/server/src/nav`
  between the two masters is 3.13.60's walk-edge aim. The stair's edges
  carry none: a temporary `nav_build` print of `Edge::aim` (`UO=1
  GAMETYPE=tdm NEAR=250,1824,110 EDGES=1`, digest `5491b82227c148c0`,
  3.13.62's) reads `None` on every edge of 6837, 6832, 6667 and 6439.
  VERIFIED (the dump). INFERRED: the aim moved the games, not the stair.

**The trace.** dc2304fe6 with the aim commit reversed stalls seed 90 14
again, bot 6's window as on e2f0a5333. VERIFIED (the run). A temporary
per-tick print of each bot in the area (origin, velocity, the cmd's
keys, goal, waypoint, the plan's next five nodes, the shun and the
bodies shunned, the give way, the cover hold), level time in ms.
VERIFIED (the print):

- Bots 0, 2, 6 and 8, one team, cross the area from 84 s. At 85.90 s bot
  2, up the stair on a roam at (274.6, 1823.7, 128.1), shuns 6667 under
  bot 6 coming down at (243.9, 1824.7, 152.1); its plan starts at 2123
  behind the north wall, 3.13.62's unproved start. At 86.0 s bot 6 shuns
  2123 and 6832 under bot 2 and plans back up to 6439 and round by 4979,
  4151 and 3723 to the north floor. Both walk off pressed along the
  north wall at y 1832.9.
- Each shun is let go once the body it keeps off has left its spot
  (3.13.34); 3.13.38's hold keeps it only while the other's plan still
  keeps off where this one stood. The next plan runs down the stair
  again, into the next teammate. The four turn back on the stair and
  the landing in turn until 94 s; bot 6 is the one held 12 s.
- One give way (`driver::Giving`) fires in the window, bot 8 to bot 2 at
  93.2 s: it needs the giver at rest (`Rest::still`), and bots that meet
  on the move are not.

On dc2304fe6 the stalls by mp_ship's stairs at x 4512 are not this.
VERIFIED (the print):

- Seed 22's 11 are bot 9 under bot 3, which holds a cover spot (4509,
  690, 8) on the stair for 4 s after a fight with its move keys zero,
  while a give way's spot (4505, 616, 16) stands in its goal. INFERRED:
  the held spot's keys (`Bot::cover_unseen`) override the give way.
- Seed 83's 8 are bot 5 about the stair's foot, pressed at (4482, 722,
  -40) with its forward key held at velocity 0 and no shun.

**The builds.**

- "Waited on": `Follower::bodies_in_way` does not count a body in the way
  whose own plan goes round this one: a shunned spot of another bot whose
  plan does not go through lies within two half-widths and a step of
  where this one stands, and that bot stands where the body does
  (`Follower::rounded_by`, set by the driver from each follower's
  `shunned` and `shuns_through`). The other walks off, this one walks
  on. With it, seeds 90 and 134 on the aim-reversed build stall 0 and 0.
  VERIFIED (the runs).
- "Walking off": "waited on" only while that body moves at
  `BODY_HELD_SPEED` (60) or more away from this one; standing still on
  its plan round, it is planned round as before.
  `nav::follower::yields::tests::a_body_planning_round_this_one_is_not_planned_round`
  (a body walking off is waited on for twice `BODY_TICKS`, one standing
  still is planned round) fails without the rule. VERIFIED (the test,
  run both ways).

**Measured** against the base measured on dc2304fe6, the default sets
and `arnhem160`: stalled, gated, kills, deaths, falls, suicides.
VERIFIED (the runs):

| Set | master | waited on | walking off |
|---|---|---|---|
| `ship1` | 73, 114, 13001, 13008, 7, 7 | 42, 82, 12980, 12993, 13, 13 | 80, 117, 13158, 13168, 9, 10 |
| `ship2` | 126, 172, 12857, 12868, 10, 11 | 477, 500, 12846, 12851, 5, 5 | 88, 95, 12958, 12965, 5, 7 |
| `ship3` | 44, 69, 12867, 12873, 6, 6 | 209, 236, 13002, 13011, 9, 9 | 88, 103, 12880, 12888, 6, 8 |
| `ship1r` | 79, 117, 12973, 12983, 8, 10 | 104, 106, 13002, 13013, 8, 11 | 65, 109, 12935, 12939, 3, 4 |
| `stalls` | 83, 0, 0, 1, 1, 0 | 83, 0, 0, 2, 0, 0 | 83, 0, 0, 1, 4, 0 |
| `carentan32` | 0, 0, 4083, 4083, 0, 0 | 0, 0, 4093, 4093, 0, 0 | 0, 0, 4093, 4093, 0, 0 |
| `arnhem32` | 0, 0, 2927, 2941, 0, 0 | 0, 0, 2971, 2985, 0, 0 | 14, 66, 2959, 2974, 0, 0 |
| `arnhem160` | 7, 44, 11730, 11790, 0, 3 | 21, 75, 11753, 11823, 0, 2 | 24, 66, 11765, 11828, 0, 2 |
| Total | 412, 516, 70438, 70547, 32, 37 | 936, 999, 70647, 70771, 35, 40 | 442, 556, 70748, 70856, 27, 31 |

- VERIFIED (the runs): screened first on master's 25 stalling matches,
  "waited on" read 412 to 122. On the full sets it fails on all three
  counts: stalled 412 to 936, falls 32 to 35, deaths less kills 109 to
  124. The new stalls are a few matches: `ship2` seeds 75 (224) and 81
  (173), `ship3` seed 176 (132).
- VERIFIED (the print, seed 81): bot 4 on the deck at (3535, 179 to 220,
  352 to 357) holds its forward key at velocity 0 for 2 s into a
  teammate that planned round it and then stopped on its plan round, at
  a waypoint or giving way to a third. Waited on, a still body is never
  planned round.
- VERIFIED (the runs): "walking off" passes falls (32 to 27) and deaths
  less kills (109 to 108) but fails stalled, 412 to 442. The `ship` sets
  read 322 and 321; `arnhem32` and `arnhem160` read 7 and 38, every
  window by the jump edges from the north floor up to (96, 1928, 180)
  and (48, 1875, 200), at (23 to 196, 1895 to 2016, 128 to 200).
- VERIFIED (the print, `arnhem32` seed 5): bot 2 there comes to rest at
  the jump edges' feet and turns back between the north floor and the
  edges' tops. INFERRED: games the change moved onto 3.13.62's open
  jump-edge row, not a stair meeting.

Neither build passes; both are held on their branch and not merged.
Left open: the jump edges from mp_arnhem's north floor up to 180 and
200, a cover hold on mp_ship's one-wide stair that keeps its give way
from moving the holder (seed 22), and 3.13.62's seed 22 point goal off
the north floor (not seen on dc2304fe6).

### 3.13.67 UO mp_carentan's rail: a point goal in the air mapped behind it, four mappings measured and held, 2026-12-04

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`, master a9f7f498d. 3.13.64 left open UO
mp_carentan `re` seed 26: under its held drop-foot rule bot 0 ran at a
wall round (528..718, 1727..1761, 72..160), its goal the point (608.9,
1669.1, 141.6) mapped to the node (608, 1728, 144).

**Master does not reproduce it.** `tmp/mg/measure.sh` sets `rocket_re`,
`nook` and `default` on a9f7f498d read 3.13.64's ed08add40 rows to the
count: stalled 475, falls 32. Seed 26 stalls 4 there, bot 9 at (617,
1686, 8), its goal (576.0, 1954.2, 160.1) standing on the node it maps
to. VERIFIED (the runs). A temporary print of each stall window's goal,
the node `NavGraph::goal_node` maps it to (through `goal_floor`) and
whether a body's capsule sweeps from that node to the point
(`nav::probe::straight_sweep`), over the 27 matches that stall on master
(the `bot_match` sets; `ship_stalls` prints none), finds three goals the
sweep does not reach from their node: UO mp_rocket seed 16, (9875, 5791,
193) on (9889, 5856, 160); mp_ship seed 13, (3548, -193, 393) on (3549,
-224, 352); mp_ship seed 36, (3500, 509, 360) on (3488, 447, 352). In
none does the bot stall near its goal. VERIFIED (the print).

**Reproduced under the rule.** With 96d5d36b9's follower change (3.13.64's
rule) applied on a9f7f498d, seed 26 stalls 185: every window of bot 0
from t5355 to t5941 has the goal (608.9, 1669.1, 141.6) mapped to (609,
1728, 144), the sweep blocked, the plan walked out (`Follower::arrival`)
in nine of the eleven. VERIFIED (the run, the print).

**The place.** A temporary lib test on UO mp_carentan's graph, UO rules.
VERIFIED (the traces):

- A point trace down from the goal meets the ground at 8.125, 133.5
  under it; `goal_floor` looks `VIEW_STAND` down, finds none and keeps
  the point.
- In the 5x5 columns round it `goal_node` scores (608.9, 1728.0, 144.1)
  69 and (672.1, 1702.2, 139.1) 81. A capsule sweep from the first to
  the point stops at 0.015 of the way; from the second it runs clear.
- Line traces from (608.9, 1728.0, 144.1) to the point run clear at 1,
  19, 48 and 64 over the feet and stop at 0.27 at 32.

That the block is a rail is INFERRED (the line traces), and so is a
stair south of it, from the nodes (672, 1702, 139), (640, 1695, 160),
(608, 1702, 182) and (576, 1695, 200) climbing west. Where the point
comes from is not traced: `Bot::goal_any` hands the follower an enemy's
origin as a point goal, and a body in the air there is INFERRED.

**Four mappings.** Each in a new `goal_dest` in `nav::follower`, which
`Follower::follow` and `walled_off` take in place of `goal_floor` then
`goal_node`. VERIFIED (the code):

- v2 (1546fc462): a point whose node the capsule sweep does not reach
  from maps to the nearest of the next 8 nodes in the 5x5 columns
  (perches and edgeless nodes left out) that it does reach from.
- v3 (62dc946ae): v2 for a point with no floor within `VIEW_STAND` only.
- v4 (aafca4a50): such a point, its node's sweep blocked, maps from the
  floor under it within `falls().max` (480 under CoD1's heights). Seed
  26's point maps to (608.1, 1671.2, 8.125). A lib test (a point 200 in
  the air south of a railed block, its nearest node on the block) fails
  without it.
- v5 (80278151d): v4 with the wall read by line traces at 19, 32 and 48
  over the feet in place of the sweep.

With the rule on top, v2, v4 and v5 each stall seed 26 0; v3 was not run
so. VERIFIED (the runs).

**Measured**, a9f7f498d against each, stalled, gated, kills, deaths,
falls, suicides (`compare.sh`'s order). VERIFIED (the runs,
`compare.sh`):

| Set | a9f7f498d | v4 |
|---|---|---|
| `ship1` | 73, 114, 13 001, 13 008, 7, 7 | 72, 227, 13 015, 13 022, 6, 7 |
| `ship2` | 126, 172, 12 857, 12 868, 10, 11 | 69, 99, 12 921, 12 937, 14, 16 |
| `ship3` | 44, 69, 12 867, 12 873, 6, 6 | 196, 207, 12 945, 12 958, 11, 13 |
| `ship1r` | 79, 117, 12 973, 12 983, 8, 10 | 22, 26, 13 028, 13 033, 5, 5 |
| `stalls` | 83, 0, 0, 1, 1, 0 | 83, 0, 0, 1, 1, 0 |
| `carentan32` | 0, 0, 4083, 4083, 0, 0 | 0, 0, 4124, 4124, 0, 0 |
| `arnhem32` | 0, 0, 2927, 2941, 0, 0 | 5, 5, 2952, 2964, 0, 0 |
| `rocket11` | 0, 207 145, 1632, 1632, 0, 0 | 36, 194 223, 1652, 1652, 0, 0 |
| `rocketuo` | 57, 132 182, 946, 955, 0, 1 | 102, 140 434, 957, 966, 0, 1 |
| `carentanre` | 4, 12 165, 1250, 1258, 0, 0 | 4, 11 416, 1270, 1274, 0, 0 |
| `nook49` | 9, 361 408, 5448, 5450, 0, 2 | 9, 357 667, 5397, 5397, 0, 0 |
| `nook49r` | 0, 363 700, 5338, 5341, 0, 3 | 0, 357 981, 5351, 5352, 0, 1 |
| Total | 475, 1 077 072, 73 322, 73 393, 32, 40 | 598, 1 062 285, 73 612, 73 680, 37, 43 |

| Variant | Stalled | Falls | Deaths less kills | Sets |
|---|---|---|---|---|
| a9f7f498d | 475 | 32 | 71 | all twelve |
| v2 | 903 | 43 | 74 | all twelve |
| v3 | 617 | 46 | 86 | all twelve |
| v4 | 598 | 37 | 68 | all twelve |
| a9f7f498d | 61 | 0 | 17 | `rocket_re` |
| v5 | 169 | 0 | 19 | `rocket_re` |

All four fail the merge rule: stalled rises in each, falls in v2 to v4.
VERIFIED (the runs). v5 stopped after `rocket_re` (61 to 169): the other
sets' stalls rose under each variant measured on them, 414 to 607, 536
and 456 under v2, v3 and v4. VERIFIED (the runs).

- v2: a floor point beside a wall fails the sweep where the body's box
  at its end touches the wall. On 1.1 mp_rocket, from (9979, 5755,
  160.1) to (9975, 5765, 160) the sweep stops at 0.59 and from (10080,
  5904, 160.1) to (10063, 5890, 160) at 0.06, with every line trace from
  1 to 64 over the feet clear. VERIFIED (the traces). 1.1 mp_rocket seed
  12 held 21 remaps and a new 212-tick stall at 3.13.64's crate gap.
  VERIFIED (the print).
- v3: falls rise on mp_ship's four sets, 31 to 45. INFERRED: the node a
  sweep reaches the point in the air from has no floor under the way
  there, and the walk out at the point (`Follower::arrival`) steps off.
- v4: mp_ship's falls 31 to 36 and stalls 322 to 359; the rocket sets'
  stalls 57 to 138, all in 3.13.60's and 3.13.64's upper floor round
  (8919..9264, 5930..6177, 338..379), seeds 1, 11, 16, 19 and 22.
  VERIFIED (the runs). INFERRED: the remapped points move the draws onto
  those known spots, as 3.13.64's rule did.
- v5: UO mp_rocket seed 2 stalls 81 in the same area; the stalled bot's
  goal maps the same under v5 as on master, and the match had parted
  from master's through nine remaps before it. VERIFIED (the print).

Held: the code stays off this branch, on
`hold/bots-goal-across-wall-1204-code` (v5 at its tip, v4 its
grandparent).

Left open: a point goal in the air mapped to a node behind a rail (no
master window seen); mp_rocket's upper floor, where any change to the
draws lands new windows (3.13.60, 3.13.64).

### 3.13.68 CoD4's census stalls after 3.13.60: a post over the street, a pin by the curb, 2026-12-04

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`, master a84305eee. Master ed08add40
(3.13.60) raised three `cod4census` matches from 0 stalled to 622
(`sab` mp_citystreets seed 10), 169 (`koth` mp_strike seed 6) and 86
(`koth` mp_strike seed 3); 3.13.60 measured no CoD4 set. a84305eee
replays the three. VERIFIED (the runs).

**What 3.13.60 moved.** Two temporary switches turned off its follower
halves, the steer at an aimed walk edge's aim (`Follower::walk_aim` in
`route_core`) and the re-proof at the aim (`edge_holds` walking at
`NavGraph::aim`). With both off, the three matches' `DIGEST=50` lines
equal 5c4ac7555's line for line and stall 0. With only the steer off,
mp_citystreets seed 10 first differs at tick 3550 rather than 300, and
stalls 0. VERIFIED (the runs). The first aimed walk edge a bot rides on
mp_citystreets seed 10, before tick 300, is bot 5's (3456, -386, -95)
to (3488, -391, -95), aimed at (3486.8, -399.0), 8 south of the node.
VERIFIED (a temporary per-tick print of each bot's goal, waypoint, the
plan's next four nodes and the edge under way). Neither stall below stands on
an aimed edge, and no part of 3.13.60 holds the bot at either: the
steer moves the match's flow onto two spots that hold a bot on master's
code as well. INFERRED (the digests, the prints).

The aims are 1.7's too. Walked by a `Cod4Walk` body over the clip map
and the map's brushes, from the node toward the far node and toward the
aim: of mp_citystreets' 110 aimed walks, 23 arrive at the node and 107
at the aim, 84 only at the aim; of mp_strike's 140, 22 and 137, 115
only at the aim. Under CoD1's walk none arrives at the node and every
one at the aim. VERIFIED (a temporary lib test over the census graphs).

**mp_strike: a post over the street.** Bot 2 of seed 6 holds
`Goal::To((-2159.9, -1100.6, 78.125))` through its stall to the end:
`Bot::objective_goal`'s guard post for `Guard { at: (-2488.8, -1200.1,
74.1), hold: Far }`, a graph node (`posts`). VERIFIED (the prints).
`goal_floor`'s point trace from it reads the street at z 26.1, so
`goal_node` maps the goal to the street node (-2112.0, -1055.5, 26.1),
52 under the post, which reaches the post's node over the graph. The
plan ends there, the follower walks at the point (`Follower::arrival`),
and the bot runs round the street under the post for the rest of the
match. VERIFIED (a temporary lib test on mp_strike's graph, the
prints). Seed 3's stall samples stand at the same spot. VERIFIED (the
stall lines). What the post's body stands on, off the point under its
centre, is not read. INFERRED: a gap under the node.

**mp_citystreets: a pin by the curb.** Bot 0 of seed 10 comes to rest
on the ground at (4735.39, 612.63, -3.63), its stall lines run from tick
4820 to 5400, and every cmd presses forward at its unstick spells'
headings. VERIFIED (the prints of the bot's cmd and playerstate:
`pm_type` 0, `pm_flags` 0, `groundEntityNum` 1023, speed 190, velocity
0). From that origin a box trace 4 units down, west and north meets a
face with normal (0.190, -0.981, 0.034), and east and south the curb's
slope with normal (-0.055, 0.657, 0.752). VERIFIED (traces over the clip
map). The level's pmove from the bot's own playerstate and cmd moves it
not at all with no bodies and no brushes, nor over the clip map alone,
nor under `Rules::default`. A body spawned there in a lib test, 400 ms
of cmds at 16 yaws: forward, back, strafe, crouch and 16 ms cmds move it
under a unit, 8 ms cmds free it at yaws -135 and -67.5, a jump frees it
at yaws 90 to 157.5. Rounded to (4735.4, 612.6, -3.6) every key moves
it. VERIFIED (the lib test). `Bot::wedged` counts only a body held off
the ground. Whether retail 1.7 holds a body there is not measured.

**The fix.** `goal_floor` keeps a point goal as its own floor when it
is the guard post the bot was dealt (`Follower::post`, which
`route_core` sets from `BotView::guard_post` each tick; a post is a
graph node) and the floor under it reads more than `JUMP_HEIGHT` down.
Any other point goal maps from the floor under it as before. VERIFIED
(the code).
`nav::follower::tests::a_guard_post_on_a_node_over_a_gap_maps_to_that_node`
(a node over a 4-unit gap 52 up) maps the post to the node and a plain
point there to the floor's node, and fails without the rule. VERIFIED
(the test, run both ways). With it mp_strike seeds 3 and 6 stall 0, and
mp_citystreets seed 10 still stalls 622 at the pin. VERIFIED (the runs).

**Measured and held: every goal on a node over a gap.** The first build
kept any point goal within 1 unit of a node whose floor reads more than
`JUMP_HEIGHT` down. mp_ship holds at least 80 graph nodes 44 to 52 over
a deck that a point trace falls to, so goals at those nodes mapped to
another node, and 16 to 31 of each ship set's 72 matches took another
course. VERIFIED (a temporary lib test listing the nodes, the rows). The
largest new stall there, `ship1r` seed 4 (0 to 114), is a bot turning
between two routes along the deck at y 380, z 204 under goals off any
node, mapped by the floor trace as on master. VERIFIED (a temporary
per-tick print). That build failed the merge rule on falls and deaths
less kills. VERIFIED (`compare.sh`).

**Not kept: every goal on a node is its own floor.** The rule with no
height test changed the node a goal on mp_ship maps to at many posts a
step or a slope over the floor the point trace reads (8 to 48 under),
and so the flow of nearly every `ship` match. VERIFIED (a temporary
print, seeds 1 to 4). It stalled mp_citystreets seed 10 0 and strike's
two 0, but over `default` read stalled 405 to 451, falls 32 to 47,
deaths less kills 49 to 67 against master (whose `default` rows equal
ed08add40's). VERIFIED (the runs, `compare.sh`).

**Measured.** `measure.sh` with release binaries; `default` and
`cod4census` against the b4f415e1e baseline, whose rows equal
ed08add40's, and `rocket_re` and `nook`, which the baselines lack,
against a84305eee's binaries. The post build is measured on master
a205a1cee merged in, the node build on a84305eee. Stalled bot-ticks,
falls and deaths less kills, base > branch. VERIFIED (the runs,
`compare.sh`).

| set | post build: stalled | falls | deaths - kills | node build, held: stalled | falls | deaths - kills |
|---|---|---|---|---|---|---|
| `default` | 405 > 405 | 32 > 32 | 49 > 49 | 405 > 531 | 32 > 38 | 49 > 58 |
| `rocket_re` | 61 > 61 | 0 > 0 | 17 > 17 | 61 > 61 | 0 > 0 | 17 > 17 |
| `nook` | 9 > 9 | 0 > 0 | 5 > 5 | 9 > 9 | 0 > 0 | 5 > 5 |
| `cod4census` | 1294 > 1209 | 0 > 0 | 430 > 421 | 1294 > 1098 | 0 > 0 | 430 > 422 |
| total | 1769 > 1684 | 32 > 32 | 501 > 492 | 1769 > 1699 | 32 > 38 | 501 > 502 |

Under the post build `default`, `nook` and the stalls of `rocket_re`
replay their base match for match; `carentanre` moves gated ticks only.
In `cod4census` six matches' stalls move: mp_strike seeds 3 and 6 from
86 and 169 to 0, `sab` mp_bog seed 12 from 29 to 0, and `koth`
mp_carentan seeds 6 and 7 from 0 to 121 and 72, both at one spot round
(1032..1061, 125..205, -8..68), the bots mantling up and dropping back.
VERIFIED (the rows, the stall lines). That spot holds the hill's guard
post, now planned to as its own node, is INFERRED and not traced.

Left open: the pin at (4735.39, 612.63, -3.63), which mp_citystreets
seed 10 still reaches: a body held at rest on the ground under every
move key has no way out, and whether retail holds it is not measured.
3.13.75 measures it: the body is off the ground, retail holds it too,
and a jump into the mantle north of it frees it.
mp_carentan's mantle loop under `koth`.

### 3.13.69 mp_ship's crease under the hold beam and the upper deck's cells, traced; a stuck start's jump, measured and held, 2026-12-04

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`, master 95ec259dc. The three largest
1.1 stall windows on the baselines ed08add40 and b4f415e1e, whose ship
rows are equal: `ship2` seed 104 (96 stalled, 119 gated), `stalls`
seeds 1303 (62) and 629 (19), the last two left open by 3.13.38.

**The crease, `ship2` seed 104.** A temporary per-tick print of the
follower in a box round (2190, -310, -48): the body, its pace, the
plan's next nodes, the `level`, `reached`, `past` and `foot` reads and
`edge_holds`' verdict. VERIFIED (the print):

- Bot 1 comes onto the rib's node 4414 (2214, -325, -48) at pace (-84,
  87) for the jump edge up to 3938 (2176, -319, -32), leaves the ground
  at (2210, -326, -44) and slides north to (2189, -289, -48) by pace
  (-60, 126). The walk on held from where it passed the node.
- There it stands from about tick 10040 to 10378, its z between -48 and
  -9, every plan starting at 4414 43 across with 4414 the waypoint. It
  gets out on one of its own jumps at about tick 10360.
- A bot ran the same slide earlier in the match, on the path 5373, 4414,
  3938, 3016, and got out on a jump too.

`ship1r` seed 70's 39 stand at (2188, -289, -48) too. VERIFIED (the
stall line). 3, "2026-10-13d" named the crease from `ship_stalls` seed
603.

**The crease's shape.** A temporary lib test over mp_ship's world, box
traces of a standing box. VERIFIED (the traces):

- The beam's top lies at -32; its east side is a slope with normal (0.79,
  0.49, 0.36) (brush 5249) down to a strip of floor at -48 (brush 5248)
  a cell wide, then the hold's floor at -64. The strip runs south-east
  from (2195, -295).
- At its north end a box centred at (2188.875, -289.13, -47.875) touches
  a face at x 2203.875 (normal -x, brushes 3524 and 3525) and one at y
  -274.1 (normal -y, brush 3527). Pressed toward 4414, the body is
  clipped by the x face and the slope, and the line between them climbs
  south.
- `walk_as` from there to 4414, from the walk's running start at 190
  units/s straight at the node, arrives without a jump at (2215.6,
  -324.7, -47.9). Set off at rest (`walk_with`, pace zero) the walk
  arrives only with the bot's jump (`as_a_bot`), at (2218.2, -328.1,
  -47.9). `NavGraph::walkable_start` walks its starts at the running
  start, so it gives 4414 as a walk, `Some(false)`, and from the second
  spot, (2188.875, -292.7, -43.9), the same. INFERRED (the code): the plan
  then has no jump to cue (`Follower::jumping`).

**The upper deck's cells, `stalls` seeds 1303 and 629.**
`ship_stalls` `TRACE=5:0:300` and the same follower print in a box round
(3550, 15, 352). VERIFIED (the print, the traces):

- The deck at (3520 to 3600, -170 to 200, 352) is three cells split by
  rails whose faces stand at y 8 and 16 and at y 112: a box centred at
  x 3536 to 3548 passes them, one at 3549 or east pins at y -7, 31.1 or
  96.9.
- Bot 5 spawns in the south cell, crosses into the middle one by the edge
  (3581, -7) -> (3549, 33), and heads north for (3581, 89) -> (3552, 135).
  Its plan holds the edge on, from the body at its pace, (116, 155),
  `false`; on the node at tick 55 the edge is avoided and the plan made
  again. The next plan has no way round and takes the edge anyway
  (`planned_round`), from rest; the bot slides west along the rail to x
  3552.2 and stops, 4 short of the gap. The way back south, (3577, 32) ->
  (3552, -7), pins at x 3552.7 the same way.
- `walk_with` over those edges: from the node at the running start, both
  arrive; from the node at rest, and at 190 units/s straight at the rail
  ((0, 190) north from (3580, 92), (0, -190) south from the node),
  neither does. (3581, 135) -> (3552, 90) does not arrive even from the
  running start.
- From tick 114 to 292 (seed 1303) the bot has no waypoint. INFERRED:
  both edges out of the middle cell are dead and no plan finds a way.
  Seed 629's bot, back in the south cell, leaves the deck by the risky
  drop (3496, -96, 352) -> (3450, -96, 272) at tick 277.

**The builds.**

- "Every start": `walkable_start` walks a start from the body at its own
  pace (`Footing::pace`), where it walked from the running start. Seed
  104 then stalls 0. `nav::graph::tests::a_start_is_walked_at_the_bodys_own_pace`
  holds the crease's two answers, `Some(false)` from the running start
  and `Some(true)` at rest. VERIFIED (the test).
- "Slow": only a body under 60 units/s across walks its start at its
  pace.
- "Stuck": only the plan after one stalled short of its first node
  (`STUCK_TICKS`; `Follower::stuck_start`).
- "Stuck, jump": as "stuck", and the start walked at the body's pace is
  taken only when only a jump reaches it (`Some(true)`); otherwise the
  start is the running start's, as on master. With it the crease's
  bot gets a jump start at (2188.9, -289.1, -47.9) toward 4414 and seed
  104 stalls 0. `nav::follower::tests::a_plan_stuck_short_of_its_first_node_walks_its_start_at_the_bodys_pace`
  fails without the flag. VERIFIED (the print; the test, run both ways).

**Measured** against the b4f415e1e baseline, the `default` sets:
stalled, gated, kills, deaths, falls, suicides. "Every start" screened
first on the 24 stalling matches read 405 to 111. VERIFIED (the runs,
`compare.sh`):

| Set | master | every start | slow | stuck | stuck, jump |
|---|---|---|---|---|---|
| `ship1` | 73, 114, 13001, 13008, 7, 7 | 39, 107, 12919, 12928, 9, 9 | 66, 256, 13185, 13194, 9, 9 | 73, 114, 13000, 13007, 7, 7 | 73, 114, 13001, 13008, 7, 7 |
| `ship2` | 126, 172, 12857, 12868, 10, 11 | 38, 103, 12914, 12924, 8, 10 | 4, 10, 12853, 12861, 7, 8 | 30, 53, 12848, 12861, 12, 13 | 30, 53, 12850, 12862, 11, 12 |
| `ship3` | 44, 69, 12867, 12873, 6, 6 | 178, 202, 13005, 13017, 11, 12 | 65, 116, 12824, 12834, 10, 10 | 44, 69, 12858, 12864, 6, 6 | 44, 69, 12860, 12866, 6, 6 |
| `ship1r` | 79, 117, 12973, 12983, 8, 10 | 30, 130, 12980, 12996, 16, 16 | 103, 122, 12977, 12992, 15, 15 | 40, 69, 12945, 12955, 9, 10 | 40, 68, 12984, 12993, 8, 9 |
| `stalls` | 83, 0, 0, 1, 1, 0 | 83, 0, 0, 1, 1, 0 | 83, 0, 0, 1, 1, 0 | 83, 0, 0, 1, 1, 0 | 83, 0, 0, 1, 1, 0 |
| `carentan32` | 0, 0, 4083, 4083, 0, 0 | 31, 31, 4045, 4046, 0, 1 | 0, 0, 4146, 4146, 0, 0 | 0, 0, 4083, 4083, 0, 0 | 0, 0, 4083, 4083, 0, 0 |
| `arnhem32` | 0, 0, 2927, 2941, 0, 0 | 3, 25, 2927, 2941, 0, 0 | 3, 25, 2926, 2935, 0, 0 | 0, 0, 2927, 2941, 0, 0 | 0, 0, 2927, 2941, 0, 0 |
| Total | 405, 472, 58708, 58757, 32, 34 | 402, 598, 58790, 58853, 45, 48 | 324, 529, 58911, 58963, 42, 42 | 270, 305, 58661, 58712, 35, 36 | 270, 304, 58705, 58754, 33, 34 |

- VERIFIED (the runs): "every start" and "slow" move nearly every
  `ship` match (783 and 808 of the 1120 rows unchanged) and fail on
  falls (32 to 45 and 42) and on deaths less kills (49 to 63 and 52).
- VERIFIED (the runs): "stuck" moves 17 matches and fails on falls, 32
  to 35, and deaths less kills, 49 to 51. Its three new falls (seeds 93,
  104 and 47 redrawn) land at (3525, -395, 56), (3473, 543, 56) and
  (3904, 775, 54); none is at a spot where a stuck plan started. In
  seeds 93 and 47 every stuck start before the fall read `Some(false)`;
  in seed 104 the fall follows the crease's jump start. VERIFIED (a
  temporary print of each stuck start and each fall's victim).
- VERIFIED (the runs): "stuck, jump" moves 4 matches: `ship2` seed 104
  (96 to 0), `ship1r` seed 70 (39 to 0), `ship3` seed 205 and `ship1r`
  seed 52 (0 stalled either way). Stalled 405 to 270 and deaths less
  kills 49 to 49 pass; falls 32 to 33 fail by seed 104's second fall,
  bot 8 at (3473, 543, 56) at tick 10572, after the crease's jump start
  moved the match. Traced in 3.13.70. VERIFIED (the print).
- The `stalls` set's 83 is the deck's two windows and seed 1413's bot
  2 at (3592, 185, 616), on master as on every build. VERIFIED (the
  stall lines).

No build passes the merge rule alone; "stuck, jump" was held, then
merged with 3.13.71's ladder heads, where the two pass together. Left
open: the upper deck's cells (an edge that holds only
from the build's running start at its node, the bot's way out given up
with no way round), and the crease's way in, the slide off the rib on
the jump edge 4414 -> 3938.

### 3.13.70 3.13.69's extra fall traced: a fight off mp_ship's ladder head, and the ship sets' fall spots, 2026-12-04

Retail has no bots; measured on vcod-server only, release, 1.1,
`VCOD_BOT_THREADS=1`, `STALLS=1`, on 3.13.69's "stuck, jump" merged with
master (d825fd2fc). `ship2` seed 104, traced with a temporary per-tick
print of the bot's route (body, velocity, ground and rungs, goal,
waypoint, `stop`, enemy in view, the plan's next nodes) in a box round
the fall.

**Seed 104's second fall.** VERIFIED (the print):

- Bot 8 climbs the ladder at (3369, 503) from the floor at 56 (524 800
  ms level time). On the rungs at 527 400 ms its goal moves to (4155,
  552, 96) and the plan made there runs 5607 (3359, 512, 352), the
  ladder's head, then 13111 (3399, 508, 320) on the ledge, 13118 (3417,
  511, 320) and the drop to 13124 (3423, 547, 129).
- An enemy is in view from 527 600 ms. On the deck at (3354, 505, 352)
  the follower holds the bot on 5607 (`stop`). The fight's footwork
  closes in past the gun's range (`forward` 127, the enemy about 800
  off and 256 under) and runs the body east at 174 to 196 units/s. It
  leaves the ground at (3387, 522, 351) at 528 100 ms, comes down past
  the ledge at 320 and dies on the floor at (3473, 543, 56), 15 damage
  (tick 10572).
- No jump start is in it: the plan was made on the rungs, which start at
  a ladder's end (`NavGraph::nearest_ladder_end`), not at
  `walkable_start`'s node. INFERRED (the code). The 3.13.69 rule moved
  the match at the crease (about tick 10040), and the moved match met an
  older fall spot.

**The fall spots.** A temporary print of every body more than 250
under the last ground it stood on, with that spot, the tick, the
waypoint and whether an enemy was in view there, over the 34 `ship1`,
`ship2`, `ship3` and `ship1r` matches whose b4f415e1e rows hold a
suicide, all 31 of the baseline's ship falls among them. On this build
they hold 32 falls (the `MOD_FALLING` lines), every one of 3.13.69's 33
but the `stalls` set's, at these spots. VERIFIED (the print, the kill
lines):

| Spot | Matches | Falls | Damage |
|---|---|---|---|
| The two ladder heads beside the 320 ledges, (3361 to 3367, 515 to 517, 352) and (3361 to 3365, -381 to -386, 352), bound for the ledge's node (3399, 508, 320) or (3399, -380, 320), or held on the head | `ship1` 57, 61; `ship2` 104, 120, 121; `ship1r` 32, 50 | 7 | 15 or 16 |
| The ladder head (4992, 513, 375), its back down to (4966, 544, 56) | `ship1` 16, 18; `ship2` 78, 132; `ship3` 211 | 5 | 27 |
| 20 others, at most two at one spot | | 20 | 2 to 110 |

- At the first spot the bodies leave the deck's lip and come down past
  the ledge; 4 of the 7 had an enemy in view there. Seed 61's bot walks
  off at 91 to 100 units/s with an enemy in view, seed 120's at 91 to
  100 just off the rungs, seed 57's at 143 to 169; seed 121's at 190
  units/s stops dead across at x 3389, 348 high, and drops straight
  down. VERIFIED (the print). 3.13.37 traced the ledge's lip from the
  east; this is the way onto it from the deck. INFERRED (the nodes).
- Seed 16 at the second spot: the bot comes onto the head at 187 units/s
  while its plan is made again (no path for two ticks, at rest on the
  last waypoint), slows to 72 units/s and leaves the ground north of the
  lip at (4993, 518, 375). Its fall is 319, 27 damage, which kills only
  a hurt bot. VERIFIED (the print).

**Held in a fight.** Two builds over "stuck, jump", each keeping the
walk's keys (turned to the aim, `walk::rekey`) in a fight while the bot
is held. A temporary test held the change: an engaged bot with an enemy
900 off and 264 under closes in (`forward` 127) unless held, and held
its keys stay at 0. VERIFIED (the test, run both ways on "every stop").
Seed 104 played no fall on either build. VERIFIED (the runs).

- "Every stop": any `BotView::stop`.
- "The follower's hold": only `Follower::holding` and the jump wait
  (`Follower::jump_wait`), a flag of its own on the view.

Measured against the b4f415e1e baseline, the `default` sets: stalled,
gated, kills, deaths, falls, suicides. "Stuck, jump" is 3.13.69's
column. VERIFIED (the runs, `compare.sh`):

| Set | master | stuck, jump | every stop | the follower's hold |
|---|---|---|---|---|
| `ship1` | 73, 114, 13001, 13008, 7, 7 | 73, 114, 13001, 13008, 7, 7 | 43, 90, 13045, 13055, 8, 10 | 42, 42, 13070, 13079, 9, 9 |
| `ship2` | 126, 172, 12857, 12868, 10, 11 | 30, 53, 12850, 12862, 11, 12 | 58, 76, 12857, 12869, 9, 12 | 109, 237, 12928, 12936, 7, 8 |
| `ship3` | 44, 69, 12867, 12873, 6, 6 | 44, 69, 12860, 12866, 6, 6 | 174, 232, 12881, 12895, 10, 14 | 168, 264, 12858, 12868, 10, 10 |
| `ship1r` | 79, 117, 12973, 12983, 8, 10 | 40, 68, 12984, 12993, 8, 9 | 28, 84, 12929, 12944, 14, 15 | 93, 301, 12838, 12849, 11, 11 |
| `stalls` | 83, 0, 0, 1, 1, 0 | 83, 0, 0, 1, 1, 0 | 83, 0, 0, 1, 1, 0 | 83, 0, 0, 1, 1, 0 |
| `carentan32` | 0, 0, 4083, 4083, 0, 0 | 0, 0, 4083, 4083, 0, 0 | 0, 0, 4083, 4084, 0, 1 | 0, 0, 4073, 4074, 0, 1 |
| `arnhem32` | 0, 0, 2927, 2941, 0, 0 | 0, 0, 2927, 2941, 0, 0 | 0, 61, 2975, 2986, 0, 0 | 0, 0, 2905, 2921, 0, 1 |
| Total | 405, 472, 58708, 58757, 32, 34 | 270, 304, 58705, 58754, 33, 34 | 386, 543, 58770, 58834, 42, 52 | 495, 844, 58672, 58728, 38, 40 |

- "Every stop" moves 341 of the 1120 rows and fails on falls (32 to 42)
  and deaths less kills (49 to 64). "The follower's hold" moves 312 and
  fails on all three: stalled 405 to 495, falls 32 to 38, deaths less
  kills 49 to 56. VERIFIED (the runs). INFERRED: the fight's keys run
  through every ship match where a held bot fights, so either build
  redraws most of them, and the totals swing further than one fall.
  Neither is kept.

"Stuck, jump" stays held on its branch, failing by seed 104's one fall:
an older spot the moved match ran into, not the rule's jump start. Left
open: the two ladder heads beside the 320 ledges, the ladder head at
(4992, 513, 375), and the footwork's close-in and strafe keys, which no
drop stops.

### 3.13.71 mp_ship's ladder heads beside the 320 ledges: a fight's footwork kept off the drop, measured, 2026-12-04

Retail has no bots; measured on vcod-server only, release, 1.1,
`VCOD_BOT_THREADS=1`, `STALLS=1`, master 76715a566. The spot is
3.13.70's first: the ladder heads 5607 (3359, 512, 352) and 5385 (3359,
-384, 352), each with a walk down onto a ledge node, 13111 (3399, 508,
320) and 13099 (3399, -380, 320), across the ladder's shaft. It held 7
of the baseline's 32 lethal falls. Traced with a temporary per-tick print
of the route, the fight's keys and the follower's hold in a box round
each head.

**The mechanisms on master.** VERIFIED (the print):

- The fight's footwork runs the bot off the deck into the shaft: `ship1`
  seed 57 (strafe, the enemy on the ladder under it), seed 61 (closing
  in at the ADS pace 91), `ship2` seed 104 (a strafe just off the
  rungs).
- `ship1r` seed 32: 3.13.37's lip hold is set from the deck 32 over
  13099, then the retreat walks the path's slowed keys across the gap.
  INFERRED (the code): `rest_top`'s floor check bounds the body only
  from below, so a body on the deck passes it.
- `ship2` seed 121 and `ship1r` seed 50: a teammate held on 13099 blocks
  the run at 190 units/s in the air, the "stops dead at x 3389" of
  3.13.70.
- `ship2` seed 120: a slow turn east off the ladder's top after the
  climb.

The fight's footwork is the largest, 3 of the 7.

**The ledge's shape.** Box traces of a standing box over mp_ship's world
in a temporary lib test. VERIFIED (the traces): a box stepping east off
the deck lands on the north ledge only with its centre at y 508 or
south, and on the south ledge only at y -380 or north; a box north or
south of that comes down past the ledge to the floor at 56 to 96.
The fights that ran bots off stood up to 28 across from the head
nodes, which sets `HEAD_NEAR` at 32. VERIFIED (the print).

**The rule.** `NavGraph::by_ladder_ledge` reads true within
`HEAD_NEAR` (32) across and a step up or down of a node that stands
within 32 of a ladder box whose top is level with it (from a step under
to a jump over) and whose foot lies more than a hurting fall (256,
`nav::falls().min`) under it, with a way down more than 256 (the back
down the rungs) and a walk down a step to a jump (neither jump, leap
nor mantle) whose far node lies across the shaft, the way the back
down's does. On 1.1 mp_ship only the two heads qualify;
`nav::graph::tests::a_ladder_head_with_a_walk_down_onto_a_ledge` holds
three bodies by them that read true and three that do not (the floor
under the north head, the deck 100 west of it, the crow's nest's
plate). VERIFIED (the test). With an enemy in view, a body on the
ground and off the rungs, by such a head, the driver fills
`BotView::brink`, the 8 octants of `drops()` that fall more than 256.
After `engage`'s footwork, `keep_off_brink` reads the keys' heading
from the aim's yaw; if the octant either side of it holds a drop, the
bot stands (`forward` and `right` 0).
`bots::fight::tests::footwork_steps_no_way_a_drop_lies_by_a_ladders_head`
fails with the call removed. VERIFIED (the test, run both ways).
`BotWorld::HOLDS_LADDER_HEADS` is off for CoD2 and CoD4: measured on
CoD1 and UO only.

**Measured** against the b4f415e1e baseline, the `default` sets:
stalled, gated, kills, deaths, falls, suicides. "Every deep head" is the
first build: the same probe and footwork stop by any ladder head over a
fall of more than 256, without the ledge's walk. "Ledge heads" is the
rule above, the branch's. "Ledge heads, stuck, jump" is the rule with
3.13.69's "stuck, jump" cherry-picked onto it. VERIFIED (the runs,
`compare.sh`):

| Set | master | every deep head | ledge heads | ledge heads, stuck, jump |
|---|---|---|---|---|
| `ship1` | 73, 114, 13001, 13008, 7, 7 | 56, 91, 12942, 12947, 5, 5 | 114, 149, 13040, 13043, 2, 3 | 114, 149, 13040, 13043, 2, 3 |
| `ship2` | 126, 172, 12857, 12868, 10, 11 | 84, 105, 12884, 12895, 10, 11 | 85, 109, 12819, 12830, 10, 11 | 85, 109, 12819, 12830, 10, 11 |
| `ship3` | 44, 69, 12867, 12873, 6, 6 | 228, 300, 12931, 12938, 7, 7 | 42, 140, 12957, 12967, 10, 10 | 42, 140, 12964, 12973, 9, 9 |
| `ship1r` | 79, 117, 12973, 12983, 8, 10 | 136, 163, 12956, 12967, 10, 11 | 61, 171, 12991, 13001, 9, 10 | 61, 171, 12999, 13008, 9, 9 |
| `stalls` | 83, 0, 0, 1, 1, 0 | 83, 0, 0, 1, 1, 0 | 83, 0, 0, 1, 1, 0 | 83, 0, 0, 1, 1, 0 |
| `carentan32` | 0, 0, 4083, 4083, 0, 0 | 0, 0, 4083, 4083, 0, 0 | 0, 0, 4083, 4083, 0, 0 | 0, 0, 4083, 4083, 0, 0 |
| `arnhem32` | 0, 0, 2927, 2941, 0, 0 | 0, 0, 2927, 2941, 0, 0 | 0, 0, 2927, 2941, 0, 0 | 0, 0, 2927, 2941, 0, 0 |
| Total | 405, 472, 58708, 58757, 32, 34 | 587, 659, 58723, 58772, 33, 34 | 385, 569, 58817, 58866, 32, 34 | 385, 569, 58832, 58879, 31, 32 |

- "Every deep head" moves 190 of the 1120 rows and fails on stalled
  (405 to 587) and falls (32 to 33). VERIFIED (the runs). INFERRED: the
  deep heads elsewhere on the ship hold fights that no ledge's walk
  lies by, and standing there reshuffles the matches.
- "Ledge heads" moves 176 rows, all on `ship`, and passes: stalled 405
  to 385, falls 32 to 32, deaths less kills 49 to 49. A build of master
  plays `ship1`'s rows the baseline's. VERIFIED (the runs).
- "Ledge heads, stuck, jump" moves 177 rows and passes: stalled 405 to
  385, falls 32 to 31, deaths less kills 49 to 47. It differs from
  "ledge heads" in two rows, `ship3` seed 205 (a fall fewer) and
  `ship1r` seed 52 (a suicide fewer), two of the four matches 3.13.69's
  rule moved. VERIFIED (the runs). "Ledge heads" alone already plays
  the crease's two stalls (`ship2` 104, `ship1r` 70) at 0. VERIFIED
  (the rows). INFERRED: their matches moved before the bots reached the
  crease, so the two rules combine, and "stuck, jump" adds a fall fewer
  and no stall fewer.

**What is left at the heads.** On "ledge heads" `ship1` seeds 57 and 61,
`ship2` 104 and `ship1r` 32 and 50 play no fall; `ship2` 120 and 121
keep theirs, neither a fight's. VERIFIED (the runs). A temporary print
of every body more than 250 under its last ground, over the 13 matches
whose falls are new on this build: 5 of their 14 lethal falls are still
at the heads, every one with an enemy in view: `ship2` 81 and `ship3`
214 by the north head, `ship3` 158 off the north head's rungs at 337,
`ship1r` 4 by the north head, `ship1r` 41 by the south head. VERIFIED
(the print, the kill lines). Seed 81's bot runs the retreat's path keys
at 195 units/s along the north wall at y 516.9, north of the line where
the ledge catches a body; seed 214's retreat turns the walk's keys from
a way back down the ladder while the view is turned off it. VERIFIED
(the print). 158, 4 and 41 are not traced. The heads still hold at least
7 lethal falls on this build, in other matches; none traced is the
footwork's.

The rule merged with 3.13.69's "stuck, jump": the code is the last
column's build.

Left open: the retreat's keys and the route's at these heads
(`retreat_keys` rekeys the path's keys, which no brink stops);
3.13.37's lip hold set from the deck over 13099 (`rest_top`'s floor
bounded only from below); a teammate held on 13099 in the deck runner's
way; the slow turn off the north ladder's top.

### 3.13.72 UO mp_rocket's crate top: a drop's foot passed from the top, the body pinned under a wall, measured and held, 2026-12-04

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`, master a49a90b4c. 3.13.64 traced UO
mp_rocket `re` seed 16's two windows to the north crate top and held a
broad rule for it.

**Re-measured.** Seed 16 on a49a90b4c stalls 57, the same two windows,
bots 6 and 4 at (9024, 6074, 379) and (9082, 6090, 338). VERIFIED (the
run).

**The place.** A body settled on a 2-unit grid (UO rules, the `re`
script brushes unlinked) stands on the north crate's top at 379.1 for x
9014 to 9046 and y 6096 to 6144, on the south crate's for y 6026 to
6074, and on the gap's floor at 340 to 344 for y 6076 to 6094. From x
9048 east a body set down at 400 starts in solid: a wall over the crate
tops, under which the gap's floor runs on east to (9077, 6096, 338).
VERIFIED (a temporary lib test). A point traced down at (9039.3, 6109.8)
meets no ground: the crate top a body stands on at x 9046.9 holds it by
the box's edge, not under its centre. VERIFIED (the trace).

**The trace.** A temporary per-tick print of each bot in the box round
the crates (origin, speed, ground, goal, waypoint, the path's node
before, under way and after, best, idle, avoided edges) and of each
avoided edge with the line that avoided it, ticks of the driver.
VERIFIED (the print):

- Bot 6 on the crate top node 3572 (9024, 6137, 379) runs the edge to
  2685 (9077, 6096, 338), stops at x 9046.9 and slides to y 6101.2; the
  run-off check avoids the edge.
- The plan round is 3572, 3117 (9030, 6096, 342), 2685. The follower
  passes 3117 from (9034.0, 6116.7, 379.1), 21 across and 37 over it, and
  the bot heads for 2685 from the crate top. It pins at (9046.9, 6096.2,
  379.1), its speed 28 to 0 in two ticks. No avoid is logged at the pass,
  so `edge_holds`' walk on from there arrived (3.13.64's knife edge).
  INFERRED (the code).
- Its stall circle's spell avoids 3117 to 2685 (`Follower::stuck`), it
  falls into the gap, and the plan from there goes round by the north,
  (9023, 6151, 350), into 3.13.64's crowd.
- Bot 0 runs the same course at the same spot earlier in the match, and
  bots on the crate top in 1.1 mp_rocket `re` do too: a temporary print
  of the third build under "Not kept" below, over 1.1 seeds 1 to 48,
  reads 67 pins under that wall.

**The rule, held.** `Follower::follow`, before the pass: a body on the
ground under `UNPIN_SPEED` whose edge under way starts at a drop's foot (the
edge into it down more than a step), standing more than a step over the
foot and within a step of the drop's top, on that top's floor
(`probe::standing_along`: a body box dropped every 16 units along the
line from the top's node meets ground within a step), with its box,
swept level at its own height, stopped short of the node after the foot
(`straight_sweep`), takes the foot back as its waypoint
(`Follower::walled_foot`). That foot is then passed only from its own
floor (`Follower::foot_from_top`, cleared with the path). Seed 16's bots
then walk off the crate top into the gap and east. VERIFIED (the
print). `nav::follower::tests::a_drops_foot_reads_walled_from_its_top_only_with_a_wall_before_the_node_on`
(a synthetic crate, gap and lintel: walled from the top, not from the
floor, nor with no lintel, nor from a crate across the gap) and
`nav::follower::tests::rockets_gap_node_is_taken_back_from_a_pin_on_the_crate_top`
(UO mp_rocket at the pinned origin) fail without it. VERIFIED (the
tests, run both ways). The code is held on
`hold/bots-rocket-crate-top-edge-1204-code`.

**Not kept.** Each measured on the same sets as below, against a49a90b4c
(`default` the baseline's rows, `rocketuo` my run of a49a90b4c, 57).
VERIFIED (the runs, the print):

- The spell avoids the drop into the foot, not the edge on, when the body
  stands on the drop's top: seed 16 stalls 0, but `rocket_re` read 79
  (rocketuo 75), and 25 of the 32 UO matches took another course.
- The foot is not passed at all from the top while the level sweep to the
  node on stops short: `default` 405 to 605 stalled (`carentan32` 0 to
  193, `ship3` 44 to 112), `rocket_re` 61 to 88. It fires wherever a
  wall stands past a drop whose foot a body passes from the top, and 43
  to 52 of each `ship` set's 72 matches took another course.
- The pin rule without the top's floor: `rocket_re` 209. In the room at
  338 it fired 61 times over 1.1 seeds 1 to 48 with the body at (9215 to
  9266, 5930, 371), on another 371 floor 100 from the drop's top (9175,
  6000, 371), and walked it back to (9217, 5951, 338).

**Measured**, on a49a90b4c, before 3.13.69 and 3.13.71 merged: the
baseline against the held rule,
`tmp/mg/measure.sh` sets `rocket_re`, `default` and `cod4census`:
stalled, falls, deaths less kills, base > rule. VERIFIED (the runs,
`compare.sh`):

| set | stalled | falls | deaths - kills |
|---|---|---|---|
| `default` | 405 > 405 | 32 > 33 | 49 > 50 |
| `rocket_re` | 61 > 69 | 0 > 0 | 17 > 18 |
| `cod4census` | 1209 > 1242 | 0 > 0 | 421 > 419 |
| total | 1675 > 1716 | 32 > 33 | 487 > 487 |

- VERIFIED (the runs): stalled 1675 to 1716 and falls 32 to 33 fail the
  merge rule; deaths less kills hold at 487.
- VERIFIED (the rows): `default`'s stalls replay their base match for
  match; 25 of the 288 `ship` matches take another course, and their
  falls move by one each in `ship1` seed 12 and `ship2` seed 135 (up)
  and `ship3` seed 211 (down).
- VERIFIED (the rows, the stall lines): `rocketuo` 57 to 38, every match
  moved. Seed 16 drops to 14: a 12 s window of a bot circling north of
  the crates, which ends as the rule takes it off the crate top into
  the gap and east (the print). Seeds 17 (13) and 29 (11) are new:
  17's bot 8 in the room at 338 under the jump up to (9264, 5905, 371),
  29's bot 4 north of the crates at (9046, 6205, 362). `rocket11` 0 to
  27, all seed 33's bot 4 in the room at 338 under the jump up to (9217,
  5904, 371); 3.13.73 traces those jumps. 35 of the 48 1.1 matches
  moved.
- VERIFIED (the rows): `cod4census` moves 29 of its 1260 matches; three
  gain stalls, `sd` mp_bog seed 10 (0 to 4), `koth` mp_bog seed 1 (0 to
  20) and `sab` mp_overgrown seed 6 (0 to 9). Not traced.

Left open: seed 16's crate-top pins, which the rule ends at the crate
but whose moved matches meet the jumps up in the room at 338 (3.13.73)
and new windows on CoD4's mp_bog and mp_overgrown.

### 3.13.73 mp_rocket's door given up in a fight, and the jumps up in the room at 338, measured and held, 2026-12-04

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`, master a49a90b4c. 3.13.64 left two
mp_rocket `re` defects open: bot 8's spell at the door in UO seed 16
("The door, not explained"), and the jumps up onto the 371 tops in the
room at 338, seen only under its held rule.

**Replayed on a49a90b4c.** UO mp_rocket seed 16 stalls 57 at 3.13.64's
two crate-top windows, ending at ticks 1751 and 1819, and bot 8's door
spell starts at 78.05 s as there. UO seeds 18, 19 and 26 and 1.1 seed
28 stall 0, with no stall or gated sample in the room at 338. VERIFIED
(the runs).

**Edges given up.** A temporary print of every edge a follower gives up
(`Follower::gave_up` rising), with whether the bot was engaged and
whether an unstick spell did it, over `rocketuo` (seeds 0 to 31) and
`rocket11` (1 to 48). VERIFIED (the print):

| | UO | 1.1 |
|---|---|---|
| edges given up | 1394 | 1652 |
| by an unstick spell | 1177 | 1514 |
| by a spell begun engaged | 790 | 934 |
| the door, (9264, 5854, 208) to (9317, 5861, 208), all engaged | 37 | 24 |
| the three jumps up in the room at 338, none engaged | 65 | 157 |
| (9114, 5952, 296) to (9175, 6000, 371), none engaged | 81 | 140 |

**The door: a fight's keys at the jamb.** A temporary per-tick print of
bot 8's view, cmd, waypoint, edge under way and avoided edges, seed 16,
ticks of 50 ms. VERIFIED (the print):

- From 76.95 s the bot tracks an enemy to the east. `Bot::footwork`
  owns the move keys: forward 127 and right 127 at view yaw 3 to 6, so
  the body runs south-east and slides east along the wall at y 5841.1
  down the stair. Its waypoint from 77.30 s is the door edge's aim
  (9315.9, 5868.8), 34 degrees north of east.
- At 77.55 s it stops at (9274.9, 5841.1, 208.1), x velocity 132 to 0 in
  a tick: the box's east face at x 9289.9 meets the jamb. INFERRED (the
  half-width, the stop). From 77.85 s the fight holds forward 127,
  right 0 east into it.
- At 78.05 s the stall circle starts a spell (`Bot::think_wander`), and
  `Follower::stuck` avoids the door edge. The plan round goes back up
  the stair.

The walk at the aim from that spot arrives (3.13.64); the fight's keys,
not the edge, pinned the body.

**The jumps up: a spent jump against the face.** 1.1 seed 46, bot 8,
75.5 to 78.0 s. VERIFIED (the print): it reaches the foot (9217, 5951,
338) at 190 units/s heading south, with the jump edge to (9217, 5904,
371) under way; at (9224, 5960) it runs into bot 2, standing beside the
face at (9215, 5931); it jumps there, rises 29.5 into bot 2's box and
falls back; with the jump spent (`Follower::jump_spent`) it walks on
into the face at y 5930.1, pinned, until a spell 10 ticks later avoids
the edge. 3.13.64's re-proofs read the same edge `Blocked` from beside
the face and `Arrived` from the node at rest. Not changed here.

**The fix.** A spell begun with the bot engaged (`RouteIn::fighting`,
`Bot::engaged`) keeps the edge under way when it is a walk edge proved
aimed beside its far node (`Follower::stuck_in_fight`, `Edge::aim`);
any other edge is avoided as before. VERIFIED (the code).
`nav::follower::tests::a_spell_in_a_fight_keeps_an_aimed_walk_edge`
fails without it. VERIFIED (the test). Seed 16's 57 go: bot 8 keeps the
door edge through its spell. VERIFIED (the runs).

**Not kept: no spell blames an edge in a fight.** `Bot::stuck` left
unset for any spell begun engaged. Over `rocket_re` and `default`:
stalled 466 to 362, falls 32 to 52, deaths less kills 66 to 88.
VERIFIED (the runs). Two in three spells start in a fight, so it
redraws nearly every ship match.

**Measured**, `tmp/mg/measure.sh` sets `rocket_re`, `default` and
`cod4census` against the a49a90b4c baseline: stalled, falls, deaths
less kills, base > fix. VERIFIED (the runs, `compare.sh`):

| Set | stalled | falls | deaths - kills |
|---|---|---|---|
| `rocket_re` | 61 > 7 | 0 > 0 | 17 > 8 |
| `default` | 405 > 360 | 32 > 35 | 49 > 50 |
| `cod4census` | 1209 > 1208 | 0 > 0 | 421 > 422 |
| total | 1675 > 1575 | 32 > 35 | 487 > 480 |

- VERIFIED (the runs): the merge rule fails on falls, 32 to 35: `ship1`
  7 to 10, `ship3` 6 to 9, `ship2` 10 to 7. The rule redraws 53, 44, 50
  and 46 of the four ship sets' 72 matches, and a redrawn match meets
  3.13.70's fall spots or misses them. INFERRED.
- VERIFIED (the runs): UO mp_rocket's 57 go to 3, UO seed 14's bot 0 on
  the stair at (9135, 5891, 260) bound for (9114, 5952, 296).
  `carentanre` replays its base. `cod4census` moves `sab` 731 to 757
  and `dom` 107 to 80.

The door rule fails the merge rule on falls and is held on its branch,
not merged.

Left open: the door given up in a fight; the spent jump against the
face in the room at 338; the jump up (9114, 5952, 296) to (9175, 6000, 371), the most given-up edge
on mp_rocket; which other edges a pin in a fight should keep.

### 3.13.74 mp_ship's ladder heads beside the 320 ledges: the route's keys kept off the drop too, measured and held, 2026-12-05

Retail has no bots; measured on vcod-server only, release, 1.1,
`VCOD_BOT_THREADS=1`, `STALLS=1`, master 6434eefdc (3.13.71's rule with
3.13.69's "stuck, jump"). 3.13.71's open item: the heads 5607 (3359, 512,
352) and 5385 (3359, -384, 352) beside the ledge nodes 13111 (3399, 508,
320) and 13099 (3399, -380, 320). Traced with a temporary per-tick print
of the route's keys, the keys after the fight, the keys sent, the view,
the enemy, the retreat and `BotView::brink`, in a box round each head,
and over every fall match with a print of the last ticks on the ground
before a body came 250 under them.

**The traced falls on master.** VERIFIED (the print, the kill lines):

- `ship2` seed 81 (bot 7) and `ship1r` seed 4 (bot 7): the route's own
  keys, no retreat. The follower has pulled the waypoint past 5607 to
  13111; the body runs at 183 to 195 units/s along y 515 to 517, an
  enemy just in view and the fight not yet holding the keys (they are
  the path's), and leaves the deck at x 3369. Seed 81's bot is not
  retreating at the fall: its retreat started on the head at (3359,
  516.9) 109 ticks before and ran west, off the drop. 3.13.71's reading
  of the fall as the retreat's keys does not hold on this build.
- `ship3` seeds 214 (bot 0) and 158 (bot 6): with `brink` set, the
  route's keys walk east off the head at 21 to 47 units/s, too slow to
  cross the shaft. Seed 214's retreat starts on the tick the body leaves
  the ground; seed 158's bot catches the rungs at 337 and jumps off them
  over the ledge to the floor.
- `ship1r` seed 41 (bot 2, south head): the footwork's strafe heads 71 to
  94 degrees, into the wall north of the head, and the body slides east
  along the wall off the lip at 20 to 50 units/s. No octant either side of
  the keys' heading holds a drop.

None of the five is the retreat's keys on the ground: `retreat_keys`
and `cover_keys` are two of the key sources that ran past
`keep_off_brink`, the route's another.

**The rule.** `keep_off_brink` moves from `engage`, after the footwork,
to the end of `Bot::think`, after the retreat and the flee: whatever set
the tick's keys (the route, the footwork, a teammate's sidestep, the
retreat, a cover, a frag's flee), keys heading within an octant of a drop
in `BotView::brink` stand. `brink` is still filled only for a body on the
ground off the rungs with an enemy in view by a `by_ladder_ledge` head.
`bots::walk::tests::the_route_steps_no_way_a_drop_lies_by_a_ladders_head`
and 3.13.71's footwork test fail with the call removed. VERIFIED (the
tests, run both ways). The five seeds play no fall on it. VERIFIED (the
runs).

**Measured** against the 6434eefdc baseline's rows, the `default` sets:
stalled, gated, kills, deaths, falls, suicides. "Last keys" is the rule
above, the branch's. "Last keys, brake" adds a brake: a body moving
toward a `brink` octant faster than 20 units/s gets keys against its
run; measured on the four ship sets only. VERIFIED (the runs,
`compare.sh`):

| Set | master | last keys | last keys, brake |
|---|---|---|---|
| `ship1` | 114, 149, 13040, 13043, 2, 3 | 40, 149, 13028, 13037, 8, 9 | 44, 53, 12974, 12982, 7, 8 |
| `ship2` | 85, 109, 12819, 12830, 10, 11 | 78, 90, 12847, 12859, 12, 12 | 40, 73, 12744, 12755, 11, 11 |
| `ship3` | 42, 140, 12964, 12973, 9, 9 | 76, 119, 12834, 12839, 4, 5 | 45, 55, 12871, 12878, 7, 7 |
| `ship1r` | 61, 171, 12999, 13008, 9, 9 | 50, 97, 12945, 12953, 8, 8 | 33, 52, 12894, 12904, 10, 10 |
| `stalls` | 83, 0, 0, 1, 1, 0 | 83, 0, 0, 1, 1, 0 | |
| `carentan32` | 0, 0, 4083, 4083, 0, 0 | 0, 0, 4083, 4083, 0, 0 | |
| `arnhem32` | 0, 0, 2927, 2941, 0, 0 | 0, 0, 2927, 2941, 0, 0 | |
| Total | 385, 569, 58832, 58879, 31, 32 | 327, 455, 58664, 58713, 33, 34 | |
| Ship sets | 302, 569, 51822, 51854, 30, 32 | 244, 455, 51654, 51688, 32, 34 | 162, 233, 51483, 51519, 35, 36 |

- "Last keys" moves 254 of the 1120 rows, every one on the four ship
  sets, and fails: stalled 385 to 327, falls 31 to 33, deaths less kills
  47 to 49. VERIFIED (the runs). The other three sets play the
  baseline's rows: `ship_stalls` runs with no shooting, and no other map
  holds a `by_ladder_ledge` head.
- "Last keys, brake" moves 266 of the 288 ship rows and fails on the
  ship sets: stalled 302 to 162, falls 30 to 35, deaths less kills 32 to
  36. VERIFIED (the runs). Traced, its brake is pressed at the lip itself
  (`ship1r` seed 4: from 101 units/s down to 17 at x 3368.5, short of the
  ledge, into the shaft), and once with a jump held from the route
  (`ship1r` seed 8). Not kept.

**Where the falls are.** The print over every fall match of the three
builds, the spot the body last stood on. VERIFIED (the print):

| Build | Falls at the two heads | With an enemy in view | Without |
|---|---|---|---|
| master | 7 of 31 | 5: `ship2` 81, `ship3` 158, 214, `ship1r` 4, 41 | 2: `ship2` 120, 121 |
| last keys | 6 of 33 | 2: `ship2` 83, `ship1r` 18 | 4: `ship1` 47, `ship2` 120, 121, `ship3` 201 |
| last keys, brake | 5 of 35 | 1: `ship1r` 4 | 4: `ship2` 120, 121, `ship3` 165, 189 |

- On "last keys" the two left with an enemy in view stood with the run
  still on them: `ship1r` 18's bot at (3368.8, -381.4) with keys 0 and 64
  units/s east, `ship2` 83's strafing at 75 degrees with 68 east, a unit
  or two off the lip. VERIFIED (the print).
- On "last keys" the falls without an enemy are the route's run onto
  the ledge itself, at 54 to 191 units/s: from y 515 north of the north
  ledge's catch line (`ship1` 47, `ship2` 120), from y -386 to -387 south
  of the south one's (`ship2` 121, `ship3` 201). Their health on the last
  ground tick is 4 to 15, but 100 for `ship3` 201. On the brake's build
  `ship3` 165's bot runs on the line at y 507 at 189 units/s and still
  comes down past the ledge, and 189's runs for the ladder's foot down
  the rungs from y 517 at 177. VERIFIED (the print). INFERRED: at the
  graph's 190 the run carries over the narrow ledge, so the walk onto it
  holds only from a slower start on its line. `brink` is felt only with
  an enemy in view, so no key rule here reaches them.
- The rest, 24 to 30 a build, lie at 15 to 20 other spots, at most 4 at
  one, and move with the matches: the rule redraws most ship matches,
  and the totals swing by more than the heads' falls. INFERRED (the
  counts).

No build passes the merge rule: "last keys" cuts stalled but raises
falls and deaths less kills, and is held on its branch, not merged.
Left open: the route's run from a
head onto its ledge at pace or off the catch line (the falls without an
enemy, which include 3.13.71's slow turn off the north ladder's top,
`ship2` 120), and a body that stands by the drop with its run still on
it.

### 3.13.75 mp_citystreets' curb pin: held in the air on retail too, a jump into the offered mantle, 2026-12-05

3.13.68's open item: `sab` mp_citystreets seed 10's bot 0 at rest at
(4735.39, 612.6255, -3.6305838), between the curb's slope and the face
north of it, 622 stalled bot-ticks in the a49a90b4c baseline.

**Off the ground, not on it.** 3.13.68's print read `groundEntityNum`
1023, which is 1.7's `ENTITYNUM_NONE`; the world is 1022
(`vcod_cod4::pmove::ENTITYNUM_WORLD`). VERIFIED (the code). So the body
is held at rest in the air, the case `Bot::wedged` counts, and the
`kill` it then asks for is refused without `sv_cheats` (3.13.44.4, whose
way out through the team menu was held off master). VERIFIED (the code).

**Retail holds it too.** I ran 3.13.44.4's placement probe on retail
1.7's `cod4_lnxded`, on loopback inside `unshare -rn`, with mp_citystreets
and a probe gametype that adds one test client. Two changes: the `PROBE
place` line carries the origin as f32 bits (0x4593fb1f, 0x44192808,
0xc0685b7c), and the breakpoint at 0x8175460 logs the client's
playerstate before each `ClientThink`: the origin's bits, the velocity,
`pm_flags` (+0xc) and `groundEntityNum` (+0x70). Each run is one frame
with no keys at the placed origin, then 8 frames (400 ms) of one key set
at one yaw, set by `setPlayerAngles` with the cmd's angles cleared.
VERIFIED (the run):

- With no keys, and with forward at the 16 yaws 0 to 337.5 in steps of
  22.5, the body keeps the bits it was placed at, with
  `groundEntityNum` 1023 and velocity 0. The exception is yaw 22.5, which
  slides it to (4735.9331, 612.7286, -3.6815) and holds it there. Back,
  both strafes, and crouch with forward, all at yaw 0, hold it too.
- Jump with no move key at yaws 90, 112.5, 135 and 157.5 starts a mantle
  (`pm_flags` 4). After the 8 frames the body is at (4730.7568,
  636.6302, 20.7971), on the face's top. At the other 12 yaws it stays.
  Forward with jump mantles at the same four yaws and ends at (4730.7568,
  638.0302, 20.7971) at 90 and at (4729.7349, 637.6519, 20.7971) at 135.

From the same bits, with the same cmds and the mantle clips installed,
vcod's 1.7 pmove over the clip map gives every one of those ends to the
bit. VERIFIED (`curb_pin::citystreets_curb_pin_holds_and_mantles_as_retail`).
The hold is retail's. The only way out is the mantle up the face north
of the body (normal (0.190, -0.981, 0.034), 3.13.68), whose yaw square
into it, 101, lies among the four. INFERRED (the yaws). 3.13.68's lib
test saw no jump free it because it ran without the mantle clips
installed. INFERRED (`Rules::default` takes the installed clips; my
first run without them mantled at no yaw).

**The rule.** `BotView::climb_offered` reads pmove's mantle hint
(`ps.mantle.flags`' `HINT`, which `Mantle_Check` sets while the view
faces a climb it would take: `vcod_cod4::pmove::mantle::check`). CoD1 and
CoD2 leave it false. A body held at rest in the air for
`HELD_SPLIT_TICKS` (`Bot::held`) with a climb offered presses jump
(`Bot::think`). A held body's heading comes from its stall spells, so
the hint comes up once a spell faces the face. VERIFIED (the code).

- `a_body_held_in_the_air_jumps_into_an_offered_climb`: no jump with no
  climb offered, and a jump from the 4th held tick with one. VERIFIED
  (the test).
- `cod4_bot_held_by_citystreets_curb_climbs_out` places a bot on
  mp_citystreets `war` at the pin. With the rule it is 16 units out 91
  ticks later. Without it the bot is still there after 1200 ticks.
  VERIFIED (the test, run both ways).
- In `sab` seed 10, a temporary print of the rule's jumps reads one, at
  (4735.39, 612.6255, -3.630583) after 12 held ticks, and the match
  stalls 0. VERIFIED (the run).

**Measured.** Retail has no bots; measured on vcod-server only, release,
`measure.sh` against the 84633bc2d baseline, `cod4census` and
`default`. Stalled bot-ticks, falls and deaths less kills, base >
branch. VERIFIED (the runs, `compare.sh`):

| set | stalled | falls | deaths - kills |
|---|---|---|---|
| `cod4census` | 1209 > 587 | 0 > 0 | 421 > 421 |
| `default` | 385 > 385 | 31 > 31 | 47 > 47 |
| total | 1594 > 972 | 31 > 31 | 468 > 468 |

`default` replays the base match for match. Six `cod4census` matches
move: `sab` mp_citystreets seed 10 from 622 stalled to 0, and five with
no stall either way (`dom` mp_broadcast 8, `koth` mp_crash_snow 2, `war`
mp_crash 2 and 6, mp_creek 4), redrawn after a bot's jump changed the
flow. VERIFIED (the rows). The rule passes the merge rule.

### 3.13.76 mp_rocket's jumps up in the room at 338: a spent jump taken again from the foot, measured and held, 2026-12-05

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, master 84633bc2d. 3.13.73 traced the spent jump
against the face and left it open: the three jumps up from (9217, 5951,
338) and (9260, 5948, 338) onto the 371 tops at (9217, 5904) and (9264,
5909).

**Replayed.** 1.1 seed 46, with a temporary print of each edge given up
and a per-tick print of each bot in the room (origin, velocity, waypoint,
jump cue, edge under way, `Follower::jumped`, `idle`): the three jumps are
given up 10 times in the match, every time by an unstick spell, the body
at y 5930 to 5934. Two courses. VERIFIED (the print):

- Bot 8, on the jump from (9217, 5951) to (9217, 5904), comes onto the
  foot at 190 units/s heading south, stops in a tick at (9223.7, 5959.7)
  against bot 2, jumps there on its pinned ticks, rises to 367.6 and comes
  down at (9228.6, 5955.6, 338.1). With the jump spent it walks at the
  top's node, into the face at y 5930.1, and stands pinned 14 ticks until
  the spell.
- Bot 2, on the jump from (9260, 5948) to (9217, 5904), steered at the
  edge's aim (9222, 5898), runs past the foot into the face at (9253.1,
  5930.7), slides west along it at 82 to 109 units/s and jumps where the
  slide stops, (9219.9, 5930.1). Its z velocity drops from 170 to 0 at
  360.1 and it falls back. INFERRED: the box meets the lip over the face,
  3.13.22's "rises to 359".

**The rule tried.** `Follower::back_to_foot`, on the tick a body lands:
the jump edge under way's jump spent, the body on the ground within a
step of the foot's height and not on the top's floor, and the walk on
from there at its pace (`walk_with`, no jump) not arriving. Then the foot
is the waypoint again, held (`Follower::held`, `stops_on`) until the body
rests on it, the jump is cued again, and the edge is passed from there by
`edge_holds`' re-proof as any held node is; once an edge
(`Follower::rejumped`). 3.13.22 tried one more jump from rest on the foot after any spent jump and did not keep it; this one adds the landing and the walk on as conditions. On seed 46 the three jumps are given up once,
all edges 85 to 31. VERIFIED (the print). Bot 2's retry: it rests on the
foot, runs at the aim, stops against the face at (9243.0, 5930.1), jumps
there and lands on the top at (9242.8, 5929.8, 371.1). VERIFIED (the
print). UO mp_chateau `re` seeds 0 to 31: stalled 196 to 157; the rule
fires on 3.13.22's stair from spots where the walk on is `Blocked` (x 1061 to 1109) or needs a jump (x 1034, 1045); from (1039.7, 956.9), 3.13.22's landing, the walk on arrives without a jump and the rule stays off. VERIFIED (the runs, the print).

**Measured, the rule as above**, against the 84633bc2d baseline's rows,
`ship1` to `ship3`: stalled 241 to 324, falls 21 to 38, deaths less kills
23 to 40; 70, 71 and 72 of the 72 matches moved. VERIFIED (the runs,
`compare.sh`). With the rule's test printed and the rule off, over 1.1
`ship` seeds 1 to 12 it holds 207 times: 192 jumps up, 5 jumps down, 10 level jumps; 16 of them at one spot, a body come down at (5817.6, 596.8,
56) off the jump from (5860.6, 576, 56) to (5820.9, 576, 76). Over 1.1
mp_rocket `re` seeds 1 to 24, 130 times. VERIFIED (the print).

**Narrowed.** Besides the above: a jump up (the top more than a step
over the foot), the body walled off from the top (`straight_sweep` to it
stops short), floor the whole way back to the foot (`straight_floor`),
and the jump from rest on the foot, at the edge's aim, landing. With the
rule off it holds 7 times over the 12 `ship` seeds and 82 over the 24
mp_rocket seeds: 63 on the room's three jumps, 16 on the jumps up to (9175, 6000, 371) and (9175, 6048, 371) north of it, and one each on three others: two up to 379 at x 9024 and (10514, 6047, 160) to (10560, 6001, 193). VERIFIED
(the print).
`nav::follower::tests::a_spent_jump_fallen_back_beside_the_face_goes_back_to_the_foot_once`
(mp_rocket, bot 2's spot) fails without it; 
`a_spent_jump_whose_walk_on_arrives_walks_on` (UO mp_chateau's stair)
holds both ways. VERIFIED (the tests, run both ways).

**Given up, narrowed.** The same print over 1.1 mp_rocket `re` seeds 1
to 48, the rule off against on: the room's three jumps given up 158 times
against 29, all edges 1669 against 1553, `stalled` 0 against 53; the rule
holds 168 times. UO seeds 0 to 31: 29 against 2, 1407 against 1215,
`stalled` 57 against 87; it holds 106 times. VERIFIED (the print, the
runs).

**Measured, narrowed**, `tmp/mg/measure.sh` sets `rocket_re`, `default`
and `cod4census` against the 84633bc2d baseline: stalled, falls, deaths
less kills, base > rule. VERIFIED (the runs, `compare.sh`):

| Set | Matches | Stalled | Falls | Deaths less kills |
|---|---|---|---|---|
| `rocket_re` | 112 | 61 > 140 | 0 > 0 | 17 > 20 |
| `default` | 1120 | 385 > 391 | 31 > 33 | 47 > 49 |
| `cod4census` | 1260 | 1209 > 1224 | 0 > 0 | 421 > 425 |
| Total | 2492 | 1655 > 1755 | 31 > 33 | 485 > 494 |

`compare.sh`: FAIL on all three counts. By set: `rocket11` 0 > 53,
`rocketuo` 57 > 87, `carentanre` 4 > 0; `ship1` 114 > 97, `ship2` 85 >
93, `ship3` 42 > 66, `ship1r` 61 > 37, `arnhem32` 0 > 15; CoD4 `koth`
285 > 230, `dom` 107 > 177, `war`, `sd` and `sab` level.

- VERIFIED (the rows): about half of each `ship` set's 72 matches move
  (38, 39, 47 and 35), and their falls move by one in 25 of them, up in
  13. The rule holds under once a `ship` match; a match it touches is
  redrawn.
- VERIFIED (the rows): CoD4 `koth` and `dom` move 55 down and 70 up;
  the rule holds on CoD4's maps too. Not traced.
- VERIFIED (the stall lines): the new mp_rocket windows stand under jumps other than the three: 1.1 seed 11's bot 6 at (9146, 6000, 338) under
  the jumps up to (9175, 6000, 371) from (9113, 6048, 338) and (9114,
  5952, 296), 3.13.73's most-given-up edge; seed 27's at (9192, 6043,
  338). UO seed 16's 57 at the crate top (3.13.72) stay; seed 30's bot 4
  adds 30 at (9220, 6060, 338).

The rule fails the merge rule on all three counts. It is held on its
branch, not merged. It ends the
pins it was written for, but every match it moves meets mp_rocket's and
mp_ship's other stall and fall spots or misses them, and the totals swing
by more than the room's pins weigh: on master those add no 12 s window.
3.13.72's held crate-top rule has new windows under these three jumps (rocket11 seed 33, rocketuo seed 17). This retry would end pins of that kind there; the two rules were not measured together. INFERRED.

Left open: the jumps up to (9175, 6000, 371), where the redrawn matches
stalled; why the bot's jump from against the face at x 9220 meets the lip
where the jump from (9243, 5930.1) clears it.

### 3.13.77 mp_ship's walks onto the 320 ledges taken from rest on the head, measured and held, 2026-12-05

Retail has no bots; measured on vcod-server only, release, 1.1,
`VCOD_BOT_THREADS=1`, `STALLS=1`, against master 84633bc2d (the code of
3.13.74's master). 3.13.74's open item: the route's own run from the
heads 5607 (3359, 512, 352) and 5385 (3359, -384, 352) onto the ledge
nodes 13111 (3399, 508, 320) and 13099 (3399, -380, 320). I traced it
with a temporary per-tick print of the route (body, velocity, ground and
rungs, waypoint, the plan's next edges, `stop`, enemy, keys) in a box
round each head, and with a print of every body that came 250 under the
last ground it stood on, with the spot it left and its waypoint there.

**The traced falls on master.** VERIFIED (the print, the kill lines):

- `ship2` seed 120 (bot 4): the bot tops out of the north ladder at
  (3364.1, 517.5, 352) moving west at 113 units/s, keys `forward` -127
  and `right` -64. The head is in `REACH` on that first tick on the
  ground and is passed at once, so the waypoint is 13111. The body
  turns, leaves the deck at (3369.8, 514) at 94, an enemy seen for two
  ticks sends the plan back to 5607 in the air, and the body stops on
  the ledge's face at x 3397.9 and falls.
- `ship3` seeds 214 (bot 0) and 158 (bot 6): after a back down given up
  at the lip, a new goal passes 5607 from 4 to 6 east of the node at 15
  to 21 units/s. The body leaves the deck at 55 to 86 and falls short;
  both plans flip back west in the air.
- `ship2` seed 121 (bot 4): a teammate standing on the south ledge at
  (3419, -378), held for the drop on from 13099, stops the 190 units/s
  runner in the air at x 3389. A block, not the run, which 3.13.74 read
  as a run south of the catch line.

**The ledge's catch.** Walks over mp_ship's world in a temporary lib
test. VERIFIED (the walks):

- A run straight east off the north deck catches the ledge only with
  its centre at y 510 or south. At y 512 and north it falls at every
  pace to 190.
- From rest on 5607 the walk at 13111 lands.
- A run straight east at 190 overshoots the ledge. The walk at the node
  lands from there only because its keys pull the body back at the node
  in the air.
- The graph also walks onto each ledge straight from the deck 44 west of
  the head: 13145 (3315, 508, 352) to 13111 and 13147 (3315, -380, 352)
  to 13099, along a line within 4 of the head.

**The rule.** `NavGraph::ledge_walk` reads true for a walk down a step to
a jump, neither jump, leap nor mantle, onto a ledge node that a
`by_ladder_ledge` head walks down to, passing within `HEAD_NEAR` of that
head; on 1.1 mp_ship the four edges above. On the ground at the edge's
first node's floor, `Follower::ledge_head` holds that node
(`Follower::held`, `stops_on`): the body closes on the node itself and
takes the walk only at rest there, re-proved from there (`edge_holds`).
Once the node is passed, the ledge node stays the waypoint in the air
until the body lands, whatever the goal does (`Follower::ledge_air`).
`BotWorld::HOLDS_LADDER_HEADS` turns it on (`Follower::ledge_heads`),
off for CoD2 and CoD4.
`nav::follower::tests::a_ladder_heads_walk_onto_its_ledge_is_taken_from_rest`
fails with `ledge_heads` off, and its in-air step fails with the in-air
waypoint off. VERIFIED (the test, run each way).

The builds I measured on the four ship sets (`ship1`, `ship2`, `ship3`,
`ship1r`; the rule-off build plays 3.13.74's master rows). The last two
columns count the fall prints: those that left the deck within 20 of
y 510 or y -380, x 3300 to 3400, and all of them. VERIFIED (the runs,
the print):

| Build | Stalled | Falls | Deaths less kills | From the two heads' decks | Waypoint the ledge node | All |
|---|---|---|---|---|---|---|
| rule off (master) | 302 | 30 | 32 | 363 | 327 | 1290 |
| the head held unless the body runs at the ledge over 100 units/s | 317 | 44 | 51 | 225 | 173 | 1119 |
| the deck walks too, the in-air waypoint, a run on only where a straight run lands | 243 | 37 | 40 | 168 | 113 | 994 |
| as the last, a run on where the walk at the node lands | 235 | 40 | 43 | 182 | 131 | 1013 |
| the deck walks, the in-air waypoint, every body held (the branch) | 224 | 33 | 36 | 163 | 110 | 964 |

- The first build's run-on let a body held at 189 units/s, 5 short of
  the node, brake at the lip: it left the deck at 45 and fell short.
  VERIFIED (the print on that build).
- Of the branch's 163, 89 had an enemy in view as they left. VERIFIED
  (the print). What is left is mostly bodies sent onto the ledge with an
  enemy in view, a teammate on the ledge in the way and the runs that
  still miss its catch. INFERRED (the traced cases).

**Measured** against the 84633bc2d baseline, the `default` sets:
stalled, gated, kills, deaths, falls, suicides. VERIFIED (the runs,
`compare.sh`):

| Set | master | the branch |
|---|---|---|
| `ship1` | 114, 149, 13040, 13043, 2, 3 | 98, 121, 12862, 12874, 11, 12 |
| `ship2` | 85, 109, 12819, 12830, 10, 11 | 90, 187, 13004, 13014, 10, 10 |
| `ship3` | 42, 140, 12964, 12973, 9, 9 | 19, 102, 12910, 12918, 6, 8 |
| `ship1r` | 61, 171, 12999, 13008, 9, 9 | 17, 74, 12919, 12925, 6, 6 |
| `stalls` | 83, 0, 0, 1, 1, 0 | 81, 0, 0, 2, 1, 0 |
| `carentan32` | 0, 0, 4083, 4083, 0, 0 | 0, 0, 4083, 4083, 0, 0 |
| `arnhem32` | 0, 0, 2927, 2941, 0, 0 | 0, 0, 2927, 2941, 0, 0 |
| Total | 385, 569, 58832, 58879, 31, 32 | 305, 484, 58705, 58757, 34, 36 |

- The branch fails the merge rule: stalled 385 to 305, falls 31 to 34,
  deaths less kills 47 to 52. `carentan32` and `arnhem32` play the
  baseline's rows. VERIFIED (the runs). No other measured map holds a
  `by_ladder_ledge` head. INFERRED (the two rows).
- Its lethal falls, matched to the fall print by bot and time: 5 or 6
  at the two heads, each with an enemy in view; master's held 7 there,
  2 of them without one. The rest lie elsewhere and move with the
  redrawn matches: the ladder head at (4990, 517, 375), the hold's rim
  near (4800, ±100, 400), the crow's nest, and near
  (3583, ±300, 1030). VERIFIED (the print, the kill lines). INFERRED:
  the rule halves the falls off the two heads' decks, but every ship
  match is redrawn and the totals swing by more than the heads hold.

Held: the rule fails the merge rule. It is held on its branch, not merged.
Left open: the bodies sent onto a ledge with an enemy in view (the
fight's keys go still in the air, so a run at 190 overshoots the
ledge), a teammate on the ledge in the runner's way, and deck
runs along the north wall at y 517, which something at the ladder (the
rail, INFERRED) pushes north off the catch. VERIFIED (the print) for
the first two.

### 3.13.78 CoD4 mp_carentan's wall by the hill: a mantle's foot read as its landing, traced; the height test with the stuck respawn, 2026-12-05

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`, master 84633bc2d. 3.13.68's post build
moved `koth` mp_carentan seeds 6 and 7 from 0 stalled to 121 and 72, at
one spot round (1032..1061, 125..205, -8..68). 84633bc2d replays both.
VERIFIED (the runs).

**The trace.** A temporary per-tick print of each bot inside the box
(900..1200, 0..350, -40..120): origin, ground, velocity, goal, guard
post, waypoint, stop, jump, the view's mantle flag, and the plan's next
five edges with each one's kind and landing (`Edge::land`). Seed 6.
VERIFIED (the print):

- The spot is a wall whose face stands at x 1071 over a step at z 27,
  its top at 68 to 70. The graph climbs it by mantle edges from the step,
  2683 (1055, 162, 27) to 9669 (1056, 155, 68), 3067 (1056, 134, 27) to
  9628 (1056, 127, 68), 3439 (1056, 100, 27) to 9579 (1056, 89, 68), and
  from 3438 (1022, 126, 27) to 9628 and 9669. The top nodes stand on the
  lip at x 1056, their box over the step, and the probe's landings lie
  just past the face: (1072, 162, 70), (1072, 134, 70), (1072, 100, 70).
- Bot 1 (axis) reaches 2683's foot at (1055.9, 155.6, 27.1), pressed on
  the face, 17 flat from the landing. Its waypoint is the top node
  (1056, 155, 68), 41 over its head, not the landing. It shuffles along
  the face, jumps (the stall lines' `pm_flags` 0x4000, `JUMPING`, no
  `MANTLE`) to z 43 to 64 and comes back down to 27, until the follower
  gives the edge up and plans the next one along the wall, 3067 to 9628.
  The same there. Walking the step south to 3439 it runs past the node
  off the step's end, down to z -8, and stands at (1055.9, 85, -7.9) under
  3439's edge, 76 under its top, until the plan drops. Bot 3's samples
  are the same loop. Bot 1 is in the box for 425 ticks. Seed 6 holds
  154 bot-ticks on the step (x 1050..1059, y 100..199, z 27.1, not
  climbing) with a mantle edge under way.
- The goals are the hill's guard posts east of the wall, (1249.7, 185.0,
  -19.7) and (1279.3, 416.0, -14.9), and a point goal at (1183.9, 321.9,
  -17.4). None stands on the wall. 3.13.68's guess, that the hill's post
  sits on that mantle's top, does not hold: the wall lies on the way to
  the posts, and 3.13.68's post rule moved the match's flow onto it.
  INFERRED (the goals against the wall).

**The cause.** A CoD4 bot on a mantle edge runs at the probe's landing
until it stands within `MANTLE_LANDED` (24) of it, then on to the node
(`BotWorld::MANTLE_AIMS`, bot-objectives.md 12.8). That test was flat.
At this wall the foot lies 17 flat from the landing, 43 under it, so the
foot read as landed, and the bot steered at the top node over its own
head instead of into the face. VERIFIED (the code, the print).
INFERRED: with no key into the face, `Mantle_Check`'s hint comes and
goes with the shuffle, and the jump it cues runs as a plain jump.

**The height test.** `mantle_landed` counts a body as landed
only within `MANTLE_LANDED` flat and up within `STEPSIZE` (18) of the
landing's height. A body under the landing runs at the landing, into
the face. CoD4 only: no other game sets `MANTLE_AIMS`. VERIFIED (the
code). A unit test reads this wall's foot as not landed and the top as landed, and fails
with the flat test. VERIFIED (the test, run both ways). With the test, bot 0 of
seed 6 climbs from (1050.9, 168.2, 27.1), `MANTLE` set the next tick,
onto the top at (1066.9, 168.2, 68.1) in 13 ticks; seed 6 holds 5
bot-ticks on the step with a mantle edge under way, and seeds 6 and 7
stall 0 and 0. VERIFIED (the print, the runs).

**Measured.** `tmp/mg/measure.sh`, sets `cod4census`, `default` and
`rocket_re`, against the 84633bc2d baseline, so neither build holds
3.13.75's jump into an offered mantle. Stalled bot-ticks, kills,
deaths, suicides, base > build; falls are 0 in every CoD4 row and 31 >
31 over `default` in both builds. VERIFIED (the runs, `compare.sh`):

| set | height test | height test + stuck respawn |
|---|---|---|
| `c4.war` | 21 > 178, 16 168 > 16 421, 16 264 > 16 527, 96 > 106 | 21 > 178, 16 168 > 16 419, 16 264 > 16 526, 96 > 107 |
| `c4.sd` | 65 > 15, 5640 > 5543, 5682 > 5586, 42 > 43 | 65 > 15, 5640 > 5543, 5682 > 5586, 42 > 43 |
| `c4.koth` | 285 > 0, 13 351 > 13 197, 13 470 > 13 296, 119 > 99 | 285 > 0, 13 351 > 13 191, 13 470 > 13 292, 119 > 101 |
| `c4.sab` | 731 > 1592, 9787 > 9689, 9881 > 9790, 94 > 101 | 731 > 61, 9787 > 9700, 9881 > 9802, 94 > 102 |
| `c4.dom` | 107 > 123, 14 151 > 14 269, 14 221 > 14 340, 70 > 71 | 107 > 123, 14 151 > 14 269, 14 221 > 14 340, 70 > 71 |
| `default` | 385 > 385, every row equal | 385 > 385, every row equal |
| `rocket_re` | not run | 61 > 61, every row equal |
| total | 1594 > 2293; deaths less kills 468 > 467 | 1655 > 823; deaths less kills 485 > 488 |

- The height test moves 1014 of the census's 1260 matches: a mantle
  whose landing lies within 24 flat of its foot is in most of them.
  mp_carentan's wall, `sab` mp_citystreets seed 10 (622) and `sd`
  mp_bloc seed 3 (65) go to 0. VERIFIED (the rows).
- 1531 of the height test's 1592 in `sab` are mp_strike seed 5: bot 0
  backs into mp_strike's crease (3.13.44.4) under a fight's keys, away
  from its waypoint, and rests off the ground at (-1759.3,
  -898.3, 22.0) to the match's end. VERIFIED (a temporary per-tick print
  round the crease). Retail holds a body there too.
- So the second build adds 3.13.44.4's stuck respawn through the team
  menu (`BotWorld::respawn`), held in 3.13.44.6 because no census match
  reached a CoD4 wedge. mp_strike seed 5 then stalls 0, and
  `cod4_bot_held_in_a_crease_respawns_without_cheats` passes. VERIFIED
  (the run, the test). The respawn's `spectator` suicides the bot, so
  each one adds a suicide. INFERRED (the script). Deaths less kills
  equals the suicides in every census set. VERIFIED (the rows).
- Left in the second build, besides `sab` mp_shipment seed 1 (56, as
  in the base): `war` mp_bloc seed 10 (92), a bot at (-2849..-2776,
  -4766, -24..56), one of four samples on a ladder (`pm_flags` 0x8), and
  mp_creek seed 3 (86), a bot at (-3300..-3291, 5570..5594, -128..-38),
  three of four on a ladder; `sd` mp_bloc seed 10 (15); `dom` mp_overgrown
  seeds 4 and 10 (26, 48) and mp_broadcast seeds 2, 4 and 6 (49); `sab`
  mp_backlot seed 12 (5). VERIFIED (the rows, the stall lines). Not
  traced.

The height test alone raises the stalls; with the respawn the stalls
halve, falls hold, and deaths less kills rises 3. Neither build passes
the merge rule. The second build is merged anyway, on 2026-12-06: it
halves the stalls and ends the wall's loop, and the rise in deaths less
kills is its own suicides. Measured again on master ed5bbd493, it gives
the same totals: stalled 1033 > 823, falls 31 > 31, deaths less kills
485 > 488. VERIFIED (the runs, `compare.sh`).

Left open: the step's south end that a bot walking to 3439 runs off (3.13.81), mp_strike's crease
reached by a fight's footwork, and the two ladders above.

### 3.13.79 mp_ship's ledge heads: the route's keys kept in the air off them, measured and held, 2026-12-05

Retail has no bots; measured on vcod-server only, release, 1.1,
`VCOD_BOT_THREADS=1`, `STALLS=1`, against master ed5bbd493. 3.13.77's
first open item: a body sent off the heads 5607 (3359, 512, 352) and
5385 (3359, -384, 352) for the ledge nodes 13111 (3399, 508, 320) and
13099 (3399, -380, 320) with an enemy in view. I traced it with a
temporary print, per tick, of every body in a box round each head (body,
velocity, ground and rungs, waypoint, enemy, engaged, keys) and of every
body that came 250 under the last ground or rungs it stood on, with that
spot and whether an enemy was in view there; the print leaves the play
alone (its `ship4` rows are the baseline's).

**The fight's keys in the air.** VERIFIED (the print):

- `ship2` seed 80 (bot 7) leaves the deck at (3373, 511.4) at 190
  units/s, engaged, the waypoint 13111. On the ground its footwork closes
  in (`forward` 115). In the air the fight's keys read 0 and 0 every
  tick, the body keeps its 191 to x 3430 at z 316 and falls past the
  ledge.
- A fight's keys own the cmd in the air as on the ground
  (`Bot::think_wander`: `engage`'s footwork, `cover_engage`, the step
  aside), and `keep_off_brink` reads nothing there (`BotView::brink` is
  felt standing only). The route's keys at the node pull the body back
  once it passes the node (3.13.77, "The ledge's catch").
- Over the four ship sets, master's 367 falls off the two heads' decks
  sort by what was in view as the body left the deck, its pace there
  (over 150 units/s or not) and where it came down (past x 3420 or
  short):

| Class | master |
|---|---|
| enemy in view, fast, past the ledge | 95 |
| enemy in view, slow, short | 45 + 14 (plan turned back for the head in the air) |
| enemy in view, slow, past | 43 |
| no enemy, fast, short | 40 |
| no enemy, fast, past, plan turned back | 39 |
| the rest | 91 |

**The rule.** `BotView::ledge_head` reads true on the ground within
`HEAD_NEAR` of a `by_ladder_ledge` head (`by_ledge_head`, the probe
`brink_probe` already ran). A bot that last stood on the ground or the
rungs by such a head (`Bot::off_ledge_head`) keeps the route's forward
and right keys in the air while it steers, turned to the aim
(`walk::rekey`, as a `bas` blast's clearing does), and the fight keeps
the view, the trigger and the stance keys. `BotWorld::HOLDS_LADDER_HEADS`
turns it on, off for CoD2 and CoD4, so only mp_ship's rows move.
`bots::walk::tests::in_the_air_off_a_ledge_head_the_route_keys_hold`
fails with the rule off. VERIFIED (the test, run each way).

The builds I measured on the four ship sets: stalled, falls, deaths less
kills, and from the print the falls off the two heads' decks, the fast
ones with an enemy in view that came down past the ledge, and the
lethal falls off the heads (a death after the fall print). VERIFIED (the
runs, the print):

| Build | Stalled | Falls | Deaths less kills | From the heads' decks | Enemy, fast, past | Lethal off the heads |
|---|---|---|---|---|---|---|
| master | 302 | 30 | 32 | 367 | 95 | 6 |
| the route's keys in the air in every fight | 439 | 29 | 34 | 270 | 16 | - |
| only off a ledge head (the branch) | 450 | 38 | 39 | 239 | 10 | 8 |

- The every-fight build ran before the print counted deaths ("-"); it
  moves every CoD4 and mp_rocket row as well, so I measured the
  ledge-head build only.
- The rule takes out the class it was written for (95 to 10) and a third
  of the falls off the heads' decks. The lethal ones off the heads do not
  go down. Of the branch's 8: 4 left the deck under the fight's keys on
  the ground, stopped at the lip with the body still moving (`ship1r`
  seeds 4 and 9, 183 and 69 units/s) or strafing off it (`ship1r` 22,
  `ship2` 136); 2 had the plan turned back for the head in the air
  (`ship2` 120, `ship3` 214); 1 ran south of the catch line under the
  route's keys (`ship2` 134, y -388); 1 was stopped in the air by a
  teammate on the ledge (`ship2` 121). Four of them (`ship2` 120 and 121,
  `ship3` 214, `ship1r` 4) are master's own. VERIFIED (the print).
- The other lethal falls lie where 3.13.77 found them: the ladder head at
  (4990, 516, 375), the hold's rim near (4790, ±100, 340..400) and
  (4224, -175..348, 335), the crow's nest and its spar near (4920, 17, 1254), (3840, 13, 800) and
  (3636, -344, 624). INFERRED: every ship match is redrawn, and the
  totals swing by more than the heads hold.

**Measured** against the ed5bbd493 baseline: stalled, gated, kills,
deaths, falls, suicides. VERIFIED (the runs, `compare.sh`):

| Set | master | the branch |
|---|---|---|
| `ship1` | 114, 149, 13040, 13043, 2, 3 | 168, 221, 13059, 13067, 8, 8 |
| `ship2` | 85, 109, 12819, 12830, 10, 11 | 9, 29, 12908, 12920, 12, 12 |
| `ship3` | 42, 140, 12964, 12973, 9, 9 | 124, 140, 12949, 12957, 7, 8 |
| `ship1r` | 61, 171, 12999, 13008, 9, 9 | 149, 243, 12907, 12918, 11, 11 |
| `stalls` | 83, 0, 0, 1, 1, 0 | 83, 0, 0, 1, 1, 0 |
| the rest of `default`, `cod4census`, `rocket_re` | 648, 351417, 69950, 70402, 0, 422 | the same |
| Total | 1033, 351986, 121772, 122257, 31, 454 | 1181, 352050, 121773, 122265, 39, 461 |

- The branch fails the merge rule on all three: stalled 1033 to 1181,
  falls 31 to 39, deaths less kills 485 to 492. Every row but the four
  ship sets plays the baseline's, `stalls` included: the rule moves no
  CoD4 row (`HOLDS_LADDER_HEADS` off) and no other measured map holds a
  `by_ladder_ledge` head. VERIFIED (the runs). The stalls move in single
  matches away from the heads (`ship1` seed 44, 157; `ship1r` seed 8,
  63). INFERRED: the redraw, as in 3.13.77.

Held: the rule fails the merge rule. It is held on its branch, not
merged. Left open: a fight's stopped keys at the lip still let a body
running at the drop slide off it at 40 to 100 units/s and fall short into
the shaft (the "enemy in view, slow, short" class), and 3.13.77's own
items. VERIFIED (the print) for the first.

### 3.13.80 mp_rocket's tops at 371 in the room at 338: no lip, the ceiling a jump's step meets; the jumps up dropped, merged anyway, 2026-12-06

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`, master b0d67d473. 3.13.76 left open
why bot 2's jump from against the face at x 9220 falls back from 360.1
where the jump from (9243, 5930.1) lands on the top.

**Replayed.** 1.1 mp_rocket `re` seed 46 gives up 85 edges, as in
3.13.76. A temporary per-tick print of each bot in the room (origin,
velocity, waypoint, jump cue, the edge under way, the cmd) and of every
`MoveWorld::box_trace` from a box at (9200..9245, 5925..5935, 355..365)
that stops short. VERIFIED (the print):

| tick | origin | velocity | cmd |
|---|---|---|---|
| 1493 | (9219.9, 5930.1, 338.1) | (6, 0, 0) | forward 127, up 127 |
| 1494 | (9220.2, 5930.1, 349.6) | (7, 0, 210) | forward 127 |
| 1495 | (9220.5, 5930.1, 359.1) | (6, 0, 170) | forward 127 |
| 1496 | (9220.8, 5930.1, 360.1) | (4, 0, 0) | forward 127 |
| 1497 | (9220.9, 5930.1, 359.1) | (3, 0, -40) | forward 127 |

The edge under way is the jump from (9260.4, 5948, 338.1) to (9216.8,
5904.1, 371.1), aimed at (9222.5, 5898.4). The nearest other body, bot 8,
stands at (9176.1, 6052.8, 338.1).
On the tick from 1495 the slide's trace stops at fraction 0.001 on brush
2376 (lump 4, normal +y), and a trace from (9220.5, 5930.1, 359.1) to 378.1,
19 up, stops at fraction 0.672 on brush 2142 (normal -z). VERIFIED (the
print).

**The brushes.** Read from the map's collision: the world brushes over
(9170..9290, 5860..5970, 320..460), lump-4 indices, but for the walls east
of x 9284 and the roof over 448. VERIFIED (the brushes):

- 2376, `industrial/metal@blackpipe`: a rail, x 9161 to 9284, y 5911 to
  5915, z 370 to 371. Its top is the 371 tops' floor: those nodes stand
  on the rail, their box over the drop south of it.
- 2375, the same material: a rail at z 355 to 356, y 5912 to 5914.
  2367 to 2374, `common/caulk`: 2 by 2 posts at x 9194, 9226, 9258 and
  9283, z 338 to 370.
- 2147, `common/caulk`: the floor, z 332 to 338, y 5910 to 6036.
- 2142, `belgium/ceiling/concrete@ceiling_bunker`: the ceiling, x 9092
  to 9284, y 5826 to 6181, z 442 to 448.

So a standing box (70 tall) on the rail's top has 0.875 to the ceiling.
Nothing else stands over x 9200 to 9240. There is no lip at x 9220.

**The cause: the jump's step under the ceiling.** A body pressed south
into the rail while it rises is blocked, under its jump's origin, so 1.1's
`PM_StepSlideMove` takes the jump's step (`cod11-mantle.md`, "The jump's
step"): the up trace over 19 meets the ceiling at 371.875 and the step
lifts a unit less (`cod11-mantle.md`, "The step-up stops a unit short"),
to 370.875, under the rail's top. The stepped slide is blocked on the
rail again and runs up into the ceiling (z velocity 0), and the down pass
drops the body to 360.1. Whether that stepped move is kept or reverted
to the plain rise is the revert test, which compares the two moves'
displacements along the velocity with a margin of 0.001 (`step_slide`).
Both moves are blocked on the same rail, so the test turns on the last
digits. INFERRED (the code against the print).

A walk of the same jump (`nav::walk`'s `Sim`, 1.1 rules, forward at the
aim) from each spot against the face, x 9200 to 9270 by 2.5, with x
velocities -150 to 50 at takeoff. VERIFIED (the walks):

| start | on the rail in 14 ticks | falls back from under 362 | neither |
|---|---|---|---|
| y 5930.125, on the face | 112 of 140 | 21 | 7 |
| y 5934, 4 off the face | 109 of 140 | 0 | 31 |
| y 5940, 10 off the face | 7 of 140 | 1 | 132 |

(x 9270, where every start falls back, is left out.) The jumps that fall back
lie at scattered x, 9220 and 9242.5 among them, for one x velocity and
not the next. Neither the edge's aim nor its jump spot decides it: x
9243's retry in 3.13.76 landed on the same draw. A bot jumps pinned on
the face (`PinJump`), where one jump in seven falls back.

**The rule.** `NavGraph::drop_capped_jumps` drops every jump edge up more
than a step, not a leap or a crouched one, whose top's standing box
rises less than 0.875 before it meets something: a settled node stands
0.125 over its floor, so the jump's step, a unit under the ceiling, never
lifts a body blocked under such a top onto it. CoD1 graphs only (`lip`);
CoD2's and CoD4's bots jump by their own pmove. VERIFIED (the code).
INFERRED: CoD4's graph is proved under CoD1's pmove (`GRAPH_RULES`), so
without the `lip` gate a first build moved `c4.koth` mp_strike seed 7 (9
to 0 stalled on the staged matches). VERIFIED (the staged run).
`nav::build::tests::a_jump_up_under_a_ceiling_a_step_cannot_clear_is_dropped`
fails without it. VERIFIED (the test, run both ways).

The jump edges up with under a unit of room, by map (1.1; UO from the
1.5 and UO paks; room over the node). VERIFIED (a temporary census of
the graphs built without the rule):

- mp_rocket: 17 at 1.1 and at UO, every one onto the room's tops at 371
  (room 0.75 over the node): from (9260, 5948, 338) and (9217, 5951,
  338) onto (9217, 5904), (9264, 5909), (9168, 5905), (9175, 5952) and
  (9175, 6000); onto (9175, 6000) and (9175, 6048) from (9216, 5998..6093,
  338), (9169, 6096, 338), (9113, 6048, 338), (9170, 6054, 338) and
  (9114, 5952, 296), 3.13.73's most given-up edge.
- mp_brecourt: 5 at 1.1, 8 at UO, onto (3168, -821, 20), (1584, -720,
  16) and at UO (1824, -721, 16), room 0.
- mp_chateau: 1 at 1.1, 6 at UO, onto (164, 1568, 217) and (832..864,
  1822, 205), room 0.75 to 0.82.
- UO mp_arnhem: 8 onto (816..960, 1015, 113), room 0.75, dropped; 6 onto
  (-2736, -184, 49), room 0.956, kept: the step lifts that body 0.08
  over the floor. A build that dropped those 6 too (a unit for 0.875)
  read every `arnhem32` row the same.
- None on mp_carentan, mp_dawnville, mp_depot, mp_harbor, mp_hurtgen,
  mp_pavlov, mp_powcamp, mp_railyard or mp_ship.

Seed 46 then gives up 71 edges. Over `rocket11` the edges given up go
1670 to 1324, over `rocketuo` 1408 to 1176. VERIFIED (the runs).

**Measured**, `tmp/mg/measure.sh` sets `rocket_re`, `default` and
`cod4census` against the ed5bbd493 baseline (b0d67d473's census is row
for row the same): stalled, falls, deaths less kills, base > rule.
VERIFIED (the runs, `compare.sh`):

| Set | Matches | Stalled | Falls | Deaths less kills |
|---|---|---|---|---|
| `rocket_re` | 112 | 61 > 23 | 0 > 0 | 17 > 20 |
| `default` | 1120 | 385 > 402 | 31 > 31 | 47 > 49 |
| `cod4census` | 1260 | 587 > 587 | 0 > 0 | 421 > 421 |
| Total | 2492 | 1033 > 1012 | 31 > 31 | 485 > 490 |

`compare.sh`: FAIL on deaths less kills. `cod4census`'s rows are the
unit build's; the rule never runs on a CoD4 graph (`lip`), and they read
the baseline's to the row. VERIFIED (the runs, the code).

- VERIFIED (the rows): every `ship` set, `stalls` and `carentan32` read
  the baseline's to the row: mp_ship and mp_carentan have no such edge.
- VERIFIED (the rows): `rocket11` 0 > 8, `rocketuo` 57 > 11, `carentanre`
  4 > 4. UO seed 16's 57 at the crate top (3.13.72) go. The new windows
  stand on the upper floor west of the room, by the jumps up to 379 at x
  9024 (1.1 seeds 7 and 12, UO seeds 0 and 26) and at (9116, 5989, 314)
  (UO seed 8). VERIFIED (the stall lines).
- VERIFIED (the rows): `arnhem32` 0 > 17, every match redrawn: seed 14's
  bot 4 at (-2611, -144, 136), seed 22's bot 6 at (79, 1854, 200).
- VERIFIED (a rerun with `VERBOSE=1`): `rocketuo`'s deaths less kills,
  9 > 12, is its suicides, 1 > 4, each a bot's own grenade's splash
  (seeds 5, 23 and 31). `arnhem32`'s goes 14 > 16.

The rule fails the merge rule on deaths less kills, by 5 over 2492
matches, all of it in redrawn fights. Stalled goes down 21 and falls
hold. The rule is merged anyway, on 2026-12-06: it ends the room's pins,
and the rise in deaths less kills is its own grenades' suicides and a
redrawn mp_arnhem. Measured again on master 3f8e8f64f, it gives
stalled 823 > 802, falls 31 > 31, deaths less kills 488 > 493: the
`rocket_re` and `default` rows read as above, the `cod4census` rows the
baseline's. VERIFIED (the runs, `compare.sh`).

Left open: the jumps up to 379 at x 9024 on mp_rocket's upper floor,
where the redrawn matches stall (1.1 seeds 7 and 12, UO seeds 0 and 26);
whether CoD4's and CoD2's own jumps step the same way under a ceiling.

### 3.13.81 CoD4 mp_carentan's step under the hill's wall: the walk past 3439, traced, gone on master, 2026-12-06

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`, master c14c47158, whose bot rows are
the 1b1603f40 baseline's. 3.13.78 left open the walk south along the
z 27 step under the wall that ran past 3439 (1056, 100, 27) and off the
step's end. Traced with a temporary per-tick print of each bot in
3.13.78's box: origin, ground, velocity, waypoint, stop, jump, the
mantle flag, the waypoint's node and the next, and the plan's next five
edges with each one's kind and landing; then the cmd (view yaw, forward
and right keys, `pm_flags`, the mantle's flags) and the think's walked
and final yaw with the fight's state. VERIFIED (the print) for every
run below.

**The cause, on 84633bc2d.** `koth` seed 6, bot 1 walks 3067 to 3439
pressed on the face at x 1055.9, at 182 units/s. The follower passes
3439 at (1055.9, 101.9, 27.1): within `REACH` (24), and the edge on is
a mantle that rises, so neither `JUMP_PASS` nor `DROP_PASS` holds it.
The mantle's landing (1072, 100, 70) lies 16 flat of the body, so the
flat `mantle_landed` read the foot as landed (3.13.78), and the
waypoint became the top node 9579 (1056, 89, 68), 13 on along the run.
The body ran on at full pace off the step's end, off the ground at
y 92.6, down to (1055.9, 48, -7.9), and walked back under 3439's edge to
(1055.9, 85..95, -7.9) with the top node still its waypoint, until the
plan dropped. So the walk's aim carried the body past the foot, not
the pace at a drop or `DROP_PASS`. INFERRED (the code against the
print). Seed 7, bot 1 runs off twice: once
on the walk in from 3438 (1022, 126, 27), turning late onto the line
to 3439 and leaving the ground at (1041.7, 101.9) before 3439 is
reached; once, back up on the step, with 9579 its waypoint as in seed 6.
VERIFIED (the print).

**On master.** 3.13.78's height test reads the foot, 43 under the
landing, as not landed: the bot steers at the landing, east into the
face, and pmove offers the climb on the step. `koth` seeds 1 to 48 and
`war`, `sd`, `sab` and `dom` seeds 1 to 12 on mp_carentan, 96 matches,
hold 6 walks along the step toward 3439. VERIFIED (the print):

- 4 climb: `koth` seed 2 bots 0 and 5, seed 24 bot 4, seed 43 bot 1.
  Seed 2's bot 5 passes 3439 at (1055.7, 105.5) at 168 units/s, and
  the mantle takes the body at (1055.9, 99.4, 27.1), on the step.
- 1 stops: `koth` seed 11 bot 5, in from 3438, comes to rest at
  (1050.2, 106.1, 27.1) for 10 ticks and plans the mantle at 2683.
- 1 runs off: `koth` seed 48 bot 3 at (1055.9, 125.2, 27.1), 25 short
  of 3439. An enemy comes into view; `engage` turns the view onto it
  (yaw -90 to -144 over 10 ticks) and keys its strafe (forward 0, right -127). The
  strafe drives the body south along the face at 131 to 189 units/s
  off the step's end at y 89, down to (1055.9, 48, -7.9). The follower
  drops the plan there and plans up by 4543 (1055, 92, -8) and the jump
  to 3067 in the air; no body stands under 3439's edge.

The 1b1603f40 baseline holds no stalled CoD4 census row on mp_carentan
and no stall line there. VERIFIED (`rows.tsv`, the stall lines).

No code: on master the follower's walk stops on the step or climbs.
Left open: a fight's strafe that carries a CoD4 body off a ledge.
`keep_off_brink` (3.13.71) stops footwork only by CoD1 and UO ladder
heads (`HOLDS_LADDER_HEADS` off for CoD4). The drop here is 35 units and
costs a detour, not a stall. VERIFIED (the code, the print).

### 3.13.82 The new CoD4 census stalls after 3.13.78: an island ladder paced off the graph, and a slanted ladder slid off, 2026-12-06

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`, master c14c47158, whose bot rows are the
1b1603f40 baseline's. 3.13.78 left `war` mp_bloc seed 10 (92), `war`
mp_creek seed 3 (86) and `dom` mp_overgrown seed 10 (48) stalling where
the ed5bbd493 baseline stalled 0. The baseline's binaries replay all
three. VERIFIED (the runs).

**The trace.** A temporary per-tick print of each bot in a box round the
stall: origin, velocity, ground, ladder flag, `ps.ladder_vec`,
`ladder_middle`, the view, the goal, the waypoint and the plan's next five
edges, the cmd's keys, and the roam pool of `NavGraph::roam_from`.
VERIFIED (the print):

- None of the three is a spot the height test makes. No mantle edge is
  under way at either war stall, and mp_overgrown's spot at (360..411,
  -4480..-4339, -241..-167) stalled the ed5bbd493 baseline's seeds 4 (27)
  and 8 (65) already; seed 10 reaches it now, seed 8 no longer does.
  VERIFIED (the print, both baselines' stall lines). INFERRED: the
  height test and the respawn redraw these matches, as 3.13.77 found for
  mp_ship.
- mp_bloc seed 10: bot 3 roams east on the graph at (-2396, -5109, 52),
  stops against a wall, and its unstick spell runs it west and jumps it
  over a low rise at (-2525, -5070, 55..72), past the flood's box (the
  spawns' box and 512, `build_here`). West of x -2406 the floor at z 52
  holds no node. Off the graph (`Roam`, no waypoint) it walks to the
  ladder at (-2812, -4766, -24..52), whose two ends, 5696 (-2812, -4766,
  -24) and 5697 (-2883, -4766, 52), `link_ladders` linked outside the box:
  a component of two nodes, each with one edge, to the other. The roam
  pool from either is that pair. The bot climbs to 5697, runs off the
  head's edge for 5696 (`run_off`), climbs again, to the match's end; at
  9000 ticks it stalls 2266. VERIFIED (the print, `nav_build NEAR`).
- `NavGraph::pit` reads both ends as a pit, but only within a step of a
  node's height: up the rungs and in the fall off the head it reads
  false, and `Bot::wedged` reset the strand count each climb, so
  `STRAND_TICKS` (200) never came. VERIFIED (the code, the print).
- mp_creek seed 3: bot 4's plan climbs the ladder from 1470 (-3258, 5566,
  -119) to 2596 (-3309, 5609, 176). Grabbed facing yaw 150, the rungs'
  `ps.ladder_vec` is (1, 0, 0); grabbed facing 122 it is (0.94, -0.34,
  0). On (1, 0, 0) the body slides along the face at 42 to 46 units/s, y
  5606 to 5565, and lets go 30 to 50 up, falling back to the foot; on
  (0.94, -0.34, 0) it climbs square at (-3292.2, 5592.2). The strafe
  toward `ladder_middle` (y 5591.1) is released while the body slides the
  other way (`Bot::steer`, a pace the grab carried in), and the slide
  never bleeds. VERIFIED (the print). INFERRED: the ladder brush is turned
  about 20 degrees, a grab from yaw 150 strikes an axial bevel of its box
  trace, and the climb's airborne press into the face along `vLadderVec`
  (`PRESS`, -50, `pmladder::ladder_move`, an immediate at 0x820aad8 on
  1.7) meets the turned face and slides the body along it, faster than
  the 16 units/s sideways bleed takes off.

**The fixes.** Two, in `bots::walk`. VERIFIED (the code):

- The strand count holds on the rungs and in the air, and resets only
  on the ground off a pit. A unit test steps a stranded body through
  climbs and asks for its kill, and fails with the reset. VERIFIED (the
  test, run both ways). mp_bloc seed 10 stalls 46 at 6000 ticks and 46
  at 9000, 2266 before. VERIFIED (the runs). INFERRED: the respawn comes
  200 stranded ticks after the bot reaches the pair, and the 46 are that
  wait.
- On a ladder that presses into its face (`BotView::tops_out`, CoD2 and
  CoD4), a climb more than `LADDER_SLIDE` (8) off the middle of the rungs
  takes the forward key up and strafes back, until within
  `LADDER_CENTRED` (2) of the middle (`Bot::recentring`). With no forward
  key the press's test, the flat speed no more than the vertical, fails
  once gravity bleeds the climb, and the strafe's accelerate turns the
  slide. INFERRED (the port's `ladder_move`). A strafe held with the
  forward key does not: the body slid on at 68 to 80 units/s with the
  key toward the middle held, and fell. VERIFIED (a build that kept the
  forward key, the print). A unit test reads the pause 20 off the
  middle, held 6 off on the way back, none at 1 off, none 6 off fresh and
  none on a ladder with no press, and fails without the rule. VERIFIED
  (the test, run both ways). CoD1 and UO keep the old climb (`tops_out`
  false).
- A first build paused only while more than 8 off, and climbed again
  from 8 off: the body slid straight back out, and climbs on (1, 0, 0)
  ratcheted up at about 13 units/s. `koth` mp_creek seeds 4 and 10, 0
  in the baseline, stalled 77 and 85 on the ladder with it. VERIFIED (the
  runs, the stall lines). Back to the middle, the same climbs reach the
  top from -125: bot 1 of `koth` seed 4 to 158.6 in 229 ticks, bot 2 of
  seed 10 to 176.1 in 235; both seeds and `war` seed 3 stall 0.
  VERIFIED (the runs, the print).

**Measured.** `tmp/mg/measure.sh`, sets `default`, `cod4census` and
`rocket_re`, against the 1b1603f40 baseline. Stalled, falls, deaths less
kills, base > branch. VERIFIED (the runs, `compare.sh`):

| Set | Stalled | Falls | Deaths less kills |
|---|---|---|---|
| `c4.war` | 178 > 46 | 0 > 0 | 107 > 105 |
| `c4.sd` | 15 > 39 | 0 > 0 | 43 > 44 |
| `c4.koth` | 0 > 20 | 0 > 0 | 101 > 95 |
| `c4.sab` | 61 > 61 | 0 > 0 | 102 > 102 |
| `c4.dom` | 123 > 123 | 0 > 0 | 71 > 70 |
| `default` | 385 > 385, every row equal | 31 > 31 | 47 > 47 |
| `rocket_re` | 61 > 61, every row equal | 0 > 0 | 17 > 17 |
| Total | 823 > 735 | 31 > 31 | 488 > 480 |

- The branch passes the merge rule. No CoD1 or UO row moves; 56 of the
  census's 1260 matches do. The stalls that move: `war` mp_bloc seed 10
  92 > 46 and mp_creek seed 3 86 > 0; `sd` mp_backlot seed 5 0 > 24, a
  `Hold` guard standing still at (507.3, 1447.0, 29.8); `koth`
  mp_pipeline seed 11 0 > 20, a bot that grabbed the side of the ladder
  at (-102, 1937, 5) (`ladder_vec` (-1, 0, 0)), climbs to 130, stops
  there and goes down and up again, until a later grab
  strafes along that side to the face (0, 1, 0) and climbs to 212.
  VERIFIED (the rows, the stall lines, the print). INFERRED: both new
  ones are spots the redraw reaches, neither a pause on the slant nor a
  strand.
- A first build of the ladder rule, which climbed again from 8 off, ran
  the full sets as far as `koth`: `war` 178 > 46, `sd` 15 > 15, `koth`
  0 > 182 (mp_creek seeds 4 and 10 on the slant, mp_pipeline seed 11).
  I stopped it there. VERIFIED (the runs).

Left open: the unstick spell that jumps a bot out of mp_bloc's flood box
west of x -2406, the ladder ends `link_ladders` links outside the box,
mp_overgrown's spot at (400, -4440, -205), and a climber on mp_creek's
slanted ladder whose plan turns back down mid-climb, backed down along
the face off its edge. VERIFIED (the print) for the last.

### 3.13.83 mp_ship's ledge heads: a fight's run braked off the lip, measured and held, 2026-12-06

Retail has no bots; measured on vcod-server only, release, 1.1,
`VCOD_BOT_THREADS=1`, `STALLS=1`, against master 1b1603f40. 3.13.79's
open item: a fight's keys let go by the heads 5607 (3359, 512, 352) and
5385 (3359, -384, 352) leave a body running at the shaft to slide off the
lip, short of the ledge nodes 13111 (3399, 508, 320) and 13099 (3399,
-380, 320). I traced it with a temporary print, per tick, of every body
with an enemy in view in a box round each head (body, velocity, ground
and rungs, waypoint, engaged, keys, `BotView::brink`), and of every body
that came 250 under the last ground or rungs it stood on: where and how
fast it left the deck, the keys and the brink there, where it came down,
and a death before it stood again. The print leaves the play alone: its
`ship4` rows are the baseline's, and its deaths after a fall match each
set's `falls`. VERIFIED (the runs).

**The slide.** VERIFIED (the print):

- `ship2` seed 81, bot 7, on master: a retreat runs the path's keys
  (`forward` 106) east along y -380 at 190 units/s for 13099. The brink
  reads octant 0 from x 3336 on, and the keys stay 106. At x 3355 the
  retreat reaches its cover and the keys go 0. The body slows 190, 138,
  100, 72 and leaves the deck at x 3370.6 at 72 units/s. In the air it
  reaches x 3397.9 at z 316, under the ledge's top at 320, and slides down
  the face to the floor at 56.
- `Bot::retreat_keys` and `Bot::flee` set their keys after `engage`, and
  `keep_off_brink` ran inside `engage` on the footwork's keys only. It
  never saw the retreat's run. INFERRED (the code).
- `ship1r` seed 22, bot 7, on master: the footwork strafes north (`right`
  -127, the view at -7 to -17) along the deck's north edge at y -368. The
  keys' heading, 73 to 83 degrees, misses the brink octants 0, 6 and 7,
  but the edge turns the body east at 70 to 75 units/s. It leaves the
  deck at x 3370.5 and comes down at (3375, -402, 92).
- Of master's 42 falls in the class "enemy in view, left the deck under
  150 units/s, came down short of x 3420", 27 left with the keys at 0 and
  0.

**The rule.** `keep_off_brink` runs on the fight's last keys, after the
retreat and the flight (`Bot::think_wander`, any engaged bot), not inside
`engage`. With the body moving over `BRAKE_PACE` (40 units/s) on a heading
whose octant or its neighbour holds a brink, the keys turn against the
velocity at full speed (`walk::full_keys`). A 50 ms frame's friction
takes 27.5 off a body under `PM_STOPSPEED` (100), so a body at 40 stops
within 3 units. Slower, keys heading for a brink or a drift toward one
stand still, as before. `BotWorld::HOLDS_LADDER_HEADS` still fills the
brink on CoD1 and UO only.
`bots::fight::tests::by_a_ladders_head_a_body_moving_at_the_drop_brakes`
fails with the call removed, and so does 3.13.71's
`footwork_steps_no_way_a_drop_lies_by_a_ladders_head`. VERIFIED (the
tests, run both ways).

The builds I measured on the four ship sets: stalled, falls, deaths less
kills, and from the print the falls off the two heads' decks, those with
an enemy in view as the body left, the class above, and the lethal falls
off the heads. VERIFIED (the runs, the print):

| Build | Stalled | Falls | Deaths less kills | From the heads' decks | Enemy in view | Enemy, slow, short | Lethal off the heads |
|---|---|---|---|---|---|---|---|
| master | 302 | 30 | 32 | 371 | 226 | 42 | 7 |
| brake inside `engage` | 338 | 40 | 43 | 283 | 143 | 17 | 6 |
| brake on the last keys (the branch) | 360 | 39 | 41 | 175 | 23 | 7 | 8 |

- The branch takes out nine in ten of the falls off the heads' decks with
  an enemy in view (226 to 23), and the class above (42 to 7). The build
  inside `engage` takes out a third: the retreat's run still reaches the
  lip at 190 (`ship3` seed 145 on that build, keys 110 from x 3329 to
  3357, then the brake at 189 a tick before the lip).
- The lethal falls off the heads do not go down. Master's 7: 5 with an
  enemy in view. The branch's 8: 1 with an enemy in view, `ship1r` seed 8,
  a jump at x 3339 at 148 units/s under the brake's keys that carries
  over the shaft and past the ledge; the brake leaves `up` alone. The
  other 7 left the deck with no enemy in view, where no brink is read;
  2 of them (`ship2` seeds 120 and 121) are master's own.

**Measured** against the 1b1603f40 baseline: stalled, gated, kills,
deaths, falls, suicides. VERIFIED (the runs, `compare.sh`):

| Set | master | the branch |
|---|---|---|
| `ship1` | 114, 149, 13040, 13043, 2, 3 | 27, 46, 13015, 13026, 10, 11 |
| `ship2` | 85, 109, 12819, 12830, 10, 11 | 88, 160, 12848, 12859, 10, 11 |
| `ship3` | 42, 140, 12964, 12973, 9, 9 | 49, 64, 12787, 12795, 8, 8 |
| `ship1r` | 61, 171, 12999, 13008, 9, 9 | 196, 217, 12891, 12902, 11, 11 |
| `stalls` | 83, 0, 0, 1, 1, 0 | 83, 0, 0, 1, 1, 0 |
| the rest of `default`, `cod4census`, `rocket_re` | 438, 351417, 69996, 70451, 0, 425 | the same |
| Total | 823, 351986, 121818, 122306, 31, 457 | 881, 351904, 121537, 122034, 40, 466 |

- The branch fails the merge rule on all three: stalled 823 to 881,
  falls 31 to 40, deaths less kills 488 to 497. Every row but the four
  ship sets plays the baseline's, `stalls` included: no other measured
  map holds a `by_ladder_ledge` head, and CoD4 reads no brink. VERIFIED
  (the runs). `ship1r` seed 47 alone holds 164 of the branch's stalled,
  two bots held on the south ladder and then on its head, with no enemy
  in view on the head in that window, where the rule does not act. VERIFIED (the stall lines, the print). 31 of the
  branch's 39 lethal falls on the ship sets lie away from the heads.
  INFERRED: the redraw, as in 3.13.77 and 3.13.79.

Held: the rule fails the merge rule. Left open: the brake's jump key;
the route's walk off the heads with no enemy in view (3.13.77); the
totals of the four ship sets, which every rule at the heads redraws by
more than the heads hold (3.13.74, 3.13.77, 3.13.79 and this one).

### 3.13.84 mp_kharkov's bench wall: a four-wheel backed round toward a waypoint behind it, merged anyway, 2026-12-06

Retail has no bots; measured on vcod-server only, release, UO, against
master 1b1603f40 (master 3f8e8f64f changes nothing under the bots or the
graph). 3.13.59 left spot B open: a four-wheel with its waypoint far
behind turns on forward keys (it cannot turn in place) and sweeps into the
gap beside the bench's vehicle clip. I traced it with temporary prints:
each driver's contact clock reaching 5 s (`LEAVE_CONTACT_MS`) with its
seed, keys, back-off and stall count; per tick for the traced seeds the
hull, yaw, speed, contact clock, waypoint, its angle off the heading and
the keys; and each probe strike in `Physics::collide` (the pass, the
probe, the normal, the box's end, the pose and the committed pose). The
set is `kharkov400` (`bot_match UO=1 MAPS=mp_kharkov GAMETYPE=tdm
TICKS=1800 STALLS=1`, seeds 1 to 400, vehicles on); the prints leave the
play alone: master's run with them reads the set's kills and deaths
(1224, 1242). Seeds are `bot_match`'s, times the level's in ms. The
clip's and the wall's faces here are 3.13.59's dump, met again by the
strikes below.

**The samples.** VERIFIED (the print):

- Master's `kharkov400` holds 21 clocks: 9 tanks', 12 four-wheels'
  (seeds 12, 27, 45, 56, 59 twice, 71, 159, 356, 369, 371, 381). Seeds
  145 and 154 no longer reach one. Five of the four-wheels' stand by the
  bench's wall (x -1250..-200, y -2150..-1950): seeds 12, 27, 45, 71 and
  371.
- Seed 12, at 72500: the four-wheel at 482 units/s strikes the bench
  clip's west face (probe 2, normal (-1, 0, 0), the box's end at x -1024)
  and comes to rest yawed 0 to 10 between that face (x -1000) and the
  lamppost's clip (x -1198; probe 3, normal (1, 0, 0), the box's end at x
  -1174), its waypoint (-1008, -2297) 65 off to the right. Driven, its
  front probe strikes the clip; its back-offs (`rightmove` 127, the
  forward lock) strike the lamppost's clip. The clock runs from 72550 to
  78650.
- Seed 27: from 39500 the four-wheel drives on full lock toward
  (-1344, -2158), 125 off, into the wall, in contact from 40800 at
  (-208, -2050). At 41500 the route's waypoint goes to (-96, -1871), 80
  off the other way and 157 by 42900, and the hull sweeps west along the
  wall from x -230 to -585 on forward keys, in contact throughout. Its
  back-off at 43300 (2550 ms) does not break the contact; the clock at
  45750, (-558, -2024).
- Seed 45: a back-off (`forward` -127, `rightmove` -127) leaves the hull
  at (-550.6, -2023.0), yaw -17.2, at 39000. From then the origin, the
  yaw and the speed (-155) stand under every key to the clock at 43300:
  pass 1's probe 3 strikes the wall (normal (0, -1, 0), the box's end at
  y -1988) and pass 2's probe 0 a face at y -2071 (normal (0, 1, 0), the
  box's end at y -2047), 3.13.59's hold.

**The lock rolling back.** A four-wheel's yaw rate is `-steer * q` rolling
forward and `steer * q` rolling back (`Physics::targets`, the four-wheel
branch, 0x7d709), so one `rightmove` swings the bonnet one way forward
and the other way back. A back-off's `rightmove` is the drive's, so it
backs the bonnet away from the waypoint. INFERRED (the port).

**The rule.** A four-wheel's driver with its waypoint more than
`BACK_TURN` (90) degrees off backs (`forward` -127) on the opposite lock,
once the hull rolls back, until the waypoint is within `BACK_TURN_END`
(45): a three-point turn. It backs only with `SeatView::room_behind`:
the three back probes `collide` sweeps, each reached `BACK_ROOM` (96)
further back, meet nothing under the hull's clip mask
(`Physics::room_behind`, a bot's read). A back-off from backing drives
forward, with the backing's lock; one from a drive backs as before. A
teammate on foot behind holds a backing hull as one ahead holds a drive.
Tanks are untouched. `bots::tests::a_four_wheel_backs_round_toward_a_waypoint_behind_it`
and `a_four_wheel_in_contact_backing_round_backs_off_forward` fail with
the rule off and pass with it. VERIFIED (the tests, run both ways).

**The builds.** Each on `kharkov400` with the clock print: the
four-wheels' clocks, those by the bench's wall, those keyed back with no
back-off under way (backing round), the tanks' clocks, kills and deaths.
VERIFIED (the print, the runs):

| Build | Four-wheel clocks | By the bench's wall | Backing round | Tank clocks | Kills | Deaths |
|---|---|---|---|---|---|---|
| master | 12 | 5 | 0 | 9 | 1224 | 1242 |
| back round, 90 and 45, blind | 14 | 1 | 5 | 9 | 1201 | 1219 |
| blind, and no backing after a back-off | 16 | 1 | 0 | 9 | 1193 | 1216 |
| blind, and every four-wheel back-off on the opposite lock | 17 | 0 | 6 | 9 | 1229 | 1252 |
| the same, backing past 110 | 21 | 0 | 2 | 9 | 1179 | 1205 |
| the opposite-lock back-off alone | 27 | 1 | 0 | 10 | 1222 | 1241 |
| back round with room behind (the branch) | 8 | 1 | 0 | 11 | 1204 | 1223 |
| room behind, and no backing after a back-off | 8 | 1 | 0 | 10 | 1208 | 1229 |

- Backing blind takes four of the five clocks off the bench's wall and
  adds three at (-1712, -3247), seeds 144, 310 and 340. Seed 340 at 9100:
  driving at 400 units/s with the waypoint swinging from 81 to 137 off, it
  strikes a face west, backs round, and from 9750 its back right probe (5)
  strikes a sloped face (normal (-0.9, 0, 0.44), the box's end at
  (-1667, -3213)) to the clock at 14000. VERIFIED (the print).
- The opposite-lock back-off, alone or with backing round, adds clocks
  over master's. VERIFIED (the runs).
- With room behind no clock comes backing round. The branch's 8: seed 45
  as on master (above: a back-off's, the pose held by the two passes);
  two at (-1769, -3188) (seeds 144, 340) and five elsewhere, all on
  forward keys, not traced. The tanks' 11 hold 8 of master's 9 and three
  where seeds 280, 337 and 386 now play other games (two at (-80,
  -2020)); the tanks' keys are master's. VERIFIED (the print).

**Measured** against the 1b1603f40 baseline, its `kharkov400` run by me
with the baseline's binaries: stalled, gated, kills, deaths, falls,
suicides. VERIFIED (the runs, `compare.sh`):

| Set | master | the branch |
|---|---|---|
| `kharkov` | 0, 2, 1224, 1242, 0, 4 | 0, 2, 1204, 1223, 0, 4 |
| `default`, `cod4census`, `rocket_re` | 823, 351986, 121818, 122306, 31, 457 | the same |
| Total | 823, 351988, 123042, 123548, 31, 461 | 823, 351988, 123022, 123529, 31, 461 |

- The branch fails the merge rule: stalled stays 823 (mp_kharkov's
  stalled is 0 on both; a clock ends in the riders' exit, not a 12 s
  stall), falls stay 31, deaths less kills 506 to 507. Every row but
  `kharkov` plays the baseline's: no other set drives a four-wheel.
  VERIFIED (the runs). Measured before master 6a90855ec was merged in,
  whose walk and graph changes play other games on every set; not
  measured again.

The rule fails the merge rule, which reads none of the clocks it takes
off. It is merged anyway, on 2026-12-06: it takes the four-wheels'
clocks from 12 to 8 and those at the bench's wall from 5 to 1, and the
one more death less kills is a redrawn `kharkov` set. The other sets do
not drive a four-wheel, so master's baseline rows stand. Left open: seed 45's hold, which a back-off drives into
(no key moves the hull once there; 3.13.88 takes it up); the clocks at (-1769, -3188) on the
branch; a measure of the contact clocks beside `stalled`.

### 3.13.85 mp_rocket's crate tops at 379: the ceiling over the gap's east end stops a jump; no pinned jump under it, measured, 2026-12-06

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`, on 3.13.80's rule (its branch tip
ea3f79b5a; master 50745bbae reads `rocket_re` row for row the same).
3.13.80 left open the windows its redrawn matches stall in on the upper
floor west of the room at 338, by the jumps up to 379 at x 9024: 1.1
seeds 7 (1 stalled) and 12 (7), UO seeds 0 (2), 8 (2) and 26 (7).
VERIFIED (the runs).

**The brushes.** Read from the map's collision: the world brushes over
(8960..9110, 5980..6230, 320..470), lump-4 indices. VERIFIED (the
brushes):

- 2115 and 2118, `common/caulk`: x 9028 to 9092, y 6041 to 6059 and 6111
  to 6129, z 313 to 373, each with a slanted end plane. 2116 and 2117 over
  them, `common/caulk`, z 373 to 379: 3.13.72's two crate tops at 379.1,
  the north one's node 3572 (9024, 6137, 379).
- 2143, `common/caulk`: the gap's floor between them, x 9028 to 9092, y
  6059 to 6111, top 338.
- 2133, `belgium/walls/concrete@bunkerext`: a lintel, x 9074 to 9092, y
  5808 to 6199, z 412 to 442. 2145, the same material: x 9062 to 9092, y
  5796 to 6211, z 442 to 448.
- Nothing else over x 8960 to 9062 up to 470: no cap over the tops.

The bots jump up to the tops from the gap. A standing box (half-width 15) east of x 9047 rising straight up
meets 2145 at 442 and stops at 371.9, short of the tops' 379.1. West of
x 9047 nothing stands over it. VERIFIED (the brushes; a box trace in the
test below).

**The jumps.** A temporary per-tick print of each bot in the box round
the gap (origin, velocity, cmd, waypoint, the path's nodes, the edge
under way) over the five matches. VERIFIED (the print):

- 125 takeoffs on a jump edge up to one of the tops: 115 land on 379.1.
  Four set off from x 9049.7 to 9058.9 and top out at 371.9, under 2145.
  Six rise to 382 to 398 but come down off the top, into the gap or past
  it.
- UO seed 0 bot 8, heading west along the gap, stands blocked at (9056.8,
  6095.9, 338.1) by bot 0 at the jump's spot (9026.6, 6095.9, 343.0). It
  makes the pinned jump there (forward 127, up 127), tops out at 371.9 and
  comes back down with its jump spent. It walks on to (9028.7, 6095.9,
  342.7) and stands pressed on the north top's face with no jump cued: the
  window.
- 1.1 seed 7 bot 2 jumps against the north face at (9017.5, 6095.9). On
  the takeoff tick (z 355.5, z velocity 210) `bodies_in_way` lets go of a
  shun it took earlier and drops the plan. The plan made from the air
  starts at node 3119 and goes east, and the bot comes down at
  (9043.2, 6095.8, 340.2). Twice in the window.
- 1.1 seed 12, UO seeds 8 and 26: no failed jump in the window. A
  teammate on the stair south at (9113..9116, 5938..6005, 284..326) holds
  the bot up, `bodies_in_way` plans round him west over the tops, and the
  release once he moves plans back to the stair, over and over. UO seed 26
  also lets go of a shun at the jump's foot (9017.9, 6074.1, 343.7).

**The rule.** `Bot::think_wander`: a pinned jump on a jump edge needs
`view.capped` off, the room test slot of `PinJump::after`. `capped` is
set in `route_core` (CoD1's pmove probes) on a jump edge up, not a leap,
when `nav::capped_under` holds: a standing box traced straight up from
the body stops short of the top's height. A body pinned there keeps its
key at the top and jumps once it moves out from under the ceiling.
VERIFIED (the code). Over `rocket_re`'s mp_rocket matches it holds
363 bot-ticks (218 on 1.1, 145 on UO), every one in the gap at x 9048 to 9094 or beside it at x
9107, on the jumps up to the tops at 379. VERIFIED (a temporary print).
`nav::probe::tests::rockets_gap_under_the_ceiling_caps_a_jump_up_to_379`
fails with `capped_under` returning false. VERIFIED (the test).

**Not kept.** No release of a shun in the air or while a jump edge is
under way (`bodies_in_way`), with the rule above. On the five matches:
19 stalled to 9 (seeds 7, UO 0 and 26 to 0). Over `rocket_re`, rows
against 50745bbae's binaries: 23 to 113 (`rocket11` 8 to 30, `rocketuo` 11
to 79, UO seed 25 alone 64 at (9905, 5919, 160)). No release in the air
alone: 133; that with the rule above: 151. VERIFIED (the runs). Each
redraws the matches it touches; their new windows stand round the same
gap and stair, and elsewhere.

**Measured**, the rule, `tmp/mg/measure.sh` sets `rocket_re`, `default`
and `cod4census` against the baseline of master 50745bbae: stalled,
falls, deaths less kills, base > rule. VERIFIED (the runs, `compare.sh`).

| set | matches | stalled | falls | deaths less kills |
|---|---|---|---|---|
| `ship1` | 72 | 114 > 59 | 2 > 2 | 3 > 3 |
| `ship2` | 72 | 85 > 85 | 10 > 9 | 11 > 10 |
| `ship3` | 72 | 42 > 42 | 9 > 8 | 9 > 8 |
| `ship1r` | 72 | 61 > 60 | 9 > 9 | 9 > 9 |
| `stalls` | 768 | 83 > 83 | 1 > 1 | 1 > 1 |
| `carentan32` | 32 | 0 > 0 | 0 > 0 | 0 > 0 |
| `arnhem32` | 32 | 17 > 0 | 0 > 0 | 16 > 14 |
| `rocket11` | 48 | 8 > 24 | 0 > 0 | 0 > 0 |
| `rocketuo` | 32 | 11 > 9 | 0 > 0 | 12 > 8 |
| `carentanre` | 32 | 4 > 4 | 0 > 0 | 8 > 8 |
| `c4.war` | 252 | 46 > 46 | 0 > 0 | 105 > 105 |
| `c4.sd` | 252 | 39 > 39 | 0 > 0 | 44 > 44 |
| `c4.koth` | 252 | 20 > 20 | 0 > 0 | 95 > 95 |
| `c4.sab` | 252 | 61 > 61 | 0 > 0 | 102 > 102 |
| `c4.dom` | 252 | 123 > 123 | 0 > 0 | 70 > 70 |
| `total` | 2492 | 714 > 655 | 31 > 29 | 485 > 477 |

`compare.sh`: PASS. Stalled 714 > 655, falls 31 > 29, deaths less kills
485 > 477. VERIFIED (the runs, `compare.sh`):

- `rocket11` 8 > 24, `rocketuo` 11 > 9, `carentanre` 4 > 4. Of the five
  windows only UO seed 0's goes, 2 > 0: 1.1 seeds 7 (1) and 12 (7), UO
  seeds 8 (2) and 26 (7) stall as before, held by the shuns above. 1.1
  seed 39 goes 0 > 16, bot 8 at (9124, 6088, 338) after 12 s round
  (9033, 6077, 375), its waypoint (9121, 6096, 338): the same gap,
  redrawn; the rule held there 10 ticks well before the window.
  VERIFIED (the stall lines, a temporary print).
- `ship1` 114 > 59 is seed 16 alone, 55 > 0. `arnhem32` 17 > 0 is seeds
  14 (9) and 22 (8), the windows 3.13.80 redrew. Every other `ship1` and
  `arnhem32` match stalls as in the baseline. VERIFIED (the stall lines).
- `cod4census` reads the baseline's to the row: the rule runs on CoD1's
  pmove probes only. VERIFIED (the rows, the code).

The rule passes the merge rule on the redrawn `ship1` and `arnhem32`
matches; on `rocket_re`, the set it was made for, stalled goes 23 > 37.

Left open: the shun cycle at the stair south of the gap, where
teammates hold each other up and the plans swing between the stair and
the tops; a shun let go in the air on a jump's takeoff.

### 3.13.86 CoD4 mp_overgrown's gully at (400, -4440, -205): walk edges up a band too steep to stand on, read as a ladder, dropped, held 2026-12-06, merged 2026-12-09

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`. The 1b1603f40 baseline stalls `dom`
mp_overgrown seeds 4 (26) and 10 (48) at (360..411, -4480..-4339,
-241..-167), and its binaries replay both. VERIFIED (the runs).

**The trace.** A temporary per-tick print of each bot in the box
(300..480, -4560..-4300, -280..-120): origin, velocity, ground, the
mantle and climb flags, the waypoint, the cmd's keys and yaw, the goal
and the plan's next five edges with each one's kind and landing; then a
print inside `Follower::edge_holds` of each walk it ran there. Seed 10.
VERIFIED (the print):

- Not a mantle. The stall lines' mantle state (flags 4, timer 666) is
  left over from an earlier climb; `pm_flags` is 0 on every sample, and
  no edge under way is a mantle.
- The spot is a gully. Its floor runs at x 343, z -256; its east wall
  rises to a top at x 427, z -172. Under a player box the wall reads, at
  y -4374: normal z 0.553 at x 370..376, 0.702 at x 382, then 0.69956 from
  x 388 to 418, then 0.789 from x 424. The 0.69956 band (45.6 degrees) is
  not walkable: 1.7's trace leaves `walkable` clear there
  (`vcod_cod4::collision`'s close, `normal.z >= 0.7`), and CoD1's
  ground test fails it too. VERIFIED (a temporary probe, both clips).
- The graph holds plain walk edges up the wall that climb more than a
  jump: 8149 (380.4, -4375.1, -216.9) to 8026 (426.9, -4372.7, -172.0),
  45 up; 8027 (382.5, -4412.9, -221.1) to 7844 (427.3, -4419.4, -181.4),
  40 up; 8362 to 8149 and 8259 to 8258. VERIFIED (`nav_build NEAR`).
- Bot 1 (axis) is in the box for 17.3 s. It passes 8149, runs at 8026
  at 80 to 110 units/s, leaves the ground at z -207 on the band, rises
  to -190 and slides back to the foot; again and again, then the same
  up 8027 to 7844, then 8027 to 7646, until a plan out by 7415 to 6864
  takes it away. VERIFIED (the print).

**The cause.** The follower reads any edge that climbs more than
`JUMP_HEIGHT` (39) as a ladder's foot to its head: `Follower::rising`
holds the foot as a rung, and `edge_holds` takes such a climb as proved
without walking it from the body. So no walk from where the bot stands
ever runs on 8149 to 8026. VERIFIED (the code, the print: no
`edge_holds` walk on either edge). Walked again, under both the graph's
CoD1 step and `Cod4Walk`, from 8149 at 0, 0.25, 0.5, 0.75 and 1 times
the run's 190 units/s, and from the bot's own spots and paces, the walk
up to 8026 falls back every time. 8027 to 7844 arrives at some paces
and falls at others. VERIFIED (a temporary probe). INFERRED: the flood
proved 8149's edge on its walk to the column's centre, which crosses
the band elsewhere.

**The fix.** `NavGraph::drop_slope_climbs`, on graphs built without the
lip (CoD2 and CoD4): every plain walk edge (no jump, leap, crouched jump
or mantle) that climbs more than `JUMP_HEIGHT` with no ladder box near
either end (`ladder_near`) is walked again from rest on its node to the
far node's floor, and dropped when that walk slides or does not arrive.
VERIFIED (the code). The 21 census maps under `dom` drop 163 edges:
mp_overgrown 55, mp_creek 54, mp_pipeline 19, mp_countdown 16, the rest
5 or fewer; mp_backlot, mp_bloc, mp_bog, mp_farm, mp_killhouse,
mp_showdown, mp_strike and mp_vacant none. Every spawn stays in one
component on each. VERIFIED (`nav_build`). CoD1 and UO graphs keep the
lip and do not run the pass; on them the same test would drop 57 edges
over mp_ship, mp_carentan, mp_rocket and mp_dawnville and 44 over UO's
mp_arnhem, mp_rocket and mp_carentan. VERIFIED (`nav_build`). A unit
test builds mp_overgrown's CoD4 graph and asks for no edge from 8149 to
8026 and a way up; it fails without the pass. VERIFIED (the test, run
both ways). Seeds 4 and 10 stall 0 with it. VERIFIED (the runs).

**Measured.** `tmp/mg/measure.sh`, sets `default`, `cod4census` and
`rocket_re`, against the 50745bbae baseline. Stalled, falls, deaths
less kills, base > branch. VERIFIED (the runs, `compare.sh`):

| Set | Stalled | Falls | Deaths less kills |
|---|---|---|---|
| `c4.war` | 46 > 46 | 0 > 0 | 105 > 95 |
| `c4.sd` | 39 > 215 | 0 > 0 | 44 > 40 |
| `c4.koth` | 20 > 0 | 0 > 0 | 95 > 102 |
| `c4.sab` | 61 > 90 | 0 > 0 | 102 > 103 |
| `c4.dom` | 123 > 49 | 0 > 0 | 70 > 70 |
| `default` | 402 > 402, every row equal | 31 > 31 | 49 > 49 |
| `rocket_re` | 23 > 23, every row equal | 0 > 0 | 20 > 20 |
| Total | 714 > 825 | 31 > 31 | 485 > 479 |

- The branch fails the merge rule: the stalls rise. No CoD1 or UO row
  moves. Five census rows' stalls move: `dom` mp_overgrown seeds 4 and
  10, 26 > 0 and 48 > 0; `koth` mp_pipeline seed 11, 20 > 0 (3.13.82's
  side grab of the ladder at (-102, 1937, 5)); `sd` mp_citystreets seed
  5, 0 > 176; `sab` mp_overgrown seed 2, 0 > 29. VERIFIED (the rows).
- The two new ones lie away from every dropped edge: mp_citystreets
  drops 4, the nearest 1000 units off, and none of mp_overgrown's 55
  lies within 400 of seed 2's spot. VERIFIED (`nav_build`). Traced with
  the same print: in mp_citystreets seed 5 bot 0 holds a `Hold` goal at
  rest at (4711.9, 1005.4, 20.1), and bot 4, a teammate whose plan runs
  by 4904, 5286 and 5650 round him, pins at rest at (4687.5, 987.9,
  20.1) with its forward key held, 30 from him, again and again, as
  3.13.82's `sd` mp_backlot guard did. In mp_overgrown `sab` seed 2 bots
  0 and 2, teammates, back and strafe round each other over (500..630,
  -3940..-3800) while their goals flip between (85, -3971, -119) and
  (392, -3936, -164). VERIFIED (the print). INFERRED: the redraw brings
  both, as 3.13.77 and 3.13.82 found.

Held: the pass fails the merge rule. It is held on its branch, not
merged. Left open: a teammate pinned on a `Hold` guard standing still in
its way, and two teammates whose goals flip round each other.

Measured again on 2026-12-09 under the merge rule that judges match by
match (a one-sided sign test per measure, and the target spot clear),
after the merges of 3.13.87 to 3.13.107. `cod4census` in full, 360
matches, against fb8b7b34d with `--target 400,-4440`: stalled better 8,
worse 0 (331 > 65); falls 0 and 0; deaths less kills better 12, worse
13 (p 0.500); the target's stall events 9 > 0. mp_overgrown seed 2
stalls 0 in every gametype (`war` 52 > 0, `dom` 12 > 0). The set holds
no mp_citystreets match; the canary checks the rest. Merged. VERIFIED
(measured).

### 3.13.87 mp_rocket's south stair: a plan round a teammate dropped from the gap and from the air; kept once under way, measured and held, 2026-12-07

Retail has no bots; measured on vcod-server only, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`, master 90ebed441. 3.13.85 left open
the shun cycle by the stair south of the gap below the crate tops at
379, and a shun let go in the air. On master, `rocket_re` stalls in five
windows round them: 1.1 seeds 7 (1), 12 (7) and 39 (16), UO seeds 8 (2)
and 26 (7). VERIFIED (the runs; master's rows read the baseline's to
the row).

**Traced.** A temporary per-tick print of each bot over (8960..9200,
5880..6220, 250..420) in the five matches: origin, velocity, cmd,
waypoint, the edges under way, the shun's nodes and bodies, and each
shun, release, expiry and give-up with its reason. VERIFIED (the print):

- Every window's bot heads for (9889, 5856, 160), its plan down the
  stair's nodes 1009 (9116, 6000, 320), 640 (9114, 5952, 296) and 1010
  (9120, 5906, 266) (UO numbers one or two higher).
- 1.1 seed 12 bot 2: at (9117.5, 5968.3, 302.1) it shuns bot 6, a
  teammate crouched still on the stair at (9113, 5938, 284) with no
  waypoint after a sighting; the plan round goes west over the gap and
  up the jumps to the tops, 77 nodes to 153. Bot 6 moves 53 ticks later.
  Over the south top and back down in the gap at (9024.0, 6095.9,
  343.4), another teammate at (9013, 6131, 368), on the jump up to the
  north top, holds bot 2 up, and that shun's plan runs back east to the
  stair. Its release, with bot 2
  at (9084.1, 6095.9, 338.1), plans the stair again; on the stair bot 2
  gives up the edge down past a third teammate crouched at its foot
  (9125.7, 5901.0, 260.1), and the next shun sends it west once more.
- UO seed 26 bot 8 shuns and releases four times in 92 ticks between
  (9115, 6011, 326) and (9107, 6092, 338), each a teammate on the stair
  or at its head; the last release lands at the jump's foot (9017.9,
  6074.1, 343.7).
- 1.1 seed 7 bot 2: two releases land on the takeoff tick of a jump
  north out of the gap, toward 3574 (9025, 6136, 379) and 5187 (9023,
  6151, 350), at (9019.3, 6095.9, 365.0) and (9017.5, 6095.9, 355.5), z
  velocity 170 and 210. The plan made from the air
  starts at 3119 (9030, 6096, 342) and runs east; the bot lands back in
  the gap at (9043, 6096, 340).
- Over the five matches, 64 releases in the box: 43 with the bot two
  half-widths or more from where it was held up, 13 in the air. An
  expired shun (`SHUN_TICKS`) clears the nodes and keeps the plan; a
  release dropped it wherever the bot stood.

**The rule.** `Follower::bodies_in_way`: a release keeps the plan when
the plan was made round the bodies (not `shun_through`), still has a
next node, and the bot stands more than two half-widths, flat, from
`shun_from`; it clears the shun as before and returns false. A bot still
where it was held up drops the plan and plans again, as 3.13.34 made it.
VERIFIED (the code).
`nav::follower::yields::tests::a_plan_round_a_body_under_way_is_kept_once_he_leaves`
fails without it. VERIFIED (the test, run both ways). The five matches
then read 0 stalled; in the box their releases are 13 kept and 23
dropped against 64 dropped. VERIFIED (the runs, the print).

**Not kept.** A new shun within `SHUN_TICKS` of a release or expiry
also keeps off the last shun's nodes, beside the rule: `rocket_re` 37 >
31 (1.1 seed 38 14, UO seed 31 17, both by the same stair), and with
`REDRAW=1` 134 > 150 where the rule alone reads 134 > 53. VERIFIED (the
runs, against master's binaries).

**Measured**, `tmp/mg/measure.sh` sets `default`, `cod4census`,
`rocket_re` and `kharkov400` against the baseline of master 90ebed441:
stalled, falls, deaths less kills, base > rule. VERIFIED (the runs,
`compare.sh`).

| set | matches | stalled | falls | deaths less kills |
|---|---|---|---|---|
| `ship1` | 72 | 59 > 31 | 2 > 12 | 3 > 13 |
| `ship2` | 72 | 85 > 56 | 9 > 7 | 10 > 11 |
| `ship3` | 72 | 42 > 92 | 8 > 14 | 8 > 16 |
| `ship1r` | 72 | 60 > 32 | 9 > 7 | 9 > 12 |
| `stalls` | 768 | 83 > 83 | 1 > 1 | 1 > 2 |
| `carentan32` | 32 | 0 > 8 | 0 > 0 | 0 > 0 |
| `arnhem32` | 32 | 0 > 0 | 0 > 0 | 14 > 17 |
| `kharkov` | 400 | 0 > 0 | 0 > 0 | 19 > 19 |
| `rocket11` | 48 | 24 > 0 | 0 > 0 | 0 > 0 |
| `rocketuo` | 32 | 9 > 29 | 0 > 0 | 8 > 10 |
| `carentanre` | 32 | 4 > 0 | 0 > 0 | 8 > 7 |
| `c4.war` | 252 | 46 > 46 | 0 > 0 | 105 > 105 |
| `c4.sd` | 252 | 39 > 39 | 0 > 0 | 44 > 44 |
| `c4.koth` | 252 | 20 > 20 | 0 > 0 | 95 > 95 |
| `c4.sab` | 252 | 61 > 61 | 0 > 0 | 102 > 102 |
| `c4.dom` | 252 | 123 > 123 | 0 > 0 | 70 > 70 |
| total | 2892 | 655 > 620 | 29 > 41 | 496 > 523 |

`compare.sh`: FAIL on falls and on deaths less kills. Stalled 655 > 620.
VERIFIED (the runs, `compare.sh`):

- `rocket_re` 37 > 29. The five windows read 0: 1.1 seeds 7 1 > 0, 12
  7 > 0, 39 16 > 0, UO seeds 8 2 > 0, 26 7 > 0. The new ones: UO seed 2
  (18), bots 4 and 0 between the stair and the gap at (9023, 6064, 379)
  and (9081, 6087, 338), and seed 0 (5) at (9117, 6149, 338), each a
  crowd of teammates on the stair where a new shun on the plan round
  sends the bot back; UO seed 30 (6) at (9939, 5712, 160). VERIFIED (the
  stall lines, the print on seed 2).
- Over the same matches redrawn (`REDRAW=1`), against master's binaries:
  134 > 53. VERIFIED (the runs).
- The falls are the ship sets', every match redrawn: `ship1` 2 > 12 and
  `ship3` 8 > 14, `ship2` 9 > 7 and `ship1r` (`ship1`'s seeds redrawn)
  9 > 7. Each of `ship1`'s 12 falls and `ship3`'s 14, rerun with the
  print: only one with a release kept by the falling bot in the 300
  ticks before it (`ship3` seed 177, 297 ticks before). INFERRED: the redraw, not the kept plans, moves the
  falls; deaths less kills on the ship sets is their falls and suicides.
- `carentan32` 0 > 8 is seed 24's bot 7 at (816, 458, 8) after a crowd
  at the drop by (833, 377, 120), its release there a dropped one.
  `cod4census` reads the baseline's to the row: CoD4 bots shun no bodies
  (`SHUNS_BODIES`). VERIFIED (the stall lines, the print, the code).

Held: the rule fails the merge rule on falls (+12) and deaths less
kills (+27), all of them in the redrawn ship sets. It is held on its
branch, not merged. Left open: a new shun
on a plan round a body that sends the bot back the way it shunned, in a
crowd on mp_rocket's south stair.

### 3.13.88 mp_kharkov's second bench: a four-wheel's back-off ends where the room behind it closes, measured and held, 2026-12-07

Retail has no bots; measured on vcod-server only, release, UO, against
master 90ebed441's baseline. 3.13.84 left seed 45's hold open: a
back-off leaves a four-wheel at (-550.6, -2023.0) and no key moves it
again. I traced `kharkov400` seed 45 (`bot_match UO=1 MAPS=mp_kharkov
GAMETYPE=tdm TICKS=1800 STALLS=1`) with temporary prints, gated on a box
round the spot: per tick the driver's hull, yaw, speed, waypoint, angle
off, keys, `room_behind`, contact clock and back-off; per think the
hull, the keys the step got, `lockout_until`, each pass's pose and each
probe strike in `Physics::collide`. The prints leave the play alone: the
clock reads at master's spot. Times are the level's, in ms.

**The brushes.** Read from lumps 0, 2, 3, 4 and 29 of UO's
`mp_kharkov.bsp`. VERIFIED (the lumps):

- The wall: brushes 10892 and 10920, `common/caulk`, x -1396 to -236, y
  -1964 to -1944, z -128 to -44: 3.13.59's face at y -1964.
- A second bench, east of 3.13.59's: `misc_model`
  `xmodel/o_rs_prp_bench` at (-546, -2096, -112), yaw 20. Its clip
  brushes 2478 to 2488 (`common/clip_nosight`,
  `common/clipmissile_nosight_metal`, `common/clipweap`) span x -633 to
  -541, y -2127 to -2071, z -128 to -79; brush 2483's axial top in y is
  -2071.
- The gap between the wall and the bench's north tip is 107 wide; a
  four-wheel's probes reach about 140 across (3.13.59).

**The way in on master.** VERIFIED (the print):

- From 32150 the hull at (-121, -2060), yaw 5, drives east on full lock
  toward its waypoint (-96, -1824), 78 off; probe 0 strikes a face east
  (normal (-1, 0, 0), the box's end at x -44).
- The stall back-off at 33900 (`forward` -127, `rightmove` -127) swings
  the rear north as it backs: yaw 10 to -50. Probe 3 strikes the wall
  from 35000 (normal (0, -1, 0), the box's end at y -1988). The back-off
  runs its 30 ticks and leaves the hull at (-393, -2033) at 35500,
  rolling back at 112 units/s: about 280 units west of where it set off.
- The next stall back-off at 36850, from (-366, -2033), ends at 38350
  rolling back at 174 units/s. `room_behind` reads false from 38400. The
  forward keys brake it over 0.5 s and it rolls on to (-544, -2029):
  probe 3 strikes the wall at 38900, probe 0 the bench's north face
  (normal (0, 1, 0), the box's end at y -2047) at 38950.

**The hold.** VERIFIED (the print):

- The think at 39000 moves the hull to (-550.6, -2023.0), yaw -17.2.
  From 39050 to the riders' exit pass 1's probe 3 strikes the wall and
  pass 2's probe 0 the bench on every think, 87 of 87. A strike about
  every 500 ms, as an earlier print read it, does not come back in this
  one.
- Pass 1 leaves the velocity about (-99, -41), pass 2 about (-98, 107),
  and the committed pose stands, each think the same.

The keys never reach the step. A strike stores `level.time + 150` at
rec+0x3bc (0x8545c in `collide`'s hit path, 0x8303c for a script model),
and the drive step (0x87cd3) reads the driver's cmd only when rec+0x3bc
is under `level.time` (0x87e20 to 0x87e35). VERIFIED (the instructions,
UO's `game.mp.uo.i386.so`). The port does the same
(`Physics::drive`, `lockout_until`), so a hull that strikes every think
moves only by the strikes' pushes, retail's and vcod's alike. INFERRED
(the port, the instructions). The physics stays as it is.

**The rule.** A four-wheel's back-off that set off with
`SeatView::room_behind` ends on the tick `room_behind` reads false, and
the driver drives on that tick (`Bot::drive`, `reverse_room`). One that
set off with no room behind backs its length as before. Tanks are
untouched. `bots::tests::a_four_wheel_backing_off_stops_where_the_way_back_closes`
fails with the rule off and passes with it. VERIFIED (the test, run both
ways).

- Seed 45 under the rule: the first back-off ends at 34600 at (-212,
  -2058), about 95 units back; the second, from 36100, at 37500. The hull
  rolls on to (-376, -2045), drives off east from 38500 and is at (-100,
  -2246) at 40000. No clock. VERIFIED (the print).

**The builds**, on `kharkov400`: stalled, gated, kills, deaths, the
four-wheels' clocks, all clocks. VERIFIED (the runs, `compare.sh`):

| Build | Stalled | Gated | Kills | Deaths | Four-wheel clocks | All clocks |
|---|---|---|---|---|---|---|
| master 90ebed441 | 0 | 2 | 1206 | 1225 | 8 | 19 |
| every four-wheel back-off ends where the room closes | 0 | 142 | 1219 | 1239 | 11 | 21 |
| only one that set off with room (the branch) | 0 | 2 | 1214 | 1233 | 6 | 17 |

- The first build reads seed 51 gated 140 and four-wheel clocks 8 to 11.
  VERIFIED (the runs). Under it a back-off that sets off with no room
  behind ends on its first tick and the hull drives on into what it
  struck. INFERRED (the code). Not kept; neither seed was traced.
- Under the branch master's four-wheel clocks at seeds 45 (-551, -2023),
  64 (-702, 1782), 223 (-111, -1830) and 81 (2678, -1772) go. Two come:
  seed 29 at (1129, -83), where no back-off in a box round the spot ends
  by the rule; seed 116 at (1969, -5547), 3.13.59's spot A, driven forward
  on a stoplight's clip after a back-off the rule ended at 62550, 4 s
  before. The tanks' 11 clocks stand where master's do. VERIFIED (the
  print, `compare.sh`).

**Measured**, the branch on `tmp/mg/measure.sh` sets `kharkov400`,
`default`, `cod4census` and `rocket_re` against master 90ebed441's
baseline: stalled, falls, deaths less kills, base > branch. VERIFIED (the
runs, `compare.sh`):

| set | matches | stalled | falls | deaths less kills |
|---|---|---|---|---|
| `kharkov` | 400 | 0 > 0 | 0 > 0 | 19 > 19 |
| `default` (`ship1`, `ship2`, `ship3`, `ship1r`, `stalls`, `carentan32`, `arnhem32`) | 1120 | 329 > 329 | 29 > 29 | 45 > 45 |
| `rocket_re` (`rocket11`, `rocketuo`, `carentanre`) | 112 | 37 > 37 | 0 > 0 | 16 > 16 |
| `cod4census` (`c4.*`) | 1260 | 289 > 289 | 0 > 0 | 416 > 416 |
| total | 2892 | 655 > 655 | 29 > 29 | 496 > 496 |

`compare.sh`: FAIL, stalled 655 > 655. Every row but `kharkov` reads the
baseline's to the cell: no other set drives a four-wheel. The clocks go
19 > 17 in total, all on `kharkov`: four-wheels 8 > 6, tanks 11 > 11.
Kills and deaths each rise 8. VERIFIED (the runs, `compare.sh`).

Held: the rule fails the merge rule, which reads none of the clocks it
takes off. Left open: seed 29's clock at (1129, -83), not traced; seed 116's
four-wheel on spot A's stoplight clip; the gap beside the bench at (-546,
-2096) itself, which a hull backing in with no room at the start, or
driving in, can still reach.

### 3.13.89 The graph built without the vehicles' collmaps, measured, 2026-12-09

Retail has no bots; measured on vcod-server only, release, UO, against
master e61937eef's baseline. A `NavJob` built over a copy of the
collision that kept each vehicle's collmap instance where it stood
(section 2). The first build does not run before the vehicles spawn: the
copy already held each at its spawn, and a `bas` rebuild held each live
one where it stood then. Edges round a vehicle stayed out after it drove
off. VERIFIED (measured, a temporary print of the job's instances and a
second build over the same copy with them cleared):

| Map, build | Instances | Nodes, edges with them | Nodes, edges without | Edges only without |
|---|---|---|---|---|
| mp_cassino `tdm`, first | 2 | 8461, 56666 | 8494, 57029 | 690 |
| mp_kharkov `tdm`, first | 22 | 40780, 297165 | 41019, 300034 | 14959 |
| mp_foy `bas`, first | 36 | 62033, 468082 | 62436, 472811 | 24137 |
| mp_foy `bas`, rebuild at 142.95 s (seed 7, `scr_bas_basehealth` 3000) | 17 live | 62020, 468087 | 62434, 472874 | 25982 |

On mp_cassino all 690 lie within 400 units of a vehicle; on mp_foy they
reach 2000 units out. VERIFIED (the print, by 100-unit band). The flood
places its nodes on from where a vehicle stopped it, so the lattice
shifts past the hull. INFERRED.

**The rule.** The job's copy drops every instance
(`nav::cache::job_collision`, `CollisionWorld::clear_model_instances`).
A vehicle that parks over the graph's nodes blocks them for the
followers (section 3.5), as one driven off and left did before.
`nav::cache::tests::a_jobs_graph_leaves_the_vehicles_out` fails without
the rule and passes with it. VERIFIED (the test, run both ways).

**Measured**, the branch on `tmp/mg/measure.sh` sets `default`,
`cassino400`, `kharkov400` and `bot_vehicles` against the baseline, and
`bas_rounds` against master's binaries on the same seeds (the baseline
holds no `bas_rounds`): stalled, falls, deaths less kills, base > branch.
VERIFIED (the runs, `compare.sh`):

| set | matches | stalled | falls | deaths less kills |
|---|---|---|---|---|
| `default` (`ship1`, `ship2`, `ship3`, `ship1r`, `stalls`, `carentan32`, `arnhem32`) | 1120 | 329 > 329 | 29 > 29 | 45 > 45 |
| `cassino400` (`cassino`, `cassinor`) | 800 | 5 > 104 | 0 > 0 | 88 > 99 |
| `kharkov400` | 400 | 0 > 0 | 0 > 0 | 19 > 14 |
| `bot_vehicles` | 128 | 0 > 1 | 0 > 0 | -1750 > -1708 |
| `bas_rounds` | 16 | 5147 > 5046 | 0 > 0 | 10 > 13 |

`compare.sh`: PASS, no measure worse match by match. Stalled: 1 better,
6 worse, p 0.062 over the baseline's sets; 3 better, 6 worse, p 0.254 on
`bas_rounds`. Deaths less kills: 142 better, 146 worse, p 0.430; 3
better, 4 worse on `bas_rounds`. The CoD1 sets read the baseline's to
the cell: no vehicle. The canary on the other core sets (`arnhem160`,
`rocket_re`, `cod4census`, 58 matches) reads the baseline's to the cell
as well. VERIFIED (the runs, `compare.sh`).

- `cassino400`'s five new stalls stand far from both vehicles, (4676,
  -1979) and (-274, -288) at spawn: four in `cassinor` (seeds 75, 158,
  197, 316) on the roofs from the spawn at (4938, -1317, 256)
  (bot-objectives.md 10.6), one in `cassino` (seed 286) at (876, -784,
  64), 3.13.1's slot. Seed 286 repeats on the branch's binary and not on
  master's. VERIFIED (the runs). The changed graph re-rolls each match;
  neither spot's walks were traced. INFERRED.
- `kharkov400`'s four-wheel contact clocks go 8 > 23, six of them at one
  spot no master clock reaches, (2015, 3918, -77), in seeds 4, 25, 144,
  236, 253 and 290; no vehicle spawns within 2500 units of it. The tanks'
  go 11 > 7. VERIFIED (`compare.sh`'s clocks). Not traced. Clocks are
  outside the merge rule.

### 3.13.93 Census stalls as one-bot scenarios: two of 40 stall alone, measured, 2026-12-09

Retail has no bots; measured on vcod-server only, against master
e61937eef's baseline. The question: does a census stall (12 s within 150
units, testing.md "Bots") stall again when one bot is put where it began
and sent where it was going? `tools/stall_scenarios.py` made one scenario
a stall line of the CoD1 and UO sets `ship1`, `ship2`, `ship3`, `ship1r`,
`arnhem160`, `rocket11`, `rocketuo` and `carentanre` (40 lines, 38 with a
waypoint), and `bot_scenarios::` ran them (testing.md, "Bot scenarios").
A scenario stalls when the bot neither stands on the ground within 32
units across and 8 up or down of its last goal nor gets 150 units from
its start in 240 ticks.

I reran the 31 stalling matches with the stall line's `end`, `near`,
`unstuck` and `goals` fields added: every one printed the baseline's 40
stall lines again, the same ticks and spots, so the fields came from the
matches that stalled. VERIFIED (measured, the reruns):

- The bot's path end changed during the window in 39 of 40 windows:
  median 6 ends, at most 48 (`rocketuo` seed 8). The one window with a
  single end is `ship1` seed 42 at t3289.
- 28 of 40 windows hold ticks on an unstick heading.
- When the stall was counted, the nearest playing bot was within 64
  units in 5 of 40, within 100 in 7 and within 150 in 15, each a
  teammate; 2 had a foe nearest.

Each variant one bot alone unless it says otherwise. VERIFIED (measured,
`bot_scenarios::` with `BOT_SCENARIOS=` at 1.1 and at UO):

| start | goal | lines | stall |
|---|---|---|---|
| the window's start | the next waypoint | 38 | 2 |
| where the stall was counted | the next waypoint | 38 | 1 |
| the window's start | the path end | 38 | 0 |
| where the stall was counted | the path end | 38 | 0 |
| the window's start | the window's path ends at their ticks | 40 | 0 |
| the window's start, a teammate held at the nearest bot's spot (within 100) | the path end | 6 | 0 |
| the same | the window's path ends at their ticks | 7 | 0 |

The two that stall are `ship1` seed 4 at t7354 and t7471, one bot in mp_ship's
hull: from (2300, 491, -64) to the node at (2173, 418, -32) by
(2213, 416, -64), and from (2285, 543, -64) to (2271, 576, -32) by
(2304, 577, -64). The bot ends at (2183, 414, -40) and (2281, 570, -42),
short of the nodes' floor at -32. `ship1` seed 42's window (2284, 556,
-63) reaches the same first edge from the stall's spot (2241, 456, -64)
and stalls there too; from the window's start it leaves the 150 units.
Every other run of the variants ended inside its 12 s, 329 of 348
within 5 s: on its goal, out of the 150 units, or, `ship3` seed 201 from
the stall's spot, out of play.

INFERRED: what held the other 36 is a state one placed bot does not have
(3.13.95 restores it and measures what that buys):
the goal churn and unstick spells above, the follower's avoided edges, or
bodies that came and went in the window. The test cases they need hold
the bot's state at the window's start (its plan, its avoided edges, its
unstick clock, its brain's goal) and the bodies near it, or run the match
itself to the window's start, which replays (the reruns above) but costs
the match's prefix and moves with any change before it.

### 3.13.94 mp_ship's hull climbs: a jump's top passed from the beam's bevel 16 under it, fixed, 2026-12-09

Retail has no bots; measured on vcod-server only. The two scenarios
3.13.93 left stalling (`ship1` seed 4 at t7354 and t7471) end in a jump
edge onto the hull beam's top at z -31.875: (2209, 445, -48) to
(2173, 418, -32), and (2304, 577, -64) to (2271, 576, -32). The beam is
section 2.2's ("A walk node to node"): a point trace finds its flat top
about 5 units wide, a slope down its east side and a sheer west side,
and a body dropped anywhere from 16 units west of the top node to 7 east
of it comes to rest at -31.875, past that on the bevel at -47.875.
VERIFIED (measured, scratch point traces and idle walks over the beam,
2026-12-09).

The bot steps up onto the bevel and stands there at z -47.8748, 15.9998
under the top. `JUMP_PASS` was 16, so the follower took the top as
reached on that tick, ended the path and never jumped; with no path the
bot bobbed on the slope for the rest of the 12 s. A standing jump from
the bevel at (2209, 445) lands on the top at (2179.8, 423.0, -31.86).
VERIFIED (measured, a per-tick trace of the scenario: line 7 on the
ground at (2193.5, 425.1, -47.8748) at tick 18, waypoint gone at 19;
and a scratch walk). `JUMP_PASS` is 15 now: on the bevel the top is
still ahead, the bob cue (2.4) jumps, and `on_jump_top` arms the jump
there too. Both scenario lines pass, at ticks 35 and 141 (240 ticks of
stall before).

Measured against master 740c9635b's baseline, the branch merged with it
(`compare.sh --target 2250,500,150`). VERIFIED (measured):

| run | matches | stalled | falls | sign tests (stalled, falls, deaths - kills) | target events |
|---|---|---|---|---|---|
| `ship4`, `ship_stalls` in full | 1056 | 329 > 368 | 29 > 33 | better 9 / worse 10, 10 / 14, 10 / 14: none worse at p < 0.01 | 4 > 2 |
| `--canary` | 108 | 835 > 780 | 2 > 3 | 9 / 3, 0 / 1, 0 / 2 | 4 > 2 |

Seed 4's two events and `ship2` seed 118's are gone. The two left are
`ship1` seed 42 at t3099 and t3191, a window that stalled at t3289 on
master. Traced (bot 6, `bot_match` with a per-tick print): the bot jumps
from the bevel at (2182.4, 407.4) toward the top; at t2897, 12 units
over the top in the air, it moves 9 units east in a tick, and on to the
floor at (2224, 414, -64). A teammate (bot 4) walked along the beam top
37 units north of it at 9.5 units a tick east over those ticks, and the
jumper's health stayed at 60. Later in the window it bobs on the other
bevel at (2282, 570, -47.9) for 20 ticks with no jump, a teammate within
34 to 110 units. VERIFIED (measured, traces). INFERRED: the push is
the teammate's body; neither event stalls with one bot alone (both
windows' scenarios reach or leave within 138 ticks).

### 3.13.95 Census stalls with the bot's state restored: seven of 40, measured, 2026-12-09

Retail has no bots; measured on vcod-server only, against master
740c9635b's baseline. 3.13.93 asked for the bot's state at the window's
start. `bot_match STALLS=1` now prints it on the stall line (`state`,
`bots::BotState`) with the bodies within 300 units then (`bodies`), and a
scenario line's `state=` puts it back (testing.md, "Bot scenarios"). The
state: the follower's plan, avoided and dead edges and clock, the goal it
last walked toward, the brain's stall and unstick clocks, its wander
heading and generator, and the body's exact origin, velocity and weapon
in hand. VERIFIED (the code).

I reran the 31 stalling matches of the CoD1 and UO sets `ship1`, `ship2`,
`ship3`, `ship1r`, `arnhem160`, `rocket11`, `rocketuo` and `carentanre`
with the state printed: each printed the baseline's 40 stall lines again,
the same ticks and spots, and `mp_ship` seeds 4 and 13 printed the same
`.out` and stall lines on the base build and this one. Over the 40
windows, from per-tick prints not kept in the code: the goal the follower
walked toward changed a median 8.5 times (once in one window, 52 times in
`rocketuo` seed 8); another bot came within 100 units of the stalled one at
some tick in 32, stood within 150 at the window's start in 19, and came
within 150 at no tick in 8. VERIFIED (measured, the reruns).

One bot a line, teammates and enemies held at the `bodies` spots, at 1.1
and UO. VERIFIED (measured, `bot_scenarios::` with `BOT_SCENARIOS=`):

| state | goal | lines | stall |
|---|---|---|---|
| none (3.13.93) | the next waypoint | 38 | 2 |
| without the body | the state's goal | 40 | 1 |
| without the body | the next waypoint | 38 | 1 |
| without the body | the window's path ends at their ticks | 40 | 2 |
| without the body | the follower's goal at each tick it changed | 40 | 1 |
| whole | the state's goal | 40 | 3 |
| whole | the next waypoint | 38 | 0 |
| whole | the window's path ends at their ticks | 40 | 5 |
| whole | the follower's goal at each tick it changed | 40 | 3 |

The whole state's three variants stall seven windows between them:
`ship2` seed 136 t5506, `ship3` seed 169 t2036 and seed 201 t9813 (the
state's goal), `ship1` seed 4 t7354 and seed 49 t6396, `arnhem160` seed 81
t1791 and seed 126 t3213 (path ends). Each stalls again on a second run.
Three of the seven are among the eight windows no body came near. Every
other run left the 150 units or reached its goal, most inside 5 s.
VERIFIED (measured, on 00fd78a14).

After 3.13.94's `JUMP_PASS` 15, `ship2` seed 136 t5506's state line
reaches the floor at -32 at tick 156 instead of stalling, and its match
rerun on that build stalls nowhere, so it has no fixture line. The other
five are fixture lines and still stall; seed 4 t7354's window has 3.13.93's
line, which passes since 3.13.94. VERIFIED (measured, on 6541fdd55
merged).
`ship3` seed 201 t9813's line passes since 3.13.97.

Of the body's three, the weapon decided `ship1` seed 4 t7354. A placed
bot spawns with its own loadout: the census bot held weapon 9, the
scenario's 29. With the follower's goal replayed, the origin and velocity
restored and the weapon as spawned, the run left the 150 units at tick
112. With weapon 9 in hand it strayed up to about 60 units from the
census bot's path between ticks 30 and 110, came back within about 20
from tick 120 on as the replayed goals moved, and stalled. VERIFIED
(measured, temporary prints of both runs every 10 ticks).

INFERRED: the windows the state does not reproduce hang on what one bot
alone cannot have. The goal churn above comes from the brain's view of
the other bots (sightings, sounds, teammates' plans), and 32 of the 40
windows had a body come near that moved; held bodies stand still. A
scenario that runs the census match itself to the window's start
replays all of it, at the match prefix's cost.

### 3.13.97 The mp_ship state lines: a leap checked at the graph's pace, fixed; two held bodies, left, 2026-12-09

Retail has no bots; measured on vcod-server only, 1.1, on d44de371a.
3.13.95 left three `mp_ship` state lines stalling (fixture lines 15, 16
and 19). Traced tick by tick with a temporary print of the follower's
plan, the edge under way, the brain's waypoint, stop and jump cues, the
cmd's keys, the yield clock and every other body, in the scenario and in
the census match rerun to its window. Each line has its own cause.

`ship3` seed 201 t9813 (line 16), a leap off a rail. The plan's edge
4449 (6243.28, 378.91, 108.125) to 6583 (6175.74, 446.67, 143.25) is a
leap; the foot is a rail a body stands on by its box's edge (a point
trace under the node finds the floor at 56). The bot, a weapon at 0.9 in
hand, slowed onto the foot, came to rest at (6235.49, 378.46) with 34
units/s left, and the follower took the foot as reached (`LEAP_FOOT` 12,
`body.still`). `leap_holds` walked the leap from there at 1 from rest; it
landed, so the bot leapt. Its own leap, at 171 units/s, met the top's face
at z 140 and fell into the gap under it, where the body slid between 107
and 146 for 40 ticks, off the ground on most of them, gave up its path, came
back by another node to the same top's other leap (4932, (6239.91,
416.76, 108.125)) and fell in again. VERIFIED (the print; scratch
`walk_as` and `walk_sliding` runs from the spots).

The leap is a knife edge. At 1 from rest it lands from the node and
from 2, 4 and 12 units west of it, and fails from 6 north, south or east
of it and from where the bot rested; from the node it lands at 0.9 and
0.85 and fails at 0.95 and 0.8. VERIFIED (scratch walks). `leap_holds` now walks the leap from
where the body rests at its pace and its weapon's scale
(`Follower::walk_paced`), as `flings` and `backs_short` already do for
their edges: from where the bot rested it hits the face, so the bot
avoids the edge and plans round it
(`nav::follower::reprove::tests::a_leap_holds_only_at_the_bodys_own_pace`).
Line 16 leaves the 150 units at tick 38 (240 ticks of stall before) and is
`expect=pass`. VERIFIED (`bot_scenarios::`).

I first had a leap's foot closed on to the node itself, as a jump's foot
held for its jump is (3.13.22, `stop_on`), and passed only within 2. The
bot came to rest 1.1 off the node, leapt, and hit the face at 0.9 as
before. Not kept. VERIFIED (the print).

`ship3` seed 169 t2036 (line 15), the hold ladder's south foot. In the
scenario a teammate is held at (3280, -448, -53), on the rungs a step
over the foot: a bot whose goal is a point on the rungs climbs past it
and back, and the body bobs between z -58 and -44 every 10 ticks. The
bot waits aside for it (`Follower::ladder_yield`) only while it comes
down, so the wait starts and ends every 5 ticks; it never runs the 40
ticks of `YIELD_HUNG` on one wait nor rests after one, and the bot steps
between (3251, -440) and (3270, -495) for the rest of the 240 ticks.
Without that teammate the line leaves at tick 39. VERIFIED (the print,
the line without the `mate=`). The census window is something else,
rerun on master with the same print: the bot climbs to z 35, lets go for
an `Away` goal and drops to the floor; waits aside at (3264, -511) for
three teammates climbing the same ladder in turn, 22, 5 and 28 ticks; and
then, sent for the head (3297, -448, 56) on the edge from (3264, -473,
-64) beside the rungs, pins at (3288.9, -468.1), 16 south of the rungs,
the mirror of 3.13.49's corner at the north foot, until its unstick
spell. No body bobs on the rungs there. VERIFIED (the rerun).

`ship1` seed 49 t6396 (line 19), the hold ladder's top at 352. The
teammate held at (3341, -373, 352) stands in the one-body way east from
the ladder's top past the rungs, where the plan drops to (3399, -380, 320);
the bot presses on it at (3321.9, -393) and the replayed goals turn it
round every 20 to 40 ticks. Without that teammate the line leaves at tick
53. Master 6541fdd55's baseline no longer stalls on seed 49. VERIFIED (the
print, the line without the `mate=`, the baseline's `ship1.err`).

INFERRED: lines 15 and 19 stall on a body the scenario holds that the
census bot met moving; they stay `expect=stall` until a scenario replays
the bodies' motion (the census match run to the window's start).

Measured against master 6541fdd55's baseline, the branch on d44de371a
(`compare.sh`, no `--target`: a state line's flip stands for it).
VERIFIED (measured):

| run | matches | stalled | gated | falls | sign tests (stalled, falls, deaths - kills) |
|---|---|---|---|---|---|
| `ship4`, `ship_stalls` in full | 1056 | 368 > 575 | 555 > 1572 | 33 > 39 | better 12 / worse 20 (p 0.108), 22 / 25, 24 / 26: none worse at p < 0.01 |
| `--canary` | 106 | 874 > 743 | 54571 > 57011 | 6 > 4 | 14 / 0, 3 / 2, 3 / 2 |

The totals are information only. Two matches hold most of the own sets'
gated rise: `ship1` seed 3 (381 bot-ticks) and `ship1r` seed 2 (293, also
the canary's `ship1r` rise), both a bot in the pocket at (5660, -335, 204)
whose one way out is the plain jump to (5696, -316, 240), avoided and
taken again; master's baseline stalls there in seeds 198 and 200. Traced
on seed 3, the edge is no leap. VERIFIED (the print, the baselines).

### 3.13.98 mp_arnhem's rise: a shun let go while its body stood on the way, fixed, 2026-12-09

Retail has no bots; measured on vcod-server only. 3.13.95's two
`arnhem160` lines (seed 81 t1791 and seed 126 t3213) stall on UO
mp_arnhem's rise east of (0, 1900). The rise climbs from the floor at
128 by jump edges 26 high: to 154 at (145, 1969), (50, 1968) and
(2, 1968), to 180 at (96, 1928), (48, 1928) and (0, 1928), and to the
shelf at 200 at (48, 1875). The shelf runs east to (191, 1824, 200),
and a stair one body wide goes on east and down: nodes (246, 1824,
152), (294, 1824, 104) and (336, 1824, 72). The other way between the
floor east of the rise and the shelf runs back down the rise and round
over the floor at y 2016 to 2208. VERIFIED (measured, the UO graph's
nodes and edges on a per-tick trace of each line).

Seed 126's bot came up the rise and met a teammate standing on the
stair. After `BODY_TICKS` it planned round him (`Follower::bodies_in_way`),
the long way back down the rise. The teammate shifted on the stair, off
the spot he had stood on, and the shun was let go once no body stood
within two half-widths of that spot: the bot planned through again,
turned back and met him again. In the census window the plans round and
through alternated at t3070, 3075, 3080, 3090, 3106, 3115, 3138, 3145 and
3181, and the bot stayed between (111, 1823) and (175, 1932) for the
12 s. VERIFIED (measured, a per-tick trace of the census match and of
the scenario line).

Seed 81's bot replayed goals that changed between ticks 83 and 200, and
the UO jump penalty (1200 ms after a high landing, 1800 ms after a low
one, `Follower::jump_wait`) held it about 24 ticks at the foot of each
step of the rise. At tick 75 (census clock 1623) the shun round a body
was let go while body 3 stood on the way it had been held up on, on
the 180 shelf near (47, 1920, 184); the bot went back up toward him and
stood at (2, 1968, 154) from tick 212 to 236. VERIFIED (measured, a
per-tick trace of the scenario line).

The fix: the shun is not let go while another body stands on the way
it was held up on (`Follower::held_way`), ahead of where the bot was
held, within `HELD_WAY_REACH` (160 units) along it. A body counts
within two half-widths across of a leg, and between a step under the
leg's lower end and a step over its higher end
(`Follower::held_way_taken`). A body that walks on down the leg faster
than `BODY_HELD_SPEED` (60 units/s) does not count. Without that
exception, bots that met a teammate setting off down the stair turned
back the long way round: `arnhem160` seed 146 t5782 and seed 91 t1517
and t1567, and `arnhem32` seed 7 t4614 and t4641 stalled on a build
without it, and none of them stalled in the baseline. VERIFIED
(measured, the own sets on both builds and a per-tick trace of seed
146).

Seed 126's line now leaves the 150 units at tick 206, at (83, 1833,
200), and seed 81's at tick 220, at (18, 1904, 184). Both stalled for
the full 240 ticks before. INFERRED: seed 81's pass rests partly on
the new run taking another path. With the shun kept, its plan stayed
round at tick 75 and the run parted from the old one. The jump-penalty
holds on the rise are unchanged.

Measured against master 6541fdd55's baseline (`compare.sh`). VERIFIED
(measured):

| set | matches | stalled | gated | falls | sign tests (stalled, falls, deaths - kills) |
|---|---|---|---|---|---|
| `arnhem160` | 128 | 180 > 14 | 182 > 51 | 0 > 0 | |
| `arnhem32` | 32 | 0 > 0 | 0 > 2 | 0 > 0 | |
| both | 160 | 180 > 14 | 182 > 53 | 0 > 0 | better 5 / worse 1, 0 / 0, 29 / 39: none worse at p < 0.01 |
| `--canary` | 106 | 874 > 507 | 54571 > 55200 | 6 > 4 | better 27 / worse 1, 4 / 2, 9 / 5: none worse at p < 0.01 |

The two stalls left in `arnhem160` are seed 96 t4311 at (-2417, -675,
24) and seed 100 t287 at (173, 1820, 200), the last also in the
baseline.

One more fault showed in a trace of seed 91 t1567, on the build without
the walking-on exception. A teammate knocked the bot back west on the
stair, and `Follower::rest_top` held the lip node (246, 1824, 152) for
it, a drop of 48 to the next node. The walk comes to rest within half of
`LEAP_FOOT` of a held node, and the bot stopped 5.5 units short on the
step at 164.1. The follower passes the node only within `DROP_PASS` (8)
of its height, so neither moved on, for 52 ticks until the plan was
dropped. VERIFIED (measured, the per-tick trace). It is not fixed here;
3.13.99 fixes it.

### 3.13.99 mp_arnhem's stair lip: a node held from a step over it, fixed, 2026-12-09

Retail has no bots; measured on vcod-server only, UO, on 47f6a6287. The
fault is 3.13.98's last paragraph. `Follower::rest_top` holds the stair's
lip node (246.2, 1823.9, 152.1), whose next edge drops 48 to (294.2,
1823.9, 104.1), for a body that comes onto it fast heading away from the
drop. The walk comes to rest within half of `LEAP_FOOT` (6) flat of a
held node, and the follower passes a node whose next edge drops more than
a step only within `DROP_PASS` (8) over its height. The stair's steps are
12 high, and a body 6 west of the node stands on the step at 164.1, 12
over it. VERIFIED (the code; measured, a per-tick trace of the scenario
line below).

On 47f6a6287 the census match no longer comes to the hold: `arnhem160`
seed 91 does not stall, since 3.13.98's walking-on exception keeps the
bot off that stair there. The fixture's line is made by hand from seed
100's state at t47: its body put on the step at (238, 1824, 164.125)
running west at 150 units/s, its plan's next node the lip. The bot came to
rest at (240.4, 1823.9, 164.1) on tick 7 and stood there, the lip held,
for 41 ticks until the plan was dropped. With `ticks=40 leave=40` the line
stalls. VERIFIED (measured, the line and a per-tick trace of it).

The fix: a node held for a rest is closed on to the node itself
(`Follower::stops_on`, `BotView::stop_on`) while the body stands too far
over it to pass it: at or over its height plus the rise the pass allows
(`Follower::pass_rise`: `JUMP_PASS` for a jump's top, `DROP_PASS` for a
node a drop leaves from, 48 for any other). The walk then closes to a
unit at the creep's least key, as on a jump down's foot. On the line the
bot stepped down onto the node's floor and passed the node on tick 12,
and was 40 units off on tick 17. VERIFIED (measured, the line and
its trace).

Measured against master 47f6a6287's baseline (`compare.sh`). VERIFIED
(measured):

| set | matches | stalled | gated | falls | sign tests (stalled, falls, deaths - kills) |
|---|---|---|---|---|---|
| `arnhem160` | 128 | 14 > 37 | 51 > 87 | 0 > 0 | |
| `arnhem32` | 32 | 0 > 9 | 2 > 12 | 0 > 0 | |
| both | 160 | 14 > 46 | 53 > 99 | 0 > 0 | better 0 / worse 3, 0 / 0, 11 / 20: none worse at p < 0.01 |
| `--canary` | 106 | 1168 > 940 | 73212 > 72874 | 6 > 4 | better 6 / worse 0, 3 / 1, 4 / 2: none worse at p < 0.01 |

Only 31 of the 160 own matches changed, those where a held node came
under the body. Three stall that did not (stalled 0 before): `arnhem160`
seed 45 t3578 (stalled 5) at (66, 1899, 184) and seed 73 t4717 (18) at
(55, 1864, 200), on the rise, and `arnhem32` seed 26 t4863 (9) at (158,
1818, 200) on the shelf. Seed 100 t287 (9) at (173, 1820, 200) stalls on
both builds.
VERIFIED (measured).

In seed 26 and seed 100 no node is held in the window. The bot comes down
the stair to the lip, meets a teammate standing on the stair below it,
and after `BODY_TICKS` plans round him (`Follower::bodies_in_way`): the
long way, back up the stair and down the rise. On the rise the jump edge
(143.9, 1927.6, 179.9) to (144.8, 1968.6, 154.1) carries it on past the
step to the floor at 128; that top is passed only standing on it, so the
next plan goes back up the rise and on to the stair again. On the branch
seed 26's bot was held at t4713, passed the lip at t4728 and planned round
at t4729. VERIFIED (measured, per-tick traces of both matches). Seed 45's
and seed 73's windows open after their last hold (t3446 and t4464) and
are the same round trips over the rise. INFERRED: a re-roll of the
matches the fix changed, not the hold itself. The round trip is not fixed
here; 3.13.102 traces it again and fixes two of its causes.

### 3.13.100 mp_ship's pocket at (5660, -335, 204): a cover hold read as a stall, fixed, 2026-12-09

Retail has no bots; measured on vcod-server only, 1.1. The pocket is a
floor at 204 about 24 units across, between (5648, -345) and (5672,
-324), under the deck at 240 to 268. Its one way out in the graph is the
jump edge 4351 (5666, -345, 204) to 2669 (5696, -316, 240). A body at
rest in it jumps out at once: once the edge below was live again, the
census bot planned at rest at (5671.9, -323.9) and stood on 2669's floor
at 240 within 8 ticks. VERIFIED (measured, a per-tick print of master
47f6a6287's `ship1` seed 15; hand-made scenario lines from both corners
reach 2669 in 7 and 12 ticks).

Master 47f6a6287's baseline stalls there in `ship1` seed 15, bot 6 at
t4204 and t4222, both windows starting in the pocket; 6541fdd55's showed
it as `gated` only (`ship3` seeds 198 and 200). I traced seed 15 with a
temporary print of the follower's plan, idle count and avoided edges,
the bot's cover hold and the cmd's keys. VERIFIED (the print):

- At t3810 the bot takes a cover spot (`Bot::holds_cover`, bot-combat.md
  4) on the deck over the pocket. It drops into the pocket at t3861, and
  the spot it holds becomes node 4351. With nothing in sight
  `cover_unseen` holds the keys at 0 until t3942, while the route hands
  it the jump to 2669 for its goal.
- The walk's stall circle (`think_wander`) took the objective, a bipod,
  a retreat's cover and the round's start hold as standing still on
  purpose, but not a cover hold. It started unstick spells, whose keys
  the hold overrides, and each passed `stuck` to `Follower::stuck`,
  which avoids the edge under way: 4351 to 2669 at t3899 and t3923. The
  second made it dead until the follower's clock 4123 (`avoid_edge`).
- The hold let go at t3942. Every plan out failed on the dead edge, and
  the bot wandered between (5648.4, -344.9) and (5671.9, -323.9) until
  4123. At 4144 it planned, jumped and left.

The first fix: a held cover spot restarts the stall circle as the other
holds do (`walk.rs`, `bots::cover::tests::a_held_spot_is_no_stall`).
Measured on `ship4` and `ship_stalls`, the target kept one event,
`ship2` seed 102 bot 5 at t8986. Its trace: the same edge avoided at
t8637 and t8709 by the follower's own count (`STUCK_TICKS`, 40 ticks
without closing on the waypoint), while the cover hold walked the keys
at a spot the body could not reach from the pocket, (5696, -316, 240)
at the jump's top. The keys read forward -67 right 21 with the body at
rest at (5671.9, -323.9). VERIFIED (the print). An earlier per-tick
print of `ship1` seed 3 on 3.13.97's branch read the same there: keys
forward -67 right 16, the body at rest, the edge avoided again.

The second fix: the follower judges no progress while a cover hold has
the keys (`Follower::keys_off`, set from `Bot::holds_cover` through the
route's input; `nav::follower::tests::keys_off_the_path_give_up_no_edge`).
Rerun on it, `ship1` seed 15 and `ship2` seeds 92 and 102 stall and gate
nowhere. Seed 15's edge stalls (`edges`, a follower giving an edge up)
went 353 on master, 171 with the first fix, 104 with both, in matches
each change re-rolls. VERIFIED (measured, the reruns).

No scenario line stalls. The 8 lines `tools/stall_scenarios.py` makes of
seed 15's two stall lines (state, replay, end and next goals, replay
without the state) leave or reach in 28 to 210 ticks on master and on
the fix alike: the window's state already holds the dead edge, and the
hold that killed it came before the window. VERIFIED (`bot_scenarios::`
with `BOT_SCENARIOS=`).

Measured against master 47f6a6287's baseline (`compare.sh --target
5660,-335`, radius 128; at 96 neither run has an event: both stall
lines are counted where the bot stood when the 12 s ran out, 124 and
126 units off). VERIFIED (measured):

| run | matches | stalled | gated | falls | sign tests (stalled, falls, deaths - kills) | target events |
|---|---|---|---|---|---|---|
| `ship4`, `ship_stalls` in full | 1056 | 724 > 415 | 1035 > 493 | 39 > 50 | better 19 / worse 15 (p 0.804), 32 / 38 (p 0.275), 35 / 44 (p 0.184): none worse at p < 0.01 | 2 > 0 |
| `--canary` | 106 | 1168 > 344 | 73212 > 71678 | 6 > 3 | 34 / 2, 6 / 3, 11 / 12: none worse at p < 0.01 | 2 > 0 |

The totals are information only. In `ship1` stalled rose 30 > 106; its
worst matches (seeds 36 and 62) stall at the hold's ladders and deck
ladders, other spots than the pocket.

Left: a pocket whose one way out is dead still waits out `AVOID_TICKS`
when the edge is given up for a real reason. INFERRED: a fight's
footwork moves the keys off the path too, and the follower still counts
those ticks; not changed here.

### 3.13.101 A fight's keys read as a stall: the edge under way given up, fixed, 2026-12-09

Retail has no bots; measured on vcod-server only, 1.1. 3.13.100 left the
fight's keys open: they move the body off the path as a cover hold does,
and the follower can give up the edge under way on them. I printed each
give-up (`Follower::gave_up`) over `ship4` in full on 1098509ab: the bot,
the way it came (the follower's own `STUCK_TICKS`, or the walk's stall
circle through `Follower::stuck`), how many of the idle ticks the last
think's keys were the fight's, and whether the bot was engaged when the
circle fired. The print draws nothing; the run's rows are the 1098509ab
baseline's, match for match. VERIFIED (measured):

- The print counted 32 426 give-ups over the 288 matches. 31 757 came
  through the stall circle, 26 003 of them (82%) with the bot engaged.
  The circle reads a body that has not left 15 units in 10 ticks
  (`STALL_TICKS`) as stuck, and a fight that holds its ground on the
  sights or strafes in place does that. The spell's heading never moves
  the body, since `engage` sets `forward` and `right` after it, but the
  spell tells the follower the edge under way held the body, and the
  follower avoids it.
- `ship1r` seed 67's bot 4 fought from (4513.9, 637, 56) and gave up four
  edges at t3956, 3980, 4004 and 4028, one a spell: each plan round took
  the next edge from there.
- 669 came through `STUCK_TICKS`, 250 of them with more than half the 41
  idle ticks under the fight's keys.
- None of the 27 stalled windows holds a give-up of the fight's: a window
  with an engaged tick counts as held. Four start with one among their
  avoided edges: `ship2` seed 84 t6964 and t6978, `ship3` seed 194 t4604,
  `ship1r` seed 67 t4318.
- None of the 27 starts with a dead edge. 3.13.100's other leftover, a
  pocket whose one way out is dead, costs no stall time here and is left
  as it was.

The fix: `Bot::keys_off` holds while a cover spot is held or the last
think's keys were the fight's (`Bot::fight_keys`): what `engage` left,
standing still on the sights included, unless a clearing took them or a
retreat or the flight changed them after. On it the stall circle restarts,
as on a cover hold, and the follower judges no progress
(`Follower::keys_off`), so neither gives up the edge under way.
`bots::fight::tests::a_fight_on_the_spot_is_no_stall` holds it; it fails
without the fix. `an_engaging_bot_strafes` now watches 200 ticks: with no
spell drawing from the bot's generator, seed 13's first 80 strafed one
way only. VERIFIED (the tests).

Measured against master 1098509ab's baseline (`compare.sh`, no
`--target`: the ticket names no spot). `edges` (bot_match's give-up
count) over `ship4` went 32 941 > 7 645. VERIFIED (measured):

| run | matches | stalled | gated | falls | sign tests (stalled, falls, deaths - kills) |
|---|---|---|---|---|---|
| `ship4`, `ship_stalls` in full | 1056 | 415 > 557 | 493 > 583 | 50 > 52 | better 15 / worse 22 (p 0.162), 34 / 38 (p 0.362), 40 / 42 (p 0.456): none worse at p < 0.01 |
| `--canary` | 107 | 1022 > 296 | 55062 > 48236 | 2 > 7 | 35 / 8, 2 / 5 (p 0.227), 10 / 19 (p 0.068): none worse at p < 0.01 |

The totals are information only. By size, the own sets' stalled rose 450
in the worse matches and fell 308 in the better (signed-rank p 0.191).
`ship_stalls` plays the baseline's matches: it has no enemies. Four
matches hold most of the rise: `ship3` seed 158 (0 > 120), `ship2` 117
(0 > 86), `ship1r` 44 (0 > 58) and `ship2` 87 (0 > 55). Seeds 87 and
158 stall where the baseline stalls too: the hull beam at (2250, 500,
-64) (3.13.94) and the hold ladder's foot at (4400, 700, -64). Seeds 117
and 44 stall at (5357, 181..310, 352) and (3758, -66, 616), which the
baseline's own sets do not hold. Seed 158 traced from t880 to t1210 with
a temporary per-tick print: bot 0 was never engaged; it failed the climb
from (4480, 736, -56) onto (4512, 707, -16) by the hold ladder again and
again, where the baseline's `ship1` seed 36 and `ship1r` seed 67 stall.
VERIFIED (the print, the stall lines). INFERRED: the four are re-rolls,
since each match changes from its first fight on; 117 and 44 are not
traced.

### 3.13.102 mp_arnhem's stair and rise: a let-go far round and a start behind the wall, fixed; goal churn, left, 2026-12-09

Retail has no bots; measured on vcod-server only, UO, on 1098509ab. The
place is 3.13.98's: the one-wide stair east and down from the shelf's
end at (191, 1824, 200), and the rise west of the floor at 128. The way
between the stair's lip (246, 1824, 152) and that floor runs 1900 units
longer round over the rise and the floor at y 2016 than down the stair.
VERIFIED (measured, the follower's path lengths in the print below).

I traced `arnhem160` seed 100, bot 1's stall at t292 (the baseline's t287
on 47f6a6287), with a temporary per-tick print of the follower's plan,
its length, the shun and its clock, the held node and the bodies within
250 units, for bot 1 and for bot 3. VERIFIED (the print):

- At t148 bot 1 comes down the stair to the lip and bot 3 comes up it:
  a head-on on the stair. Each plans round the other (`bodies_in_way`),
  bot 3 at t148, bot 1 at t151.
- Bot 3 stands mid-stair at (273, 1827, 128), 24 under the lip node and 24
  over (294, 1824, 104). With the shunned body still,
  `Follower::starts_clear` keeps only nodes within a step of the feet,
  and the one kept near is node 2123 (295, 1920, 128) on the floor behind
  the stair's north wall. No walk arrives there, and `walkable_start` fell
  back to the nearest node kept: bot 3 pressed at the wall, idle, until
  `STUCK_TICKS` dropped the plan at t193.
- Bot 1 walks the long way: back along the shelf and down the rise. Bot
  3's shun keeps bot 1's let-go off through `rounding` until it runs out
  at t207. At t208 bot 1's shun is let go and the plan dropped with the
  bot at (180, 2000, 138), 190 units down the rise; 3184 units of the plan
  round were left. The new plan, 2114 units, goes back up the rise to the
  stair. Its own shun would have run out at t210, which keeps the plan.
- In this run the jump down off the rise's 180 step landed on the 154
  node; the ticket's carry on to the floor at 128 did not happen here.

Two fixes:

- A let-go past `LET_GO_REACH` (128 units) from where the body was held
  keeps the plan round, as the shun's clock running out does
  (`yields.rs`, `bodies_in_way`;
  `nav::follower::yields::tests::a_body_let_go_far_off_on_the_way_round_keeps_the_plan_round`).
  Seed 100 reruns with no stall.
- `walkable_start` looks past `keep` when no node it keeps is walked or
  jumped to, as when it keeps none
  (`nav::graph::tests::a_start_keep_passes_only_behind_a_wall_is_not_taken`).
  On the stair the start is then (294, 1824, 104), down the stair.

Neither stalls as one bot. The five scenario lines `tools/stall_scenarios.py`
made of seed 100's stall line (the state's goal, the replayed ends, the
next waypoint, the path's end, the replay without the state) leave the
150 units at ticks 66 to 114: alone, no body meets the bot on the stair.
VERIFIED (`bot_scenarios::` with `BOT_SCENARIOS=`). The check is the
`--target 175,1900,160` compare below.

One more rule, measured and not kept: a plan round the bodies more than
1000 units longer than the way they held the body up on, to the same
end, taken as no way round (through them, waiting, standing aside for an
oncoming one). It cleared seed 141 below but stalled `arnhem32` seed 12
(57 stalled bot-ticks, 0 before) and `arnhem160` seeds 118, 147 and 154,
all at the stair: two bots both waiting head-on, and `stand_aside`'s
spot 64 units straight back at the height of the feet, inside the stair.
The own sets stalled 60 bot-ticks with it in and 15 without; waiting
without the stand-aside, 47. VERIFIED (measured, the own sets and a per-tick print of seeds 12 and
147).

3.13.99's held lip-node fix is on the same branch. Measured with the
let-go fix alone and with it added, against 47f6a6287's baseline, the
own sets stalled in the same three matches (seeds 56, 75 and 141), 17
bot-ticks each run: with the let-go fix in, the lip fix makes no stall
worse. VERIFIED (measured).

Measured against master 1098509ab's baseline (`compare.sh --target
175,1900,160`, radius 128). VERIFIED (measured):

| run | matches | stalled | gated | falls | sign tests (stalled, falls, deaths - kills) | target events |
|---|---|---|---|---|---|---|
| `arnhem160`, `arnhem32` in full | 160 | 34 > 15 | 40 > 15 | 0 > 0 | better 3 / worse 0, 0 / 0, 25 / 34 (p 0.149): none worse at p < 0.01 | 4 > 1 |
| `--canary` | 107 | 1022 > 690 | 55062 > 56046 | 2 > 2 | 23 / 1, 2 / 2, 3 / 8 (p 0.113): none worse at p < 0.01 | 4 > 1 |

Seeds 44, 100 and 120 no longer stall at the target. The one left is
`arnhem160` seed 141 t1704, bot 9, in both runs. Traced on the branch:
it climbs the rise (two UO jump waits, `Follower::jump_wait`), meets bot
3 head-on at the lip at t1585, and both plan round, bot 3 down the stair
and away, bot 9 back over the rise. On the rise the jump down to (144.8,
1968.6, 154.1) carries it to the floor at 128, under that node, which it
passes only within `DROP_PASS` of its height; it jumps back up onto it.
At t1648 the brain's goal flips back to (265, 1510, 104), past the
stair, and the plan goes up the rise again. The goal went (226, 1507,
104), (-271, 1443, 131) at t1488, (265, 1510, 104) at t1648 and (-539,
1336, 100) at t1700. VERIFIED (the print). INFERRED: the goal churn,
not the follower, makes this round trip; not changed here.

Merged with master 6fc26f209 (3.13.101) and measured again against
1098509ab's baseline. VERIFIED (measured):

| run | matches | stalled | gated | falls | sign tests (stalled, falls, deaths - kills) | target events |
|---|---|---|---|---|---|---|
| `arnhem160`, `arnhem32` in full | 160 | 34 > 113 | 40 > 119 | 0 > 0 | better 5 / worse 3, 0 / 0, 46 / 39: none worse at p < 0.01 | 4 > 3 |
| `--canary` | 107 | 1022 > 295 | 55062 > 46987 | 2 > 4 | 37 / 8, 2 / 3, 10 / 13: none worse at p < 0.01 | 4 > 0 |

Two of the three target events are `arnhem32` seed 4, bot 4 at t5086
and t5133 (68 of the 113 stalled bot-ticks). Seed 4 stalls the same on
master 6fc26f209 alone and not on this branch before the merge. The third
is `arnhem160` seed 77 t2316, which stalls on neither. VERIFIED (single
seed reruns of the three builds).

### 3.13.103 mp_arnhem's rise: a give way circling its spot at a run, a rest on it measured and not kept, 2026-12-09

Retail has no bots; measured on vcod-server only, UO, on 6fc26f209. The
place is the rise west of the floor at 128 (3.13.98): steps 26 high,
each a jump edge up, at 154 (nodes 4555 (50, 1968), 4150 (97, 1968),
3723 (145, 1969)), 180 (y 1928) and 200 (y 1875). VERIFIED (`nav_build
NEAR=80,1990,70 EDGES=1`, UO, `GAMETYPE=tdm`).

`arnhem32` seed 4 stalls there on 6fc26f209 and on no earlier baseline:
bot 4 at t5086 at (105, 1998, 128) and t5133 at (49, 1988, 154), 69
stalled bot-ticks. I traced it with a temporary per-tick print of bots 4,
0 and 8: the view, the keys, the follower's plan, idle count and shun, the
brain's goal sources and the bodies within 250 units. VERIFIED (the
print):

- Bot 4 is never engaged in either window: no enemy in view on any tick,
  `Bot::keys_off` off throughout. 3.13.101's fight keys are not in the
  stall; the match is a re-roll of one 3.13.101 changed.
- At t4844 bot 8, held at 4555 by UO's jump wait, gives way to a teammate
  (`give_way`). Its spot is node 4150 at (97.3, 1968.0, 154.1). It runs
  there and circles the spot at a run, within 12 units of it and at up to
  189 units/s, until t4871. Its walk steers at the walked-out point at the
  full key every tick and never comes to rest.
- Bot 4 jumps up onto 4150 at t4856 into bot 8. Its stall circle's spell
  at t4872 runs it off the step to the floor at (125, 2016, 129). It then
  presses the face under 4150 without a jump (t4900 to t4916), gives up
  4554 to 4150 and then 4554 to 4555 (an early jump from (155, 2001) at
  t4944), and gets up onto 4555 round by 4976 at t5002, where UO's jump
  wait holds it until t5022.
- At t5022 bot 4 gives way to bot 0, which stands at the foot (44, 1997,
  128) in its own jump wait with a shun of 4555. Bot 4's spot is 4150
  again. It circles it at a run from t5027 (x 86 to 108). The spell at
  t5051 runs it off the step to (206, 2021, 128). The follower had walked
  the point out (`Follower::arrived`) and heads straight at it, 26 over
  the floor: no plan again, since the body is not `ARRIVED_DROP` (48)
  under it. Bot 4 presses the face from t5069 to t5099, until the give way
  ends at t5102 with bot 0 96 units from where bot 4 stood.
- Over the whole match, 14 give ways. The 5 on the rise circled their
  spot: 11 to 81 ticks each, 9 to 58 of them at over 50 units/s, 3 with a
  spell. `arnhem160` seed 54 (bot 0 at t5390, the baseline's third event
  at the target below) holds the same: bots 8 and 0 circle the spots 4150
  and (33, 1969, 154), three of their four give ways with a spell.

A give way is meant to stand at its spot: its latch ends once the bot has
rested there and the teammate is still held up (3.13.34). Circling, the
bot never rests, so the latch runs its full `GIVE_WAY_TICKS`, and the
stall circle reads the circle as stuck. INFERRED (the code).

The rule tried: a give way's spot, once the plan to it is walked out, is
rested on as a stand aside's spot is (`rests_on_give_way` set
`BotView::stop`; kept on a held branch). The walk slows onto it and
stands, and the stall circle restarts on `stop`. On it, seed
4's first give way to reach its spot (bot 7 at t2560, before the match
parts from master's) rested 20 of its 29 ticks with 2 over 50 units/s,
where master's rested none with 8. Seeds 4 and 54 no longer stall.
VERIFIED (the print, the runs).

No scenario line stalls. `tools/stall_scenarios.py` made 8 lines of seed
4's two stall lines (the state's goal, the next and end waypoints, the
replayed goals, no state, the stall's own spot). On master and with the rule
alike they leave 150 units or reach their goal in 10 to 58 ticks. VERIFIED
(`bot_scenarios::` with `BOT_SCENARIOS=`). The check is the
`--target 77,1995` compare below.

Measured against master 6fc26f209's baseline (`compare.sh --target
77,1995`, radius 128). VERIFIED (measured):

| run | matches | stalled | gated | falls | sign tests (stalled, falls, deaths - kills) | target events |
|---|---|---|---|---|---|---|
| `arnhem32`, `arnhem160` in full | 160 | 167 > 126 | 167 > 132 | 0 > 0 | better 6 / worse 8 (p 0.395), 0 / 0, 38 / 34 (p 0.722): none worse at p < 0.01 | 3 > 5 |
| `--canary` | 252 | 178 > 246 | 122302 > 124188 | 16 > 10 | better 5 / worse 7 (p 0.387), 12 / 8, 28 / 18: none worse at p < 0.01 | 2 > 1 |

The totals are information only. By size, the own sets' stalled rose 120
in the worse matches and fell 161 in the better (signed-rank p 0.525);
the canary's rose 149 and fell 81 (p 0.098), most of it `ship2` (0 > 60),
`ship1r` (2 > 25) and `rocketuo` (0 > 21), not traced. Seeds 4 (69 > 0)
and 54 (39 > 0) leave the target. Five new events enter it: `arnhem32`
seed 11 (bot 9 at t3791, 0 > 24 stalled) and `arnhem160` seeds 61 (t3616,
0 > 9), 85 (t1184, 0 > 8) and 91 (bot 6 at t3486 and bot 2 at t3556,
0 > 38). I traced 11, 61 and 91 on the fix with the same print for every
bot. VERIFIED (the print):

- Seed 61, bot 2: no give way in the window. A head-on at the stair lip
  (246, 1824, 152) at t3485 and the way back over the rise: 3.13.102's
  round trip.
- Seed 11, bot 9: bot 1 gives way to it from 4555 at t3575 and rests on
  its spot 4150 for 40 ticks. 4150 is on bot 9's plan round bot 1 (4976
  to 4150), so bot 9 waits at the foot. It goes up by 4555 once bot 1
  has left it. Its jump to 4978 meets bot 7 standing on that step. The
  plan round bot 7 starts at (-41, 2018, 183), 55 over the floor at 128,
  and bot 9 presses toward it for 50 ticks (t3649 to t3699) before it
  gives the edge up.
- Seed 91: bot 6's stall circle fires a spell at t3418, on the give way's
  first tick, before the spot is walked out, and runs it off the step.
  Bot 2's walk to its spot (-11.7, 1950.5, 154.1) at t3480 runs off the
  step to the floor at 128 under the walked-out point. There it now rests
  (t3490 to t3510) where master's pressed the face. UO's jump wait then
  holds it at the foot of every step.

With the rule cherry-picked onto the held round-trip branch (3.13.102's
tip e957dc1d7), the own sets stalled 199 (that tip alone: 113) and the
target held 5 events (that tip alone: 3, seed 4's two and seed 77).
Seeds 91 and 11 stall with the same lines on both builds with the rule.
VERIFIED (measured).

Two lines of `crates/server/tests/fixtures/bot_scenarios.txt` that pass on
master stall with the rule: `arnhem160` seed 81 (start (4, 2044, 128)) and
seed 126 (start (175, 1932, 128)). A line's `mate=` bots hold their spots
by a forced goal, which `Bot::goal` ranks under a give way. In seed 81's
line mates 1 and 2 give way to the bot, and with the rule they rest on
their spots, 5376 (5, 2016, 128) among them, at the foot of the jump to
(2, 1968, 154) the bot ends pressing under. In seed 126's the bot itself
gives way at tick 176 and rests on its spot. VERIFIED (the print, the
lines).

Not kept: the target does not clear (3 > 5) and two scenario lines turn
to stalls. INFERRED: the rule ends the circling that held seeds 4 and 54,
but the rest it puts in its place holds a node of the one-wide rise for
up to `GIVE_WAY_TICKS`, and another teammate's way round can need that
node (seed 11, the seed 81 line). The circling is left as it was. Left
open as well: a walked-out point a jump step over the body is headed at
with no plan (seed 4 t5069, seed 91 bot 2), a plan round a body that
starts at a node 55 over the floor (seed 11), and a give way's spot on
another teammate's way round.

### 3.13.105 CoD4 mp_bloc's thin wall at (2212, -6672, 35): a jump onto its top carried over it, fixed, 2026-12-09

Retail has no bots; measured on vcod-server only, CoD4 1.7, release,
`VCOD_BOT_THREADS=1`, `STALLS=1`, master 6fc26f209. Its `c4.war` holds
all seven stall lines within 128 of the wall: mp_bloc seed 3 slot 2 at
t2700 and t2720, seed 12 slot 0 at t2580, 66 and 54 stalled bot-ticks.
I reran seed 3 with a temporary per-tick print of the body, its mantle
flags and the follower's path, `best`, `idle` and avoided edges; it
replays the baseline's STALL lines exactly. VERIFIED (the runs):

- The path runs 1829 (2206, -6720, 0) or 2151 (2254, -6720, 3), then
  2809 (2212, -6672, 35) on the wall's top, then 3374 (2161, -6624, 0)
  on the floor behind. The edges onto 2809 from 1829 and 2151 are jump
  edges, not mantle edges: the graph's walk lands the jump on the top.
  The only mantle edges onto 2809 climb it from the north, from 3106 and
  3374. VERIFIED (a dump of the graph's edges round 2809).
- On the jump the bot's key starts 1.7's mantle at that wall
  (cod4-pmove.md 17): `pm_flags` 0x4 (`PMF_MANTLE`) from t2595, mantle
  flags 0x5 (`OVER` and `STAND`). The over clip sets the body down at
  (2219, -6655, 4) behind the wall. The follower never passes 2809 from
  31 under it (its floor test wants the body within a step), so the bot
  runs back at 2809 and mantles south over the wall at t2619, then north
  again, until edges onto the top go avoided one by one. On one pass the
  mantle ended on the top instead (flags 0x4, t2718, standing at z 35)
  and the path went on.
- Whether the climb ends on the top or behind turns on where along the
  wall it starts. `mantle_walk` run north from y -6700 every 2.5 units of
  x lands on the top (z 35, y -6683) from x 2210 to 2218, behind (z 4,
  y -6649) from 2220 to 2238, on the top from 2240 to 2252 and behind
  from 2255 to 2270. The graph cannot say which a bot's jump meets.

The fix: the follower notes the edge under way while pmove's climb runs
(`Follower::climbing`). Once the body stands on the ground again more
than a step under that edge's top, past it along the edge, on an edge
that climbs more than a step, the climb carried it over: the plan starts
again from there (`Follower::carried_over`, with the fallen-off
path's `fell` start). Only CoD4 reports the climb, so CoD1 and CoD2
bots are untouched. `nav::follower::tests::a_climb_carried_over_the_top_plans_again`
holds it; it fails without the fix. VERIFIED (the test).

A first cut took drop edges too. On `c4.dom` mp_broadcast seeds 4 and 8
it fired on the drop from 10008 (1, -647, 184) to 5438 (34, -703, 79),
where a mantle on the way down sets the body at z 48, and those matches
went from 2 and 0 stalled to 29 and 10. Limited to climbs, both play
as the baseline's. On mp_bloc `c4.war` seeds 3 and 12 the rule fired
five times: four on 1829 to 2809, one on a second thin wall, 750 (-281,
-4560, 4) to 513 (-281, -4512, 35). VERIFIED (a temporary print).

Measured against 6fc26f209's baseline, `compare.sh --target 2212,-6672`.
VERIFIED (measured):

| run | matches | stalled | falls | deaths - kills | sign tests (stalled, falls, deaths - kills) | target |
|---|---|---|---|---|---|---|
| `cod4census` in full | 360 | 458 > 331 | 0 > 0 | 98 > 91 | better 3 / worse 0 (p 1.000), 0 / 0, 8 / 2 (p 0.989) | 7 > 0 |
| `--canary` | 252 | 178 > 171 | 16 > 16 | 69 > 69 | 1 / 0 (p 1.000), 0 / 0, 1 / 1 (p 0.750) | none in the sample |
| after merging master 795ed85ae, against its baseline: `cod4census` in full | 360 | 458 > 331 | 0 > 0 | 97 > 88 | 3 / 0 (p 1.000), 0 / 0, 9 / 1 (p 0.999) | 7 > 0 |
| the same, `--canary` | 252 | 334 > 327 | 8 > 8 | 57 > 57 | 1 / 0 (p 1.000), 0 / 0, 1 / 1 (p 0.750) | none in the sample |

The totals are information only. 357 of the 360 matches play stall for
stall as the baseline: mp_bloc `c4.war` seeds 3 (66 > 0) and 12 (54 > 0)
and mp_broadcast `c4.dom` seed 9 (16 > 9) changed. By size, deaths
minus kills rose 2 in the worse matches and fell 9 in the better
(signed-rank p 0.977); after the merge, 1 and 10 (p 0.995). The same
three matches changed stall counts in both runs. The canary's one changed stall count is
mp_broadcast `c4.dom` seed 9 again; every 1.1 and UO match in it plays
as the baseline's.

### 3.13.106 Census stalls replayed from the match: all of them; a snapshot of every bot: none, measured, 2026-12-09

Retail has no bots; measured on vcod-server only, against master
795ed85ae's baseline. 3.13.95 left the stalls that hang on the other bots.
Two ways to give a scenario those bots, measured on the baseline's
`arnhem32` and `arnhem160` stall windows (`arnhem32` seed 4 t5086 and
t5133, `arnhem160` seed 38 t2570 and t2620, seed 77 t2316):

- Replay: a scenario line names the census match (`seed=`, `bots=`), the
  ticks run before the window (`at=`) and the stalled bot (`bot=`). The
  runner builds `bot_match`'s server for that seed, runs it with every
  bot playing, and watches the bot for the window (`replay` in
  `tests/bot_scenarios.rs`; testing.md, "Bot scenarios"). VERIFIED (the
  code).
- Snapshot: a fresh server on the same seed, its 10 bots on the census's
  teams, every bot's `BotState` and body (3.13.95) at the window's start
  put back at once, taken from the replay; the stalled bot watched for
  240 ticks, its goal left to its brain or forced to the state's goal.
  VERIFIED (a temporary test, not kept).

What each did. VERIFIED (measured, `bot_scenario_replays` and
`bot_scenarios::` with `BOT_SCENARIOS=`, at 1.1 and at UO):

- Replay: after 4848 ticks, `arnhem32` seed 4's bot 4 holds the census
  line's `state` byte for byte, and its window ends on the census's spot
  (105, 1998, 128). All 5 windows stall, as do the baseline's other 22
  CoD1 and UO windows its `--match` lines cover (`ship1`, `ship2`,
  `ship3`, `carentan32`, `rocket11`, `rocketuo`): 27 of 27. At the test
  profile, 6 UO lines 8 at a time with the bots' pass serial, a line
  took 14 to 22 s for 2078 to 4895 ticks, and the three fixture lines
  below 6 to 11 s as a batch of their own; the release `bot_match` ran
  `arnhem32` seed 4 to t5086 in 11 s.
- Snapshot: 0 of 5 stall. The bot leaves the 150 units at ticks 56, 58,
  77, 77 and 117, the same with its goal forced. About 2 s a line. The
  census could print it: `bot_match STALLS=1` takes every playing bot's
  state each tick already.
- The one-bot lines `tools/stall_scenarios.py` makes of the same windows
  (with the state and its goal, `--goal replay`, `next`, `end`, and
  without the state): 0 of 27 stall.

INFERRED: the snapshot puts back the follower and the clocks, not what the
brain decides with: its sightings, the spots it heard, its target, health
and ammo, and the script's state. Every bot decides again from a blank
view in the same tick.

A replay line moves with any change before its window. The 40 `--match`
lines of 6fc26f209's baseline stall on 6fc26f209's code, every one. On
795ed85ae, after the fixes of 3.13.99 and 3.13.102, 28 end `Stale` (the
bot elsewhere when the prefix ends), 9 stall and 3 pass: `arnhem160` seed
100 t292, 3.13.102's head-on on the stair, which no one-bot line
reproduced, leaves at tick 106; seed 158 t3997 at tick 171; `ship2` seed
127 t1198 at tick 238. VERIFIED (measured, the same lines on both
builds).

Kept: the replay lines, `#[ignore]`d for their prefix
(`bot_scenario_replays`), and `--match` in the generator. Three are
fixture lines, one a stalled bot: `arnhem32` seed 4 t5086, `arnhem160` seed
77 t2316 and seed 38 t2570. `arnhem160` seed 100 t362 and seed 134 t806,
from a run with an unmerged head-on rule, do not stall on 795ed85ae's
baseline and have no line. VERIFIED (the baseline's stall lines).

### 3.13.107 A candidate rule switched on at a replay line's window: the census's own stalls read, measured, 2026-12-09

Retail has no bots; measured on vcod-server only, UO, on 9a719efc3
against master 90f1c3128's baseline. A 3.13.106 replay line goes `Stale`
once a fix changes the match before its window: the line says nothing
about the fix.

The switch. `bots::trial` names candidate rules, a bit each in
`Trials`, and the candidate's code reads `trial::on(name)`. The driver
holds the set on (`BotDriver::trials`, kept over a new level) and enters
it as a thread-local for the bots' pass (`bots::driver::step`);
`driver::par::map` carries it to the workers, as it does the walk
rules. `trial=<name>[@T]` on a scenario line turns it on before tick `T`
(a replay's default `at`, the window's first), `bot_match TRIAL=` from
the first tick, `tools/stall_scenarios.py --match --trial <name>` makes
the lines. Without the `testing` feature `on` is `false`; master lists
no trial. VERIFIED (the code).

The proof: 3.13.102's let-go rule (`Follower::bodies_in_way`'s
`LET_GO_REACH` return) put behind trial `letgo` on a scratch commit, not
kept. VERIFIED (measured):

- `bot_match TRIAL=letgo` over `arnhem32` and `arnhem160` (160 matches)
  prints every row and every stall line of 90f1c3128's baseline. With
  the trial off, 116 of the 160 rows differ and 8 matches stall.
- Each of the 8 off stalls as a replay line (`--match`), run off, on at
  the window (`--trial letgo`) and on from tick 0 (`trial=letgo@0`, the
  census with the rule in):

| Census stall (trial off) | Off | On at the window | On from tick 0 | 90f1c3128's census |
|---|---|---|---|---|
| `arnhem32` seed 4 t5086 bot 4 | stall | stall | stall | stalls |
| `arnhem32` seed 4 t5133 bot 4 | stall | stall | stall | stalls |
| `arnhem32` seed 10 t5721 bot 2 | stall | leaves, tick 209 | `Stale` | no stall |
| `arnhem32` seed 15 t1853 bot 1 | stall | leaves, tick 131 | `Stale` | no stall |
| `arnhem160` seed 54 t5390 bot 0 | stall | stall | `Stale` | no stall |
| `arnhem160` seed 95 t1797 bot 2 | stall | leaves, tick 145 at (291, 1826, 116) | leaves, tick 145 at (291, 1826, 116) | no stall |
| `arnhem160` seed 95 t1828 bot 2 | stall | leaves, tick 113 at (284, 1825, 119) | leaves, tick 113 at (284, 1825, 119) | no stall |
| `arnhem160` seed 153 t4611 bot 2 | stall | stall | `Stale` | no stall |

- Off, the lines reproduce 8 of 8. From tick 0, 4 of 8 go `Stale`, as
  3.13.106's did. At the window none can: all 8 read the rule, 4 leave
  and 4 still stall. On the 4 lines both can run, the window reads as the
  census with the rule in, the seed 95 pair to the tick and the spot.
- Cost: the 24 lines took 3.4 to 15.3 s each at the test profile, 32.6 s
  as one batch 8 at a time.

INFERRED (the runs): seeds 54 and 153 hold stalls the let-go rule does
not clear in their own match; the census with the rule in plays another
match there and does not show them.

Limits. INFERRED (the code): a rule switched on at the window starts
from what the prefix built without it, so a rule whose effect builds up
over the match (a plan kept from before the window, memory of spots)
reads weaker in the window than in the census. A rule read while a graph
builds (`nav::build`, on its own thread) is not under the switch: 3.13.99's
lip-node fix in `graph.rs` cannot be tried this way.

A switch that is off changes nothing: the branch's canary on 90f1c3128's
baseline (`measure.sh --canary`, 252 matches over the 16 core sets,
CoD4's included) prints every row as the baseline does, stalled, falls
and deaths less kills the same in 252 of 252. VERIFIED (measured).

### 3.13.108 mp_arnhem's crouched window: a jump fallen back on its foot not jumped again, fixed; the stair lip overshot, left, 2026-12-09

Retail has no bots; measured on vcod-server only, UO. Two `arnhem160`
stalls of master fb8b7b34d's baseline, each a replay line (3.13.106)
traced with a temporary per-tick print of the bot's origin, velocity,
follower state (waypoint, next node, jump cue and wait, shun, avoided
edges) and every bot within 200 units. Both stalled the same way on
master 42fa9a7e4's baseline, after 3.13.109. VERIFIED (measured).

Seed 38 t2570, bot 1, at the crouched window at (-2305, -648). The sill
stands at z 46 between the floor at 24 and the floor at 0, and the
graph's edges over it (1883 to 1997, 1558 to 2350, 2229 to 2350) are all
jump and crouch. The window is about one body wide. VERIFIED (the
graph; measured, the trace). Bots 1, 5, 7 and 9 came to it together. Bot
7 landed on the sill and was pushed back off it (`game/stuck.rs`'s
StuckInClient) by bot 1, which pressed beside it. Bot 1, held off the
window's line by bot 7's body, jumped beside the jamb at x -2321.6 and
fell back on its foot's floor. `Follower::jump_spent` then cued no
second jump on that edge (the rule 3.13.22 keeps for mp_chateau's
stair), so both bots pressed the sill's face, idle, until the stall
circle gave the edge up (avoided from server time 119250) and they
wandered. A bot alone passes the window from (-2304, -700), (-2322,
-664) and (-2304, -663) in 23 to 30 ticks. VERIFIED (the trace; measured,
one-bot lines).

The fix: a crouched jump that came down on its foot's floor (within a
step of the foot's height) nearer the foot than the top is jumped again
(`Follower::fell_back`, run on each landing). From there no walk reaches
the sill, unlike mp_chateau's stair, where a body that came down partway
walks on (`Follower::took_off`). A plain jump edge is unchanged
(`nav::follower::tests::a_crouched_jump_fallen_back_on_its_foot_is_jumped_again`).
VERIFIED (the code).

Seed 77 t2316, bot 0, on the stair below the shelf at (48, 1875, 200).
Bot 8 ran off the shelf (node 6439 at (191, 1824, 200)), flew over the
lip node 6667 at (246, 1824, 152) and landed at (290, 1826, 116), on the
floor of node 6832 at (294, 1824, 104), 36 under the lip. The follower
passes a node a drop leaves from only within `DROP_PASS` (8) of its
height, and 36 under is short of `FELL_BELOW` (48), so bot 8 walked back
up toward the lip, into bot 0 coming down. Bot 0 planned round over the
rise (3.13.102's round trip), its goal moved (server time 113050) and two
UO jump waits followed. VERIFIED (the trace).

A candidate for seed 77, not kept: a body on the ground, dropping, more
than `DROP_PASS` under the node, within a step of the next node's height,
nearer it flat than the node is and with a straight floor to it, passes
the node (trial `drop_passed`).

Both rules as trials, on at the window (3.13.107), `leave=150` unless
noted. VERIFIED (measured, `bot_scenario_replays`):

| line | off | `crouch_rejump` (the fix) | `drop_passed` |
|---|---|---|---|
| seed 38 t2570 | stall | leaves, tick 78; `leave=300`: tick 101 at (-2246, -504, -4), through the window | stall |
| seed 77 t2316 | stall | stall | leaves, tick 106; `leave=300`: tick 145 at (308, 1666, 72) |
| seed 65 t2074 (42fa9a7e4's baseline) | stall | stall | leaves, tick 99 at (285, 1830, 116); `leave=300`: tick 166 |

In the census `drop_passed` replays every arnhem match another way and
brings new stalls to the stair and the rise. Against 42fa9a7e4's
baseline, with the fix in (`TRIAL=drop_passed`, `arnhem160` and
`arnhem32`): 87 of 160 matches differ, stalled 53 > 91 (better 3 / worse
5, p 0.363), deaths less kills better 45 / worse 42 (p 0.666), and the
targets hold 3 stall events (seeds 63 and 115 by the shelf, seed 116 by
the window). Against fb8b7b34d's baseline it was the same: deaths less
kills better 30 / worse 48 (p 0.027), targets 5 > 2. VERIFIED (measured).
INFERRED: passing the lip changes where every runner off the shelf goes
next, so its effect on the census is a re-roll; it is left.

Measured against master 42fa9a7e4's baseline, the branch merged with it
(`compare.sh --target -2333,-663 --target 97,1953`, radius 128).
VERIFIED (measured):

| run | matches | stalled | falls | sign tests (stalled, falls, deaths - kills) | target events |
|---|---|---|---|---|---|
| `arnhem160`, `arnhem32` in full | 160 | 53 > 8 | 0 > 0 | better 2 / worse 0 (p 1.000), 0 / 0 (p 1.000), 5 / 9 (p 0.212): none worse at p < 0.01 | 4 > 1 |
| `--canary` | 252 | 11 > 11 | 5 > 5 | 0 / 0 (p 1.000), 0 / 0 (p 1.000), 1 / 2 (p 0.500): none worse at p < 0.01 | none named |

By size, own sets: deaths less kills up 11 in the worse matches, down 6
in the better (signed-rank p 0.159); it is the same in 146 of the 160.
Seed 38 no longer stalls (35 bot-ticks on the baseline). Seed 77 (10)
does not stall either, but its match changed before the window: its line
goes `Stale`, as does seed 38 t2620's. The canary's deaths less kills
moved in 3 of 252 matches, up 1 in each of the 2 worse and down 1 in the
better; its 11 stalls are `c4.dom`'s, unchanged. The target event left is
seed 65 t2074 at (95, 1930, 179), 23 from (97, 1953), its match the
baseline's: the stair below the shelf, as seed 77's was. VERIFIED
(measured).

Left: the stair lip overshot, seed 65's line (`expect=stall`).

### 3.13.109 mp_ship's stalls replayed and grouped; a fighter giving way held on its cover spot, fixed, 2026-12-09

Retail has no bots; measured on vcod-server only, 1.1, against master
fb8b7b34d's baseline. Its four `ship4` sets stalled 423 bot-ticks and
`stalls` (`ship_stalls`) 83.

The replay lines. `tools/stall_scenarios.py --match` made a line of each
of the 26 stall lines of `ship1`, `ship2`, `ship3` and `ship1r`.
`ship1r` runs `bot_match REDRAW=1`, which draws the bots' streams off
another seed; a replay line now takes `redraw=1` for it, and the
generator writes it for a `REDRAW=1` set (testing.md, "Bot scenarios").
On master's build all 26 stall. `ship_stalls` has no replay; its windows
were traced with its `TRACE=`. VERIFIED (measured, `bot_scenario_replays`
with `BOT_SCENARIOS=`).

A control. A scratch trial that only turned every bot's random draws over
at the window (`Bot::rand` stepping its generator again on each draw, not
kept) made 25 of the 26 lines leave, at ticks 29 to 220; the 26th ended
`Out`. VERIFIED (measured). INFERRED: these stalls hang on what the
other bots do in the window, so any change to the bots' play there can
clear the line. A line that leaves with a candidate on at the window
(3.13.107) shows the candidate acting only where the lines it should not
touch keep stalling; the merge rule's census decides.

The groups, each window traced with a temporary per-tick print of the
bot's origin, velocity, ground and ladder flags, unstick spell,
waypoints, path end and goal, and every playing bot within 200 units
with its waypoint, ladder and ground flags, its fight (`engaged`), cover
hold, retreat and target, its give way (`BotDriver::giving`) and its
rest windows. Bot-ticks are the baseline's rows. VERIFIED (the prints):

| group | windows (set seed tick) | bot-ticks | status |
|---|---|---|---|
| A, a teammate fighting from a cover spot on or by the narrow way the bot walks: the hold's stairs at x 4512 (north and south) and x 6700 (east, both sides), the passages at (5623, -419, 56) and (3958, -96, 304) | `ship1r` 41 t8557 and t8599, 61 t8890 and t9510, 33 t1380, 36 t8098; `ship3` 187 t4408 | 115 | fixed here |
| A at a ladder: the fighter at the ladder's head or foot | `ship3` 145 t2026; `ship1r` 72 t8873, 53 t7136; `ship1` 1 t3652 | 83 | open |
| B, the heard spot flipping between two fights: a climb turned round on the ladders at (4245, 225), (3280, 567) and (3369, 506), the floor paced | `ship2` 102 t7669 and t7715; `ship3` 214 t9732, 160 t5173, 151 t2379 | 43 | open |
| C, a head-on on the companionway stair at (5404, 330, 204..344), one bot resting on the other's head | `ship2` 117 t618, t640, t696 | 86 | open; fixed in 3.13.113 |
| D, the hull beam's bevel on its south side, no body near | `ship3` 156 t3847, t3870, t3907 | 57 | open, with the beam's other stalls (3.13.94) |
| E, the east stair at (6200, -190): an `away` goal on and off every 1 to 3 ticks, each to another far node; a loop up and round the stair | `ship3` 213 t5165 and t5210; `ship1r` 22 t1743 | 36 | open |
| other | `ship1r` 39 t5025 | 3 | |
| the deck corridor at (3535..3581, -157..100, 352): no waypoint for 190 ticks, no body near | `stalls` 1303 t268, 629 t265 | 81 | likely 3.13.100's dead edge, unproven |

In group A the holder is engaged and holds a cover spot within 100
units of the stalled bot for 116 to 220 of the window's 239 ticks. On
`ship1r` seed 41 the driver had it giving way (`give_way_among`, the
waiting bot's follower shunning the node it stood on) at t8399 to t8429
and t8459 to t8494, while the fight's cover keys held it on the stair at
(4502, 707, -16) and (4512, 692, 0). The waiting bot stood at (4540,
758, -64) with its waypoint 92 units off, walked round, came back and
stood again. VERIFIED (the prints). The give way set the goal
(`Bot::goal`), but a bot with a target in sight takes the fight's keys
(`Bot::engage`), which walk only to the cover spot or a sidestep for a
teammate in the line of fire; out of sight, `Bot::cover_unseen` held the
spot. VERIFIED (the code).

The fix: a bot the driver has giving way lets go of its cover spot and
walks to the give way's spot under the fight's aim, standing, then holds
there (`Bot::engage`); out of sight, a held spot is let go as well
(`Bot::cover_unseen`). The give way itself is unchanged: by a ladder the
shun's give way does not start
(`bots::cover::tests::a_bot_giving_way_leaves_its_spot_for_the_give_ways`).

On at the window as trial `fight_gives_way`, against the control.
VERIFIED (measured, `bot_scenario_replays`):

| lines | off | control (every draw turned over) | `fight_gives_way` |
|---|---|---|---|
| A, 7 | 7 stall | 6 leave, 1 `Out` | 7 leave, ticks 58 to 149 |
| A at a ladder, 4 | 4 stall | 4 leave | 4 stall |
| B to E and other, 15 | 15 stall | 15 leave | 3 leave (`ship3` 151, 213 t5165, `ship1r` 39), 12 stall |

On the final build 22 of the 26 lines go `Stale`. The 4 that still run
still stall and are fixture lines (`expect=stall`): `ship2` seed 117's
three (group C) and `ship1r` seed 22 (group E). `arnhem32` seed 4 t5086
goes `Stale` at UO too: the rule plays mp_arnhem's match another way
before that window. VERIFIED (measured).

Measured against master fb8b7b34d's baseline, the branch merged with
master a4a6496cb (`compare.sh --target 4500,730 --target 4520,-590
--target 6700,430 --target 6740,-300`, radius 128). The trial from tick
0 (`TRIAL=fight_gives_way`) printed the same `ship4` rows as the final
build. VERIFIED (measured):

| run | matches | stalled | falls | sign tests (stalled, falls, deaths - kills) | target events |
|---|---|---|---|---|---|
| `ship4`, `ship_stalls` in full | 1056 | 506 > 264 | 33 > 30 | better 15 / worse 9 (p 0.924), 27 / 23 (p 0.760), 36 / 28 (p 0.870): none worse at p < 0.01 | 5 > 0 |
| `--canary` | 252 | 327 > 11 | 8 > 5 | 10 / 0 (p 1.000), 8 / 5 (p 0.867), 20 / 14 (p 0.885): none worse at p < 0.01 | 4 > 0 |

By size, `ship4` and `ship_stalls`: stalled up 88 in the worse matches,
down 330 in the better (signed-rank p 0.926); falls up 25, down 28; deaths
less kills up 30, down 37. The stalls left in `ship4` are elsewhere:
`ship3` 211 on the hull beam's north side (21), `ship1r` 45 on the hold
ladder (20), `ship1` 29 at the ladder (5240, 425, 92) and 38 at (5015,
142, 568), `ship3` 173 at the north hold ladder's foot, and `ship2`
117's head-on unchanged (86). `ship_stalls` plays with fire off, but
bots still track a seen enemy, so 3 of its 768 matches changed. By size,
the canary: stalled up 0, down 316 (signed-rank p 0.998); falls up 5,
down 8; deaths less kills up 14, down 21. Its stalls left are `c4.dom`'s
11, down from 55.

Left: group A at a ladder, and groups B, C and E, each its own
follow-up; D with the hull beam's other stalls (3.13.94).

### 3.13.110 The control built in: a replay line's `control=1`, 2026-12-09

Retail has no bots; measured on vcod-server only, 1.1 and UO, on master
42fa9a7e4.

3.13.109's control was a scratch trial. It is now a replay-line key,
`control=1`: from the line's `at`, `Bot::rand` steps its generator once
more on each draw (`trial::control`, the `Trials::CONTROL` bit beside
the named rules, not in `TRIALS`), and nothing else changes.
`stall_scenarios.py --match --control` writes it. Without the `testing`
feature `control` is `false`. VERIFIED (the code).

The proof, key off and on over the 7 replay lines of
`bot_scenarios.txt`. Off is what the list already runs, and each line's
result, tick and spot match 42fa9a7e4's own build exactly. VERIFIED
(measured, `bot_scenario_replays`):

| Line | Off | `control=1` |
|---|---|---|
| `ship2` seed 117 t618 bot 1 | stall | leaves, tick 144 at (5404, 321, 395) |
| `ship2` seed 117 t640 bot 1 | stall | leaves, tick 129 at (5457, 372, 259) |
| `ship2` seed 117 t696 bot 1 | stall | leaves, tick 165 at (5308, 158, 448) |
| `ship1r` seed 22 t1743 bot 2 | stall | leaves, tick 131 at (6206, -9, 56) |
| `arnhem32` seed 4 t5086 bot 4 | `Stale` (as on 42fa9a7e4) | `Stale` |
| `arnhem160` seed 77 t2316 bot 0 | stall | leaves, tick 125 at (281, 1824, 128) |
| `arnhem160` seed 38 t2570 bot 1 | stall | leaves, tick 163 at (-2545, -663, 24) |

All 6 lines that run leave with the key on: the stalls in them hang on
what the other bots do, as 3.13.109 found for 25 of 26 `ship` lines.

Off changes nothing in the bots' play: the release `bot_match`,
`ship_stalls` and `bot_vehicles` of this branch and of 42fa9a7e4, over
the canary (`measure.sh --canary`, 252 matches over 16 sets, CoD4's
included), print the same row in 252 of 252 matches, and `compare.sh`
shows stalled, falls, deaths and kills the same in every set. The
latest baseline's game sets predate 42fa9a7e4's play change, so it is
not the reference here. VERIFIED (measured).

### 3.13.111 mp_ship's east stair: a point goal walked into a live frag's reach and out, fixed, 2026-12-12

Retail has no bots; measured on vcod-server only, 1.1, against master
fd52ffce1's baseline and its rebase onto 54687f255, whose CoD1 sets it
copied. 3.13.109's group E: the east stair at (6200, -190),
an `away` goal on and off every 1 to 3 ticks.

The lines. `ship3` seed 213 (t5165, t5210) no longer stalls on
fd52ffce1's census, whose `ship3` stalls are seeds 173 and 211 only, and
fb8b7b34d's run dir is gone, so it has no line. `ship1r` seed 22 t1743,
bot 2, is the fixture's `expect=stall` line and still stalls on master.
VERIFIED (the baseline's stall lines; measured, `bot_scenario_replays`).

The trace: a temporary per-tick print of the bot's origin, goal,
`frag_near`, enemy and noise, and of every armed missile (origin, weapon,
owner, `dropped`) with the bot's view yaw. The goal is `To` a noise or
memory at (5717..5896, -532, 96), beyond the stair. VERIFIED (the prints):

| window ticks | input | what the bot did |
|---|---|---|
| 27 to 31 | a cook dropped by bot 8 (`dropped`, so known to every bot) at rest at (5866, -532, 57) | at the stair's top, 393 across from it at (6177, -291, 134): `away`; 402 across a tick after the turn, `to` again, and the flight's keys carried it off the stair's side to the floor at 56 |
| 94 to 98 | bot 5's frag in flight at (5998..6023, -375, 125..110) | noticed only while ahead (`notices_frag`'s 60 degrees): `away`, `to` at tick 95, `away` |
| 134 to 141 | bot 4's dropped cook falling from (6120, -368, 139) | `away` until it rolled out of 400 |
| 171 to 186 | the same cook at rest at (5896, -523, 57) | back at the stair's top 399 across: `away`, off the stair east, down to 56 at (6213, -273), `to` at 402 |

Between the spells the bot walks round on the floor at 56 to (6166, -66)
and up the stair again, about 100 ticks a round. The goal does not
change; the frag is past the bot's goal on the same side, so the walk
to the goal brings the bot into `FLEE_REACH` (400) and the flight out of
it. VERIFIED (the prints). INFERRED: the ticket's `ship3` seed 213 window,
`away` every 1 to 3 ticks by (6246, -84, 56), is the same reach edge or
the notice cone; its census no longer plays it.

The fix: a point goal nearer a live frag across than the bot, with the
frag past `FLEE_REACH` and within `FLEE_WAIT` (528) across and
`FLEE_HEIGHT` up or down, the one the bot would run from nearer, waits:
`Goal::Hold` (`Bot::frag_ahead`), and the body stands for it, looking
about (`Bot::waits_on_frag`, `standing` in `Bot::think_wander`). The view
carries the frag (`BotView::frag_wait`, built in all three games as
`frag_near` is, with the wider reach). VERIFIED (the code;
`bots::tests::a_bot_waits_for_a_live_frag_on_its_goals_side`).

A first cut with the `Hold` alone, the body free, paced the wait's edge:
a held bot with no waypoint takes a wander heading at the full key
(`think_wander`'s last arm), it stepped out of 528, the goal walked it
back in, and the goal flipped every 2 to 3 ticks for 30 ticks at
(6236, -156, 80). VERIFIED (measured, the replay line, trial on).

On at the window as trial `frag_wait` (3.13.107). VERIFIED (measured,
`bot_scenario_replays`):

| line | off | control (3.13.110, on 42fa9a7e4) | `frag_wait` |
|---|---|---|---|
| `ship1r` seed 22 t1743 bot 2 | stall | leaves, tick 131 at (6206, -9, 56) | leaves, tick 75 at (6164, -299, 126): stands at (6212, -174, 108), 497 across from the cook, ticks 1 to 49, goes up and over the stair once it went off |

The census with the trial on from tick 0 (`TRIAL=frag_wait`, `ship3`
and `ship1r` in full) against fd52ffce1's own sets: 142 of 144 rows
differ; stalled 65 > 100, falls 17 > 18; sign tests better 5 / worse 4
(p 0.746), 13 / 14 (p 0.500), 13 / 15 (p 0.425), none worse at
p < 0.01; target events 1 > 0. The stalls it added are `ship1r` seed 26's
four on the hull floor at (2261, 527, -48), 3.13.94's climbs, a match
re-rolled before them. VERIFIED (measured).

Measured against master 251a5dbae's baseline (3.13.112's fix in), the
branch merged with it (`compare.sh --target 6246,-84 --target
6197,-272`, radius 128; the canary without targets, which it does not
sample), and before that against 54687f255's. VERIFIED (measured):

| run | matches | stalled | falls | sign tests (stalled, falls, deaths - kills) | target events |
|---|---|---|---|---|---|
| `ship3`, `ship1r` in full, 251a5dbae | 144 | 81 > 17 | 14 > 20 | better 6 / worse 2 (p 0.965), 12 / 17 (p 0.229), 13 / 18 (p 0.237): none worse at p < 0.01 | 1 > 0 |
| `--canary`, 251a5dbae | 252 | 63 > 59 | 5 > 13 | 3 / 3 (p 0.656), 4 / 12 (p 0.038), 24 / 27 (p 0.390): none worse at p < 0.01 | none named |
| `ship3`, `ship1r` in full, 54687f255 | 144 | 65 > 100 | 17 > 18 | 5 / 4 (p 0.746), 13 / 14 (p 0.500), 13 / 15 (p 0.425) | 1 > 0 |
| `--canary`, 54687f255 | 252 | 11 > 112 | 5 > 9 | 0 / 5 (p 0.031), 5 / 9 (p 0.212), 25 / 26 (p 0.500) | none named |

By size against 251a5dbae, own sets: stalled up 17 in the worse
matches, down 81 in the better; falls up 18, down 12 (signed-rank p
0.147); deaths less kills up 20, down 13 (p 0.126). `ship1r` seed 22,
the target's event at (6206, -83, 80), no longer stalls; `ship3` seeds
162, 185 and 211 and `ship1r` seeds 39 and 45 lose theirs; `ship1r`
seeds 57 (10, at (5330, 379, 204)) and 68 (7, at (3670, -739, -64)) gain
stalls. The canary: 192 of 252 rows differ; stalled up 26, down 30;
falls up 12, down 4 (signed-rank p 0.024), each a fall at its own
64-unit cell over mp_ship's ladders and decks, none twice and none by
the stair; deaths less kills up 29, down 28 (p 0.465). Its added stalls
are `ship1` seed 16 (21) on the hull floor at (2236, 541, -32), the
climbs to the nodes at -32, `ship1` seed 66 (4) at (4801, 129, 324) and
one bot-tick on `carentanre`. VERIFIED (measured).

Against 54687f255 the own sets added 74 bot-ticks on that hull floor
(`ship1r` seed 26 at (2224..2282, 450..527, -64..-48)). Seed 26's window,
replayed on the final build with the per-tick print, holds no frag in
reach or in the wait band; its goal is `To` (2114, -272, -24) for 124 of
its 240 ticks. VERIFIED (measured). INFERRED: re-rolled matches finding
the hull's known climb; on 251a5dbae seed 26 does not stall.

On the final build the fixture's `ship1r` seed 22 line goes `Stale` (bot
2 at (6213, -112, 80) when the prefix ends) and is dropped. At UO, on
54687f255 with the fix, `arnhem160` seed 65 t2074 went `Stale` too (bot
3 at (-97, 1569, 64)); 3.13.112 has since swapped it for a one-bot line.
VERIFIED (measured).

Left: a frag noticed in the cone still flickers `frag_near` as the view
turns (window ticks 94 to 98); the wait band reads the same notice.

### 3.13.112 mp_arnhem's stair lip flown over: passed while a body stands on the way back, fixed, 2026-12-12

Retail has no bots; measured on vcod-server only, UO, on master 54687f255.
The place is 3.13.98's: the one-wide stair east and down from the shelf's
end, node 6439 at (191, 1824, 200), over the lip node 6667 at (246, 1824,
152) to node 6832 at (294, 1824, 104), each edge a drop of 48. 3.13.108
left the overshoot there open, and `arnhem160` seed 65 t2074 (bot 3 at
(95, 1930, 179)) was the one stall of 54687f255's baseline in `arnhem160`
and `arnhem32`. Its replay line still stalled on 54687f255. VERIFIED
(measured, the baseline's stall lines and `bot_scenario_replays`).

I traced the line's window with a temporary per-tick print of every bot
within the stair's box: origin, velocity, ground flag, waypoint and the
node after it, the stop flags, the detour and the goal. VERIFIED (the
print):

- Window tick 81 to 92: bot 1 runs off the shelf at 190 units/s, flies
  over the lip and lands at (301, 1818, 104) on tick 92, 48.0 under the
  lip and past 6832. The follower passes a node a drop leaves from only
  within `DROP_PASS` (8) of its height, and the fall-off check wants more
  than `FELL_BELOW` (48) under, so the lip stays its waypoint and bot 1
  walks back up the stair.
- Bot 3 runs off the shelf 4 ticks behind it, lands at (267, 1833, 128) on
  tick 95, 24 under the lip, walks back up and passes the lip on tick 98,
  standing on it. Bot 1, coming up, stands at (281, 1816, 116) in its way.
  On tick 102 bot 3 drops its plan and plans round bot 1
  (`Follower::bodies_in_way`): back along the shelf and the long way over
  the rise, where it stalls (3.13.102's round trip).

A runner with the way back clear overshoots the lip the same way: on the
trial run below, bot 3 landed at (278, 1833, 128), 24 under it, and walked
back up two steps before it went down. VERIFIED (the print). INFERRED:
3.13.108's `drop_passed` passed the lip for every runner that landed past
it, so it moved every run down the stair by the ticks the walk back takes.

The fix: `Follower::overshot`, run before the body shun on CoD1 and UO
(`SHUNS_BODIES`). A body on the ground whose waypoint is a node a drop
leaves from, past the node toward the next one (ahead of it along the next
edge and nearer the next node flat than the node is), more than
`DROP_PASS` under it and no more than a step under the next node, with a
straight floor to the next node, passes the node while another body stands
on the way back up: over the body's feet, under the node before plus a
step, and within `BODY_REACH` (48) flat of the run from the body to the
node or from the node back to the one before. A jump or leap edge on from
the node is left alone. With the way back clear the body walks back as
before (`nav::follower::tests::a_lip_flown_over_is_passed_while_a_body_stands_on_the_way_back`).
VERIFIED (the code).

Tried first as trial `overshoot` (3.13.107). VERIFIED (measured,
`bot_scenario_replays` and the census):

- Seed 65's line, on at the window: leaves on tick 106 at (285, 1824,
  128), down the stair. Bot 1 passes the lip on its landing tick, with
  bot 3 in the air 22 flat from the lip, and goes on down; bot 3 walks
  back to the lip alone and follows it. With `control=1` and no rule the line leaves
  too, on tick 182 at (294, 2034, 128): the long way round, not the stair.
- `TRIAL=overshoot` over `arnhem160` and `arnhem32`: deaths less kills
  moved in 43 of 160 matches against the baseline (better 28, worse 15),
  where `drop_passed`'s moved in 87 (45 and 42, against 42fa9a7e4's).
  Kills, deaths, stalls or falls moved in 108: the pass is rare, but a
  match it fires in plays on another way. The final build (the rule
  without the switch) prints the same 160 rows.

Seed 65's replay line goes `Stale` on the fix (bot 3 at (-215, 1406, 60)
when the prefix ends) and is dropped. The fixture's new one-bot line puts
the bot at bot 1's landing with its plan at the lip and a teammate held on
the step at 140 behind it: with the rule the bot reaches the stair's foot
on tick 16, without it on tick 46, after walking back up into the
teammate. `arnhem160` seed 126's line (3.13.98) now leaves on tick 160 at
(282, 1824, 143), down the stair. VERIFIED (measured, `bot_scenarios::`).
Seed 38's replay line (3.13.108) goes `Stale` on the fix and is left in
the fixture. VERIFIED (measured).

Measured against master 54687f255's baseline (`compare.sh --target
246,1824 --target 97,1953`, radius 128). VERIFIED (measured):

| run | matches | stalled | falls | sign tests (stalled, falls, deaths - kills) | target events |
|---|---|---|---|---|---|
| `arnhem160`, `arnhem32` in full | 160 | 8 > 0 | 0 > 0 | better 1 / worse 0 (p 1.000), 0 / 0 (p 1.000), 28 / 15 (p 0.984): none worse at p < 0.01 | 1 > 0 |
| `--canary` | 252 | 11 > 63 | 5 > 5 | better 0 / worse 5 (p 0.031), 2 / 2 (p 0.688), 6 / 6 (p 0.613): none worse at p < 0.01 | 0 > 0 |

By size, own sets: deaths less kills up 17 in the worse matches, down 37
in the better (signed-rank p 0.986); the target's one event, seed 65, is
gone. The canary stalled in 5 more matches, none fewer: `ship1` seed 56 t8132,
`ship2` seed 76 t6572, `ship3` seed 185 t4478 and t4532, `rocket11` seed
9 t726 and `rocketuo` seed 7 t3708, none at a drop's top. Each replays as
a stall on the fix (`--match`), and with `control=1` five of the six lines
leave, on ticks 61 to 227; `ship3` seed 185 t4478 still stalls. A
temporary print of each pass the rule made over those six replays fired
7 times, at drop tops on mp_rocket's stair near (9238, 5895, 225) and on
mp_ship, none within 200 units of a stalled bot's window start. VERIFIED
(measured, `bot_scenario_replays`; the print). INFERRED: these stalls hang
on what the other bots do in matches the rule changed before the window,
a re-roll, not the pass itself. By size, the canary's deaths less kills
rose 8 in the worse matches and fell 8 in the better (signed-rank p
0.451). VERIFIED (measured).

### 3.13.113 mp_ship's companionway stair: a body pressed up under another resting on its head steps back, 2026-12-13

`ship2` seed 117 held 86 stalled bot-ticks on LATEST 251a5dbae, at the
companionway stair (5404, 330, 204..344): group C of 3.13.109. VERIFIED
(the census rows, the three replay lines t618, t640, t696 stalling to
tick 239 on 251a5dbae's build).

- The cause, VERIFIED (a per-tick trace of the t618 line): bot 9 drops
  off the 396 deck toward (5405, 325, 204) and lands mid-stair at (5419,
  333, 304). Its plan climbs back to the stair's top node (5402, 321,
  344), the only edge out of the mid-stair node. Bot 1, pushed off the
  396 edge by `StuckInClient`, lands on a narrow ledge at (5417..5421,
  304, 344..350) on the well's south side, over bot 9's head: flat 29..33
  apart, bot 1's feet 48..78 over bot 9's.
- Every 3 to 5 ticks `StuckInClient` throws the two apart at 180..190
  units/s, bot 1 south into the ledge's wall and bot 9 north into the
  stair's. The well is about 60 wide, so they never part. Bot 1 is in the
  air most ticks and cannot steer, and bot 9 keeps pressing up into it.
  `bodies_in_way` never fires, because bot 1 is off the ground, and bot
  9's held count (4 slow ticks) resets at each push. VERIFIED (the same
  trace).
- Alone, bot 1 slides off the ledge's north edge in about 15 ticks, drops
  onto the stair and walks up to (5374, 326, 352). VERIFIED (the trace
  with bot 9 removed).
- The fix, `Follower::under_body` (`nav/follower/yields.rs`): a body on
  the ground with another over it (feet more than a step and at most a
  standing height and a step over its own, within `RISING_REACH` flat, on
  its waypoint's side) for `PRESSED_TICKS` without moving `STACKED_MOVED`
  flat steps `GIVE_STEP` back from its waypoint for `GIVE_TICKS`, through
  `pressed_yield`'s give latch. It reads the origins, not the speeds,
  since the pushes reset every speed count. VERIFIED (ours, the code).
- On the replay lines, VERIFIED (the run): as trial `under_body`, on at
  the window, the t618 line (watched to 300 units, 400 ticks) leaves at
  tick 256 and stalls all 400 with it off; the t640 and t696 lines leave
  with it on. The fixture keeps the three lines as `expect=pass`. The
  `ship1r` seed 22 t1743 line (3.13.111) went `Stale` with that fix.
- Not measured: the rule merged on 2026-12-13 at the owner's call, before
  its census and compare against the bot merge rule (own sets `ship2` and
  `ship4`, the canary, `--target 5410,320`) had run.

### 3.14 CoD4's fall heights, 2026-11-21

Retail has no bots; this section is measured on vcod-server only.

- The graph's walks and the bots judged every drop by CoD1's
  `bg_fallDamageMinHeight` 256 and `MaxHeight` 480 in all games: a walk
  falling past 250 failed (`nav::max_drop`), a paced one past 200
  (`paced_drop`), the hurt probes looked 256 down, the perches and the
  deadly ladders 480, and a cornered bot shunned a drop past 256. 1.7's
  are 128 and 300 (cod4-pmove.md's dvar table), and 1.7 now deals the
  fall's damage (cod4-combat.md 16), so a CoD4 graph kept drops that hurt
  its bots. INFERRED (the code).
- Each is now read off the fall heights in force (`nav::with_falls`,
  `nav::falls`): `max_drop` 6 under the minimum, `paced_drop` four fifths
  of that, the hurt probes the minimum, the perches and ladders the
  maximum. A graph keeps the heights it was built under
  (`NavGraph::falls`, `moving`) and its cache key names any but CoD1's.
  CoD4 builds and steps its bots under `bots::cod4::FALLS` (122 and 97.6
  for the two walks), and its follower's `fall_kills` reads the level's
  `bg_fallDamage*` and the bot's health. CoD1's numbers are unchanged
  (250, 200, 256, 480). VERIFIED (the code).
- CoD1 graphs do not move: `nav_build` 1.1 `mp_carentan` digest
  `1baf499747ec4377` and `mp_depot` `4fc972434e1c5317` before and after.
  VERIFIED (measured, release).
- CoD4 graphs move (`GAME=cod4 nav_build`, release, on 9e2e5196e and the
  branch):

| Map | Nodes | Edges | Aimed jumps | Mantles | Digest |
|---|---|---|---|---|---|
| mp_crash before | 8444 | 60723 | 151 | 1091 | `1208f8a971ee304f` |
| mp_crash after | 8441 | 60240 | 152 | 1092 | `73280528fc53949e` |
| mp_crossfire before | 12308 | 88854 | 189 | 1425 | `6f7cd722c8450ed1` |
| mp_crossfire after | 12313 | 88462 | 191 | 1421 | `9160085b8a1662a1` |
| mp_overgrown before | 9633 | 68011 | 80 | 331 | `a185278ff20e7b7b` |
| mp_overgrown after | 9643 | 67865 | 82 | 331 | `fa92e6bb819a6acf` |

  Every spawn stays on the graph and in one component on all three. About
  0.5% of the edges go, the drops past 122. VERIFIED (measured).
- The CoD4 bot digests move with the graph and the damage
  (`GAME=cod4 DIGEST=1 BOTS=12 TICKS=3000`, mp_crash `war`, release):

| Seed | Digest before | Digest after | Kills | Suicides | Stalled bot-ticks |
|---|---|---|---|---|---|
| 1 | `d209948883f72da6` | `2571b0b2e5ce4648` | 47 / 44 | 0 / 0 | 19 / 0 |
| 2 | `441fe509d19f9699` | `8ae7618cdb6e8ae8` | 42 / 51 | 0 / 0 | 0 / 109 |
| 3 | `8e2244c1cbeb8b9c` | `d9816850deb9a922` | 43 / 48 | 0 / 1 | 0 / 4 |
| 4 | `a3eba214d55804b4` | `87939ed1880d0902` | 45 / 42 | 1 / 0 | 0 / 0 |
| 5 | `fcdf81da56f1f345` | `780fe923937e70df` | 49 / 42 | 0 / 0 | 0 / 0 |
| 6 | `0d1140148c0fb2d9` | `5661bad59f254abd` | 39 / 42 | 0 / 0 | 0 / 0 |

  Kills 265 before, 269 after; suicides 1 and 1; stalled bot-ticks 19
  and 113. VERIFIED (measured).
- The stalls are one spot, on master's build as on this one: the foot of
  the mantle up onto the ledge at about (1400, 195, 188), 60 over the
  ground at 126, with a teammate standing on the ledge's top. Its local
  graph is the same before and after (`NEAR=1380,190,60 EDGES=1`: nodes
  (1414, 190, 126), (1408, 195, 187), (1391, 189, 186) and their edges,
  mantles included, only renumbered), and no drop near it is past the new
  122. `STALLS=1`, 12 bots, 3000 ticks, release:

| Build | Seed | Bot-ticks | Bot | Where, first line | Teammate on the ledge |
|---|---|---|---|---|---|
| master | 1 | 19 | slot 10, allies | (1425, 125, 126) tick 980 | slot 4 at (1403, 190, 186) |
| master | 9 | 7 | slot 6, allies | (1426, 86, 116) tick 740 | slot 2 at (1355, 238, 200) |
| branch | 2 | 109 | slot 9, axis | (1398, 182, 137) tick 1760, mantling | slot 7 at (1373, 235, 226) |
| branch | 3 | 4 | slot 0, allies | (1384, 159, 175) tick 1360 | slot 10 at (1372, 204, 190) |
| branch | 16 | 19 | slot 10, allies | (1431, 189, 127) tick 1040 | slot 8 at (1367, 233, 198) |

  Seed 2's bot mantles up (`pmf` 0x4, the mantle's flags 4), reaches
  the top at z 189 beside the teammate 31 off, and comes back down to
  126, four times over 100 ticks (ticks 1760 to 1860). Master's seeds 2
  to 8 and 10 to 16 and the branch's 1, 4 to 15 stall nowhere. The new
  heights leave no node without an edge out (mp_crash, `NEAR=0,0,100000`:
  0 dead ends of 8444 before, 0 of 8441 after) and every spawn in the one
  component. VERIFIED (measured). The mantle loop under a teammate is
  older than this change; 3.15 traces and closes it. INFERRED (the runs).

### 3.15 The mantle loop under a body on mp_crash's ledge, 2026-11-21

Retail has no bots; this section is measured on vcod-server only. The
3.14 stalls, traced per tick (temporary prints of each `Follower::reset`
and `stuck` caller, the goal, the edge and the bodies within 200; release,
`GAME=cod4`, mp_crash `war`, 12 bots):

- Seed 2, slot 9: a teammate stands still at the landing, so
  `Follower::mantle_held` (bot-objectives.md 12.20) gives up one ledge
  edge after another and the bot dawdles at the foot. Its own stall
  circle (`Bot::think`, `STALL_TICKS`) fills meanwhile and
  fires on the tick the next climb starts (z 119, `PMF_MANTLE` set),
  which drops the plan. The plan made in the air picks the nearest node,
  the foot (3774), and its next waypoint is another foot node (2959):
  once up, the bot walks back off the top, falls to 126 and climbs
  again. Four times in 100 ticks. VERIFIED (the trace).
- Seed 52, slot 10: the bot jumps for the climb before the hold test
  sees it under the landing on the ground, so the rule never fires; the
  climb ends at (1409, 195, 187) with a teammate still at (1381, 207,
  191), 28 across and 12 along, the boxes push apart and the bot falls
  off the lip. VERIFIED (the trace).
- The fixes, all vcod's own. A body mid-climb (`BotView::climbing`,
  `BotWorld::climbing`, CoD4's `PMF_MANTLE`) restarts the stall circle,
  so no spell fires during a climb
  (`bots::walk::tests::a_body_mid_climb_is_not_stuck`), and the follower
  starts no plan until the climb is over
  (`nav::follower::tests::no_plan_starts_mid_climb`). `mantle_held`
  reads the body in the climb's jump as well as on the ground, but not
  once the climb runs. VERIFIED (the code). CoD1, UO and CoD2 never set
  `climbing`: the 1.1 `tdm` set (mp_carentan, mp_harbor, mp_depot,
  mp_brecourt, 8 bots, 3000 ticks, seeds 1..=16) prints the same 64
  digests before and after. VERIFIED (measured).

`GAME=cod4 STALLS=1 DIGEST=1 BOTS=12 TICKS=3000`, mp_crash `war`,
release, before is master af564b3c7:

| Seed | Digest before | Digest after | Kills | Stalled |
|---|---|---|---|---|
| 1 | `2571b0b2e5ce4648` | `c5268d6d872da7f5` | 44 to 42 | 0, 0 |
| 2 | `8ae7618cdb6e8ae8` | `36e1ab1f17d56a22` | 51 to 45 | 109 to 0 |
| 3 | `d9816850deb9a922` | `71a10ff9ac23625f` | 48 to 49 | 4 to 0 |
| 9 | `bba447b173f576d5` | `0aad33d337184eac` | 34 to 55 | 0, 0 |
| 16 | `a5e3bc40a989c2b9` | `6c9f1bbe37b3565c` | 42 to 45 | 19 to 0 |
| 25 | `41a6911ab82bd2ee` | `03767e7707cc1916` | 53 to 42 | 19 to 0 |
| 39 | `5454caf85e37dcc4` | `6a4a217a5a905b47` | 57 to 46 | 0 to 49 |

- Seeds 1 to 64: kills 2831 to 2891, stalled bot-ticks 151 to 62,
  mantles 3387 to 3102 (fewer climbs made twice), suicides 21 and 21
  (all own frags). Every digest moves: a stall spell or a plan dropped
  mid-climb happens in every match. VERIFIED (measured).
- Left: seed 39, slot 10, 49 bot-ticks at the same ledge. Its goal is a
  point 39 over a body standing still on the landing (the noise or the
  memory of whoever stands there), so the rule gives the climb up, the
  plan round ends at the same ledge's other edges, and the bot paces the
  foot until the body moves. Seeds 5 and 7 (6 and 7) stall elsewhere.
  INFERRED (the trace's goal against the bodies). Open.
- `koth`, `sd`, `sab` and `dom`, seeds 1 to 4: stalled 0 to 76, all but
  3 in `sab` seed 2, two bots head-on on a ladder at (-91, -883, 160..235)
  (`pmf` 0x8; section 3, "the head-on ladder"), a meeting the new
  matches reach and master's do not. Kills 781 to 770. VERIFIED (measured).

### 3.16 A jump over a pit between level ledges, 2026-11-26

bot-objectives.md 4.2.1's last open stall: on mp_rocket's upper floor bots
paced under a node 33 units up, (9217, 5904, 371).

- A player makes the climb. VERIFIED (ours, `pmove::STEPSIZE` 18,
  `pmove::JUMP_HEIGHT` 39, `pmove::slide`'s jump step, cod11-mantle.md
  "The jump's step"): a ground jump rises 39, and a body blocked under its
  jump's origin plus 39 steps up by the rest, at most 18. 33 is under the
  apex. The graph has it: jump edges into node 604 at (9217, 5904, 371)
  from 56 (9217, 5951, 338) and 47 (9260, 5948, 338) in the pit, and from
  290 (9175, 5952, 371) across it, level with 604. VERIFIED (`nav_build
  NEAR=`, `JUMPS=`, master fa9faa6ac).
- Traced: `bot_match GAMETYPE=re BOTS=10 MAPS=mp_rocket`, seed 78, bot 2,
  ticks 4500 to 4800, with a temporary print each tick of the body, its
  cmd, its waypoints and the brain's view. On the edge 290 to 604 the bot
  ran off 290's ledge into the pit at (9196, 5930, 338), jumped from under
  604 (`jump_under`) and landed on 604's ledge at (9216, 5929, 371), 25
  short of the node, its jump cooling down. `Follower::jump_wait` then
  sent it back to the edge's foot, 290, level with the top: waypoint 290,
  `stop`. It walked back off the ledge into the pit, four times in 3.7 s
  (ticks 4716 to 4791), until one landing the wait missed. VERIFIED (the
  trace).
- The fix: `jump_wait` waits nowhere for a body on the top's own floor
  (within a step of it) nearer the top than the foot; the jump is made
  (`nav::follower::tests::a_jump_over_a_pit_is_not_waited_on_from_its_top_ledge`).
  A foot under its top, and mp_cassino's ledge and top-side cases (its
  other tests), wait as before.

VERIFIED (measured, ours, release, `bot_match GAMETYPE=re BOTS=10
TICKS=6000`, on bot-objectives.md 4.2.2's tip against the fix; wins by
team):

| Set | Build | stalled | upper-floor windows | captures | pickups | carrier deaths | allies W | axis W | kills |
|---|---|---|---|---|---|---|---|---|---|
| mp_rocket, seeds 1-144 | tip | 88 | 3 | 35 | 469 | 183 | 277 | 109 | 3358 |
| mp_rocket, seeds 1-144 | fix | 174 | 1 | 47 | 447 | 169 | 275 | 108 | 3350 |
| mp_rocket, seeds 145-288 | tip | 482 | 1 | 46 | 427 | 149 | 270 | 118 | 3304 |
| mp_rocket, seeds 145-288 | fix | 33 | 1 | 41 | 450 | 164 | 293 | 103 | 3344 |
| mp_carentan, seeds 1-48 | tip | 117 | - | 134 | 456 | 123 | 226 | 36 | 1970 |
| mp_carentan, seeds 1-48 | fix | 117 | - | 129 | 452 | 127 | 215 | 44 | 1922 |
| mp_pavlov, seeds 1-48 | tip | 0 | - | 89 | 393 | 234 | 151 | 120 | 2054 |
| mp_pavlov, seeds 1-48 | fix | 0 | - | 78 | 400 | 250 | 146 | 130 | 2068 |

- The wait fires on many jump edges: 138 of mp_rocket's first 144
  matches moved, 43 of mp_carentan's 48 and 45 of mp_pavlov's. Over
  mp_rocket's 288 stalls go 570 to 207 and captures 81 to 88; the largest
  either side are single matches in bot-objectives.md 4.2.1's document
  room (seed 228 153 on the tip, seed 112 124 with the fix). VERIFIED (the
  runs). Captures fall 5 on mp_carentan and 11 on mp_pavlov over 48
  matches each. INFERRED (the per-match spread above) that these are the
  matches moving, not the rule.
- The upper-floor windows left are other edges: seed 114 at (8967, 6168,
  361) toward (9025, 6238, 369) on both builds, seed 227 at (9145, 5974,
  308) on the tip and seed 203 at (9062, 6074, 338) with the fix. VERIFIED
  (the stall lines). Not traced.

## 4. Memory and hearing

Two goals sit between a visible enemy and `Roam`, both kept by the brain
(`Bot::remember`, `Bot::recall_goal`) from what `BotView` carries.

- Memory. Every tick an enemy is visible, its chest point pushed
  `MEMORY_LEAD_S` (0.5 s) along its velocity (`EnemyView::velocity`) is
  remembered. Out of sight the spot stays a goal for `Skill::memory_ticks`
  (100, 5 s) and is dropped once the bot stands within 64 units of it
  horizontally and 96 vertically. The memory outlives the target's identity
  (`forget_ticks`, 1 s): an enemy back in sight within another
  `forget_ticks` of being dropped is taken again on a third of the
  reaction delay, after that as a new target with the full delay
  (`bot-combat.md` 8).
- Pre-aim. While a remembered spot within `SHOOT_RANGE` is a goal and the
  waypoint is level, the view turns toward the spot at `turn_deg` per tick
  and the move keys are rotated so the body keeps the path. Ladder and ledge
  waypoints keep the path's own view. A UO bot with the breath to sprint a
  straight of `SPRINT_ROOM` or more that ends short of the spot runs it
  looking along the path and sprints: the rotated keys leave the line, and
  in a game of running fights (`uo_bots_fight_and_sprint_in_tdm` seed 19
  on c8c3fd1f) pre-aim took about 330 bot-ticks with the room to sprint
  and left 64 sprinted leg-ticks in 90 s (VERIFIED, measured).
- Hearing. The server records a noise for every `EV_FIRE_WEAPON` shot in the
  per-cmd attack pass (grenade throws and melee excluded), for every blast
  the missile pass sets off, chest high at the shooter or the blast, with the
  client it belongs to, for every round a manned turret fires, at its muzzle,
  the gunner's, and for every script `radiusDamage` (the S&D bomb), chest
  high above its origin, nobody's. `step_bots` takes the list at the top of the next
  tick and hands each bot the loudest one it did not make (`bots::loudest`:
  the smallest distance over range, inside range). No line of sight is
  needed, and no sight cone (`bot-combat.md` 8): a shot behind the bot is
  heard as well as one ahead. Teammates' fire counts: a friend shooting
  means an enemy near him.
- A heard noise is a goal for `Skill::noise_ticks` (200, 10 s, about 2200
  units at run speed) and is replaced by any newer one, but never replaces the
  spot of a seen enemy. On the rungs a newer one from another fight, 400 or
  more off the spot and no nearer the bot, replaces it only once the spot
  has gone 2 s unheard (`Bot::retunes`, 3.13.41).

- Answering. On a side, with team play on, a bot hears only the noises
  fewer than `team::ANSWERS` (2) teammates stand nearer, the noise's own
  shooter not counted (`team::answers`, the server's view pass); the
  rest of the team keeps to its roam. VERIFIED (measured, ours,
  `bot_match`, `bot-combat.md` 7): before it, every teammate in range
  went to the same shot, and in a six-a-side `tdm` 72% of bot-ticks had
  two or more teammates within 400 units.

Ranges: `HEAR_GUNFIRE` 2000 and `HEAR_BLAST` 1500 units. VERIFIED
(`soundaliases/iw_sound.csv` in `pak1.pk3`): every rifle, pistol and gun
`weap_*_fire` alias has `dist_max` 7800 (one `airfield` variant of the MP40
has 3000), the grenade throws 350, and `grenade_explode_*` 6000. 7800 covers
most of a stock map and would pull every bot to every fight, so the bot
ranges are a choice that keeps roughly the aliases' 1.3 ratio, not retail data.
