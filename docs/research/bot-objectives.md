# Bot objectives (S&D, retrieval, Behind Enemy Lines, United Offensive)

How vcod's debug bots (`--bots`) play stock Search & Destroy, Retrieval
(section 4) and Behind Enemy Lines (section 5), what changes on a
United Offensive server (section 6), UO's own `ctf`, `dom`, `hq` and
`bas` (section 7), UO's vehicles (section 10), CoD2's `sd`, `ctf` and
`hq` (section 11), CoD4's `sd`, `sab`, `dom` and `koth` (section
12), and how a team spreads round an objective in all of them (section
13). The brain is
`crates/server/src/bots/objective.rs` (`ObjTarget`, `think_objective`); the
server fills `BotView::sd` and `BotView::linked` in
`crates/server/src/server/bot_world.rs` (`bot_sd`, `site_stand`) from
`ScriptRuntime::sd_objectives` (`crates/server/src/game/script/objectives.rs`).
Navigation is in `bot-navigation.md`.

## 1. What stock `sd.gsc` asks of a player

Line numbers are `maps/MP/gametypes/sd.gsc` in `pak5.pk3`.

- VERIFIED (`sd.gsc` `bombzones`, 1797-1814): the sites are the two
  `trigger_multiple` entities with targetname `bombzone_A` and `bombzone_B`;
  `level.planttime` is 5 and `level.defusetime` 10 (seconds). The defuse
  trigger is the entity with targetname `bombtrigger`, sent 10000 units down
  by `_utility::triggerOff` (`maps/MP/_utility.gsc` 134-141).
- VERIFIED (map scripts, `maps/MP/mp_*.gsc`): each map sets
  `game["attackers"]` and `game["defenders"]`. `mp_pavlov` has axis attack,
  `mp_carentan` allies. VERIFIED (grep of `sd.gsc`): the gametype only
  mentions the two assignments in its header comment (51-52) and never
  writes either key, so the sides hold for the whole map.
- INFERRED (`bombzone_think`, 1816-1935, branch conditions): a plant starts
  when a player whose `pers["team"]` is the attackers' touches a zone, is on
  the ground and holds use, while the other zone has no `.planting`. The
  script then `linkTo`s the planter to the zone and counts 0.05 s per frame
  while use stays down; a release or a death before 5 s aborts and unlinks.
- INFERRED (same function, the success arm): a finished plant deletes both
  zones, spawns `level.bombmodel` at `getPlant()` (the planter's feet), moves
  `bombtrigger` to the model's origin and sets `level.bombplanted = true`.
  `bomb_countdown` (1956) runs the 60 s fuse; the explosion deletes
  `bombtrigger` (1956-1990).
- INFERRED (`bomb_think`, 1993-2085, branch conditions): a defuse starts when
  a defender on the ground has `isLookingAt(bombtrigger)`, stands under 64
  units from its origin and holds use. It links the defuser the same way and
  needs use held 10 s; success deletes `bombtrigger`. The progress loop does
  not test `isLookingAt` again, so only the start needs the aim.
- VERIFIED (measured on ours, `mp_rocket`): the moved defuse trigger's bounds
  are centred 8 units above its origin, which is the point the bot aims at.

## 2. What the server tells the brain

- `linked`: `sim.link_to` is set, which is the plant's and defuse's
  `linkTo`. A linked body cannot move, so the brain does not count it stuck.
- `friend_in_line`, every tick in a team game (`Server::bot_friend_in_line`):
  a live teammate's box, grown 8 units (`FRIEND_MARGIN`) for aim error and
  spread, crosses the line from the muzzle point to the enemy's chest short
  of it. The trigger stays up and a running burst ends
  (`bots::fight::tests::a_teammate_across_the_line_holds_fire`). The enemy is
  the 10 Hz cached one; the teammates' boxes are this tick's. A design choice
  for vcod's bots, not a retail measurement.
- `sidestep`, with `friend_in_line` (`NavGraph::sidestep`): the nearest
  graph node one or two level edges (no jump, no drop past a step, no
  risky edge) from the bot's nearest, 24 to 128 units off and more across
  the line than along it, from whose eye the line to the enemy passes
  every teammate's grown box and the world (`shot_trace`). While both are
  set the brain walks to it standing, off its sights, the view on the
  enemy, and the next tick checks the line again
  (`bots::fight::tests::a_blocked_bot_steps_aside_to_clear_the_line`,
  `nav::graph::tests::a_sidestep_goes_across_the_line_on_level_edges`). No spot,
  and the bot holds as before. The server keeps a bot's spot
  (`BotDriver::sidesteps`, `bots::held_sidestep`) until the body is
  within 16 units of it, it no longer clears the line, or 3 s have passed;
  only then does it pick again. Picked afresh every tick, the nearest spot
  moved with the body and with a teammate walking across the line, and the
  bot swung between spots (`a_sidestep_is_held_until_reached_or_blocked`).
- The aim. The brain aims from `eye_height`, the body's
  `viewHeightCurrent`, at the enemy's `chest`, two thirds of the enemy's
  own view height up (40 standing, 26.7 crouched, 7.3 prone). Until
  2026-10-15 it aimed from a fixed standing 60 at a fixed 40, while the
  round leaves from `muzzle_point` (combat doc 2.1): a crouched bot put
  every round 20 units low at 900 and hit legs and low walls. The enemy's
  pick tests the line from the eye to the chest and, failing that, to the
  enemy's eye, which then becomes the aim point (`bots::aim_point`): a
  wall that covers the chest but not the head no longer eats every round.
  The trigger waits while `eye_settled` is false, the eye still easing
  between stances, since the aim was taken at the tick's start
  (`bots::fight::tests::a_crouched_bot_aims_from_its_own_eye`,
  `a_chest_behind_cover_is_aimed_over`,
  `the_trigger_waits_for_the_eye_to_settle`). Design choices, not retail
  measurements.
- `gun_offset` (`ClientSim::gun_offset`): the last cmd's shot direction
  less the view it was built from. Down a sight a round leaves along the
  swayed gun, not the view, and from the view the previous cmd left
  (`cod11-combat.md` 15.1); a scope at rest idles up to 0.45 degrees off
  (`adsIdleAmount` 45 times 0.01). The brain turns the view to where the
  gun lands on the aim point, and the trigger tests the gun's line from the
  view it holds now, as a player reads the reticle. Until 2026-10-15 it
  put the view on the target: measured (ours, release, mp_cassino `tdm`,
  6 bots, seeds 1-11 odd, a temporary per-shot dump of the round's line
  against the aim point), scoped shots past 600 units missed it by 10.1
  units on average, 13 of 27 past the 10-unit hit radius the trigger
  allows; with the offset 8.4 on average, none of 38 past it (what is
  left is the skill's own aim error). Kills over seeds 1-23 odd went from
  208 to 254 (`a_scoped_bot_aims_the_swayed_gun`).
- The scope through a rechamber: the brain holds the sight button down
  (`a_scoped_bot_holds_the_sight_through_a_rechamber`). On 1.1 the scope
  stays up; on 1.5 and UO the engine lowers it for the bolt and the held
  button raises it again (`coduo-movement.md` 6), as for a player, so a
  scoped bot shoots about every 1.7 s there. Retail's rule, not the bot's.
- `sd`, only while the level's `g_gametype` is `sd`, read fresh every frame
  because a `map_restart` respawns the zones under new handles:
  - `role`: the bot's `sessionteam` against `game["attackers"]` /
    `game["defenders"]`;
  - `sites`: each zone still standing, its absolute bounds and a standing
    point: the nav graph node inside the bounds (16 units in from the sides)
    nearest the middle, from the largest strongly connected component, so a
    bot anywhere on the main graph can path to it. Cached per bounds for the
    life of the graph;
  - `bomb`: once `level.bombplanted` and while `bombtrigger` exists, its
    origin and the middle of its bounds. `None` again after a defuse or the
    explosion.

## 3. The brain

Goal order: a plant or defuse in progress (use held, or linked), a live
frag, a retreat's cover (bot-combat.md 5), a visible enemy, a health pack for a
hurt bot (bot-combat.md 5), objective travel, then the rest. Use is pressed only at the
objective, since its rising edge also picks up weapons and mounts turrets.

- Sites are dealt out by rank: a bot's place among its team's bots by slot
  (`SdView::rank`), so a team's bots go A, B, A, ... on both sides.
- Attacker before the plant: its site, moved on by one for every failed
  try in a life. Inside the zone (8 units in) it stops, looks 60 degrees up
  and holds use. Held 20 ticks with no link, or 6 s in all, counts as
  failed: it lets go for 10 ticks and goes to the other site.
- The upward look is for the press's rising edge, which also takes the item
  or turret `G_GetActivateEnt` picks (`cod11-items.md` 2.1). INFERRED (from
  `activate_score`'s 128-unit reach and 0.76 cone, about 40 degrees): an
  item lying on the floor within reach sits more than 30 degrees below
  level, so a view 60 up leaves it outside the cone, and a weapon dropped in
  the zone is no longer swapped for the planter's.
- Attacker after the plant: stands 96 to 250 units from the bomb. A body on
  the bomb would block a defender's `isLookingAt`, and the planter starts
  on it.
- Defender before the plant: goes to its site's standing point and holds
  within 250 units of it, looking about.
- An enemy in sight that no round has gone at for 10 s is left out of
  the bot's view for 30 s (`Bot::count_futile`, `Bot::ignores`): two UO
  bots, one holding only an LMG it could not deploy on a stair, the other
  a dry pistol and rockets (which go at no player), stood facing each
  other for twenty minutes of a `bas` round.
- Defender after the plant: only the lead, its team's playing bot nearest
  the bomb (lower slot on a tie, `SdView::lead`), goes for the defuse. The
  rest stand 96 to 250 units off the bomb like the attackers: defenders
  crowding the bomb stood in each other's line from eye to trigger. A dead
  lead hands the defuse to the next nearest on the next frame.
- The lead walks to the bomb, stops within 48 units, turns onto the aim
  point at the normal turn rate, and presses use once the view has sat
  within 1 degree for two ticks (the aim trace is read a frame late,
  `cod11-gsc-object-model.md` 23.1). It holds 10.5 s, or lets go after 20
  ticks with no link and tries again.
- The defuse press's rising edge is `Cmd_Activate_f`'s too, and a weapon
  lying by the bomb (a planter's, dropped where he died) can outscore the
  trigger and swap the held weapon away. INFERRED (from `activate_score`:
  an entity dead on the view scores its distance from the eye): with the
  eye over the bomb, the trigger's middle is nearer than anything lying on
  the floor. So while the end frame's cursor hint names a weapon
  (`BotView::use_takes_weapon`, the hint at or past the protocol's weapon
  base) the lead does not press: it closes in to 16 units of the bomb and
  settles again, and after 5 s of that presses whatever it takes
  (`bots::objective::tests::a_defuser_closes_in_rather_than_take_a_weapon_by_the_bomb`,
  2026-10-18). Not seen in a run yet: in 8 six-bot shoot-on `mp_carentan` S&D
  runs (`ship_stalls`, seeds 1-15 odd, 6000 ticks) no bot killed another, so
  no weapon lay by a bomb. The `bas` plant and defuse press the same key on
  the same edge (`bas.gsc` 3184, 3702: `useButtonPressed` while the
  `trigger_lookat` fires) and keep back the same way, closing in to 16 units
  of the charge's model (section 7.2; since 2026-10-20). In six four-bot
  shooting mp_foy rounds no bot settled on a charge with a weapon hint, so it
  is covered by
  `bots::objective::tests::a_bas_planter_closes_in_rather_than_take_a_weapon_by_the_charge`
  only.
- A death sits out the round. VERIFIED (`maps/MP/gametypes/sd.gsc`
  `Callback_PlayerKilled` 756, `spawnSpectator` at 856; `re.gsc` 838, 973,
  `pak5.pk3`): after the 2 s `wait`, the dead player gets the killcam or a
  spectator spawn, never `spawnPlayer`. So on an `sd` or `re` level a bot held in a crease
  (`bot-navigation.md` section 3, "mp_hurtgen's crease") does not send the
  `kill` it sends elsewhere (`BotView::one_life`): held there it is alive,
  can still shoot what comes into view and keeps its team in the round
  (`bots::walk::tests::a_body_held_in_the_air_asks_for_a_kill`). `bel`
  respawns (`bel.gsc` `Callback_PlayerKilled`, `respawn` at 681-757), so it
  keeps the kill.

VERIFIED (measured, `crates/server/tests/bot_objectives.rs`, 2 bots, shoot
off, seed 7, `mp_carentan`): the attacker plants at tick 733 of the run,
counting the match-start restart; the defender defuses 225 ticks later.
Sweeps over seeds 1, 2 and 7 with shoot off, 4 bots on `mp_carentan` and
`mp_rocket` and 6 on `mp_harbor` and `mp_dawnville`, all planted and
defused, the defuse 221 to 234 ticks after the plant. With 6 shooting bots
on `mp_carentan`, seed 1 planted and defused; seeds 2 and 7 planted and
the round ended with every defender dead. `mp_chateau` and `mp_ship` carry
no `bombzone`, `bombtrigger` or S&D spawn entity (VERIFIED, ents lump
strings), so stock S&D does not run there.

## 4. Retrieval (`re`)

### 4.1 What stock `re.gsc` asks of a player

Line numbers are `maps/MP/gametypes/re.gsc` in `pak5.pk3`.

- VERIFIED (`retrieval`, 1878-1886, and `retrieval_spawn_objective`,
  1922-1979): the objectives are the `script_model` entities with
  targetname `retrieval_objective`, gathered into
  `level.retrieval_objective`. Each one's `trigger` field is the
  `trigger_use` it targets, moved onto one of its `mp_retrieval_objective`
  spots, and its `goal` field the `trigger_multiple` it targets.
- VERIFIED (`retrieval_think`, 1981-2042): the pickup is the `trigger_use`'s
  `trigger` notify, which the use key raises through the aim pick
  (`cod11-gametypes-re-bel.md` 4.2). A player of `game["re_attackers"]`
  takes it, and `other.hasobj[self.objnum]` is set to the objective.
- VERIFIED (`hold_objective`, 2044-2073): a taken objective's trigger goes
  10000 units down (`triggerOff`, 2573-2576) and `re_pickup` is logged.
- INFERRED (`objective_carrier_atgoal_wait`, 2075, branch conditions): the
  delivery is the goal's `trigger` notify with the carrier as `other`; any
  other player's touch is let through and ignored.
- INFERRED (`holduse`, 2434-2534, branch conditions): a carrier holding use
  0.3 s is linked in place, and 2 s drops the objective.
- VERIFIED (`objective_think`, 1888-1911, and the default at 184-185): each
  objective and each goal gets a compass record with no team. With
  `scr_re_showcarrier` "0", the default, a pickup sets the objective's
  record to `game["re_attackers"]` and a drop sets it back to none, so the
  defenders' compass loses it while it is carried. With any other value
  the record stays on both compasses.
- VERIFIED (`hold_objective`, 2062; `retrieval_think`, 1983-1984): the
  record follows the carrier (`objective_onEntity`), and the next
  `retrieval_think` after a drop pins it with `objective_position`, which
  detaches it (`cod11-gametypes-re-bel.md` 7.4). While it is carried the
  record's origin still reads where the objective last lay.
- VERIFIED (`Callback_PlayerKilled`, 853-872, and
  `drop_objective_on_disconnect_or_death`, 2617-2760): a carrier's death
  drops the objective without clearing his `hasobj[objnum]`. Only the
  use-key drop (`drop_objective`, 2302-2308) and the capture (2159-2161)
  clear it. The dead carrier's `hasobj` therefore still names the
  objective while it lies there and after the next attacker takes it.
- VERIFIED (`objective_timeout`, 2422-2432): an objective left lying 60 s
  goes back to its start. VERIFIED (`retrieval_think`, 2021-2037): a
  defender's use only prints a message; defenders cannot return it.
- VERIFIED (measured on ours, `mp_dawnville`): the two goal triggers there
  are 500 by 368 units. A defender standing in one fired it every frame it
  was armed, before the carrier's touch (slot order) could, and the carrier
  stood in the goal for 85 s without delivering. INFERRED (Q3 lineage
  `multi_trigger`): a `trigger_multiple` waiting out its `wait` ignores
  every touch, so the same holds on retail.

### 4.2 The brain

`BotView::re`, filled on an `re` level from `ScriptRuntime::re_objectives`:
the bot's role, each objective's pickup trigger middle while it lies there,
its goal's standing point (`site_stand`, as for a bombzone) with the
distance at which a body is clear of the goal trigger, who carries it, the
carrier's position when the bot's team's compass shows the record, and the
record's own origin (where it last lay).

The carrier is the client the compass record follows (`entNum`), not the
one whose `hasobj` names it. Read off `hasobj`, a carrier who died kept
the objective in the bots' view: while it lay, the defenders guarded the
goal instead of it, and once a teammate with a higher slot took it, that
teammate was not told it carried and stood outside the goal.

- Attacker carrying an objective: walks to its goal and never presses use.
- Attacker otherwise: walks to the nearest objective lying there, stops
  within 48 units, turns onto the trigger's middle, and once the view has
  sat within 1 degree for two ticks taps use for two ticks (under
  `holduse`'s 0.3 s). VERIFIED (measured, `mp_dawnville`): from the side
  the graph led to, the eye's trace to the trigger's middle met the world,
  so each tap that took nothing moves the next try 40 units round the
  objective, eight sides in turn. Since 2026-11-26 the tries go only round
  the sides a standing eye there sees the trigger's middle from, and a
  dropped objective whose middle lies in solid is waited for where it
  comes back (4.2.2).
- Attacker with a teammate carrying: escorts him, holding within 250
  units and closing again when he moves on. Its compass always shows him.
- Attacker with nothing to pick up and no carrier on its compass, and the
  defender nearest the goal with one carried: a ring round its goal from
  just clear of the trigger to 150 units past. The defender nearest the
  goal as the holder was tried 2026-11-17 and not kept (below); since
  2026-11-26 it is the holder again (4.2.1). With team play off it is the
  first by rank.
- An escort within 80 units of the carrier it keeps by walks away from
  him instead of holding (`ESCORT_CLEAR`, `Goal::Away`;
  `bots::objective::tests::an_escort_steps_off_a_carrier_it_stands_on`), so it
  does not stand on his next node (below).
- Other defenders with one carried: at the carrier while the compass shows
  him (`scr_re_showcarrier` set). Under the default they walk to where the
  objective last lay, once per carry: the carrier set out from there for
  the goal, so the walk runs his likely way backwards. Then the goal ring.
- Defender with nothing carried: guards an objective by rank, within 250
  units of its trigger. A dropped objective counts as lying there.
- A dropped objective's clock (2026-11-17). VERIFIED (`re.gsc` 1965-1969:
  `startorigin` is the trigger's spot once the round has placed it; 2422-2432:
  60 s after a drop it goes back there unless taken). The server reads it
  as lying away from the trigger's `startorigin` (`ReObjective::dropped`)
  and counts the 60 s from the first frame it sees it so
  (`Server::bot_re`, `ReObjView::returns`). When a straight run at 190
  units/s to it would outlast the clock, the bot waits where it comes
  back instead: an attacker when it is the only one lying, a defender
  guarding it (`Bot::returns_first`, `outruns`;
  `bots::objective::tests::a_dropped_objective_out_of_reach_of_its_clock_is_awaited_at_its_start`).
  `bot_objectives::a_dropped_retrieval_objective_is_picked_up_again`: four
  bots, shoot off, seed 7, mp_carentan; the first carrier is killed through
  `kill`, the objective drops, the clock reads 60 s less the frames since, and
  the other attacker takes it off the floor 39 ticks later. VERIFIED
  (measured).

VERIFIED (measured, `crates/server/tests/bot_objectives.rs`, 2 bots, shoot
off, seed 7, `mp_carentan`): the attacker picks up at tick 483 and delivers
377 ticks later. The same run on each stock map for 150 s: 10 of 12 pick
up and deliver. On `mp_depot` the attacker never reaches the objective,
which lies on an upper floor at z 148; on `mp_hurtgen` every round ends in
an allied win within 18 s and nothing is picked up.

VERIFIED (measured, 2026-10-07, same run): `mp_hurtgen` now picks up at
tick 1108 and delivers at tick 2275. Its rounds ended because the lone axis
bot wandered into the minefields round its spawn (`MOD_EXPLOSIVE`, killer
`world`), and it wandered because the objective's bunker was not on the
graph (bot-navigation.md, "Spacing", "The flood" and section 3).
`mp_depot` still picked nothing up then. Its documents lie on a crate top
at z 148, and the nearest the graph got was a step 32 units below at
(-1852, -608, 116), across a gap the flood never jumped. VERIFIED (measured,
2026-10-07, `tests/bot_objectives.rs`, same run): with leaps
(bot-navigation.md, "Jumps") the attacker comes to rest on the step, leaps
onto the crate, picks up at tick 814 and delivers 224 ticks later.
VERIFIED (measured 2026-10-12, same test): with the leap's lip read off
the tick's move (bot-navigation.md, "Jumps"), at tick 483 and 272 ticks
later; the two leaps before it that walked off the step are gone.

With 6 shooting bots, `mp_carentan` delivered and `mp_harbor` picked up
twice in 150 s and delivered neither.

The goal holder by distance (tried, not kept) and the clock, against
master b8105567d.
VERIFIED (measured, ours, release, 1.1, `bot_match GAMETYPE=re BOTS=10
TICKS=6000`, mp_brecourt, mp_carentan, mp_chateau, mp_dawnville, mp_pavlov
and mp_rocket, seeds 1 to 8, 48 matches): attackers' rounds 134 of 218
(61.5%) before, 122 of 222 (55.0%) after; captures 117 and 104; carrier
deaths 148 and 167; pickups 358 and 351; kills 1666 and 1691; stalled
47 and 1592. The clock fired on none of seeds 1 to 4 (the holder alone
plays them bit for bit). 1518 of the stalled are one match, mp_carentan
seed 2. VERIFIED (trace, a temporary print every 25 ticks of the
carrier's spot and waypoints and every body within 600 units): from tick
4121 the carrier (slot 4, 39 health) paced between nodes round (446,
1799, 160), upstairs, his next node (480, 1798, 160); his own side's
escort (slot 6, `ObjTarget::Escort`, inside its 250-unit ring and so
holding) stood still at (475, 1805, 160) on it, 30 units off, to the
match's end; no defender came within 600 units. So the holder rule did
not wedge him; it changed the game to one that put the escort on the
stair. The carrier's plans round the escort found no way past (the
followers gave up 22 edges in those 550 ticks, 15 with a body near).

The fix: an escort within 80 units of the carrier it keeps by walks off
(`ESCORT_CLEAR`, `Goal::Away` from him) instead of holding. VERIFIED
(measured, same set, on master 0ec5e3343, whose run matches b8105567d's
count for count):

| Build | att W | def W | captures | carrier deaths | pickups | kills | stalled |
|---|---|---|---|---|---|---|---|
| master | 134 | 84 | 117 | 148 | 358 | 1666 | 47 |
| holder and clock | 122 | 100 | 104 | 167 | 351 | 1691 | 1592 |
| escort step-off alone | 134 | 80 | 131 | 124 | 334 | 1628 | 72 |
| holder, clock and step-off | 137 | 79 | 121 | 142 | 347 | 1657 | 140 |
| clock and step-off (shipped) | 134 | 80 | 131 | 124 | 334 | 1628 | 72 |

- mp_carentan seed 2 with the step-off: the round the carrier was held
  in ends at tick 4331, 0 stalled.
- The last row's stalled are three matches: mp_rocket seeds 3 (64) and
  6 (73) and mp_chateau seed 7 (3). Both mp_rocket ones are bots round
  the objective's room, (9700 to 10240, 5700 to 6100, 160), where the
  step-off alone stalls 39 (seed 5), the holder alone 11 (seed 6) and the
  flank parts of 9.1 479; master's eight seeds never stall there. Not
  traced (bot-navigation.md, "Open stalls, 2026-11-17"). Traced
  2026-11-26: 4.2.1.
- Shipped: the step-off and the clock, without the holder by distance.
  The holder adds 68 stalled bot-ticks over the step-off alone (140
  against 72) for no clear gain (rounds 137-79 against 134-80, captures
  121 against 131, carrier deaths 142 against 124): it was reverted.
  The shipped row plays the step-off alone's matches bit for bit (the
  clock fired on none of the 48); its stalled are mp_rocket seed 5 (39,
  the room above), mp_brecourt seeds 7 (17) and 3 (2), mp_carentan seed 5
  (7) and mp_pavlov seed 7 (7).

VERIFIED (measured, ours, 2026-10-08, release, 6 shooting bots, seeds 3
to 6, 200 s per run, the carrier read off the compass record and the
escort and chase above, against the same runs on the code before them):
`mp_carentan` picked up 17 times and delivered 9 (before: 24 and 1);
`mp_dawnville` 19 and 0 (23 and 0), `mp_harbor` 4 and 0 (4 and 0),
`mp_brecourt` 10 and 0 (10 and 0). Kills were 55 to 66 per map in both.
On the three maps that never deliver the carrier dies on the way; the
rounds end on eliminations.

### 4.2.1 mp_rocket's document room, 2026-11-26

The stalls round (9900, 5800, 160) on mp_rocket `re` (4.2, 9.1) are the
documents' room: a room about x 9872 to 10048, y 5800 to 5912, floor at
160, the documents at (9875, 5791, 193) by its south wall, its south
door a gap where a standing box's middle fits only at x 9960 to 9968,
y 5744 to 5792. VERIFIED (a standing-box trace grid at 8-unit steps over
the built graph, temporary `nav_build` dump, master 35f10513c). Measured
first: `bot_match GAMETYPE=re BOTS=10 TICKS=6000 MAPS=mp_rocket`, seeds
1 to 48, master: 273 stalled bot-ticks, 9 of 48 matches, seed 10 the
most (88). VERIFIED (measured, ours, release). Traced with a temporary
print of each bot's target, goal, post and plan every 5 to 20 ticks:

- Seed 21, ticks 3891 to 4130. The defender in slot 7 crouched on its
  guard post at (9984, 5808, 160), the room's mouth behind the door
  ([`posts::assign`]'s pick). Slot 1, leaving for a post outside, pressed
  between him and the south wall for 10 s and its follower gave up 8
  edges: the wall keeps a box's middle at y 5800 or more, the crouched
  guard's box keeps it at 5795.6 or less, so no box passes him on that
  side, and past his other side the door's gap is under his box too.
  VERIFIED (the trace).
- Seed 104, ticks 3740 to 4160. The rank-0 defender on its post at
  (10081.6, 6048.0, 160), in a corridor north-east of the room; another
  defender bound west paced beside him for 20 s. VERIFIED (the trace).
- Seed 10, ticks 4800 to 5100. A defender's post moved within 128
  units of the node the sweep's plan had ended at, (9889, 5856, 160); the
  follower keeps a destination node within `RETARGET` of a moved point
  and took the parked plan up, then walked at the post (9792, 5900, 160),
  106 units off across the room's west wall, for 10 s, until the post
  moved again. VERIFIED (the trace).
- Seed 8, ticks 1920 to 2200. A defender in the room failed the door's
  edge twice with a teammate coming in through it; both edges went dead
  (`Follower::avoid_edge`), no plan left the room without them, and the
  follower rested for 10 s. VERIFIED (the trace).

The fix (`posts::closes_way`): no post, round an objective
(`posts::survey`) or out on its ways in (`posts::outer`), stands where a
body closes a way. The graph's edges a passing box's middle cannot run
along past a standing box there (flat, a 60-unit square round it, within
a standing height) are taken out; if their
far ends do not all reach the first of them in 12 hops (`DETOUR_HOPS`)
without those edges, the node is passed over. A corridor one node wide
closes, one three nodes wide does not, and a one-node door between two
rooms closes at the door and beside it
(`bots::posts::tests::a_body_in_a_narrow_way_closes_it`,
`no_post_stands_in_a_door`; `outposts_hold_the_ways_in_apart` now runs on
corridors three nodes wide). It applies to every game's posts.

VERIFIED (measured, ours, release, master 35f10513c against the branch,
`bot_match GAMETYPE=re BOTS=10 TICKS=6000`). Wins are by team, not side:
the attackers are allies but on mp_dawnville.

| Set | Build | stalled | captures | pickups | carrier deaths | allies W | axis W | kills |
|---|---|---|---|---|---|---|---|---|
| mp_rocket, seeds 1-144 | master | 936 | 76 | 446 | 174 | 264 | 109 | 3123 |
| mp_rocket, seeds 1-144 | door rule | 41 | 60 | 410 | 153 | 247 | 137 | 3268 |
| six maps, seeds 1-24 | master | 419 | 286 | 842 | 345 | 405 | 246 | 4854 |
| six maps, seeds 1-24 | door rule | 321 | 293 | 857 | 347 | 396 | 247 | 4919 |
| six maps, seeds 1-24 | door rule, holder by distance | 52 | 305 | 816 | 302 | 414 | 234 | 4826 |

The six maps are 4.2's (mp_brecourt, mp_carentan, mp_chateau,
mp_dawnville, mp_pavlov, mp_rocket). The door rule's 321 are one match,
mp_pavlov seed 6 (315), below.

- VERIFIED (the table): on mp_rocket the room's stalls go (936 to 41,
  none in the room; 144 matches). The defenders win more of its rounds
  (109 to 137) and the attackers carry less out (captures 76 to 60).
  INFERRED: guards that held the door had kept their own side in.
- VERIFIED (the table): over the six maps captures and pickups hold
  (286 to 293, 842 to 857).
- The goal holder by distance (4.2, dropped 2026-11-17 for the stalls
  it added there) was tried again on the door rule: stalls 321 to 52,
  captures 293 to 305, carrier deaths 347 to 302, pickups 857 to 816.
  VERIFIED (the table). Kept: with team play on, the playing defender
  nearest a carried objective's goal holds it (`ReView::holds_goal`,
  `Server::deal`); with it off, the first by rank.
- `sd` on mp_brecourt, mp_carentan, mp_chateau, mp_dawnville, mp_depot,
  mp_harbor, mp_hurtgen, mp_pavlov, mp_powcamp and mp_railyard, 10 bots, 12000 ticks, seeds 1 to 4: plants 272 to 286,
  defuses 79 to 92, stalled 735 to 549, rounds 266 to 282. VERIFIED
  (measured, ours, release).
- United Offensive, 10 bots, 6000 ticks, mp_arnhem, mp_berlin,
  mp_cassino and mp_sicily: `ctf` seeds 1 to 24 flags taken 126 to 127,
  captured 15 to 23, returned 68 to 69, stalled 6674 to 2751; `dom` seeds
  1 to 12 flags captured 730 to 766, levels ended 15 and 15, stalled
  4277 to 4869. VERIFIED (measured, ours, release).
- CoD4 1.7 `sd`, `GAME=cod4 BOTS=10`, mp_crash, mp_backlot, mp_strike
  and mp_crossfire, seeds 1 to 8: plants 87 to 104, defuses 26 to 35,
  stalled 197 to 192, kills 1064 to 1062. CoD2 1.3 `sd`, `GAME=cod2
  BOTS=10`, mp_toujane, mp_carentan, mp_burgundy and mp_dawnville, seeds
  1 to 8: plants 136 to 126, defuses 65 to 68, stalled 2 to 50 (one
  match, mp_toujane seed 7, a bot held up by a teammate), kills 1316 to
  1292. VERIFIED (measured, ours, release). Rerun 2026-11-26 on master
  fa9faa6ac, `GAME=cod2 GAMETYPE=sd BOTS=10 MAPS=mp_toujane`: seed 7
  stalls 0, and seeds 1 to 32 stall 39 in three matches (seed 4 23, 16
  14, 27 2). Traced every other tick, seed 4's bot paced a 150-unit circle
  at (1119 to 1166, 2544 to 2632, 46) at up to 150 units/s with no
  teammate within 160, and seed 16's walked off south-west at 140 units/s
  past a still teammate 31 to 69 off: no body held either. VERIFIED (the
  runs, a temporary `STALLS` print every other tick). Nothing to fix there;
  INFERRED that a merge since moved seed 7's match off the queue.

Tried on the way, not kept. VERIFIED (measured, ours, release, mp_rocket
seeds 1 to 144 unless named, stalled bot-ticks):

| Variant | stalled |
|---|---|
| master | 936 (273 on seeds 1-48) |
| a walked-out plan whose node is not the point's nearest plans again to it (seed 10's wall) | 894 (417 on 1-48) |
| a start its dead edges pen in (under 64 nodes reached) plans through them (seed 8's rest) | 971 |
| both | 623 |
| a body whose box touches the bot's counts as in its way (`Follower::bodies_in_way`), seeds 1-48 | 1111 |

- The arrival replan and the pen moved the stalls between seeds more
  than they cut them; the touching rule planned round guards it only
  brushed. INFERRED (the per-seed counts).
- A retrieval pickup's side moved on after 3 s (60 ticks) with the body
  no 16 units nearer it, on the door rule, six maps seeds 1 to 8:
  stalled 319 to 268, pickups 286 to 262, captures 98 to 90. VERIFIED
  (measured, ours, release). Not kept. It was aimed at mp_pavlov seed 6
  (315 stalled on the door rule): an attacker walked out its plan at
  (-9337, 10016, 160) and walked at the pickup's side (-9360, 9985, 162)
  into a wall for the rest of the round; the tap that moves the side
  never came. VERIFIED (the trace). Traced 2026-11-26: 4.2.2.
- Left: mp_rocket's upper floor at (9100 to 9240, 5900 to 6160, 338 to
  371), a climb toward a node 33 up (wp (9217, 5904, 371)) that bots
  pace below, 3 to 8 windows in 144 matches on every build above.
  VERIFIED (measured). Traced 2026-11-26: bot-navigation.md 3.16.

### 4.2.2 A dropped objective the use key cannot reach, 2026-11-26

4.2.1's mp_pavlov seed 6 stall no longer came up on master fa9faa6ac; the
same spot did on other seeds. VERIFIED (measured, ours, release,
`bot_match GAMETYPE=re BOTS=10 TICKS=6000 MAPS=mp_pavlov`, seeds 1 to 48):
986 stalled bot-ticks, seeds 11 (635), 21 (160) and 36 (191), every window
at (-9340 to -9190, 10000 to 10140, 110 to 160). Traced on seed 11 with a
temporary print of each attacker's target, goal, `pick` and walked-out
point every tick there, and point traces through a temporary `nav_build`
dump. VERIFIED (the trace and the traces):

- A carrier died and dropped the objective with its pickup trigger's
  middle at (-9397.97, 9983.69, 162.13), in the open, 0.19 units south of
  a wall 8 thick (faces at y 9983.875 and 9992.125), with another wall at
  x -9360.125 to the east, the floor at 160.125 and a ceiling at 253.875.
- Three attackers walked up from the north and tapped from (-9395, 10018),
  (-9399, 10007) and (-9425, 10000): every tap took nothing. The eye's
  trace from (-9399, 10007, 220) to the middle meets the wall at
  (-9398.35, 9992.125, 182.55), and the use key's pick traces from the
  muzzle to the trigger's middle and skips a candidate the world blocks
  (`G_GetActivateEnt` 0x4f503..0x4f52e, cod11-items.md 2.1;
  `item::activate_ent`).
- Each failed tap moves the try to the next side. The first, 40 east at
  (-9357.97, 9983.69), lies past the east wall: the graph's node nearest it
  is node 27 at (-9337, 10016, 160), in the room east, and each attacker
  walked out its plan there and pressed into the corner at (-9336, 10007)
  for the rest of the objective's 60 s. No tap came to move the side on.
- Seeds 21 and 36 are a drop at the same wall whose middle lies inside a
  brush. `getPlant` starts its traces 10 over the feet and 11 ahead
  (`maps/MP/_utility.gsc` 182-222), so a carrier who died facing the wall
  drops the objective into it. VERIFIED (the runs below: with only the
  buried rule on, those two matches alone moved). INFERRED (the script)
  that a `bulletTrace` started in solid ends there.

The fix, on the server's `re` view (`Server::bot_re`, `pickup_reach`):

- `ReObjView::buried`: the trigger's middle is inside solid or glass.
  Every pick's trace to it ends on the world, so nobody takes it before
  `objective_timeout` sends it back. Attackers and defenders both wait
  where it comes back, as for one the run cannot reach before its clock
  (`bots::objective::tests::a_buried_objective_is_awaited_at_its_start`).
- `ReObjView::sides`: of the nine tries (the middle and the eight sides
  40 off it, `objective::pickup_side`), those whose point the middle
  reaches at its own height and whose standing eye (60 over the floor
  under the point) reaches the middle, by the pick's mask, and since
  4.2.5 under which a standing box fits. The taps go
  round those alone; with none, round all nine as before
  (`server::bot_world::tests::a_pickup_is_seen_from_the_sides_on_its_side_of_a_wall`,
  `bots::objective::tests::the_taps_go_round_the_sides_that_see_the_pickup`).

VERIFIED (measured, ours, release, master fa9faa6ac against the branch,
same settings; wins by team):

| Set | Build | stalled | captures | pickups | carrier deaths | allies W | axis W | kills |
|---|---|---|---|---|---|---|---|---|
| mp_pavlov, seeds 1-48 | master | 986 | 86 | 391 | 231 | 151 | 119 | 2041 |
| mp_pavlov, seeds 1-48 | buried and sides | 0 | 89 | 393 | 234 | 151 | 120 | 2054 |
| mp_carentan, seeds 1-48 | master | 117 | 134 | 456 | 123 | 226 | 36 | 1970 |
| mp_carentan, seeds 1-48 | buried and sides | 117 | 134 | 456 | 123 | 226 | 36 | 1970 |
| mp_rocket, seeds 1-144 | master | 88 | 37 | 463 | 178 | 277 | 108 | 3344 |
| mp_rocket, seeds 1-144 | buried and sides | 88 | 35 | 469 | 183 | 277 | 109 | 3358 |

- mp_carentan's 48 matches came out byte for byte; 16 of mp_rocket's 144
  moved, with its stalls where they were (4.2.1's room and
  bot-navigation.md 3.16's climb). VERIFIED (the runs).
- The buried rule alone: stalled 635 (seed 11's, untouched), captures 86,
  pickups 391. VERIFIED (measured).
- Tried, not kept: a side the follower walked out its plan to and came no
  16 units nearer in 3 s passed for the next (4.2.1's tried rule, on a
  walked-out plan only). Over the buried rule alone it took seed 11 from
  635 to 163; with the sides on as well the 48 matches came out byte for
  byte as without it. VERIFIED (measured).

### 4.2.3 A plan round a guard that starts under him, 2026-11-27

mp_rocket's seeds 1 to 48 on master fd4cae5a1 stall 40 bot-ticks, all
seed 33's bot 5 at (9469 to 9612, 5835 to 5901, 174 to 208). VERIFIED
(measured, ours, release, `bot_match GAMETYPE=re BOTS=10 TICKS=6000
MAPS=mp_rocket STALLS=1`). The spot is a ramp corridor west of the
documents' room, rising from (9650, 5859, 164) to (9455, 5856, 208),
with two rows of graph nodes at y 5856 and 5901 joined by plain level
edges. VERIFIED (a temporary `nav_build` dump of the nodes and edges).
Traced with a temporary per-tick print of the follower's waypoint,
path, avoided edges and shunned nodes:

- Bot 5, a defender bound for its post on the upper floor at (9121,
  6143, 338), runs up the corridor. Slot 7, a teammate, holds its post at
  the top, (9454, 5856, 208), standing at (9458.2, 5863.2, 208.1) on node
  5758. Bot 5 runs into him at tick 3050 (184 units/s to 43). VERIFIED
  (the trace).
- At tick 3053 `Follower::bodies_in_way` shuns node 5758 and drops the
  plan. The new plan starts at `NavGraph::walkable_start` (the shun sets
  `fell`), whose score, flat distance plus four times the height, puts
  5758 first (31 against 63 for node 5162, 9 units down the ramp), and
  whose walk there reads no bodies. The search never keeps off its
  start, so the plan is 5758, 6360 and on, through the guard. VERIFIED
  (the trace).
- `stand_aside` gives way only to an oncoming body; the guard stands.
  From tick 3074 bot 5 stands pressed on him until `pressed_yield` steps
  it back at 3082; it runs back down, the follower gives an edge up
  (tick 3110) and plans the same way again, four times to tick 3340.
  VERIFIED (the trace).
- Not 4.2.1's door: `posts::closes_way` reads false on every corridor
  node but its west end, (9360, 5856, 208). A box's middle passes the
  guard on the row at y 5901 (node 6359 at (9463, 5901, 208)). VERIFIED
  (the dump with `closes_way` per node). No mover, clip or link is
  involved. INFERRED (the trace: the only body near is the guard, and
  the edges round him are plain).

Tried, not kept: a plan round still bodies in the way starts at no node
within a step of the bot's height that they stand over, nor at one whose
leg from the bot comes nearer one than two half-widths and than the bot
now stands (`NavGraph::walkable_start` taking only the nodes such a test
passes, all of them when it passes none). A unit test on a corridor two
nodes wide held it, and seed 33 stalled 0 (the match moves from tick 3001
on). VERIFIED (measured, ours, release). It failed
`bots::a_bot_backing_onto_a_climber_climbs_back_onto_the_crows_nest`
from y 56: the bot on mp_ship's crow's nest plate at (4977, 36, 1219)
shunned the climber just off the rungs at (4959, 60, 1219) and planned
from (4993, 35, 1219) instead of the node under him; within four ticks
the climber left the plate through the hatch and died of the fall.
VERIFIED (the gate, a temporary print of each plan with a shun). Without
the rule the gate passes. VERIFIED (the gate). INFERRED: a plan through
the body is what sets `shun_through`, which `stand_aside` reads, so the
rule takes the give way from a body met at a ladder's head. Left open; a
rule kept off any ladder's ends would keep the head's give way.

Kept 2026-11-28 with that rule (`Follower::starts_clear`): the start keeps
off still bodies only while neither the bot nor any body it plans round
stands within `LADDER_NEAR` (96) across of a ladder's box, between a
standing height under its foot and one over its head. The crow's nest
gate passes from all five starts (the bot on the plate at (4977, 36,
1219), the rungs on the face at x 4975, y 59 to 69), and so does
`bots::bots_meeting_head_on_at_a_ladder_take_turns`. VERIFIED (the
gates). `nav::follower::yields::tests::a_plan_round_a_body_does_not_start_under_him`
holds it on a corridor two nodes wide. Seed 33 stalls 0 with the rule on
9.1.1's build without the `re` parts, against 40 on master fd4cae5a1.
VERIFIED (measured, ours, release, `bot_match GAMETYPE=re BOTS=10
TICKS=6000 MAPS=mp_rocket`). On master 53a030b6f, parts on, seed 33 stalls
0 with or without it: the parts move the match. VERIFIED (measured). The
six maps: 9.1.1.

On the tried rule's runs (9.1.1's six maps, seeds 1 to 48):

- mp_rocket seed 46: a defender's goal flips every 15 to 45 ticks
  between sweeping where the documents lay, (9873, 5793, 192), and its
  post at (8163, 143, 250), 36 stalled bot-ticks. VERIFIED (the trace).
  INFERRED (the code): `Server::deal` hands `ReView::holds_goal` to the
  defender nearest the goal each tick with no margin, and two about as
  far off trade it. Fixed 2026-11-28, below.
- mp_brecourt seed 10, 166: bot 0 paces (618 to 626, 190 to 229, 33 to
  35) under the edge from (624, 192, 33) to (580, 240, 75), with no body
  near and no shun, and its follower gives no edge up while its point
  goal moves every tick. VERIFIED (the trace). INFERRED: a carrier it
  chases. Traced and fixed 2026-11-28: 4.2.4.

The goal's holder, 2026-11-28 (`bots::team::goal_holder`, read by
`Server::deal` with last tick's holders in `BotDriver::re_holders`): the
playing defender nearest a carried objective's goal takes the hold, and
keeps it until another stands `team::HOLD_MARGIN` (512) nearer, or until
it is down or out of play
(`bots::team::tests::the_goal_holder_keeps_the_hold_inside_the_margin`).
Traced first on 9.1.1's build without the `re` parts, the start rule on,
with a temporary print of the holders and each defender's distance to
the goal every tick: from tick 3613 to 3837 defenders 5 and 7 stood 6345
to 6503 from the goal, within 10 of each other on 140 of the 225 ticks
and never more than 151 apart, and the hold went between them 42 times,
as often as every other tick. Bot 5 stalled at
(9783, 5802, 160), 10 stalled bot-ticks. With the margin seed 46 stalls
0. VERIFIED (the trace; measured, ours, release, `bot_match GAMETYPE=re
BOTS=10 TICKS=6000 MAPS=mp_rocket`).

### 4.2.4 A chase planned again from its edge's foot, 2026-11-28

4.2.3's mp_brecourt seed 10 came back on 9.1.1's build without the `re`
parts, with 4.2.3's start rule: 166 stalled bot-ticks, bot 0 at (616 to
626, 189 to 229, 33 to 35) from about tick 2440. VERIFIED (measured,
ours, release, `bot_match GAMETYPE=re BOTS=10 TICKS=6000
MAPS=mp_brecourt STALLS=1`). Traced with a temporary per-tick print of
the follower's plan, next node, `idle`, `best`, destination and parked
plan. VERIFIED (the trace):

- The goal is a point running west at about 190 units/s, from (-95, 812)
  at the follower's tick 2460 to (-2196, 1045) at 2698. INFERRED: a
  carrier.
- The plan runs node 894 at (624.1, 192.5, 33.1), node 1893 at (579.9,
  239.6, 75.1), 42 up, and on. From 894 the bot heads for 1893, runs
  from (616, 191) to (626, 229) and stops there; its best distance to
  1893 falls from 104 to 88.
- Every 16 ticks (the follower's 2463, 2479, ...) the goal's node moves
  more than `RETARGET` (128) off the plan's destination. The follower
  parks the plan, under way on 894 to 1893, and plans again from the node
  nearest the bot, 894: the new plan is 894, 1893 and on, from its first node,
  with `best` and `idle` reset. The bot walks back to 894 and sets off up
  the edge afresh. `idle` reaches 3 before the next plan, never
  `STUCK_TICKS` (40), so the edge is never given up. No body is near and
  nothing is shunned.

The fix (`Follower::waypoint`): a new plan whose first two nodes are the
edge the plan parked within `PARK_TICKS` was under way on starts on that
edge, with that plan's `best` and `idle`
(`nav::follower::tests::a_plan_for_a_moved_goal_goes_on_along_the_edge_under_way`).
Seed 10 on the same build with it stalls 0. VERIFIED (measured, ours,
release). INFERRED: the fix moves every chase, so the match moves from
the first replan on as well; the six maps: 9.1.1.

### 4.2.5 A pickup side no body stands on, 2026-11-28

On master 3700b7168 the six maps of 9.1.1, seeds 1 to 48, stall 1180
bot-ticks, 1010 of them on mp_pavlov, seeds 26 (760) and 15 (183) at
(-9337 to -9160, 10007 to 10134, 106 to 160): 4.2.2's spot. VERIFIED
(measured, ours, release, `bot_match GAMETYPE=re BOTS=10 TICKS=6000
STALLS=1`). Traced on seed 26 with a temporary per-tick print of each
attacker's target, `pick` and the objective's `sides`, and point and box
traces of the collision round the drop through a temporary test. VERIFIED
(the trace and the traces):

- The objective lies dropped with its trigger's middle at (-9400.57,
  9983.55, 162.13), on a strip of floor at 160 about 8 deep between a sill
  to the north (its face at y 9983.875, its top between 182 and 190) and a
  drop to 34 to the south. The wall 4.2.2 names at x -9360.125 stands to
  the east.
- `sides` reads 0, 1 and 5: the middle, east (-9360.57, 9983.55) and west
  (-9440.57, 9983.55). The sides to the south stand over the drop, their
  eye 126 lower; those to the north are past the sill.
- A standing box fits on the floor under the west side, not under the
  east one: 0.44 from the east wall and 0.33 from the sill.
- Attackers on `pick` 1 take the second seen side, the east one. The
  graph's node nearest it is node 27 at (-9337, 10016, 160), past the
  wall; three attackers walked out their plans there and pressed into the
  corner at (-9336.9, 10007.1) for the objective's 60 s. A side is tapped
  from within 16 of it, so no tap came to move `pick` on. CoD1's bots do
  not give up a point they walked out to (`Bot::track_reach` runs on CoD4
  alone).

The fix (`pickup_reach`): a side but the middle counts as seen only where
a standing box (`HALF_WIDTH`, `HEIGHT_STAND`) fits on the floor under it.
The middle is tapped from anywhere within 48, so it needs none. Here the
sides go to 0 and 5
(`server::bot_world::tests::a_pickup_is_seen_from_the_sides_on_its_side_of_a_wall`,
whose wall-hugging east and west sides now drop out).

VERIFIED (measured, ours, release, the same knobs, master 3700b7168 and
the fix, each with a control: the same build with each bot's start hold
drawn off another constant, as 9.1.1). Wins by team:

| Build | stalled | captures | pickups | carrier deaths | allies W | axis W | kills |
|---|---|---|---|---|---|---|---|
| master | 1180 | 622 | 2128 | 947 | 891 | 441 | 10260 |
| master, holds redrawn | 448 | 626 | 2132 | 943 | 915 | 425 | 10258 |
| sides stood on | 237 | 624 | 2134 | 951 | 891 | 441 | 10273 |
| sides stood on, holds redrawn | 448 | 622 | 2130 | 946 | 915 | 425 | 10263 |

- VERIFIED (the runs): the fix moves three of master's 288 matches,
  mp_pavlov seeds 15 and 26 (both to 0 stalled) and mp_brecourt seed 39,
  and three of the control's, none of whose stalls move. mp_pavlov goes
  from 1010 to 67.
- The control reads 732 under master. Most of that is the two mp_pavlov
  matches, which the redrawn holds do not reach. INFERRED (the per-match
  counts).

### 4.2.6 A guard pins a teammate in a nook, 2026-11-28

9.1.1's mp_dawnville spot at (335 to 466, -16210 to -16032, 2 to 30)
stalls on 4.2.5's build too: seed 35 93 bot-ticks, its control seeds 1
(122) and 37 (112). VERIFIED (measured, the runs of 4.2.5). Traced on
seed 35 with a temporary per-tick print of the follower (plan, start,
shunned nodes and bodies) and of each bot's cmd near the spot, and box
traces through a temporary test. VERIFIED (the trace and the traces):

- The spot is a nook at the foot of a stair: the stair runs north up
  from about y -16058 to the floor at 30, a wall closes the nook's west
  at x 320.125 and a block its south, its north face at y -16103.875.
- Slot 2, a defender, came down the stair hugging the wall into the nook
  and stopped at (335.13, -16088.875, 4.88), against the wall and the
  block. A teammate held its post crouched at (364.77, -16083.47, 4.68),
  30.12 off. The two capsules (30 summed) clear by 0.12, but a box sweep
  from slot 2 with the guard in the world hits the guard on every way
  but west and south, where the wall and the block stand: a body's
  middle keeps x 335.125 or more off the wall and 334.77 or less past
  the guard at his y. No move frees it.
- Slot 2's follower shuns the guard's node 723 and node 1045 under
  itself (`Follower::bodies_in_way`). 4.2.3's start rule keeps the plan
  off both, `NavGraph::walkable_start` finds no walk to the one node
  left near, node 1051 at (336.1, -16135.1, 5.9) past the block, and
  starts there anyway: slot 2 presses at it for 40 ticks a plan. Every
  plan from 1045, when the shun runs out, runs into the guard again.
- The guard never moves. CoD1's bots have no give way: `give_way` reads
  only the block `mates_in_way` sets, which runs on CoD2 and CoD4
  (`PARTS_MATES`).

The fix (`driver::give_way_among`): on CoD1 (`SHUNS_BODIES`) a still bot
gives way to a teammate within `GIVE_WAY_REACH` (96) held up under
`HELD_UP_SPEED` (60) whose follower shuns the node nearest it
(`Follower::shuns`), stepping `GIVE_WAY_STEP` (64) on, away from him, as
CoD2's and CoD4's guards do for 12.7
(`bots::driver::tests::a_still_bot_gives_way_to_a_teammate_shunning_its_node`).
Neither may stand by a ladder (`NavGraph::by_ladder`, 4.2.3's rule):
without that `bots::a_bot_backing_onto_a_climber_climbs_back_onto_the_crows_nest`
failed from y 71, a bot dying on mp_ship's crow's nest. VERIFIED (the
gate, with and without the give way). The ladder rule moves none of the
288 matches below. VERIFIED (the runs).

VERIFIED (measured, ours, release, master 3700b7168 with 4.2.5, against
the same with the fix; six maps seeds 1 to 48, the knobs of 4.2.5, each
with its control). Wins by team:

| Build | stalled | captures | pickups | carrier deaths | allies W | axis W | kills |
|---|---|---|---|---|---|---|---|
| 4.2.5 | 237 | 624 | 2134 | 951 | 891 | 441 | 10273 |
| 4.2.5, holds redrawn | 448 | 622 | 2130 | 946 | 915 | 425 | 10263 |
| give way | 211 | 613 | 2109 | 954 | 883 | 457 | 10228 |
| give way, holds redrawn | 571 | 601 | 2102 | 929 | 899 | 457 | 10330 |

- VERIFIED (the runs): mp_dawnville stalls 0 on both give way rows,
  against 93 and 234 without it. The totals stay inside the controls'
  spread (211 against 571).
- VERIFIED (the runs): pickups fall 25 and 28, captures 11 and 21, and
  the axis win 16 and 32 more rounds, most of them on mp_rocket (axis 34
  and 37 to 44 and 44, allies 89 and 88 to 82 and 86). INFERRED: about
  1340 rounds a row put one standard error on a win count near 17, so
  the shift is one to two of them; not settled.
- VERIFIED (the runs, `STALLS=1`): the control's mp_rocket 241 is seed
  13 (205), a bot at (9499, 1955, 280) pressing at node 10281 13.5 units
  north up the slope, and seed 23 (36) on bot-navigation.md 3.16's upper
  floor. Traced on seed 13 with a print of each give way: 26 in the
  match, none by or for that bot. Left open.

Tried, not kept: `walkable_start` scoring the nodes `keep` passes only
while a walk or a jump arrives at one of them, else all of them, so no
start lies a wall away. With it seed 35's plans start at node 1045 under
the bot, which stays pinned (89 stalled). VERIFIED (the trace; measured,
the same set): stalled 218 and 583 on 4.2.5 with it and its control, 151
and 571 with the give way as well; it moves one control match on the
give way build. No count moves past the controls.

### 4.2.7 A far guard's outpost swaps sides of a door every tick, 2026-11-28

bot-navigation.md 3.13's mp_carentan door (y 1776 to 1784) stalls 57
bot-ticks on seed 36 of 4.2.6's build. VERIFIED (measured, the runs of
4.2.6). Traced on that seed with a temporary per-tick print of the bot's
goal and what `Bot::goal` reads (give way, lane, guard post, heal,
enemy), of its follower, and of `driver::deal_far`'s guards, near one,
pulls and each guard's `posts::Held`. VERIFIED (the trace):

- Bot 9, an axis guard holding far round (362, 2106, 195), is dealt an
  outpost that swaps each tick between (547.6, 1856.1, 8.1), north of
  the door, and (447.9, 1571.5, 0.1), south of it; its `Held::turn`
  counts up by one a tick (212, 213, 214, ...). Its goal follows, the
  follower parks one plan and takes up the other, and the waypoint
  swaps sides of the door each tick: 3.13's still yaw and the 18
  units/s creep.
- Bot 7, earlier in slot order, holds the outpost (582.4, 1728.0, 160.1)
  over the door. Bot 9's two posts stand 201 and 262 off it, inside
  `OUT_SPREAD` (400). `posts::assign_by` deals bot 9 the best post
  `OUT_SPREAD * 0.5` (200) off and 64 off its last. The next tick its
  keep test reads the rules' first spread (400), drops the post, and the
  pick, passing over the post just held, takes the other, which clears
  200 too.

The fix (`posts::Held::spread`): a post is kept while the teammates
dealt before it stand the spread it was dealt at off, not the first.
A post dealt at a looser spread (`OUTER`'s 200 or any, `INNER`'s
shared one) is kept until its spell ends or a teammate comes nearer
than that (`bots::posts::tests::a_guard_sharing_a_post_keeps_it`: a
fourth guard on `INNER`'s row, which before the fix moved off its
shared post on the next tick). Seed 36 stalls 0. VERIFIED (the test,
the run).

VERIFIED (measured, ours, release, `bot_match GAMETYPE=re BOTS=10
TICKS=6000 STALLS=1`, 9.1.1's six maps, seeds 1 to 192, 1152 matches a
row; master ad956a78a and the fix, each with a control, its start
holds drawn off `0x2545_f491_4f6c_dd1d`, the constant 4.2.5's and
4.2.6's controls used). Wins by team. The last row is one standard
error of a row's total, from the spread of the per-match counts:

| Build | stalled | captures | pickups | carrier deaths | allies W | axis W | kills |
|---|---|---|---|---|---|---|---|
| master | 1047 | 2475 | 8369 | 3733 | 3456 | 1851 | 40937 |
| master, holds redrawn | 1036 | 2454 | 8368 | 3725 | 3467 | 1870 | 41017 |
| fix | 526 | 2510 | 8370 | 3689 | 3493 | 1836 | 41000 |
| fix, holds redrawn | 501 | 2512 | 8347 | 3661 | 3468 | 1859 | 40893 |
| one standard error | 140 to 290 | 57 | 90 | | 48 | 48 | |

- VERIFIED (the runs): seeds 1 to 48 of master read 4.2.6's give way
  row match for match. The fix moves only mp_carentan, mp_pavlov and
  mp_rocket matches; mp_brecourt, mp_chateau and mp_dawnville read the
  same to the count.
- VERIFIED (the runs, `STALLS=1`): mp_carentan stalls 489 on master,
  25 matches (seed 36 57, seeds 92 and 156 94 each; 27 of the 30
  windows begin within 150 of the door, on the 8 floor between it and
  (445, 1690)), and 23 with the fix, one match: seed 87, bot 0 at
  (1142, 1546, -8), another spot, not traced; it stalls 0 on master
  1fe7b3b7c (bot-navigation.md 3.13.13). Master's control stalls
  342 there in 16 matches, the fix's 0.
- VERIFIED (the table): the stall totals fall from 1047 and 1036 to 526
  and 501, where each build's two rows read 11 and 25 apart. Captures,
  pickups and wins move under one standard error.

### 4.2.8 The give way measured longer, 2026-11-28

4.2.6 left open whether its give way costs the attackers: on 288
matches pickups fell 25 and 28, captures 11 and 21, and the axis won 16
and 32 more rounds. Measured again on 4.2.7's fix with the give way and
without it (`give_way_among`'s shun test off), seeds 1 to 192, the knobs
of 4.2.7. VERIFIED (measured, ours, release). Wins by side: the
attackers are allies but on mp_dawnville:

| Build | stalled | captures | pickups | carrier deaths | att W | def W |
|---|---|---|---|---|---|---|
| 4.2.7, no give way | 1153 | 2516 | 8361 | 3673 | 3056 | 2243 |
| 4.2.7 | 526 | 2510 | 8370 | 3689 | 3058 | 2271 |

- VERIFIED (the runs): without it mp_dawnville stalls 587 in seven
  matches (seeds 35, 60, 89, 127, 150, 170, 192, each 40 to 127), each
  window starting in 4.2.6's nook at (335 to 347, -16089 to -16071);
  with it 0. Captures move by 6, pickups by 9, the
  attackers' wins by 2 and the defenders' by 28, each under half a
  standard error of the difference (81, 128 and 68).
- VERIFIED (the runs): on mp_rocket, 4.2.6's worry, the give way reads
  pickups 550 to 603 and the attackers' wins 352 to 371, the other way.
  Seeds 1 to 48 alone still read 4.2.6's shift (captures 633 to 594,
  the attackers' wins 775 to 745, under one standard error each).
- INFERRED: 4.2.6's shift was noise of 288 matches; the give way costs
  the attackers nothing measurable and is kept as it stands.

### 4.2.9 Documents in a crack over the ground's underside, 2026-11-30

bot-navigation.md 3.13.15 left mp_pavlov seed 5 at 1.1 (`bot_match
GAMETYPE=re BOTS=10 TICKS=6000 STALLS=1`): `stalled` 522 on master
0440ecd78, all bot 0's. VERIFIED (the run). Traced with a temporary
per-tick print of the bot's goal, waypoint, the objectives' view and its
follower (destination, the goal's node, `arrived`, the nodes within 90 of
the goal, which of them the destination reaches and the body's capsule
sweeps to), and point and box traces of the collision there through a
temporary test. VERIFIED (the print, the traces):

- The documents lie dropped with their trigger's middle at (-8593.45,
  10119.97, -86.60). Bot 0, an attacker, holds 25 off the middle (goal
  `Hold`, follower clock 2905), and the tap takes nothing; its next try
  is side 6, (-8621.73, 10091.69, -86.60).
- Side 6's own node (`NavGraph::goal_node`) is the destination, node
  9928 at (-8608.6, 10149.1, -108.7), so `Follower::walled_off` does not
  apply. The path ends there on clock 2910, and the body walks at the
  point and presses the slope's face at y 10127.1, z -103, through
  server tick 3740. No tap comes from there to move `pick` on.
- `sides` reads the middle and sides 6, 7 and 8. The floor under the
  middle and under those three lies at -191.875, the base under the
  terrain (`nav::under_ground` true there); sides 1 to 5 fail the
  existing tests.
- Along x -8625 the ground reads -104.3 to -108.1 from y 10120 north, a
  face from -99.4 at y 10116 (its normal's z 0.35) to -63.6 at y 10112,
  and -19.4 to -22.5 south of y 10108. Over the middle a floor's
  underside stands at -18.87.
- From eyes 11, 40 and 60 over the ground at (-8575, 10128, -104.8) and
  (-8610, 10122, -100.1) the use pick's trace to the middle ends on the
  world at 0.60 to 0.95 of the way, at x -8589 to -8600, y 10120.1 to
  10121.8; from the floor over it at -16.5 and -17.6 at 0.14 to 0.98.

So the middle sits in a crack a few units past the face, seen only from
eyes under the terrain, where no body stands. INFERRED (the traces).

The fix (`pickup_reach`): no try, the middle's included, counts from a
floor under a sheet of ground. With none left and the middle's own floor
under one, the objective reads `buried`: attackers and defenders wait
where it comes back, as for one inside solid (4.2.2)
(`server::bot_world::tests::a_pickup_over_the_grounds_underside_is_buried`;
the middle read `(false, sides 0, 6, 7, 8)` before it).

Measured on 3.13.15's sets, release, master and the fix, each with its
`REDRAW=1` control (bot-navigation.md 3.13.11); the attackers are allies
but on mp_dawnville. VERIFIED (the runs):

| Build | stalled | captures | pickups | att W | def W | kills |
|---|---|---|---|---|---|---|
| 1.1 master | 568 | 412 | 1396 | 503 | 391 | 6822 |
| 1.1 master, redrawn | 2 | 404 | 1355 | 493 | 396 | 6785 |
| 1.1 fix | 46 | 413 | 1398 | 504 | 392 | 6828 |
| 1.1 fix, redrawn | 2 | 404 | 1355 | 493 | 396 | 6785 |
| UO master | 1975 | 1522 | 3988 | 1623 | 889 | 19216 |
| UO master, redrawn | 1866 | 1596 | 4029 | 1697 | 842 | 19129 |
| UO fix | 1975 | 1522 | 3988 | 1623 | 889 | 19216 |
| UO fix, redrawn | 1866 | 1596 | 4029 | 1697 | 842 | 19129 |

- VERIFIED (the runs): at 1.1, six maps, seeds 0 to 31, the fix moves
  one match of the 384, seed 5 (522 to 0 stalled); its control reads
  master's to the line. The 46 left are seed 16's bot 6 on 3.13.15's
  slope, from (-7882, 10132, -79) toward (-7801, 10112, -20).
- VERIFIED (the runs): at UO, seeds 0 to 95, none of the 1152 matches
  moves.
- Master's 1.1 rows are 3.13.15's "fix" rows to the line. VERIFIED (the
  runs). Its UO rows are those of 3.13.15, which the fix reads to the
  line; that master reads them too is INFERRED (no CoD1 code moved
  between the two).

## 5. Behind Enemy Lines (`bel`)

### 5.1 What stock `bel.gsc` asks of a player

Line numbers are `maps/MP/gametypes/bel.gsc` in `pak5.pk3`. The team swap
itself was measured against retail in `cod11-gametypes-re-bel.md` 8.

- VERIFIED (150, 283-310): the team menu is `team_germanonly`, and the
  menu response handler has an `axis` and a `spectator` case and no
  `allies` one. A player only ever joins axis; the script picks who plays
  allied. A bot that answered the menu with `allies` stayed a spectator.
- VERIFIED (`Set_Number_Allowed_Allies`, 1329-1352): `level.alliesallowed`
  is 1 for up to 3 axis players, then one more per 3, up to 11 past 30.
  `CheckAllies_andMoveAxis_to_Allies` (1265-1327) moves random players
  across to keep the allied count there.
- INFERRED (`Callback_PlayerKilled`, 634-760, branch conditions): an axis
  player who kills an allied one becomes allied on his respawn 2 s later
  (`move_to_allies`) while there is room, and the victim respawns axis.
  An allied player who kills an axis one scores a point. An allied death to
  himself or the world moves him to axis and an axis player across.
- INFERRED (`make_obj_marker`, 1563-1606, and `give_allied_points`,
  1608-1628): an allied player scores one point on spawning and one every
  `scr_bel_alivepointtime` seconds (10) while alive, and heals 3 health a
  second under 100. With `scr_bel_showoncompass` 1 (the default, 96-97),
  each one carries objective slot `entnum + 1`, team axis: the axis compass
  shows it. INFERRED (`updateScriptCvars`, 1167-1265, `wait 1` and the
  `update obj` notify; 1588-1603): every `scr_bel_positiontime` seconds (6)
  the marker moves to the mean of where it was and where the player
  stands, so it trails him.

### 5.2 The brain

`BotView::bel`, filled on a `bel` level: whether the bot is allied (the
hunted side), and the live objective records its team's compass shows
(`GameHost::objectives` filtered as `objectives_for` does), which on the
axis side are the allied players' markers.

- Every bot answers `team_germanonly` with `axis`.
- A visible enemy comes first on both sides, as everywhere.
- Hunted (allies): with no enemy in sight, `Goal::Away` from the last
  enemy it saw or the gunfire it heard (`Bot::recall`, else the tick's
  noise), else from its own marker (record `entnum + 1`), else `Roam`. It
  never walks toward a noise. Its compass does not show the marker; the
  bot reads it because a player knows the hunters walk to where he was,
  and moving off it keeps the marker trailing. The points come from
  staying alive.
- Hunters (axis): a remembered or heard spot first, else the nearest
  marker it has not yet stood at, else `Roam`. The marker sits still for
  6 s, so a hunter that reached it looks round from there (the roam)
  instead of standing on it, and heads for it again once it moves.

VERIFIED (measured, ours, 2026-10-08, `mp_brecourt` `bel`, 6 shooting
bots, release, two runs of 120 and 90 s): all six joined; the axis
killed an allied bot 8 times in each run, so 8 swaps each; allied bots
killed axis ones 6 and 7 times and earned 17 and 11 `bel_alive_tick`s.
Whether the hunt and the flight look sensible is pending a hand check.

VERIFIED (measured, ours, 2026-10-08, release, 6 shooting bots, seeds 1
to 4, 150 s, `mp_brecourt` and `mp_carentan`): with the flight from the
bot's own marker the allied side earned 160 `bel_alive_tick`s over the
eight runs, against 163 without it. The flight changes how the hunted
move, not measurably how long they live.

A marker off the graph (2026-11-17). INFERRED (`bel.gsc` 1588-1603, the
mean of the marker and the player): a marker between a player on a
ledge and where he stood below hangs in the air, and one between two
sides of a wall sits in it; `arrived` (64 across, 96 up or down) never
holds there, so the hunter walked at it until it moved. A marker counts
as stood at once the follower walked out the plan to it
(`Bot::walked_to`, every game) and the body came no 16 units nearer in
60 ticks (`Bot::marker_short`;
`bots::objective::tests::a_hunter_gives_up_a_marker_off_the_graph`). VERIFIED
(measured, ours, release, 1.1, `bot_match GAMETYPE=bel BOTS=8
TICKS=6000`, mp_brecourt, mp_carentan and mp_harbor, seeds 1 to 4): every
count and every match line the same as before; the rule fired on none.

## 6. United Offensive

Line numbers are `maps/mp/gametypes/sd.gsc` in UO's `pakuo00.pk3`.

- VERIFIED (`sd.gsc` 2125-2133, `bombzone_think` 2141-2205, `bomb_think`
  2350-2362): the sites, the bomb trigger, the plant and defuse times and
  the defuse's `isLookingAt` and 64-unit reach are 1.1's. The plant adds
  `!(other isinvehicle())` and `_util_mp_gmi::canPlantGMI()`
  (`maps/mp/_util_mp_gmi.gsc` 373-415: a `bulletTrace` 18 down from 10
  over the feet, 11 ahead along the view, then at the feet, then at four
  corners 16 out, hits something not a `script_vehicle`), at the start
  and every frame of the hold. A bot standing on the zone's floor passes both,
  so the brain is section 3's unchanged.
- VERIFIED (`checkMatchStart` 1503-1531, `endRound` 1558-1560): UO's
  version notifies `kill_endround` and then threads `endRound`, whose
  first line is `level endon("kill_endround")`; 1.1's threads it only.
  vcod's VM queued a notify to the end of the step and killed the new
  `endRound`, so the match-start round reset never ran, the round's
  `level endon("round_ended")` had already ended both bombzone threads,
  and no plant could start for the rest of the map. The VM now acts on a
  notify where it executes, as retail does (`cod11-gsc-language.md` 9,
  `probe_endon_late`). The same pattern opens UO's `re`, `bas`, `ctf` and
  `dom`.
- VERIFIED (measured, ours, 2026-10-14, `mp_cassino` `sd`, 2 bots, seed
  7, UO rules, `tests/bot_objectives.rs`
  `uo_bots_plant_and_defuse_on_cassino`): the attacker plants at tick 779
  and the defender defuses 224 ticks later; the next round plants at 1778
  and defuses 224 later again.

Weapons, from UO's menus (`ui_mp/scriptmenus/weapon_*.menu`,
`pakuo00.pk3`) and `weapons/mp/*` (`pakuo07.pk3`), each VERIFIED (the
files):

- UO's menus add `mg30cal_mp` to the American and British, `svt40_mp` and
  `dp28_mp` to the Russian, `gewehr43_mp` and `mg34_mp` to the German, and
  `bel`'s two-nation menus (`weapon_americangerman` and kin, `bel.gsc`
  222) offer both sides'. A UO bot answers from `bots::WEAPON_MENUS_UO`,
  a two-nation menu from both nations' lists. The three `weaponClass lmg`
  guns (`mg30cal_mp`, `mg34_mp`, `dp28_mp`; `scr_allow_mg30cal`,
  `scr_allow_dp28`, `scr_allow_mg34` in `_teams.gsc` 1592-1753) fire only
  off the deployed bipod with the sight at 0.99 or more
  (`coduo-movement.md` 6, 7). `bren_mp` and `bar_mp` are `weaponClass
  rifle`.
- An LMG bot (`Bot::bipod`): with an enemy in sight it holds the sight
  button, which deploys the bipod where it stands (on a mount, or prone),
  keeps its move keys at 0 and fires once `PlayerState::deployed` and the
  sight fraction is 0.99. A deploy that has not taken 10 ticks after the
  press (a wall ahead, no room to go prone) lets the button go for 2 s,
  and so does a target more than 50 degrees round `proneDirection` (the
  cap is `bg_lmg_yawcap`'s 55): the breakdown, then a fresh deploy facing
  it. The bipod stays down 3 s after the target is lost. An LMG is put
  away only with the bipod up (the putaway, `coduo-movement.md` 7), and
  its 1.8 s deploy is as long as a fight at pistol range, so an LMG bot
  with an enemy inside 500 units, or resting its button, draws the pistol;
  no frag is thrown with the bipod down. Whether a deployed bot looks
  right is pending a hand check. VERIFIED
  (measured, ours, 2026-10-15, `ship_stalls` `UO=1 SHOOT=1`, `mp_cassino`
  `tdm`, seeds 13, 15, 17, 33): the deployed bots stand for the stall
  count's 12 s, 952, 1 049, 951 and 1 570 stalled bot-ticks against 0,
  0, 187 and 20 with the three LMGs restricted, and their kills were 2 of
  the 25 on seed 33. `ship_stalls` and `uo_bots_fight_and_sprint_in_tdm`
  no longer count a deployed bot (`BotBody::deployed`).
- UO's grenades are `fraggrenade_mp` and its three national twins
  (`weaponSlot grenade`), `smokegrenade_mp` and `flashgrenade_mp`
  (`weaponSlot smokegrenade`, no damage) and `satchelcharge_mp`
  (`weaponSlot satchel`). A bot throws only the `grenade` slot's.
- Every UO grenade has `cookOffHold 1` and the frag's `fuseTime` is 4
  (`coduo-movement.md` 12): the fuse starts at the sight button's edge
  once the pullback runs. A UO bot's throw holds the trigger 24 to 33
  ticks and the sight button from the fifth, so it cooks 1.0 to 1.5 s and
  lets go with 2.5 s or more left; a 1.1 bot's hold is 6 to 13 ticks with
  no sight button
  (`bots::grenade::tests::a_uo_frag_is_spooned_after_the_pullback`).
-  A throw aims (`Bot::lob_angles`,
  `bots::grenade::tests::a_throw_lobs_over_the_enemy`): through the switch,
  the hold and the switch back the view turns toward the enemy in sight and up
  over it, 5 to 25 degrees with the range. The grenade stages used to send
  zero angles, so on 1.1 too the frag went wherever `delta_angles` pointed. No
  throw goes at an enemy nearer than 250: the frag's blast is 350 units, 120
  damage at its centre falling to 5 at its edge (`fraggrenade_mp`, both
  patches), so at 250 it still takes 38 from the thrower. VERIFIED (measured,
  ours, 2026-10-14, `mp_cassino` `tdm`, 6 shooting bots, 120 s, ten seeds,
  release): before the aim and the minimum, 3 of 8 frag kills over five seeds
  were the thrower's own; after, 1 of 11 over ten (seed 8).
- What still killed the thrower (VERIFIED, measured, ours, 2026-10-15,
  same runs, `crates/server/examples/obj_watch.rs` with each throw and
  missile contact logged): over seeds 1 to 19 odd, 3 of 15 frag kills.
  One frag struck a teammate's body 25 units in front of the hand and
  came straight back past the thrower (a stock frag bounces off a live
  player, and vcod's UO bounce then damped only in water; since
  2026-10-16 it keeps a tenth off a body, coduo-diff.md 21); in two the enemy had
  closed to 77 and 105 units during the hold. Over seeds 21 to 39 odd
  more: lobs from an upper floor into its ceiling or a window frame that
  dropped the frag at the thrower's feet, a short throw that rolled back,
  and throwers that ran after their enemy into their own blast. Hence:
  - `BotView::lob` (`Server::lob_probe`): of the lobs 5 to 40 degrees
    over the line from the eye, every 5, nearest first to the one the
    range asks for, the first whose flight (the throw's launch, gravity,
    50 ms steps for 1.5 s) meets no wall and no body before 0.6 of the
    range and 250 units across. No throw starts without one, the hold
    turns onto it, and the release waits for one and for the view within
    2 degrees of it in pitch and yaw. An enemy that leaves sight during
    the hold is still thrown at where it was last seen, by a lob probed
    there (`Bot::throw_target`).
  - An enemy inside 250 units at the release: the frag goes the other
    way, by a lob probed at a spot 400 off along that yaw, else 30 up.
    The release waits until the view is on that lob, or within 30
    degrees of the throw's yaw without one, 16 ticks at most (a UO frag
    cooks on meanwhile, with 2.5 s or more left).
  - `BotView::frag_near`: a live frag or satchel within 400 across and
    160 up or down, the bot's own or one it notices (`bots::notices_frag`,
    since 2026-10-21: in a clear line and within 60 degrees of the view,
    or within 150; bot-combat.md 6.5). The goal is away from it and the
    keys run that way, the view still on the fight. Since 2026-12-12 a
    point goal nearer such a frag within 528 across (`frag_wait`) than
    the bot waits, the body standing (bot-navigation.md 3.13.111).
  VERIFIED (measured, ours, 2026-10-15, release `ship_stalls` `UO=1
  SHOOT=1`, `mp_cassino` `tdm`, 6 bots, 120 s, seeds 1 to 39 odd): with
  the turn-away and the release wait alone, 5 of 35 frag kills were the
  thrower's own; with the flight from live frags too, 4 of 17; with the
  lob probe, 0 of 12, among 499 kills. Fewer frags kill at all: the
  probe passes on most throws from indoors, and everyone runs from one.
- Since 2026-10-21 (bot-combat.md 6.5) a throw goes only where the gun
  cannot: at an enemy in sight no round has gone at for 1.5 s, or where
  a slow one was lost 0.2 to 3 s ago; from a body at rest; never with a
  teammate within the blast of the landing (`Server::lob_probe`). A 1.1
  or 1.5 frag with no clear lob once the hold's wait is out is put back
  through a switch to the rifle rather than let go.
- By 2026-10-16 three releases still went off the probed flight
  (VERIFIED, measured, ours, release `ship_stalls` `UO=1 SHOOT=1`,
  `mp_cassino` `tdm`, 6 bots, 120 s, each throw logged): the release
  checked only the yaw, and seed 1's frag went at -22 pitch with the lob
  at -5.75, struck the wall over its enemy 240 units off and rolled 360
  back past the thrower; seed 27's enemy left sight in the hold and the
  frag went along the view into the cover; seed 39's turned-away throw
  went 30 up into a wall behind. Seeds 1 to 39 odd: 2 of 14 frag kills
  the thrower's own before, 0 of 11 after the pitch wait, the remembered
  target and the probed turn-away; seeds 41 to 79 odd, 2 of 4 before
  and 1 of 2 after. The one left (seed 73) is a throw at 269 units by a
  bot already hurt: the blast at that range is about 30, which the
  250-unit minimum accepts. Run again 2026-11-14 (the same set, seeds 1
  to 79 odd): no frag killed its thrower, 9 frag kills on c6d7e1bd9 and
  13 with 10.8's changes, seed 73's 2 among them. VERIFIED (measured).
  No health-aware range was added: the tally no longer shows the case.
- The tick a throw started still went out with zero angles and no target
  recorded: only the stage ticks after it aimed and remembered the enemy.
  VERIFIED (measured, ours, 2026-10-19, release, `tests/bots.rs`
  `uo_bots_fight_and_sprint_in_tdm`, seed 1, each start, hold and
  release logged): bot 5's start tick turned its view from yaw 155 onto
  `delta_angles`' 45, the enemy left sight on the next tick, and with no
  target the hold neither turned nor waited: the cooked frag went flat
  along 45 and killed the thrower. VERIFIED (bisected, ours): the gate
  passed until master ace5f143 (the pickup reads the cmd byte). INFERRED
  (read off `Bot::think_grenade` and `think_cook`, whose byte names the
  frag from the start tick on): that merge changed the game's course,
  not the throw. The start tick now aims and records its target
  like the stages
  (`bots::grenade::tests::the_tick_a_throw_starts_aims_and_records_the_enemy`).

VERIFIED (measured, ours, 2026-10-14, `mp_cassino` `tdm`, 6 shooting
bots, seed 1, 90 s, `tests/bots.rs` `uo_bots_fight_and_sprint_in_tdm`):
24 kills, none with an LMG or by a bot's own frag, 470 sprinting
bot-ticks, no bot 12 s in one spot, no script abort (with the UO weapons
of `coduo-diff.md` 21 merged). Bots never drive or ride a vehicle.

By 2026-10-15 that gate failed on master: `tick 1083: bot 5 12 s at
[2220.4, -864.0, -7.9]`. VERIFIED (measured, ours, release, a temporary
per-shot dump of the trace's hits and the brain's aim): bot 5 held a
crouched scoped duel at about 900 units, a shot every 2 s or so (the bolt
and the scope's re-raise), and its rounds left from the crouched eye at
40 while it aimed off 60: 1.3 degrees low, so legs (60 and 72 damage)
and a low wall took them. Over seeds 1 to 23 odd the gate failed on 8 of
12 before the aim fixes above and on 2 of 12 after them and the
sidestep. Of the two, seed 5's bot 5 stood 12 s in a long duel with
enemies on a height 1 200 units off, firing and hitting, and seed 17's
bots sprinted 82 bot-ticks against the gate's 100 (sprint counts run
82 to 604 over the twelve seeds). So the gate counts a bot's stall over
its ticks without an enemy (`BotBody::engaged`: the brain tracks a
target seen in the last second), as it already skipped a deployed LMG:
a scoped shot at range stands still by design (`Bot::footwork`). With
it, 11 of 12 seeds pass; seed 17 still misses the sprint floor. Seed 1,
the gate's: 21 kills, 465 sprinting bot-ticks. `SEED=<n>` reruns the
gate on another seed.

The sprint floor of 100 bot-ticks was the seed's more than the brain's:
how many straight legs a game routes over decides it. Since 2026-10-15g
the gate counts the bot-ticks on a leg the brain sprints when it has the
breath (`BotBody::sprint_leg`) and asserts more than 100 of them and that
at least half are sprinted. VERIFIED (measured, ours, release, seeds
1-23 odd, with the gun-offset aim and the held sidestep): 242 to 1084
sprinting bot-ticks on 243 to 1242 leg ticks, 82 to 99 per cent; 17 to
25 kills; all 12 pass. Master on the same seeds: 210 to 705 sprinting
bot-ticks, 10 to 22 kills.

On 2026-10-16 the gate failed again, on its frag assertion: seed 1's
bot3 killed by its own frag (the high release in the frag list
above). VERIFIED (bisected over master's first-parent merges, ours,
release): the first failing merge is b876e696 (`fix/prone-first-lie-15`,
a 1.5 and UO spawn thinks on the client's last cmd), which touches no
grenade code; it moves every respawn, so seed 1 plays another game, one
with that throw in it. With the release fix the gate passes on seeds 1
to 15 odd. In release the gate runs in about 4 s (mp_cassino's graph
builds in under 1 s), the full 1 800 ticks.

On 2026-10-17 it failed on its frag assertion once more, at seed 1 on
`fix/uo-spawn-connectivity` (whose graph changes move every route) and
at seed 59 on master (2397f7a4; that game was not traced). VERIFIED
(measured, ours, release, a temporary per-tick dump of bot4's body and every armed missile, seed 1):
bot4 at (1485, -359, 72) at the foot of a stair, its enemy 193 units off
and 124 up on the landing, turned its throw away, up and behind; the
frag struck the wall at (1564, -196, 161), came back off it and rolled
down the steps to (1431, -275, 114), 100 units off, by tick 899.
bot4 stood still through tick 909: a thrower is in its grenade stages
(`Stage::Cook`, then `Stage::BackToRifle` through the stick grenade's
throw and the switch back), and `Bot::think` returned from those before
the run from `frag_near`. It set off at 910 and took the blast at 928,
222 units off. The run now applies to the grenade stages too
(`Bot::flee`). With it seeds 1 and 59 pass, and seeds 1 to 63 odd show
no own-frag kill.

### 6.1 An LMG bot camping on a long sightline (2026-11-21, not shipped)

An LMG fires only off the bipod, and the bot sets it down only with an
enemy in sight, so its fights start at whatever range it walked into.
Tried, vcod's own: a UO LMG bot with no enemy, no objective, no memory or
noise to follow and not in a seat probes 16 yaws from its prone eye
(`shot_trace` 3000 out); on a sightline of 1200 or more it holds still,
turns onto it, deploys and watches it until 15 s pass with no enemy (60 s
at most), then walks 20 s before the next camp; a deploy not down 20
ticks after the press ends the camp. VERIFIED (measured, ours, release,
master af564b3c7 plus bot-combat.md 5.3, UO `tdm`, mp_cassino and
mp_kursk, 8 bots, 6000 ticks, seeds 1..=8, kills by weapon off `VERBOSE`'s
kill lines):

| Run | LMG kills (mg34, mg30cal, dp28) | All kills | Stalled |
|---|---|---|---|
| master | 37 (20, 15, 2) | 671 | 34 |
| camping, no deploy give-up | 10 | 595 | 1369 |
| camping | 18 (12, 5, 1) | 636 | 0 |

- The first cut stood bots where no bipod goes down (a probe trace at
  mp_cassino (87, 95, 0): turned onto the lane, sight button down, never
  deployed) for the camp's whole 15 s. VERIFIED (the trace).
- With the give-up, LMG kills halve: the longest sightline from where the
  bot happens to stand is not where enemies come from, and a camped body
  faces one lane while the fight finds it from another. INFERRED (the
  kill counts). Not kept. A lane chosen toward the enemy's side or the
  last noise, and preferring mounts (`bg_lmg_yawcap`'s arc on a sill),
  are untried. Open.

### 6.1.1 A lane toward the last enemy, 2026-11-26 (not shipped)

Tried, vcod's own: 6.1's camp with the lane picked toward the enemy. The
bot keeps the last enemy it saw or heard (the enemy's origin, or the
noise's spot). With an LMG, no enemy, objective, memory or noise and no
seat, on the ground, it probes 16 yaws from its prone eye (`shot_trace`
3000 out) and camps on the longest lane at least `MIN` long within
`ARC` of the bearing to that contact: turns onto it, holds the sight
button once facing it, watches it until 15 s pass with no enemy (60 s
at most); a deploy not down 20 ticks after the press, a noise or memory
to follow, an objective or the gun put away end it, then it walks 20 s
before the next. No contact yet, no camp. VERIFIED (measured, ours,
release, master 35f10513c plus the camp, UO `tdm`, mp_cassino and
mp_kursk, 8 bots, 6000 ticks, kills by weapon off `VERBOSE`'s kill
lines):

| Seeds | Run | LMG kills (dp28, mg30cal, mg34) | All kills | Stalled |
|---|---|---|---|---|
| 1-16 | master | 53 (3, 17, 33) | 1357 | 12 |
| 1-16 | MIN 600, ARC 45 | 52 (3, 32, 17) | 1342 | 5 |
| 1-16 | MIN 600, ARC 45, 1 s before probing again when no lane does | 55 (2, 39, 14) | 1299 | 29 |
| 1-16 | MIN 400, ARC 60 | 78 (3, 39, 36) | 1373 | 10 |
| 17-48 | master | 163 (24, 53, 86) | 2617 | 281 |
| 17-48 | MIN 400, ARC 60 | 150 (19, 31, 100) | 2464 | 385 |
| 17-48 | MIN 300, ARC 75 | 138 (24, 30, 84) | 2452 | 290 |

- VERIFIED (the table): over seeds 1 to 48, MIN 400 and ARC 60 takes
  228 LMG kills against master's 216, and 3837 kills in all against
  3974. The first 16 seeds' 78 against 53 did not hold on the next 32.
- VERIFIED (measured, a temporary print, MIN 600 and ARC 45, seeds 1 to
  4, 8 matches): 42 camps, 16 ended by the quiet 15 s, 19 by something
  to follow or do, 5 by a refused deploy; 1051 thinks found no lane in
  the arc.
- Not kept: no more LMG kills than master and fewer kills in all.
  INFERRED (the counts): the contact's bearing is a stale guess of where
  the next enemy comes from, as the longest sightline was. Mounts
  (`bg_lmg_yawcap`'s arc on a sill) are still untried: finding a sill a
  standing bipod takes needs a probe of its own. Open.

## 7. United Offensive's `ctf`, `dom`, `hq` and `bas`

Line numbers are `maps/mp/gametypes/<gt>.gsc` in `pakuo00.pk3`; the
server reads each gametype's state off the script every frame
(`ScriptRuntime::uo_objectives`) and deals each bot a `bots::UoView`
(`Server::bot_uo_view`), its zones' standing points by `site_stand` as
for a bombzone. Roles go by rank (the bot's place among its team's bots,
shuffled per round as section 9's since 2026-11-26, 9.3; by slot before,
and with team play off): odd ranks keep their own side's objective, even ranks go for
the other side's, so a lone bot attacks. A visible enemy still comes
first everywhere.

### 7.1 What the scripts ask of a player

- VERIFIED (`ctf.gsc` `ctf`, `ctf_spawn_flag`, 2514-2699): each team's
  flag is the entity `ctf_flag_allies` / `ctf_flag_axis` in
  `level.allies_flag` / `level.axis_flag`, its `trigger` the
  `trigger_multiple` it targets, its `goal` the `trigger_multiple` its
  `mp_gmi_ctf_flag` spot targets, and `mobile_trigger` the one its
  `_mobile` model targets, sent 10000 down (`triggerOff`, 3424) while the
  flag is home. VERIFIED (measured, ours, mp_cassino): the axis flag's
  goal lies at the allied flag's home and the other way round, so a
  carrier captures at his own base.
- INFERRED (`ctf_think`, 2701-2814, branch conditions): a touch of the
  flag's trigger, or of the mobile trigger once it has `moved`, by a live
  player of the other team takes it (`hold_flag`: `carried_by`, `moved`,
  both triggers off); a touch of the mobile trigger by its own team
  returns it home (`reset_flag`). A player in a vehicle is passed over.
- INFERRED (`flag_carrier_atgoal_wait`, 2946-3087): the carrier's touch
  of the carried flag's `goal` captures only while his own team's flag
  is not `moved`; every other touch is passed over and the wait goes on.
- VERIFIED (`drop_flag`, 3125-3257; `flag_timeout`, 3259-3291): a
  carrier's death leaves the flag at his feet with the mobile trigger on
  it, and 20 s lying there sends it home. With `scr_ctf_showoncompass`
  0, the default (304), no compass marker follows a carried flag.
- VERIFIED (`hold_flag` 2905-2944, `reset_flag` 3089-3123, `drop_flag`):
  `carried_by` is set in `hold_flag` (2913) and cleared only in
  `reset_flag` (3104) and the spawn (2687); the carrier's `hasflag` is
  set in `hold_flag` (2912) and cleared by `drop_flag` (3195) and the
  capture (3072). A flag lying out still names its fallen carrier in
  `carried_by` (14.11).
- VERIFIED (`ctf_think` 2701-2814): the return's branch tests only the
  toucher's team and `moved`, so a carrier's own touch returns his flag
  too; CoD2's `flag` (1095-1166) the same, by `atbase`.
- VERIFIED (`dom.gsc` `Flag_InitTriggers`, `Flag_ZoneThink`, 1461-1750):
  the flags are the triggers `flag1` .. `flag14` by targetname, each with
  a `team` (`neutral` at the start). INFERRED (branch conditions): each
  frame of a zone with live players of one team only in it, not in a
  vehicle and not its owners, adds 0.05 s, and half again for each
  capper past the first, until `script_timer` (10 by default) turns it;
  any player of the other team in the zone stops the count.
  `Flag_AllCapturedThink` (1757-1800) ends the round when one team holds
  every flag.
- VERIFIED (`hq.gsc` `hq_setup`, 1720-1755; `hq_radio_think`, 1871-2168):
  the radios are `level.radio`, the `hqradio` script models, one at a
  time on show (`hidden` false), each with a `team` (`none` while
  neutral) and a `radius` (`script_radius`, else `level.radioradius`
  120); `level.zradioradius` is 50 (186-196). INFERRED (branch
  conditions): a playing player not in a vehicle within `radius` across
  and 50 up or down counts; a neutral radio with one team only near it
  and that team holding no other is captured over `RadioCaptureTime`,
  and a held one with the other team near it and no holder is
  neutralized over `RadioNeutralTime`. The next radio's marker is
  objective 0 at its origin before it shows (`hq_obj_think`, 1792).
- VERIFIED (`bas.gsc` `BaseAssault_GMI`, 4089-4186): the bases are
  `level.bases`, the `gmi_base` script models, each with `script_team`,
  `health` (`scr_bas_basehealth`, 24500) and `alive`; a team wins when
  the other has none alive. INFERRED (`BaseAssault_base_think`,
  3844-4060): only a player's `MOD_PROJECTILE*`, `MOD_GRENADE*` or
  `MOD_ARTILLERY*` from the other team takes health off (3954); at 0 the
  base is breached, and every attached thing with a `script_idnumber`
  (its walls, `script_brushmodel`s) is deleted. INFERRED
  (`BaseAssault_ObjectiveZone_think`, 3666-3800): a breached base's
  `objective` (a `trigger_lookat`, `BaseAssault_get_objective` 3081)
  fires for a player of the other team looking at it within 150 units
  of its `objectivemodel`; on the ground with use held he is linked and
  plants over `scr_bas_planttime` (15 s), the hold breaking past 155
  units. `BaseAssault_bomb_think` (3137-3273) is the defuse, the same for
  the base's own team over `scr_bas_defusetime` (10 s).
  `BaseAssault_bomb_countdown` (3586-3664) blows after `scr_bas_bombtime`
  with a 1000-damage `radiusDamage` on every player within 500 units,
  and kills the base.
- VERIFIED (`bas.gsc` 3137-3157, 3852): `BaseAssault_bomb_think`
  decrements `count` when its trigger fires with the match or round not
  started or the round ended, and nothing in the function sets it;
  `BaseAssault_base_think`'s twin sets `count = 1` first. INFERRED (the
  script alone): a player looking at a live charge in the end-of-round
  delay (`endRound`'s `wait` of `scr_bas_endrounddelay`, 2260-2264, 10 s
  by default, 186, between `level.roundended` and the `W;` line) stops
  that thread with a script error on any engine. At `developer 0`
  the thread runs on past it and 3153's `if(count == 0)` reads the same
  unset `count`: VERIFIED (measured, `four_shooting_uo_bots_end_a_bas_round`
  on the parked-vehicle change, bot-navigation.md "Parked vehicles"), a
  second abort. The bas gates in `tests/bots.rs` pass over the two.
- VERIFIED (`pakuo04.pk3` `weapons/mp/sherman_turret_mp`,
  `PanzerIV_turret_mp`, `t34_turret_mp`): `weaponType projectile`,
  `projectileSpeed 10000`, `damage 700`, `explosionRadius 200` with 400
  inner, `fireTime 3`. VERIFIED (`elefant_turret_mp`, `su152_turret_mp`):
  `damage 2500`, `explosionRadius 400` with 600 inner, `fireTime 4`. So the
  stock 24500 (`bas.gsc` 351, "700 tank shell * 35") is 35 direct shells
  from the first three, 10 from the other two, 25 direct rockets.
- VERIFIED (`pakuo03.pk3` `vehicles/elefant_mp`, `su152_mp`):
  `turretHorizSpanLeft` and `turretHorizSpanRight` 0, `rotRate` 20; the
  Sherman's and the T-34's 180 each. The gun of the first two points the
  hull's way.
- INFERRED (`bas.gsc` 3934, branch condition): damage whose inflictor is a
  Flak 88 (`vehicletype` `flak88_mp` or `Flak88_MP`) is passed over before
  the means test.
- VERIFIED (`pakuo07.pk3` `weapons/mp/satchelcharge_mp`): `weaponType
  grenade`, `weaponSlot satchel`, `explosionRadius 450` with 500 inner and
  20 outer, `fuseTime 6`. VERIFIED (`pakuo01.pk3`
  `maps/mp/gametypes/_rank_gmi.gsc` 85-89): one satchel from battle rank 3
  up, none below; INFERRED (`_teams.gsc` `giveSatchelCharges`, 1357-1370,
  and `_rank_gmi.gsc` `DetermineBattleRank`): given at spawn only with
  `scr_battlerank` on, and rank 3 is a score of 30 (`scr_rank_ppr` 10). A
  satchel's burst counts as `MOD_GRENADE_SPLASH`, at most 500 a base.
- VERIFIED (`pakuo01.pk3` `maps/mp/_tankdrive_gmi.gsc` 33, 119-138):
  `level.tank_capture_time` is 15000; outside `dm`, `tdm` and `hq` a T-34,
  Sherman or SU-152 is the allies' and a Panzer IV or Elefant the axis'.
  INFERRED (`tank_check_capture` 289, `tank_capture_think` 345-351): a
  driver of the other side's tank sets its `capturing` to 1 for those 15 s.
  While it is set the driver's reader neither fires nor aims
  (coduo-vehicles.md, "The readers", VERIFIED there). INFERRED (code,
  `game::vehicle::physics` `StepInput::capturing`): ours holds the
  driver's keys and the turret as well.
- VERIFIED (`bas.gsc` 330-345): `scr_bas_planttime` 15,
  `scr_bas_defusetime` 10 and `scr_bas_bombtime` 60 by default.
  INFERRED (`BaseAssault_bomb_countdown`, 3591-3598, loop body): the
  base's `countdowntime` starts at the bomb time and drops by one after
  each `wait 1`, so it reads the whole seconds left on a charge.
- VERIFIED (mp_foy's entity lump, and the same on mp_italy, mp_kursk,
  mp_ponyri and mp_rhinevalley by the charges' heights): each base's
  charge sits in a room under the bunker, 176 units under the base's
  origin, down a stair whose way in is the base's `script_idnumber`
  walls (`*66` for mp_foy's axis hq), and whose stairwell holds the
  base's `rubble` brushes (`script_noteworthy rubble`, `*21`), which
  `BaseAssault_base_think` lifts 1000 units at the start (3908-3924) and
  `BaseAssault_KillBase` drops back (3475-3544). So nothing reaches a
  charge until its base is breached.
- VERIFIED (retail UO 1.51b, `client-probes/probe_spawnint` on mp_foy,
  2026-10-15, gate `spawnint_uo_ab`): those walls' `"script_idnumber"
  "foo"` reads 0, defined, as `strtol` leaves it. Ours left the field
  undefined and never deleted a breached base's walls.

### 7.2 The brain

- **ctf.** The carrier makes for the carried flag's goal, and while his own
  flag is away returns it from near or waits on a post round the goal
  (14.11); alone on his side he returns it from anywhere and goes after
  its carrier (14.15). His own flag lying out is returned by a touch: a
  defender goes for it, and so does an attacker within 1000 units or one whose
  team's carrier is out. A defender stands by his flag at home, or by the goal
  its carrier needs while it is carried. An attacker takes the other flag, at
  home or lying out, else escorts the teammate carrying it.
- **dom.** A bot sets out for a flag its team does not hold, the rank-th
  nearest, keeps it until its team holds it, and stands inside the zone (8
  units in) looking about. With every flag held it guards one by rank.
- **hq.** Neutral or the other team's radio: stand within its radius less 16
  and 34 up or down. Its own team's: guard it. None up: wait by the next one's
  marker.
- **bas, the plant.** An attacker takes the other side's alive bases by rank,
  and after each death the next one, off the defender that killed it. A
  breached base with no charge is planted: walk within 112 of the objective
  model, rest the view on the trigger's middle, hold use 15.5 s (S&D's defuse,
  section 3, with reach and hold as parameters, the close-in over a weapon
  lying by the charge included).
- **bas, the planted charge.** Guarded from within 250 units (its room or the
  bunker over it, the way a defuser comes) while `countdowntime` reads more
  than 20 s, then from 520 to 670 off, outside the blast, the bot leaving by
  the graph's flee (`Goal::Away`). Trap: guarded from outside the blast all
  along, every plant was defused unseen once each side had a defender.
- **bas, the blast.** Any bot inside the 500-unit blast of a charge about to
  go (its own side's in the last 20 s, the other side's once a defuse can no
  longer finish) flees it before anything but a live frag, fight or not: the
  gun stays on the enemy and the keys run the graph's way out, turned to the
  aimed view, no sight, no bipod (`rekey`). Trap: with the fight steering the
  keys, a planter and a defender shot it out in the charge room and both died
  in the blast (seed 5, four times a round).
- **bas, the defuse.** Each side defuses a charge on its bases (10.5 s): a
  defender that shoots, and any other bot within 2000 units. No bot starts one
  that the clock, less the straight-line run at 190 units/s, leaves no 10.5 s
  for.
- **bas, the defender.** It keeps the charge room of a breached base of its
  side's, the only way a plant comes; with none breached it guards the base
  of its side's whose health fell in the last 15 s (`BasBaseView::hit`), else
  one by rank (10.19). Sent to attack with the rest while none was breached,
  both sides shelled each other's empty bases from opposite ends of the map.
  With its side's charge ticking on the other side's base it holds that
  charge's room beside the planter instead (one on one, the defender in its
  own room won most fights and defused), and the same once its side has
  breached the other side's last base, charged or not. Trap: called only by
  the charge, it crossed the map after the planter had died and the charge was
  defused; seed 23's last base took 20 min.
- **bas, a defender that does not shoot** (`--bots-shoot` off) stops no plant
  from the room, so it attacks with the rest and defuses only a charge within
  2000 units; a side's two such bots split over the other side's bases by rank
  (shooting, both take the same one), so two charges can tick on a side with
  one bot left. A bot that does not shoot cannot stop a defuse once the
  defuser reaches the trigger: the hold ends only on release, a death or 155
  units (`BaseAssault_bomb_think` 3210), and on mp_foy's axis charge room a
  body in the lookat's line found no free floor (the table runs to about 20
  units of the defender's spot). Trap: running home to defuse from anywhere,
  it was back for every plant (about 38 s of a 60 s fuse on mp_foy), and the
  round looped on defuses (seeds 17 and 19, 64 to 68 in 29 min).
- **bas, a held room.** A bot making for a charge to plant or defuse
  whose room (300 units of the charge) a teammate died in within the last
  2 min (`BotView::fallen`, dealt with the posts) throws one frag at the
  charge before it goes in, once a life (`Bot::room_frag`): 250 to 800
  units out, with a lob found (`lob_probe`), it stops for at most 20
  ticks for the throw, then goes in without. Asked for by the 2026-10-18
  basmaps trace (mp_kursk shoot-on seeds 3 and 5, attackers arriving one
  at a time dying to a defender set in the room); until 2026-12-09 no
  run reached such a room. VERIFIED (measured, ours, release, UO, on
  415c5f50a, `bot_match UO=1 GAMETYPE=bas BOTS=4 TICKS=38000
  SET=scr_bas_basehealth=24500`, mp_kursk and mp_foy seeds 1 to 8, with a
  throwaway switch turning this rule and the LMG torso read below off):
  no throw of the rule on either map (grenades thrown 18 both arms on
  mp_foy, 20 on mp_kursk). Traced on mp_kursk seeds 4 and 7 (a throwaway
  print each tick the rule wanted a frag): 191 bot-ticks in range, a lob
  found on 1; a stock charge room lies under a floor, down a stair, and
  `lob_probe` finds no arc into it from 250 out. A first form that
  stopped in range without a lob stood 20 ticks for nothing and slowed
  mp_kursk seed 7 from 22620 to 25200; with the lob required mp_kursk's
  8 runs end on the tick of the rule off. INFERRED: a frag into those
  rooms has to go from the stair head, a point the rule would need off
  the room's entrance, which the view does not carry. Since 2026-12-09
  the probe flies the frag against the bunker's models, also tries the
  yaw down the stair, and takes a burst anywhere in the room: room frags
  went from 3 to 15 in 40 `bas` matches (bot-combat.md 6.5.2).
  (`bots::objective::tests::a_bas_planter_lobs_a_frag_into_a_held_charge_room`.)
- A standing base is breached with rockets and tank shells (below).

The breach:

- An attacker with no loaded rocket launcher (`BotView::rocket`: `weaponClass
  rocketlauncher`, clip or reserve, the one in hand first, else any) walks to
  the launcher lying about with a round left (`BasView::launchers`, off
  `ScriptRuntime::weapon_items`) that bends its way to the breach stand
  least (10.21) and taps use on it, the retrieval
  pickup's tap (section 4.2): walking over a weapon it does not carry takes
  nothing (`cod11-items.md` 1). It passes over one within 300 units of a
  standing base of the other side's (inside that bunker's walls).
- With both primary slots full the pickup drops the weapon in hand, or slot
  1's with the pistol out, never the pistol (`cod11-items.md` 5, cases 2 and
  4). So the bot first draws the primary it would rather lose
  (`Bot::swap_out`, `BotView::primaries`): an empty one before a loaded one,
  then one of the kind it fetches, then not the gun it fights with; with a
  slot free it draws nothing. Trap: reading only the first launcher held, an
  empty bazooka beside a loaded panzerschreck read as none, and a bot with its
  gun out traded the gun, then launcher after launcher, for five minutes with
  no breach (mp_foy, shooting, seed 15).
- With a launcher in hand it walks to a breach stand. `Server::breach_stands`
  picks once per base and graph a node in each of 16 sectors round the base,
  400 to 1000 units off (nearest 600), from whose standing eye a rocket
  strikes the base's model or bursts within 64 units of its origin
  (`breach_aim`: the world's missile trace and the meshes of script models and
  vehicles within 1564 units of a base, under the missile's clipmask). The bot
  takes the stand nearest its own side's nearest base, and the next one after
  2 s there with no shot.
- Wherever `Server::breach_shot` (from its muzzle, 400 to 1500 off) finds a
  shot, it stops, draws the launcher, rests the view on the aim, fires and
  reloads until the launcher is dry, then fetches another. With shoot on a
  visible enemy comes first: the gun, else the pistol, comes out over the
  launcher, and no rocket goes at a player.
- No breach rocket goes while another player's box crosses its line, where it
  would burst within 320 units of the muzzle (`BREACH_CLEAR`; the base's mesh
  reaches toward the shooter), or where a ray along the edge of the sighted
  spread cone (eight rays, 4 degrees, the bazooka's and panzerschreck's
  `adsSpread`; the panzerfaust's 3.5) meets anything within 320
  (`spread_clear`). Trap: a 320-unit range floor alone left a bot killed by
  its own splash in most four-bot rounds; the line's middle alone let the
  spread carry a rocket into the cover by the stand on mp_foy, and on mp_italy
  a bot fired twice into the Sherman (`script_vehicle` at (-3043, -2347, -40),
  190 units on, 1290 from the base, outside the 1200 the models were then
  taken within) and died of the second.
- Those checks hold only at the sighted floor, so the shot also waits for
  `aimSpreadScale` to return to 0 (`BotView::spread_scale`): a turn while the
  sights rise adds to it (`adjust_aim_spread_scale` adds nothing once
  `fWeaponPosFrac` is 1, and the decay takes a few frames). VERIFIED
  (measured, ours, release, UO install, four-bot shooting gate, mp_kursk seed
  11 on 85b67024): the axis bot at the stand (778, -10551, 392) turned about 7
  degrees with its sights half up, fired 3 ticks after they were up, and the
  rocket left along (-0.916, -0.420, -0.010) against the aim's (-0.953,
  -0.303, 0.011), 7 degrees off where `spread_clear` clears 4; its splash
  killed it (72, `MOD_PROJECTILE_SPLASH`, tick 15068).
  (`bots::objective::tests::a_bas_attacker_with_a_rocket_walks_to_a_stand_and_fires`.)

Tanks:

- A bot fetching a launcher, or walking to a stand with one, boards a tank
  within 900 units (any vehicle's 400 off a far objective stays the rule
  for the rest). In the driver's seat its objective is the other side's
  standing base it has a shot at, else the nearest, driven to as any goal
  (section 10.3); an enemy in reach still comes first.
- `Server::shell_view` deals each such base a `shot` and `laid`. The shot is
  a point on the base 400 to 2000 units from the gun's muzzle
  (`tag_flash`) that a shell aimed there strikes, the breach test above
  less the spread cone (a shell has none) and passing the tank's own hull.
  `laid` is whether a shell fired now, along the line
  `vehicle::fire::main_gun_sight` reads off the posed turret and the
  driver's last aim point (the fire call's own bend), strikes the base, with
  no body on foot across it. Both trace the shell's fall (vehicle shells fly
  `TR_GRAVITY`, `game::missile` `fire_rocket`), in eight chords, and the
  shot's aim is lifted by the fall over the flight (`shell_lands`, 16 units
  at 2000). Trap: traced straight, the allied Shermans on mp_foy laid on the
  western axis bunker (-2502, 2264) from the south, and every shell fell
  into the rise in front of it about 345 units short (seed 7, shells from
  (-2570, 328, 173) bursting on the world at (-2515, 1920, 74)): 114 allied
  shells over 8 seeds, 20 on a base.
- With a shot the hull holds and the view goes from `tag_chasecam` onto
  the point: the round bends toward where that view meets the world, up to
  5 degrees of pitch and 2 of yaw off the barrel (coduo-vehicles.md 13),
  so a view laid from the camera brings the shell onto the point where one
  laid from the muzzle passes over it by the camera's height. The gun fires
  whenever `laid` holds, shooting on or off, as a breach rocket does. An
  SU-152 or Elefant holds `upmove` as well, which turns its hull to the
  view (coduo-vehicles.md 2). A gun that has not lain on the base for 10 s
  gets the driver out; the 90 s ride clock waits while it shells.
- The other side's tank holds its new driver 15 s for the capture (7.1):
  the driver sends no keys and counts no stall or idle time meanwhile.
  Trap: read as stalls, the wait got every driver of an enemy tank out
  before the hull was his, and an SU-152 on mp_kursk was boarded, held and
  left five times over at one spot, its gun pointing away from the base.
- Satchels: none. One comes at battle rank 3 only (7.1) and bursts for 500
  at most, 2% of a stock base.
  (`bots::tests::a_bas_tank_driver_shells_a_standing_base`,
  `a_turretless_tank_turns_its_hull_onto_the_base`,
  `a_driver_waits_out_a_tank_capture`.)

The axis's wins at mp_foy and mp_kursk (2026-11-13, 8 seeds each, per side,
counted off throwaway prints: shells fired, shells on a base, driver ticks
by state), VERIFIED (measured):

| | mp_foy axis | mp_foy allies | mp_kursk axis | mp_kursk allies |
|---|---|---|---|---|
| shells fired, before the fall | 611 | 114 | 739 | 476 |
| shells on a base, before | 455 | 20 | 717 | 320 |
| shells on a base, after | 523 | 117 | 722 | 321 |
| ticks laid on a base, after | 30650 | 6329 | 41685 | 19115 |
| ticks with a shot, line not on it | 409 | 3649 | 2508 | 2934 |
| ticks driving (of them under 30 units/s) | 10385 (3926) | 15918 (5852) | 13697 (4377) | 14877 (5417) |
| turretless ticks | 0 | 0 | 1010 | 11559 |
| rides got out of | 89 | 65 | 79 | 84 |
| hulls of this side's lost | 22 | 0 | 8 | 3 |

- After the fall fix the allies' laid shells hit as the axis's do (112
  fired laid on mp_foy, 117 base hits; 320 and 321 on mp_kursk), and the rounds still go to the axis 16 in 16. What is
  left is where the tanks stand. Nearly every base shell comes from a tank
  of the other side's, captured where the map parks it by the bases it
  guards: the allied bots' own tanks, driven from their spawn at bases
  9000 to 14000 units off, made no shell on a base in 8 seeds (mp_foy's
  (-5086, -8199) 12 rides, mp_kursk's (-545, -15590) 8). VERIFIED (each
  map's entity lump): mp_foy's Shermans stand 640 (-1398, -7399), 650
  (-3387, -4572), 730 (3624, -5489) and 1100 to 2000 (-3788, -7340;
  -4519, -6585; -4437, -6020) from an allied base, and those six gave the
  axis 1200 to 6900 laid ticks each. Its Panzers by the axis bases stand
  407 (3418, 2835), 420 to 460 (1644, 5973; 767, 6183), 497 (2541, 3022),
  631 (-2012, 2662) and 686 (-2996, 2740) off; captured, (2541, 3022) gave
  the allies no laid tick in 4 rides, (-2012, 2662) 516 in 2, (-2996, 2740)
  4 in 2, and the allies reached the others too seldom to count. mp_kursk's T-34s
  at (-6259, -11435) and (-4722, -12152), 700 and 1850 from the allied base
  at (-6576, -12040), gave the axis 22800 laid ticks; the allies' best was
  the Panzer at (-1268, -3035), 13300. The allies' other captures there
  are the Elefants (turretless, slow to turn: 11559 ticks, 2934 with the
  line off).
- INFERRED (the counts above): the parking is the map's, and a human
  capturing those Panzers would find them as close to their bases, but he
  would back off for a line; ours shells only from where a shot is found
  on the way. A back-off for a tank inside 900 units with no shot (to 1100
  out) changed none of it (mp_foy 20784, mp_kursk 16306, both 16 axis
  wins; not kept). What would move it is a stand search for hulls, as
  `breach_stands` does for a body.
- The stand search for hulls, tried 2026-11-14 and not kept (commit
  1c0e9fdfc, backed out after it): a driver with no shot from where it
  stands drove to a firing spot, per base 16 sectors by 3 bands 500 to
  1800 units off, the band's middlemost graph node a hull fits on whose
  muzzle, turned to the base, `shell_aim` finds a shot from, the nearest
  by drive over the hull's nodes (a spot reached with no shot for 2 s
  given up for the next, picked again every 15 s). With it the view was
  raised by what the gun's bent line lacked of the aim's pitch: on mp_foy
  seed 7 an allied Panzer at (957, 4335, -104) with a shot at the base at
  (1228, 6157) had its gun 2.5 degrees under the 4.9 it needed (the
  camera's view met the rise short of the base), and lay there unlaid.
  VERIFIED (measured, mp_foy, seeds 1 to 8, per driver tick, counted off a
  throwaway print):

  | | axis off | axis on | allies off | allies on |
  |---|---|---|---|---|
  | ticks laid on a base | 32889 | 31147 | 3123 | 10811 |
  | ticks with a shot, line not on it | 265 | 523 | 2283 | 2871 |
  | ticks with no shot (driving to a spot, on) | 14437 | 16506 | 16260 | 23539 |
  | rounds won | 8 | 8 | 0 | 0 |

  The allies' laid ticks went up 3.5 times and their bases destroyed
  from 5 to 8 in 8 rounds, and mp_foy still went to the axis 8 in 8.
  INFERRED (the counts): the allies' own Shermans park 9000 to 14000 off
  the axis bases, so their drive to a spot outlasts the axis's shelling
  from the Shermans captured beside the allied bases; a spot does not
  change who reaches a hull first.
- The five maps with the spots (the stock-health `bot_match` below, same
  seeds, master df82d8f0a), VERIFIED (measured):

  | map | before mean | after mean | before wins axis-allies | after |
  |---|---|---|---|---|
  | mp_foy | 20789 | 22186 | 8-0 | 8-0 |
  | mp_italy | 16081 | 22119 | 8-0 | 5-3 |
  | mp_kursk | 16799 | 17924 | 4-4 | 5-3 |
  | mp_ponyri | 25439 | 23989 | 4-4 | 5-3 |
  | mp_rhinevalley | 18531 | 18899 | 6-2 | 4-4 |
  | all 40 | 19528 (13759 to 33799) | 21023 (13799 to 35479) | 30-10 | 27-13 |

  Every run ends on its bases both times. Each map's mean moved inside
  its 8 seeds' spread, so the spots were not kept. mp_rhinevalley, whose
  6 common seeds went 20944 to 23362 on the mean with the shell's fall
  traced (above), runs 18531 on all 8 seeds at this master and 18899
  with the spots, inside their 14899 to 25099: no regression at this
  tip, and the spots do not move it.

Out of rounds:

- A bot with both weapons spent draws the gun it still has. With no round
  anywhere it fetches the nearest weapon lying within 1500 units with a round
  in clip or reserve (`BasView::guns`, `DRY_FETCH`;
  `ScriptRuntime::weapon_items` reads a drop empty only when count and clip
  both hold -1, `cod11-items.md` 8; a clip-only test passed over reserve-only
  drops), and uses `kill` after 10 s only with none in reach or once that
  fetch is given up. Every shoot-on `kill` in six mp_foy rounds was a dry one;
  two were a planter dry in its charge room whose charge was then defused
  (seeds 1 and 7).
- A shooting bot with only a rocket left (no gun, pistol dry) that gave up on
  an enemy it could not fire at (section 3, the futile enemy) fetches a gun,
  never a launcher, within 800 units (`Bot::unarmed`, `ARMS_FETCH`). Trap: on
  mp_foy seed 23 an allied planter and the axis defender, each with a loaded
  launcher and a dry pistol, stood in one charge room for 5 min: eight plants,
  seven defuses, no shot. The full 1500-unit reach cost seeds 7 and 11 a
  minute and more.
- A launcher or gun the body has come no 32 units nearer to in 20 s (a node
  over it, or a tap that takes nothing) is passed over for a minute.
- mp_rhinevalley's panzerschreck at (1938, -2254, 2054) (`spawnflags 9`,
  suspended: `FinishSpawningItem` keeps its origin, cod11-items.md 14.9)
  lies in a corridor running along x, floor 2016 at x 1938 to 2038, 2000
  at 1874 and stairs down to 1940 by 1700. The 2026-10-20 run below logged
  three taps at it that took nothing, with the item dropped to (1938,
  -2254, 2017) as vcod then placed it. Rechecked 2026-11-17 on 415c5f50a
  with a lone allied `bas` bot holding its rifle and an empty bazooka (the
  swap case, `Bot::swap_out`), set down at (2002, -2254, 2017), (1874,
  -2254, 2001) and (1700, -2254, 1940): it had the panzerschreck in hand
  after 21, 28 and 292 ticks, and with the old drop to 2017 forced back
  (a throwaway switch) after the same taps. VERIFIED (measured, ours,
  release, UO; `bots::a_bas_bot_taps_mp_rhinevalleys_corridor_launcher`).
  INFERRED (not rerun at a5c81855): the refusals were the bot's own read
  of that day, the first launcher held, which 6df179540 replaced the same
  morning (the trap under "The breach"): the panzerschreck taken beside
  its empty bazooka read as no rocket, so the bot came back for the item
  respawned (`spawnflags & 8`, cod11-items.md 7), which a full
  panzerschreck cannot take.
- An LMG bot whose target's pitch lies past 45 degrees does not deploy, or
  breaks the bipod down, as for a target past the yaw cap, and draws the
  pistol when it has a round
  (`bots::fight::tests::an_lmg_target_past_the_pitch_clamp_breaks_the_bipod_down`).
  A deployed LMG's view stops 45 degrees from level (`PM_UpdateViewAngles`,
  coduo-movement.md 7). The clamp measures from `proneTorsoPitch`
  (`cap_prone_pitch`), and so does the brain once the body is deployed or
  prone (`BotView::lmg_pitch_from`); standing and not deployed it measures
  from level, the deploy's prone torso not yet laid on the ground (2026-11-17,
  `bots::fight::tests::an_lmg_pitch_clamp_measures_from_the_prone_torso`:
  prone with the torso 20 up a target 53 up is fired at, with it 20 down one
  35 up breaks the bipod down). VERIFIED (measured, ours, master 447d904f,
  mp_foy seed 21, `BAS_TRACE=1 BAS_TRACE_EVERY=20`): before it, a planter in
  the charge room at (3530, -4832, -169) and a defender in the bunker over it
  (3611 to 3642, -4705, 14), 170 to 260 apart across the hole, both deployed,
  fired 75 MG34 and 59 .30 cal rounds into the hole's lip (the rounds left
  under the line, inside the 2-degree trigger cone), drew no `D;` line, hid
  from each other by the futile-enemy rule, and the defender defused all three
  plants (ticks 7385 to 11596).

The graph over a breached base:

- The way into a breached base opens only when its walls go. The server builds
  the graph without the `rubble` brushes (`World::rubble`; out of the way
  except over a dead base) and rebuilds it on its own thread over the brushes
  the script has linked and unlinked once that count (`GameHost::brush_links`,
  bumped by `delete`, `notSolid` and `solid` on a brush model) holds still 2 s
  (`Server::relink_nav`). The cache keys on which submodels clip, so a restart
  that puts the walls back finds the old graph.
- The flood reaches 512 units past every bas entity as well as the spawns
  (`World::nav_cover`). Trap: mp_italy's western axis bunker (-4556 3760) lay
  outside the spawns' margin, the graph stopped at x -4603, its charge room
  had no node, and the four-bot shoot-off seed 11 looped on 47 defuses. The
  ignored census `every_uo_maps_spawns_reach_the_fight`
  (`tests/nav_census.rs`) checks all thirty stock charges on the graphs it
  builds for the five bas maps.
- Only bas entities widen the flood. Off the stock UO maps' entity lumps,
  the other gametypes' entities past the spawns' box and its margin are
  sd's `bombtrigger` `trigger_lookat`s (mp_rhinevalley's at -54237 21978,
  mp_sicily's -14244 11339, mp_foy's -11477 4450, among others) and
  mp_rhinevalley's `script_origin` `jesse1` (-7522 -8122 2299, gameobject
  `bombzone`); every `bombzone_A` and `bombzone_B` lies inside. VERIFIED.
  UO's `sd.gsc` turns the `bombtrigger` off at the start (2128-2129) and
  moves it onto the planted bomb (2244-2245), so where the map parks it is
  never walked to; no MP script names `jesse1` (VERIFIED, every `.gsc` in
  the stock UO paks). INFERRED: neither needs the graph, so `nav_cover`
  stays bas only.
- Engine rules this needed: a brush model's clip follows a bare `origin` write
  (the rubble's lift), and a respawned brush entity links its model again (a
  restart's walls).

Assets:

- VERIFIED (`pakuo00.pk3` `weapons/mp/bazooka_mp`, `panzerschreck_mp`,
  `panzerfaust_mp`): `weaponType projectile`, `weaponClass rocketlauncher`,
  `damage 1000`, `explosionRadius 256` with 100 inner and 10 outer, `clipSize
  1`; the bazooka and the panzerschreck `maxAmmo 3` and `reloadTime 6` with no
  `reloadEmptyTime` (their dry reload takes `reloadTime`, `cod11-combat.md`
  1.7), the panzerfaust one round. `scr_bas_basehealth` defaults to 24500,
  "700 tank shell * 35" (`bas.gsc` 351): 25 direct rockets a base.
- VERIFIED (mp_foy's entity lump): 32 `mpweapon_bazooka`, `_panzerschreck` and
  `_panzerfaust` lie about, most with `wait 15` (a few 25, some none); six are
  `script_gameobjectname bas` with `count 3`, one per base about 145 units
  from its origin beside its rocket crate, inside its bunker.
- INFERRED (ours, `GameHost::shot_models`): a rocket strikes a base's script
  model mesh before it reaches the origin, so the breach rides the direct
  `G_Damage` on a `takedamage` model (`cod11-combat.md`, the shell direct
  hits).

Measured: ours, release, UO install, `scr_bas_basehealth 3000` for the `bas`
gates in `tests/bots.rs` (`uo_bots_breach_bases_until_a_bas_round_ends`, two
bots, shoot off; `four_uo_bots_end_a_bas_round_without_shooting`;
`four_shooting_uo_bots_end_a_bas_round`) unless a line says stock
(`BAS_HEALTH=24500` there, `SET=scr_bas_basehealth=24500` in `bot_match`).

- Stock health (2026-11-13, master 55164194d against the tanks above,
  `bot_match UO=1 GAMETYPE=bas BOTS=4 TICKS=38000`, all five maps, seeds 1
  to 8, 40 runs each), VERIFIED (measured). The round's length is the tick
  of its `W;` line, 10 s (`scr_bas_endrounddelay`) past the last base; one
  with none by tick 38000 ran out the 30 min clock (a draw logs no `W;`,
  and on the stock maps a clock run out is always a draw: 10.25). Before: 37 of 40 end on their bases, mean 27896,
  median 27659, 18399 to 35479; mp_foy 27352, mp_italy 29894, mp_kursk
  28214, mp_ponyri 28155 (three draws, 2 bases each), mp_rhinevalley 25962.
  The bases took 5548 direct rockets (1000) and 16 shells (700) in all
  (counted off a print in `GameHost::damage_nonclient`, not kept): a
  tank's driver laid its gun only on players and vehicles, those 16 shells
  among them, and nothing else reached a base (no satchel, no artillery). A round was 25 rockets a base, four a launcher at most, with
  the walk to the next launcher between. After: 37 of 40 end on their
  bases, mean 20287, median 20399, 13199 to 28979; mp_foy 20659, mp_italy
  20546, mp_kursk 16266, mp_ponyri 23596 (one draw), mp_rhinevalley 20946
  (two out of time: seed 2 at 3 bases to 2, seed 5 even). Every map is 4500
  to 12000 ticks shorter on the mean, past its 8 seeds' spread. The bases
  took 3932 shells of 700, 52 of 2500 and 1972 rockets. mp_foy and mp_kursk
  went to the axis 16 times in 16 (before 8 in 16); mp_italy 6 to 2, the
  other two even. With the shell's fall traced ("Tanks"): 39 of 40 end on
  their bases, mean 20119, median 19819, 13339 to 34879; mp_foy 20042,
  mp_italy 19299, mp_kursk 16329, mp_ponyri 22188 (one draw),
  mp_rhinevalley 22996 (all 8 end; its 6 seeds that ended before run 20944
  to 23362 on the mean, inside their spread of 16000 to 32000). The bases
  took 4589 shells of 700, 60 of 2500 and 1799 rockets. Wins: mp_foy and
  mp_kursk axis 16 of 16 (above), mp_italy axis 7 of 8, mp_ponyri allies 4
  to 3, mp_rhinevalley allies 5 to 3.

- The other gametypes (2026-10-15, two bots, seed 7,
  `tests/bot_objectives.rs`): `ctf` on mp_cassino with shoot on, a flag taken
  at tick 1351 and captured 1342 ticks later (shoot off, both bots take a flag
  and wait in their goals for good); `dom` on mp_cassino, shoot off, the first
  flag at tick 843 and 4 more in the 60 s after; `hq` on mp_cassino with shoot
  on, a radio held at tick 1102 (shoot off, the two contest it for good). No
  script abort. VERIFIED (measured).
- `ctf` on mp_cassino, `tests/bot_objectives.rs`
  `uo_bots_take_and_capture_a_flag_on_cassino`'s set (two shooting bots, a
  pickup within 3000 ticks, a capture within 4000 more), the 80 even seeds
  2 to 160: 80 took a flag and 10 captured, on c6d7e1bd9 and with 10.8's
  changes alike (seed 146 captured on the second only, seed 54 on the
  first). The test's comment had 54 before the jump cue and 47 on
  2026-10-21. VERIFIED (measured, 2026-11-14). Traced in 14.15: every
  seed has drawn the same spawns since 777a5d9c3, and a lone carrier
  waited at home for good.
- Current numbers (2026-10-20, master a5c81855 against the weapon rules above,
  the four-bot shooting gate, all five maps, seeds 1 to 11 odd), VERIFIED
  (measured): all 60 runs end on their bases. After: mp_foy 10359 to 14239,
  mp_italy 9979 to 15059, mp_kursk 11339 to 16299, mp_ponyri 10379 to 16939,
  mp_rhinevalley 9879 to 14219, mean 12496 (before 12032). Every swap pickup
  logged (61 before, 56 after) dropped an empty weapon, and no plant or defuse
  settled on a cursor hint: the gun-for-gun trade and the swap at a charge did
  not come up, and rest on unit tests. What moved runs is the launcher list no
  longer fetching an empty launcher: on mp_rhinevalley seed 5 an allied bot
  with an empty bazooka had tapped another empty one three times, then an
  unreachable one at (1938, -2254, 2017) three times; without that it reached
  the fight earlier and the allies' third breach waited on the axis sniper's
  kills (8234 to 12953, before 8012). The old list alone restores master's
  ticks on mp_rhinevalley seeds 1 and 5 (10179, 10039).
- Shoot off and two bots (2026-10-18, master 7256c89c, seeds 1 to 11 odd, all
  five maps): every run ends on its bases, shoot off 6179 to 9559
  (mp_rhinevalley seed 7 slowest), two bots 9519 to 12539; no shoot-off run
  defuses a charge. VERIFIED (measured).
- Superseded rounds, one line each:
  - 2026-10-15: `bas` on mp_foy, two bots, shoot off, `scr_bas_basehealth 0`:
    a charge at tick 2020 on the axis hq, gone off 1199 ticks later. VERIFIED
    (measured).
  - 2026-10-17, first breach gates: two bots shoot off ended at 13539; four
    shoot off defused every plant after the first for 33 min; shooting over
    seeds 1 to 23 odd ended at 11059 to 29459. Before the reload fix a bot
    fired one rocket and stood on a launcher that never reloaded; before the
    shell direct hit a base took nothing. VERIFIED (measured).
  - 2026-10-17, before the defuse split: four bots shoot off, seeds 3 and 7,
    planted 97 and 113 times and defused nearly all for 29 min; after, seed 5
    still looped (the second bot called home 67 times); the shooting seed 7
    stood twenty minutes before the futile-enemy rule. VERIFIED (measured).
  - 2026-10-18, before the near-only defuse, the clock rule, the blast keys
    and the backing: shoot off looped on seeds 17 and 19 (64 to 68 defuses);
    after, shoot off 6459 to 7559 with no defuse, shoot on 8559 to 20059. The
    planter's guard alone (8 s) ended one seed in eight. VERIFIED (measured).
  - 2026-10-18, before the nav cover, the `delete` notify
    (cod11-gsc-object-model.md 14), the dry fetch and the rocket read:
    mp_italy shoot off seed 11 looped on 47 defuses, mp_foy shooting seed 11
    hit a `_spawnlogic::Player_WaitForDeath` script error; after, all 96 runs
    ended. VERIFIED (measured).
  - 2026-10-18, the gun fetch at 800: mp_foy shooting seeds 1 to 23 odd 9899
    to 17779, mean 12972 (master 13517), seed 23 14979; on master 35198659 two
    of 36 runs moved. VERIFIED (measured).
  - 2026-11-17, the rule's leftovers (backlog: mp_kursk seed 5's midfield
    endgame, mp_foy 7, 15 and 5 and mp_italy 1 slowed): the slowed seeds
    were traced on 2026-10-19 (the next line: each parts at the first round
    one run fires and the other does not, the rule acting as written), and
    mp_kursk seed 5's stretch is the open-field fight below, not a held
    room. Bot choices draw off each bot's own generator since (section 8).
    With the torso read (above) against level, the stock-health
    `bot_match` (the held-room line's set and switch) moves mp_foy seeds 2
    (19100 to 17980) and 3 (20240 to 16600) and no other of 16; mp_foy's
    mean 20900 to 20305, deaths 49 to 43, mp_kursk unchanged at 17138.
    VERIFIED (measured).
  - 2026-10-19, the LMG pitch rule against master 447d904f: 27 of 36 runs on
    the same tick, mean 12452 to 12176. The four slower runs, traced with the
    rule's clamp toggled to 90 degrees, part at the first round one run fires
    and the other does not, not by the rule. VERIFIED (measured).
  - 2026-10-19, the pit rule (bot-navigation.md section 3) on ee4c0d0b: 36
    runs end, mean 11590; the rule fired on none (a first form without the
    spawn test fired on mp_italy seed 5). VERIFIED (measured).
  - 2026-10-19, one generator per bot (section 8), submodel ladders and the
    closed breach cone, on c05581d6: 36 runs end, none with an own-rocket
    kill, mean 12143 (before the cone fix mp_kursk 11 ended at 19799 on one).
    VERIFIED (measured).
- Runs part on luck. INFERRED (code: `ClientSim::fire_recoil` takes
  `rand_from(&mut self.rng)` per round in `Server::replay_moves`): every round
  fired moves the shared spread and recoil draws after it, as on retail, so
  two runs part at the first round one fires and the other does not. Since
  2026-10-19 bot choices draw off each bot's own generator (section 8, "One
  generator per bot").
- mp_kursk seed 5's slow stretch (master 7256c89c, ticks 10303 to 15142; 12413
  to 18055 on 447d904f): both sides down to a breached last base, all four
  bots crossing toward each other's and fighting in the open between (2500,
  -4000) and (3700, -9700) (18 kills on 447d904f, none in a charge room); not
  a room held against attacker after attacker. VERIFIED (measured).

Rejected (ours, shooting gate):

- Regroup for a planter of the other side's breached last base (mp_kursk,
  seeds 1 to 11 odd): waiting 600 to 750 off the charge up to 30 s for a
  teammate farther out (slower; seed 5's planter waited by the axis spawn and
  died); the same only for a teammate 64 units nearer in 3 s (seed 1 10879 to
  18979); the same only after a life ending within 1000 of the charge (all 36
  runs on master's tick). VERIFIED (measured). INFERRED: a plant made at once,
  before the defender is back, wins more than it loses.
- Endgame rules, both sides down to one breached base (master 1080e30d, five
  maps, seeds 1 to 11 odd): the defender stays home (mp_kursk seed 7 never
  ended, 12 defuses in 29 min); it backs only a ticking charge (mp_kursk seed
  5 to 26199); a planter waits outside the blast while the other side has two
  alive and no teammate is near (mp_kursk seed 9 9839 to 23279). VERIFIED
  (measured).

## 8. Bot management

vcod's own extension, with nothing on retail to match beyond the paths a
bot joins and leaves by. `crate::botmgmt` holds the rules and the name
pool, `server/bot_admin.rs` the pass that runs at the top of the bots'
tick (every 500 ms, or the tick after an `addbot` or `removebot`) and
the commands. Every server runs that one copy over its `AdminHost`
hooks: CoD1's `Server` implements them there, `Cod2Server` and
`Cod4Server` once in `engine/bots.rs` over each game's `BotGame`.

- Names. VERIFIED: 1.1d's `ClientUserinfoChanged` (game.mp.i386.so
  0x520f4) copies the userinfo `name` into the client's 32-byte buffer at
  `client+0x212c`, stopping once 31 bytes are written, and drops a `^`
  code whose low three bits are 0. Every pool name with `[BOT] ` and a
  two-digit suffix fits in 31 bytes and carries no `^`, `\`, `"`, `;` or
  `%` (the test `the_pool_holds_a_hundred_distinct_names_that_fit`). The
  draw has its own generator, so a name never moves the server's `rand()`
  draws the seeded bot gates replay.
- One generator per bot. Retail's game module and engine draw libc
  `rand()`, one process-wide sequence: the spread (`gunrandom` 1.1d
  `0x3d4ac`, combat doc 2.2), the melee roll (`rand() % 5`), 1.5's and
  UO's fire recoil (`BG_WeaponFireRecoil`, cod15-movement.md 6), a
  missile's tumble and the stuck push (VERIFIED, each in its doc). vcod
  keeps them on the server's one generator (`Server::rng`, glibc's on
  CoD1, map-cycle doc 4.8.1), in the
  order its tick takes them. The bots are vcod's own and have no retail
  draw: VERIFIED, `cod_lnxded` 1.1d, no call to `rand@plt` (0x804a5d8)
  in `SV_AddTestClient` (0x808753c..0x8087800) or `SV_DirectConnect`
  (0x8085498..0x8085eec), and a test client sends no usercmd
  (cod11-gsc-object-model.md 25). So each bot draws its brain's
  choices and its path's (`nav::Follower::waypoint`'s roams) off its
  own `Bot::rng`, and a bot's seed and challenge come off a stream of
  their own (`BotAdmin::seed_rng`, reseeded by `Server::test_seed_rng`):
  adding a bot moves no shared draw, and one bot's choice moves no
  other's (`server::bot_admin::tests::adding_a_bot_draws_nothing_off_the_shared_rand`).
  Until 2026-10-19 the path's draws, a bot's seed and its challenge
  came off `Server::rng`, so every roam pick by any bot moved every
  later spread and recoil draw.
- Joining. A bot connects as `--bots` always did: two draws off the
  bots' seed stream in that order, the first free slot from `sv_privateClients` up, and the
  team menu answered with its side. `--bots` deals allies, axis, allies in
  turn, which balance reproduces with no humans, so the seeded gates keep
  their games.
- Team moves. A move answers the team menu (`mr <id> <team menu> <team>`)
  on the bot's behalf and clears its answered menus, so the weapon menu the
  switch reopens is answered again. INFERRED from stock `tdm.gsc`'s menu
  handler (pak5.pk3 `maps/MP/gametypes/tdm.gsc` 303-307): a player
  answering his own team while playing is ignored, one changing team while
  playing suicides first. The planner only moves a bot whose
  `sessionstate` is `dead` or `spectator`, so no move costs a death.
- Counting. Sides come from `pers["team"]`, which the team menu sets at
  once (`sessionteam` waits for the spawn); a bot still joining counts on
  the side it asks for. A human counts toward `vc_bot_minplayers` once his
  `pers["team"]` is `allies` or `axis`. VERIFIED: stock `dm.gsc` sets
  `pers["team"]` to the team menu's answer too (pak5.pk3
  `maps/MP/gametypes/dm.gsc` 267).
- Leaving. A removed bot goes through `SV_DropClient` with
  `EXE_PLAYERKICKED`, so the game's `ClientDisconnect` and the drop notice
  run as for a kick, and the slot frees at once (a bot leaves no zombie).

### 8.1 The CoD2 and CoD4 menus

A CoD2 or CoD4 bot answers the menus a player would (`bots/menus.rs`,
`bots/cod2.rs`, `bots/cod4.rs`). VERIFIED (the code) for each rule
below.

- CoD2: `serverinfo_<gametype>` is answered `close`. The team menu takes
  `autoassign` in `dm`, else `allies` and `axis` in turn. The weapon menu
  takes a weapon the bot's nationality offers and the `scr_allow_*`
  cvars allow, the one the fewest other bots carry, so a side spreads
  over the menu.
- CoD4: the team menu takes `allies` and `axis` in turn (`autoassign` in
  `dm`), then the class menu (`changeclass_marines`,
  `changeclass_opfor`) takes a stock class through `changeclass`
  (assault, spec ops, heavy gunner, demolitions, sniper), the one the
  fewest other bots carry.
- A new level (`map`, a passed vote, `map_restart`, `fast_restart`,
  `map_rotate`, a level end), round or rotation keeps the bots, and each
  answers the menus the level opens again. A new map builds a new graph.
  A CoD2 `sd` round opens no menu, and the bots play on.

## 9. Team play

vcod's own, with nothing on retail to measure against. `bots::team` holds
the rules; the server applies them once a frame with the whole team in
hand (`Server::bot_think`'s view pass) and puts the answers in each bot's
view.

- Per-round deal. The rank that deals out S&D sites and `re` objectives
  is the team shuffled by the level's `sv_serverid` (`team::round_rank`),
  which every `map_restart` moves on, so a bot that guarded A last round
  may guard B this one. Until 2026-10-20 it was the bot's place by slot,
  and the same bot went to the same site every round of a map. United
  Offensive's `ctf`, `dom`, `hq` and `bas` still deal by slot (`UoView`'s
  rank: odd ranks defend in `ctf`, the flag picks in `dom`, the bases in
  `bas`). The shuffle there, tried 2026-11-17 and not kept: VERIFIED
  (`pakuo01.pk3` `ctf.gsc`, `dom.gsc`, `bas.gsc`: each restarts its rounds
  with `map_restart`; `hq.gsc` has none). VERIFIED (measured, ours,
  release, UO, 10 bots, 6000 ticks, mp_arnhem, mp_berlin, mp_cassino and
  mp_sicily): `ctf` seeds 1 to 8 took 56 flags before and 41 after,
  captured 9 and 11, stalled 195 and 381; `dom` seeds 1 to 4 captured
  243 flags and 212, ended 7 levels and 4, stalled 1436 and 665. INFERRED:
  the shuffle only redeals which bot plays which part, so both sides'
  counts falling together is either the seed spread or a rule elsewhere
  that reads the slot order (the `ctf` posts and escorts deal by slot);
  not traced. Measured again 2026-11-26 with a control: the spread
  (9.3); UO deals per round since.
- S&D attackers go together. Every attacker goes for one site, picked per
  round (`team::round_shift`, `team::site_rank`); the defenders still
  split over both. A failed plant moves the bot on to the other site as
  before.
- Plant cover. An attacker with a teammate held at a plant
  (`linkTo`, inside a zone) within 1500 units guards him from 96 to 250
  units off (`SdView::cover`) instead of making for its own site.
- `re` escort. Only the attacker nearest the carrier
  (`team::ESCORTS`, `ReView::escort`) keeps by him; the rest go ahead and
  hold the ring round the goal he makes for. The carrier himself keeps
  his path keys through a fight and only turns the view to shoot
  (`Bot::carrying`), as a `bas` bot clearing a charge's blast does: before,
  he went `Goal::To` whatever he saw and chased it off the way home.
- Route spreading. On an objective level (`sd`, `re`, UO's `ctf`, `dom`,
  `hq`, `bas`) a plan pays double length on an edge a teammate's path
  ahead still runs along (`nav::CROWD_COST`, `team::crowd`,
  `Follower::crowd`), so a way round up to twice as long is taken over
  the teammate's. Read when a plan starts; `dm`, `tdm` and `bel` plan as
  before, so the `dm` stall runs (`ship_stalls`) are unchanged. CoD2 and
  CoD4 pay it too since section 13 (`BotWorld::SPREADS`).
- Noise answering. On any level with sides, `tdm` and `bel` included,
  only the two teammates nearest a noise go to it (`team::answers`);
  the rest of the side keeps its own way (`bot-combat.md` 7).

`team_tally` has since been folded into `bot_match` (`GAMETYPE=sd`,
`MAPS=`, `TEAMPLAY=` switching these rules per side in one build);
`bot-combat.md` 6.3 re-measures this table there.

VERIFIED (measured, ours, 2026-10-20, release, `--example team_tally`, 8
shooting bots, seeds 1-11 odd, 6000 ticks (300 s) per run, the ten 1.1 maps
that run both gametypes, totals over 60 runs each). Columns: plants,
defuses, pickups, captures, the attackers' round wins, the defenders',
kills. The machine was under heavy load; the runs are tick-driven and
seeded, so load does not move them.

| Build | sd plant | defuse | att W | def W | re pickup | capture | att W | def W |
|---|---|---|---|---|---|---|---|---|
| master (6f1b7fb2) | 217 | 80 | 138 | 154 | 234 | 9 | 164 | 198 |
| shuffle + cover + escort + crowd, attackers split | 186 | 75 | 117 | 160 | 221 | 9 | 184 | 175 |
| crowd alone | 215 | 87 | 124 | 149 | 232 | 10 | 176 | 183 |
| shuffle + cover + escort alone | 211 | 78 | 130 | 149 | 239 | 5 | 182 | 184 |
| all, attackers on one site (S&D) | 232 | 65 | 168 | 105 | | | | |
| all + carrier keeps running (`re`) | | | | | 231 | 18 | 164 | 189 |

The last two rows are the shipped build: the one-site rule touches no
`re` level and the carrier rule no `sd` one.

Spreading attackers over both sites lost S&D rounds: one or two bots at a
site met the defenders' half alone. Sent together they won 62% of the
rounds that ended (168 of 273) against 47% on master. In `re` the
captures doubled (9 to 18); pickups and round wins stay inside the run to
run spread. Captures are still rare: most carriers die on the way, and
the rounds end on eliminations (section 4.2). Section 9.2 finds where:
by the pickup, within 5 s.

### 9.1 Keeping apart (2026-11-11)

A playtest report: in `sd` a whole team moved as one, in a line, bumped
into each other and fell to one burst. Four rules on top of section 9,
on any level with a team objective (`driver::team_objective`), with team
play on, switched together by `Bot::squad` (`bot_match` `SQUAD=`):

- Route noise. Each bot plans with its own cost bias: every 384-unit
  square of the map (`nav::NOISE_CELL`) costs it up to 25% more or less
  (`nav::ROUTE_NOISE`, `Search::noisy`), drawn from a seed of the round,
  team and slot (`team::route_seed`). Two ways of about one length split
  the team; a way twice as long is never taken for it (`nav` test
  `route_noise_splits_plans_over_ways_of_a_length`). INFERRED: a draw
  per edge would average out over a path's many short edges, hence the
  squares. Only where the route pays the crowd cost (`BotWorld::YIELDS`:
  CoD1, 1.5, UO).
- Spacing. Out of a fight and a retreat, not carrying, with no bomb down,
  a bot on a plain run eases its move keys to half (`EASE_KEY`,
  `Bot::spaced`) while a teammate walking the same way (over 60 units/s,
  within 60 degrees of its heading) stands under 200 units ahead of it
  across and 96 up or down, within 45 degrees of its way
  (`team::mate_ahead`, `BotView::mate_ahead`). The keys never go to
  zero, so nothing stalls and no doorway holds.
- Staggered start. The first think alive of a one-life round draws a
  hold of 0 to 2 s (`team::START_HOLD`) off a copy of the bot's
  generator, so its other draws stay where they were (`Bot::start_draw`).
  The bot stands meanwhile; an enemy in sight ends the hold, and a
  carrier never holds.
- S&D attack parts. The round's attackers, ranked by `team::round_rank`,
  get a part (`team::squad`, dealt in `driver::deal_squads`): one
  flanker from three attackers and two from six, and from four up a rear
  guard. A flanker goes for the same site but pays `nav::FLANK_COST` (4,
  against `CROWD_COST`'s 1) on the main group's paths, so it takes a way
  round up to five times as long (where the route pays the crowd cost,
  as the noise), and holds 0.5 to 2 s first so the main group's paths
  are there to plan round. The rear guard holds 2 to 4 s
  (`team::REAR_HOLD`). Defenders keep section 9's site split and get
  the other three rules.

`dm`, `tdm` and `bel` have no team objective: VERIFIED (measured, ours,
`bot_match` `DIGEST=1`, 12 bots, `tdm`, mp_carentan and mp_harbor, seeds 1
and 2, 6000 ticks) their digests match master's bit for bit, and so does
an `sd` run with `SQUAD=none` (mp_carentan, 10 bots, seed 1, 3000 ticks).

Measured: `bot_match`, `GAMETYPE=sd`, 10 bots, the ten 1.1 maps that run
`sd`, seeds 1..=6, 12000 ticks (60 matches a row), retreat, cover and
team play on. The attackers are allies, axis on mp_pavlov. Mate and
packed are the mean over the ten maps of the attacking side's (or the
defending side's) `bot_match` columns. Each leave-one-out row is the
full set with one rule off; "parts off" puts every attacker in the main
group (a flanker still drew its hold from 0.5 to 2 s). VERIFIED
(measured, ours, `bot_match`, master 313e5a35 and `feat/bot-squad`):

| Run | att W | def W | att share | plants | defuses | kills | att mate | att packed | def mate | def packed |
|---|---|---|---|---|---|---|---|---|---|---|
| master | 297 | 259 | 53% | 501 | 214 | 4181 | 147 | 82.9% | 179 | 51.4% |
| all four rules | 283 | 251 | 53% | 470 | 205 | 3984 | 237 | 65.3% | 212 | 49.6% |
| spacing off | 285 | 244 | 54% | 475 | 213 | 4030 | 213 | 69.7% | 196 | 50.7% |
| noise off | 262 | 272 | 49% | 477 | 220 | 4048 | 208 | 70.6% | 196 | 49.9% |
| start hold off | 245 | 275 | 47% | 481 | 243 | 4031 | 228 | 67.3% | 216 | 47.6% |
| parts off | 240 | 277 | 46% | 456 | 225 | 3954 | 230 | 67.0% | 212 | 49.9% |

- VERIFIED (the table): the attackers' packed share falls from 83% to
  65% and their nearest teammate stands 237 units off against 147. It
  fell on every map, least on mp_pavlov (75% to 72%), most on
  mp_hurtgen (61% to 38%) and mp_carentan (93% to 71%).
- VERIFIED (the table): the attackers keep their 53% of rounds. Plants
  and kills per round barely move (0.90 and 7.5 on master, 0.88 and 7.5
  with the rules); there are 4% fewer rounds, INFERRED: the holds and
  the walk make a round longer.
- VERIFIED (the table): each rule left out raises the packed share
  (by 1.7 to 5.3 points) and, but for spacing, cuts the attackers' share
  of rounds by 4 to 7 points. INFERRED: with about 530 rounds a row one
  standard error on the share is about 2 points, about 3 on a difference
  of two rows, so only the parts' and the start hold's drops pass two of
  them. Spacing buys spread alone. None of the four is dropped.
- Parts outside S&D, tried 2026-11-17 and not kept: `re` attackers dealt
  the same parts (`driver::deal_squads` on `ReView::role`, a carrier
  kept in the main group). VERIFIED (measured, ours, release, 1.1,
  `bot_match GAMETYPE=re BOTS=10 TICKS=6000`, mp_brecourt, mp_carentan,
  mp_chateau, mp_dawnville, mp_pavlov and mp_rocket, seeds 1 to 8, 48
  matches, against the build with 4.2's goal holder): attackers' rounds
  123 of 222 (55.4%) to 118 of 209 (56.5%), captures 104 to 108,
  carrier deaths 168 to 151, stalled 1603 to 517. The holder build's
  1518 are one match (4.2); the parts' 479 are mp_rocket seeds 5 and 6,
  bots of both sides near (9900, 5800, 160), off any fight, against 11
  there without them. Dropped by the stall rule (bot-combat.md 1). That
  spot is the documents' room, traced in 4.2.1: guards posted in its door
  held their own side in, and with no post closing a way mp_rocket's
  seeds 1 to 144 stall 41 bot-ticks instead of 936. VERIFIED (measured,
  4.2.1's table). On master fd4cae5a1 seeds 1 to 48 stall 40, all one
  match (seed 33, 4.2.3), against 273 before 4.2.1's fix. VERIFIED
  (measured, ours, release, `bot_match GAMETYPE=re BOTS=10 TICKS=6000
  MAPS=mp_rocket STALLS=1`). Measured again and kept: 9.1.1. UO's `ctf`,
  `dom` and `bas` attackers got none.
- VERIFIED (the table): the defenders, already split over two sites,
  barely move (51% to 50% packed).

`re`, same maps, bots and length, seeds 1..=4 (40 matches a row); the
attackers are allies, axis on mp_dawnville and mp_railyard. VERIFIED
(measured, ours, `bot_match`, same builds):

| Run | att W | def W | att share | pickups | captures | kills | att mate | att packed | def mate | def packed |
|---|---|---|---|---|---|---|---|---|---|---|
| master | 317 | 116 | 73% | 454 | 83 | 3124 | 242 | 68.2% | 168 | 75.9% |
| all four rules | 296 | 134 | 69% | 444 | 92 | 3123 | 334 | 50.8% | 190 | 73.3% |

- VERIFIED (the table): the `re` attackers spread as the `sd` ones do
  (68% to 51% packed); captures and kills hold. INFERRED: their share of
  rounds, 4 points down on about 430 rounds, is inside the noise of a
  difference (about 3 points a standard error); a longer run would
  settle it.

### 9.1.1 The attack parts in `re` again, 2026-11-27

9.1's parts were dropped from `re` for mp_rocket's stall alone, which
4.2.1 fixed. Dealt again as tried then: `driver::deal_squads` reads the
role off `ReView` as off `SdView`, behind the same `Bot::squad` switch
(`bot_match` `SQUAD=`), and a bot carrying an objective stays in the main
group (`bots::driver::tests::re_attackers_get_the_attack_parts_but_the_carrier`).
Measured on 9.1's six maps, against a control as 9.3 measures: master
with each bot's start hold drawn off another constant
(`Bot::start_draw`), the same rules with every match moved. Wins are by
side: the attackers are allies but on mp_dawnville. VERIFIED (measured,
ours, release, 1.1, `bot_match GAMETYPE=re BOTS=10 TICKS=6000`,
mp_brecourt, mp_carentan, mp_chateau, mp_dawnville, mp_pavlov and
mp_rocket, seeds 1 to 48, 288 matches a row, master fd4cae5a1 and the
branch):

| Build | stalled | captures | pickups | carrier deaths | att W | def W | att share | kills |
|---|---|---|---|---|---|---|---|---|
| master | 485 | 639 | 2144 | 957 | 791 | 545 | 59.2% | 10289 |
| master, holds redrawn | 738 | 639 | 2092 | 923 | 766 | 576 | 57.1% | 10216 |
| parts | 691 | 636 | 2143 | 964 | 776 | 544 | 58.8% | 10231 |

- VERIFIED (the table): no count moves past the control's spread
  (pickups 52 apart, attackers' wins 25, stalls 253 between master's two
  rows).
- VERIFIED (the runs, `STALLS=1`): the parts' 691 are 18 matches; 447
  of them are four mp_dawnville matches (seeds 8, 19, 39, 47) with a bot
  held at (335 to 466, -16210 to -16032, 2 to 30), where master's seeds
  23 (121) and 38 (142) stall too. Not traced. None is in
  mp_rocket's documents' room: its 56 are seed 44's 37 at (10315 to
  10470, 5668 to 5758, 160), east of the room, seed 31's 17 on
  bot-navigation.md 3.16's upper floor and seed 15's 2 south of the
  room's door (`MAPS=mp_rocket STALLS=1`).
- VERIFIED (the runs), per map: on mp_rocket the attackers win 82 of
  123 rounds against 104 of 132 and 98 of 135, with pickups 134 against
  159 and 153; on mp_brecourt captures read 69 against 82 and 83. On
  mp_carentan and mp_chateau the attackers win more (219 and 127 against
  215 and 206, 121 and 116). INFERRED: a flanker's longer way costs the
  push where one corridor leads in.
- On 9.1's own set, seeds 1 to 8 (48 matches), master, holds redrawn and
  parts: stalled 0, 156, 186; captures 101, 91, 113; pickups 376, 337,
  356; att W 130, 114, 131; def W 94, 115, 89. VERIFIED (the same runs).
- Kept by the rule above (bot-combat.md 1's stall rule no longer drops
  them). The per-map moves on mp_rocket and mp_brecourt are left for a
  longer run.
- Tried with the parts, not kept: 4.2.3's start rule. VERIFIED
  (measured, the same set): stalled 817, captures 604, pickups 2110,
  with the holds redrawn 804, 604, 2131; with the parts as well 620,
  637, 2147.

Measured again 2026-11-28 on master 53a030b6f, the parts on, with 4.2.3's
start rule (now kept off ladders), 4.2.3's goal holder margin and
4.2.4's edge kept, added one at a time, and a control for each end: the
same build with each bot's start hold drawn off another constant. Same
set and knobs, `STALLS=1`. VERIFIED (measured, ours, release):

| Build | stalled | captures | pickups | carrier deaths | att W | def W | att share | kills |
|---|---|---|---|---|---|---|---|---|
| master 53a030b6f | 691 | 636 | 2143 | 964 | 776 | 544 | 58.8% | 10231 |
| master, holds redrawn | 609 | 621 | 2155 | 959 | 779 | 548 | 58.7% | 10217 |
| start rule | 568 | 633 | 2145 | 962 | 782 | 554 | 58.5% | 10261 |
| start rule, holder margin | 522 | 640 | 2145 | 941 | 774 | 548 | 58.5% | 10243 |
| all three | 254 | 652 | 2143 | 916 | 787 | 530 | 59.8% | 10241 |
| all three, holds redrawn | 562 | 623 | 2119 | 944 | 767 | 563 | 57.7% | 10243 |

- VERIFIED (the table): master 53a030b6f reads as 9.1.1's parts row
  count for count. The stalls fall at each step, but a build and its
  control stand 82 (master) and 308 (all three) apart; captures, pickups
  and wins stay inside the controls' spread (captures 15 and 29,
  attackers' wins 3 and 20).
- VERIFIED (the runs): all three's 254 are 9 matches: mp_dawnville seed
  40 (122) at (339 to 463, -16089 to -16019), the spot above where master
  stalls on seeds 8, 19, 39 and 47, and seed 7 (21) at (93 to 219, -15777
  to -15714); mp_carentan seeds 6, 11, 28, 33 and 43 (52) round (411 to
  604, 1543 to 1824, -41 to 8), where 20 of the 30 mp_carentan windows
  of master and the two controls lie too, and seed 44 (53) at (487 to 545, 3163 to 3236, -24);
  mp_brecourt seed 22 (6), as master. None on mp_rocket.
- Kept all three: each takes a traced stall out (4.2.3, 4.2.4) and moves
  no count past the controls.

The caveat above, settled on seeds 1 to 96 of mp_rocket and mp_brecourt
(seeds 1 to 48 from the six-map runs, 49 to 96 run for this; matches are
seeded alone, so a seed reads the same in either run). "Parts off" is the
same build with `driver::deal_squads` reading the role off `SdView` only,
as before 9.1.1; master's is master fd4cae5a1. VERIFIED (measured, ours,
release, same knobs):

| mp_rocket, 96 seeds | stalled | captures | pickups | carrier deaths | att W | def W | att share |
|---|---|---|---|---|---|---|---|
| master | 159 | 24 | 282 | 108 | 174 | 79 | 68.8% |
| master, holds redrawn | 580 | 40 | 302 | 116 | 180 | 73 | 71.1% |
| master, parts off | 48 | 36 | 302 | 103 | 197 | 63 | 75.8% |
| all three | 0 | 26 | 293 | 104 | 188 | 68 | 73.4% |
| all three, holds redrawn | 218 | 24 | 285 | 117 | 178 | 73 | 70.9% |
| all three, parts off | 526 | 24 | 292 | 106 | 187 | 69 | 73.0% |

| mp_brecourt, 96 seeds | stalled | captures | pickups | carrier deaths | att W | def W | att share |
|---|---|---|---|---|---|---|---|
| master | 57 | 150 | 593 | 305 | 291 | 92 | 76.0% |
| master, holds redrawn | 16 | 170 | 543 | 240 | 279 | 92 | 75.2% |
| master, parts off | 160 | 155 | 571 | 282 | 281 | 105 | 72.8% |
| all three | 13 | 147 | 593 | 288 | 281 | 99 | 73.9% |
| all three, holds redrawn | 16 | 168 | 555 | 256 | 293 | 85 | 77.5% |
| all three, parts off | 14 | 172 | 555 | 241 | 291 | 77 | 79.1% |

- VERIFIED (the tables): on mp_brecourt the parts' rows read 147 to 170
  captures and the parts-off rows 155 and 172; the attackers' share 73.9%
  to 77.5% against 72.8% and 79.1%. Seeds 1 to 48's 69 against 82 and 83
  was the seeds.
- VERIFIED (the tables): on mp_rocket the parts-on rows give the
  attackers 68.8% to 73.4% of rounds, the parts-off rows 75.8% and 73.0%;
  on all three the two read 188 and 187 wins. INFERRED: with about 255
  rounds a row one standard error on a difference of two shares is about
  4 points, so the 5 to 7 point gap on master is inside two of them and
  on all three there is none. Not settled as a loss; the parts stay.
- VERIFIED (the runs, `STALLS=1`): all three with the parts off stalls
  526 on mp_rocket in two matches. Seed 36 (365): bot 6 with no waypoint
  at (9107, 5908 to 5974, 260 to 308), under bot-navigation.md 3.16's
  upper floor; not traced. Seed 89 (161), from tick 5540: bot 9,
  bound for its post on the upper floor at (9121, 6143, 338) with no
  plan parked, held at (10078 to 10121, 6035 to 6083, 160) by teammate 1
  standing still at (10075, 6065, 160), 4.2.1's seed 104 corridor; it
  gives up edges round him and plans round him for 13 s (a temporary
  per-tick print of the follower, the same build). 4.2.4's rule does not
  act there. Both left open.

### 9.2 The retrieval carrier (2026-11-13)

Measured first, with `bot_match`'s carry counters (`bot-combat.md` 1,
`re_*`). VERIFIED (measured, ours, `bot_match`, `GAMETYPE=re`, 10 bots,
the twelve 1.1 maps whose arena lists `re`, seeds 1..=16, 12000 ticks,
192 matches, master 55164194d):

- 689 of 2206 `re_pickup` lines fall between a round's `W;` and its
  restart: the round is over and the objective is still there to take.
  On mp_depot, mp_harbor, mp_hurtgen, mp_powcamp and mp_railyard nearly
  every pickup is one of those (13 to 30 live a map against 70 to 160
  logged): the attackers win by elimination before anyone takes it.
- Of the 1159 carries that ended on a capture or the carrier's death, 444
  were captures (38%). 393 of the 715 deaths came within 5 s of the
  pickup and 444 within 600 units of where he took it; 63 within 600
  units of a goal.
- VERIFIED (measured, the exposure + lead build below, mp_brecourt seeds 1 and
  2, the bodies at each pickup in play): at 19 of 33 pickups four or five
  defenders stood within 300 units of the carrier, and 15 of those
  carriers died within 2 s. INFERRED (section 4.2): they are the
  objective's guards, and the pickup sends them to where it lay (the
  sweep) before the carrier is out of their ring.

Two rules tried first, on with team play (`TEAMPLAY=`), measured inside
the spread and not shipped:

- Exposure. The driver kept, per enemy, where a bot of which team last
  saw it, for 10 s and while the enemy was up. A carrier's plan paid
  `1 + 3 * sum(max(0, 1 - d / 800))` times an edge's length into each
  node over his team's sightings, read afresh each second and taken
  when a plan started, through a per-node factor in the search next to
  the crowd cost and the noise.
- Lead. The escort (`team::ESCORTS`, one) made for the node 400 units
  along the carrier's path ahead of him instead of the carrier's feet,
  so it met what waited on his way first.

The two rules and two arms added to them, same 12 maps and 10 bots.
Survival is captures over captures and carrier deaths; the share is the
attackers' share of rounds (allies attack but on mp_dawnville and
mp_railyard). VERIFIED (measured, ours, `bot_match`, seeds 1..=16,
192 matches a row):

| Run | att W | def W | att share | live pickups | captures | carrier deaths | near pickup | survival |
|---|---|---|---|---|---|---|---|---|
| master | 1407 | 665 | 67.9% | 1517 | 444 | 715 | 444 | 38% |
| exposure + lead | 1398 | 646 | 68.4% | 1493 | 466 | 692 | 399 | 40% |
| + the sweep, past its first 800 units | 1401 | 589 | 70.4% | 1454 | 427 | 634 | 423 | 40% |
| + the team forms up before a pickup | 1324 | 632 | 67.7% | 1208 | 384 | 525 | 321 | 42% |

- The sweep: a node within 300 units of the shortest way from where the
  objective lay to its goal cost 1.5 more, the way the defenders walk
  back down (section 4.2). VERIFIED (the table, per map): carriers
  survived more on mp_pavlov (52% to 74%), mp_carentan (76% to 87%) and
  mp_dawnville (35% to 48%) and far less on mp_chateau (42% to 24%, 160
  to 204 deaths, 118 near the pickup). Priced from the pickup on, it
  was worse there still (20% over seeds 1..=8). Dropped.
- Forming up: an attacker took a lying objective only with two
  teammates (or all of its team still up) within 400 units. VERIFIED
  (the table): survival rose because there were fewer carries; captures
  fell by 60 and the attackers won 83 fewer rounds. Dropped.

VERIFIED (measured, ours, `bot_match`, seeds 1..=8, mp_brecourt,
mp_carentan, mp_chateau, mp_dawnville, mp_pavlov, mp_rocket and mp_ship,
56 matches a row), arms tried on the way, each against master's 204
captures, 363 carrier deaths (36%) and 56.1% of rounds:

| Arm | captures | carrier deaths | survival | att share |
|---|---|---|---|---|
| a carrier within 600 units of his pickup fights as any bot while he sees an enemy | 194 | 335 | 37% | 60.1% |
| every attacker escorts while the carrier is within 800 units of his pickup | 211 | 325 | 39% | 60.7% |
| no pickup while a defender was seen within 600 units of it in the last 3 s | 166 | 298 | 36% | 52.9% |
| lead alone | 235 | 343 | 41% | 58.5% |
| exposure alone | 212 | 333 | 39% | 59.6% |
| sweep alone (from the pickup on) | 199 | 362 | 35% | 59.9% |

- INFERRED: run to run spread is wide. Master's two halves (seeds
  1..=8 and 9..=16) gave 36% and 41% survival over the twelve maps, so a
  difference of two points over 16 seeds is inside it. Exposure + lead
  held master's round share and lost no map, but its 22 more captures
  and 45 fewer deaths by the pickup are inside the spread too, so it was
  dropped.
Then the guard ring itself: no attacker took a lying objective while
more than one defender was up (the scoreboard's count), and instead
worked a ring from 150 to 300 units round it among the guards; 20 s
after the first attacker came within 300 units it took it anyway.
VERIFIED (measured, ours, `bot_match`, same 12 maps, seeds 1..=16, 192
matches): 1308 attacker and 585 defender rounds (69.1%), 1165 live
pickups, 351 captures, 543 carrier deaths, 288 of them by the pickup,
39% survival, against master's 67.9%, 444, 715, 444 and 38%. INFERRED:
fewer carries died by the pickup because there were fewer carries;
survival and round share sit inside master's 36% to 41% band and
captures fell by a fifth (mp_dawnville 70 to 52, mp_pavlov 92 to 70).
Not shipped.

- INFERRED: what kills carriers is the pickup inside the guard ring.
  Rules on the route out start after the guards have closed on the
  spot, and a carrier who stops to fight there, or waits for his team,
  or whose team waits for a clear spot or a thinned ring, did no better.
  Holding off the pickup trades carries for elimination wins that came
  anyway. What is left is the guards' side: they stand within 250 units
  of the objective (section 4.2) and close on it the moment it goes.

### 9.3 United Offensive's deal per round, 2026-11-26

9's shuffle cut UO's objective counts on 8 `ctf` and 4 `dom` seeds
(2026-11-17). Measured again on more seeds, with a control: the slot
order reversed (the last slot first), a deal as fixed as the slot
order's that no rule elsewhere can tell from it unless it reads the
slot order. VERIFIED (measured, ours, release, UO, `bot_match UO=1
BOTS=10 TICKS=6000`, mp_arnhem, mp_berlin, mp_cassino and mp_sicily,
all on 4.2.1's door rule):

| Gametype, seeds | Deal | taken | captured | returned | stalled |
|---|---|---|---|---|---|
| `ctf` 1-24 | by slot | 127 | 23 | 69 | 2751 |
| `ctf` 1-24 | slots reversed | 127 | 23 | 69 | 2751 |
| `ctf` 1-24 | shuffled per round | 139 | 18 | 88 | 1613 |
| `dom` 1-12 | by slot | | 766 | | 4869 |
| `dom` 1-12 | slots reversed | | 818 | | 4026 |
| `dom` 1-12 | shuffled per round | | 793 | | 5938 |

`dom`'s captured column counts flags taken (`dom_captured`), both
sides.

- `ctf` reversed is the by-slot run tick for tick: `ctf` reads the rank
  only by its parity (odd ranks defend, `bots::driver::ctf`), and five
  bots a side reversed keep each rank's parity. VERIFIED (the identical
  counts; `objective/uo.rs`, `driver/ctf.rs` read `rank % 2`).
- `dom`'s two fixed deals differ by 52 flags (7%) with no rule changed,
  more than the shuffle's 27 from the slot order. INFERRED: the 2026-11-17
  drop was the seed spread on 4 and 8 seeds, not a rule reading the slot
  order.
- `bas`, mp_foy, mp_italy, mp_kursk, mp_ponyri and mp_rhinevalley, 8
  bots, 12000 ticks, seeds 1 to 8, by slot against shuffled: bases
  breached 157 and 165, destroyed 112 and 110, charges planted 133 and
  130, levels ended 6 and 3, stalled 38458 and 35940. VERIFIED
  (measured, ours, release).
- Kept: UO's `ctf`, `dom`, `hq` and `bas` deal by `team::round_rank`
  (`Server::deal`'s UO pass), as `sd` and `re` do; a bot with team play
  off still by slot. `hq.gsc` has no `map_restart`, so on `hq` the deal
  is one shuffle for the level.

## 10. United Offensive vehicles

vcod's own, like section 8: retail has no bots. A bot uses a vehicle
through the keys a client sends from a seat (coduo-vehicles.md 1 and 2),
nothing else. The brain is `crates/server/src/bots/vehicle.rs`; the
server half, the seat and the vehicles near each bot, and the driver's
route, is `crates/server/src/server/bot_vehicles.rs`. `vc_bot_vehicles 0`
stops boarding and gets a seated bot out (`SeatView::off`, 10.4).

### 10.1 What the server tells the brain

- `BotView::vehicles`: each linked vehicle whose box stands within 900
  units across of the bot, or that the bot walks to board (10.22), and
  that `seat::usable` passes for its slot (`G_IsVehicleUsable`: a free
  seat, under 100 units/s, alive, no grenade in hand, every rider a
  teammate), in pool order. Only for a bot on foot. Not one whose origin
  maps to no graph node (`NavGraph::goal_node` `None`): a walk to it has
  no waypoint (bot-navigation.md 3.13.65).
- `BotView::seat`: the seat, the hull's origin, yaw and forward speed,
  whether anyone drives, whether another bot walks up to board it, and the
  world yaw of the seat's gun: a tank's turret off the hull
  (`angles2[1]`) for its driver, the gunner's MG off the turret
  (`origin2[1]`) for seat 2, none for a four-wheel's driver or a
  passenger; that gun's round speed (`projectileSpeed` of a
  `weaponType projectile` file, the tanks' shells 10000; 0 for the MGs'
  bullets); and for the driver, whether a teammate on foot stands in the
  hull's way (`Crowd`, 10.3), whether the script holds the hull for a
  capture (`capturing`, 7.1), and a tank's main gun as it stands
  (`GunSight`: the muzzle and line a shell fired now takes, and the chase
  camera; 7.2, "Tanks").
- `BotView::armor`: for a bot on foot with a loaded launcher, or one
  driving a tank, the nearest vehicle with a hostile rider (team rules as
  `bot_enemy`'s), its box's middle, velocity and riders, with a clear shot
  trace from the eye to the middle (or stopping within 24 units of the
  box: the hull's own clip). On foot only from 320 to 1500 units, past
  the launchers' 256-unit splash (`BREACH_CLEAR`, `BREACH_RANGE`); in a
  tank within the gun's 3000, with whether a shell fired now along
  `GunSight` meets the hull (`ArmorView::shell_on`, 10.11).

### 10.2 Boarding

- A bot with no enemy, no frag near, no plant or defuse under way and no
  throw in hand looks for one. With no objective (`dm`, `tdm`) any vehicle
  in the list will do; with an objective more than 1500 units off only one
  within 400; with an objective nearer it walks on. In `bas` a bot after a
  launcher, or on its way to a stand with one, takes a tank within 900
  (7.2, "Tanks"). The nearest wins and
  the graph walks the bot to it (`Bot::goal`, ahead of the objective),
  to the clear node nearest it when the vehicle is parked over its own
  (bot-navigation.md, "Parked vehicles").
- Within 90 units of the hull the bot faces the box's centre, closes to 30
  and taps use on every other tick: the server boards on the press's edge
  (`item_pass`) and takes the first free seat from 1, so a second bot
  boarding a driven tank gets the gunner's seat.
- 20 s of walking or 2 s of pressing without a seat gives the vehicle up
  for 30 s; so does every exit.

### 10.3 Driving

- The driver's waypoint is not the walk's follower: infantry passes
  (leaps, flings, ladder holds) prove walks from where a body stands, and
  a hull is not a body. `drive_waypoint` runs A* over the graph's nodes a
  box of 0.75 of the vehicle's half width fits on (clear of the world and
  the vehicle clip, contents 0x201, from 18 over the node up 48), leaving
  out jump and leap edges and any edge rising more than a step; a goal out
  of reach routes to the node nearest it. Entering a node with no room for
  a box of the full half width costs two grid steps more, one with room
  for that but not for the hull's half length one more (10.13). A hull
  with no room for the box of its half length where it stands sets off
  ahead when a route that shuts out the nodes behind it within 220
  reaches the goal (10.23). The
  waypoint is the first route node 220 or more across from the hull; nodes within 110 are passed,
  and so are those before the route node nearest the hull within 220
  along the route (bot-navigation.md 3.13.28). A
  route goes again when its goal moves 300, after 5 s without closing on
  its next node, and every 15 s.
- A node's fit is a box position test (about 3.5 us on mp_foy), tested
  as the node comes off A*'s heap, not as it goes on, and cached by node
  point and box size. The cache outlives a graph rebuild: a rebuild
  follows a script brush link change, and only the fits whose box meets a
  toggled submodel's bounds (grown 2) are dropped. A warm pass fills it
  in node order for every live vehicle's box, at most 600 tests a tick
  (`Server::warm_hull_fits`), so a plan finds its tests run. A fit is the
  same whenever it is taken, so routes match a cold cache's: `bmuo_*`,
  `dguo*` and `it_bot_vehicles_uo` match the base recording
  (cod11-map-cycle.md 4.9).
- The goal is the brain's own (`Bot::goal`): an enemy, the objective or a
  roam, which picks a node at least 1200 away with room for the box of
  the hull's half length, where it turns round, ahead of the hull on its
  first 12 of 16 draws (bot-navigation.md 3.13.28, 3.13.30). A jeep's
  driver leaves the route for an enemy on foot near ahead (10.12).
- `rightmove` steers both kinds toward the waypoint's bearing past 6
  degrees (positive lowers the yaw: `physics::targets`, the port of
  0x7d709, raises it for `rightmove < 0`);
  a tank more than 50 degrees off turns in place. A driver whose keys
  took the hull under 45 units in 1.5 s (30 units/s), or turned a tank
  in place under 15 degrees, backs off for 1.5 s with the steer held one
  way; four back-offs, or 8 s of driving, with no 300 units made get it
  out, and so does a turn in place judged blocked after a back-off that
  ended in contact under 45 units from where it set off
  (bot-navigation.md 3.13.30). A window is judged by the keys it opened under, and a change
  between turning in place and driving opens a new one (10.13). A turn
  in place in contact is judged on its own 30 ticks of contact too
  (bot-navigation.md 3.13.24). The
  window counts ground made, not speed: a hull wedged on a wall
  bounces, and read off its speed it never stalled. Ground made counts
  from where a hold (a fight, a crew wait) left the hull: from the spot
  before a 5 s fight, seed 25's tank read its drive back across it as
  headway and dithered round (2540, -2600) past the 12 s gate.
- The hull's unbroken contact (`SeatView::contact_ms`, the stuck clock
  coduo-vehicles.md 12 "Self-damage" kills it on at 7 s) backs the
  driver off at 2.5 s past where its last back-off ended
  (bot-navigation.md 3.13.24) and gets every rider out at 5 s: a tank sliding
  into a wall on a slope keeps the clock running with nobody at the
  keys, and the stuck kill's death walk kills its riders with the tank
  as attacker, which stock `tdm.gsc` 815 cannot score
  (cod11-gsc-language.md, "Runtime errors below developer 1").
- A tank's driver holds the hull still while it has an enemy, an enemy
  vehicle or a `bas` base to shoot, and every driver waits up to 10 s for a
  teammate walking up to board. While the script holds the other side's
  tank for its capture (7.1) the driver sends no keys and counts no stall,
  idle or headway time.
- A teammate on foot (not seated, axis or allies only) is in the way when
  he stands, in the hull's frame, within 40 units wide of its sides and
  ahead of its front by 120 plus 0.6 s of its speed (or as far behind its
  back, reversing), or within the corner's radius plus 40 of the origin
  for a turn in place. The driver lets the keys go for him; held 2 s it
  backs off 1.5 s straight when the way back is clear, or rolls on ahead
  1.5 s when somebody stands behind and the way ahead is clear, and the
  back-off waits while anyone is in its way. A teammate milling round the
  hull clears it a tick at a time, so the hold's count runs down a tick
  per clear tick rather than starting over. A crush (`MOD_CRUSH_TANK`) of a teammate
  was every driver's in the measurement before this rule (10.6).

### 10.4 Guns and getting out

- The view goes to the enemy's chest, ahead along his velocity by the
  round's flight (`vehicle::lead`: a shell at 10000 units/s; the MG's
  bullets, and a passenger's own weapon, aim at the body); the server
  steps the turret or MG toward it (coduo-vehicles.md 2), and `buttons` 0x1 fires once the seat's
  gun yaw is within 4 degrees and nobody else's body is in the line. A crew
  mate in the same vehicle is left out of the friend check
  (`bot_friend_in_line`). A passenger fires his own weapon a tap at a time.
  An enemy no round goes at is given up on as on foot (`count_futile`).
- With no enemy in range, a tank's driver lays its gun on
  `BotView::armor` the same way (an enemy tank's driver is out of every
  round's reach, coduo-vehicles.md 13, so only the hull is a target).
  The shell goes only while its line meets the hull; 10 s without one
  and the tank drives on, the gun still on the hull (10.11). A tank's
  main gun lays the view from the chase camera, not the eye (10.11.1).
- On foot, a bot with a loaded launcher and `BotView::armor`, and no
  other enemy nearer than the vehicle (an enemy riding in it is the
  vehicle), draws the launcher, stops its feet, turns at its skill's
  rate onto the hull's middle led by the rocket's 2800 units/s flight,
  and fires once the view rests within 2 degrees, released between shots
  and held while a teammate is in the line (`Bot::think_armor`). The
  launcher stays out for it (`off_launcher`).
- A seated bot with an enemy in range reads as engaged
  (`BotBody::engaged`), as a bot holding still to aim on foot does.
- Out: a route's end, 5 s in a standing vehicle with nobody to shoot (a
  rider) or with nothing to drive to (a driver), a route's end by the
  objective once the hull stops (10.17), 90 s in the seat (not
  while shelling a base), 10 s shelling a base with the gun's line never
  on it, four
  stalls or 8 s of driving under 300 units, a blocked turn after a
  back-off that made no ground in contact (10.3), the same 8 s for a rider
  with nobody to shoot, 2 s idle in a vehicle nobody drives once the
  tries at its driver's seat are spent (10.14), 5 s of
  the hull's unbroken contact (10.3), or `vc_bot_vehicles` set to 0. Seed 45's gunner, without the
  rider's own headway window, sat out the driver's 8 s and then the
  undriven seat's 2 s and walked off past the 12 s gate. The bot taps
  use until the server lets it out, on one frame in four, its seat's
  (`level.time / 50 % 4 == seat - 1`, 10.7); a tank holds its driver for
  1.5 s after the entry (`VEH_UnlinkPlayer`).

### 10.5 The jeep self-destruct timer outlives no jeep

INFERRED (the stock script, `pakuo01.pk3` `maps/mp/_jeepdrive_gmi.gsc`
435-470): `process_deactivate`, run on each rider's exit, starts a 90 s
self-destruct once `riding_count` is 0, ended by `stop_self_destruct`
(a boarding, `delayed_process_activate`). A jeep destroyed in those 90 s,
or with a rider in it (the death's unlink is his exit, coduo-vehicles.md
11.2), is deleted while the timer waits. VERIFIED on UO 1.51b
(`client-probes/probe_jeepdeact`, `crates/server/tests/fixtures/vehicles/
mp_foy-jeep-deactivate-uo.txt`): the free ends the timer's thread, whose
`self` the jeep is, so its `dodamage` at 469 never runs and the console
shows no error (cod11-gsc-language.md, "Freeing an object ends every
thread whose `self` it is"). vcod raised a dead-entity script error there
until 2026-10-21; the `bas` gates in `tests/bots.rs` no longer leave one
out.

### 10.6 Measured

`cargo run --release -p vcod-server --example bot_vehicles [seed...]` with
`COD_DIR` at a UO install plays one game with `vc_bot_vehicles 0` and one with
1 per seed (six shooting bots, `tdm` on mp_cassino, 3 min; `MAP=`,
`GAMETYPE=`, `BOTS=`, `TICKS=` change that, `ON_ONLY=1` skips the vehicles-off
games, `VEH_LOG=1` prints the crush and rocket lines). It prints kills, kills
off a vehicle's guns (`*turret*`, `*gunner*`) and their `D;` lines, the crush
`D;` lines on the driver's own team (with damage) and the other's, rockets
fired on foot at vehicles, vehicles gone, boardings, bot-ticks seated and
units driven. `bot_match VEHICLES=0|1` sets the cvar for a whole run, on
`bot_match`'s own seeds. `Server::test_seed_rng` keeps the seed's low bit set (`seed |
1`), so seeds 2k and 2k+1 play one game.

The runs are ours, release, on the stock UO paks.

Vehicles off against on (2026-10-20, the first vehicle round). VERIFIED
(measured):

| seed | vehicles | kills | off the guns | boardings | bot-ticks seated | units driven |
|---|---|---|---|---|---|---|
| 1 | off | 39 | 0 | 0 | 0 | 0 |
| 1 | on | 24 | 10 | 12 | 7713 | 19070 |
| 3 | off | 32 | 0 | 0 | 0 | 0 |
| 3 | on | 25 | 11 | 10 | 6326 | 18315 |
| 5 | off | 41 | 0 | 0 | 0 | 0 |
| 5 | on | 30 | 12 | 10 | 7300 | 20947 |
| 7 | off | 39 | 0 | 0 | 0 | 0 |
| 7 | on | 30 | 12 | 6 | 6925 | 21216 |

With vehicles on a third of the bots' time is seated (of 21600 bot-ticks a
game) and the tanks' guns take about 40 per cent of the kills, but a game has
about 30 per cent fewer: a tank's driver is out of every round's reach
(coduo-vehicles.md 13) and a tank is slow to lay its gun. INFERRED. The `bas`
gates on mp_foy (`tests/bots.rs`) end on their bases with 9 to 18 boardings.
VERIFIED (measured).

The crowd rule, the lead and the armor fights (2026-10-21, vehicles on, the
seven games of seeds 1 to 12). VERIFIED (measured):

| | kills | off the guns | gun hits | team crush hits | their damage | boardings | bot-ticks seated |
|---|---|---|---|---|---|---|---|
| before | 170 | 73 | 105 | 17 | 289 | 64 | 40313 |
| crowd rule only | 159 | 64 | 82 | 17 | 119 | 70 | 43579 |
| after | 167 | 58 | 71 | 13 | 74 | 67 | 45886 |

- Team crush damage falls by three quarters; what is left is mostly 1-point
  bumps of a teammate walking into a hull. Kills and gun kills move within the
  run-to-run spread (the crowd rule alone, guns untouched, gave 64 against
  73), and seed 4 carries a third of the gun kills either way. VERIFIED
  (measured).
- No lead scored better. Over the twelve seeds with the crowd rule and armor
  off, gun kills were 73 aimed at the body, 69 led by flight and the 100 ms
  enemy view lag, 50 by flight alone, 41 with a shell's 400 t² fall
  (coduo-vehicles.md 13) also lifted out, 47 with the flight lead aimed 40
  under the chest. VERIFIED (measured).
- A tank shell bursts with a 200-unit splash at 10000 units/s, so its lead is
  under 60 units at 3000; the MG is hitscan. VERIFIED
  (`weapons/mp/PanzerIV_turret_mp`: `explosionRadius 200`, `projectileSpeed
  10000`; `mg42_turret_mp`: `weaponType bullet`; UO paks). vcod keeps the
  flight lead, which a 2800 units/s rocket on a moving hull needs (a second's
  flight is 200 units at a jeep's 200 units/s), and leaves the fall and the
  lag out.
- No bot picks a launcher from the weapon menus, so in `tdm` no rocket goes at
  a vehicle. On mp_foy `bas` (`MAP=mp_foy GAMETYPE=bas BOTS=8 TICKS=6000`,
  seeds 1, 2, 4), where bots fetch launchers to breach, two rockets went at
  enemy vehicles in three games. VERIFIED (measured).
  `tests/bot_vehicles.rs`'s `a_bot_fires_rockets_at_an_enemy_tank`: a bot with
  a bazooka behind a tank an enemy bot drives fires 1 s after it is set down,
  and the tank burns out 11 s on.

Stuck drivers (2026-10-21, seeds 1 to 13 odd, 3 min each; `stuck_kills` is
`Server::test_stuck_kills`, `stuck_drivers` a driver neither fighting nor
waiting for crew whose seat stayed within 150 units of one spot for 12 s, the
`uo_bots_fight_and_sprint_in_tdm` rule). VERIFIED (measured):

| | stuck kills | stuck drivers | kills | boardings | bot-ticks seated |
|---|---|---|---|---|---|
| speed stall | 5 | 3 | 176 | 59 | 38251 |
| contact, ground-made and turn stalls, 10 s headway | 1 | 1 | 197 | 58 | 27905 |
| 10.3's rules, on master's later bots | 0 | 2 | 187 | 71 | 31542 |

The middle row's stuck kill is seed 5's Sherman sliding into a wall on the
slope at (2190, -2278, 40) after both riders got out. Riders give up a
struggling hull sooner, so fewer bot-ticks are seated. The last row's two 12 s
spells (seeds 9 and 11) are not traced. Each earlier stuck kill killed its
riders with the tank as attacker, the stock tdm 815 error
`uo_bots_fight_and_sprint_in_tdm` failed on; that gate plays with vehicles on
again. VERIFIED (measured).

That gate over odd seeds, vehicles on and off (2026-10-21). VERIFIED
(measured):

| | on, 1 to 49 | off, 1 to 49 | on, 51 to 63 | off, 51 to 63 |
|---|---|---|---|---|
| c8c3fd1f | 17, 19, 33, 45 fail | 1, 13, 19, 31, 33 fail | | |
| f47dafed | 29, 45 fail | none fail | 63 fails | none fail |

- On c8c3fd1f (superseded): 17 a ledge under a jump edge (bot-navigation.md
  "Jumps"), 13, 19 and 33 too few sprint legs (bot-navigation.md 4,
  "Pre-aim"), 45 the gunner's wait (10.4), 1 a plan across a wall
  (bot-navigation.md 3); 15 and 25 failed on the way on 10.7's lost exit and
  the stale headway anchor (10.3). INFERRED (the traces).
- On f47dafed: 29 a bot on mp_cassino's roofs (4850 to 4950, -1290 to -1440,
  256 to 303), a chain of 24-unit jump edges each waited on for UO's jump
  penalty, one jump bouncing off the step (seed 45 stalled there on c8c3fd1f
  too). 45 a tank driven back and forth over 350 units near (-150, -400), its
  ground made from the anchor reaching 300 each reversal, then the driver's
  walk in the same spot. 63 a bot's own frag. INFERRED (the stall lines); not
  traced further.
- `uo_tdm_games_that_stalled_or_never_sprinted` replays seeds 43, 17, 13, 19,
  25 and 33 with vehicles and 1 and 31 without. Seed 1 left it on
  2026-11-28 (bot-navigation.md 3.13) and came back on 2026-11-29
  (bot-navigation.md 3.13.9). Seeds 17 and 19 left it and came back on
  2026-11-30 (bot-navigation.md 3.13.19, 3.13.20).
- Superseded: with `bot-combat.md` 8's sight cone and target choice alone,
  seeds 1 and 19 pinned bot 0 on the roofs below from its spawn (4938, -1317, 256)
  for 12 s; with the grenade rules (`bot-combat.md` 6.5) and the noise
  answering (section 9, `bot-combat.md` 7) seed 1 passes and seed 13 is the
  game starved of sprint legs (331 bot-ticks on them, 330 sprinted). VERIFIED
  (measured).

The roofs, traced (`ship_stalls` with `UO=1 MAP=mp_cassino GAMETYPE=tdm
SHOOT=1 TICKS=1800`, per-tick dumps of the follower, edges from `nav_build`'s
`NEAR=` with `EDGES=1`). Each fault is a walk the graph proves that the bot's
own run does not reproduce. VERIFIED (measured, seed 17's bot 3 on 973e0e94):

- The jump edge from (4992, -1338, 295) to (4938, -1393, 303) crosses a trench
  at 256. The graph's walk (`as_a_bot`, with the walks' running start) lands
  it; from rest on the foot the same walk falls into the trench (both under
  UO's rules). A bot waiting out UO's jump penalty at rest
  (`Follower::jump_wait`) set off from rest, dropped in, and jumped at the
  roof's face 47 over it until the follower planned round (seed 17 on
  973e0e94, ticks 1544 to 1596). Now a bot held for a jump walks it again from
  the wait's spot at rest, once per edge (`Follower::rest_jump_fails`), and
  plans round one that does not land from there; an edge already avoided had
  no way round and is waited on as before.
- The dent at (4942 to 4954, -1404 to -1422, 280) stands 23 under the roof
  round it (box drops on a 6-unit grid), more than a step, and no 48-unit grid
  point falls in it, so it has no node. The walk from (4938, -1393, 303) to
  (4991, -1440, 303) crosses its corner, and the bot dropped in (tick 1702).
  No walk leaves without a jump, so `NavGraph::nearest_walkable` fell back to
  (4896, -1384, 280), behind the dent's west wall, and the bot pressed at it
  until the 12 s ran out (ticks 1708 to 1745, at (4938.8, -1410.0, 280.1)).
  Now, once no plain walk arrives, `NavGraph::walkable_start` tries a bot's
  walk from rest up to each of the nearest few nodes more than a step over the
  body, and a plan from one reached with a jump runs that leg as a jump edge
  (`Follower::jumping`), penalty wait included.
  `a_uo_bot_in_mp_cassinos_roof_dent_jumps_out` (`tests/bots.rs`) sets a bot
  in the dent at two spots: on 973e0e94 it held for all 15 s, now it is out of
  both.
- In `Follower::follow`, a landing after a tick off the ground and rungs, more
  than a step under both ends of a level non-jump edge, drops the plan, avoids
  the edge and plans again from `walkable_start`; every stuck replan and the
  unstick spell (`Follower::stuck`) start there too. Trap, VERIFIED (measured,
  seed 25 on 6b2ab6d1): a 23-unit fall into the dent, short of `FELL_BELOW`'s
  48, replanned from `NavGraph::nearest`, the node behind the wall, which
  `off_floor` passed as level; the bot pressed it (keys forward 115, between
  (4938.8, -1410.0) and (4957.1, -1405.5)) until the stuck timeout's replan
  jumped it out at tick 782. Now it lands at 671 and is out at 676.

After, over seeds 1 to 63 odd. VERIFIED (measured): on 973e0e94 seed 17 was
the only stall in the roofs' box (4800 to 5000, -1200 to -1500); on 2180b31d
with both fixes none stalls there, and `uo_bots_fight_and_sprint_in_tdm`
passes `SEED=17` and seeds 1, 19, 21, 25, 27, 33, 51. With the follower's
landing rule (6b2ab6d1 against its branch tip) stalled bot-ticks went 5789 to
5366, the stall at (4957, -1405, 280) and seed 17's on the stair at (1440,
-710) (bot-navigation.md "Jumps", "A goal that flickers") gone; one new stall
in the box (seed 13, bot 5 at (4859, -1258, 256)) is `engaged` throughout, a
fight the gates do not count, and the gate passes `SEED=25` and `SEED=17`.
Neither fix touches the graph build.

Rejected: a jump cue that skipped a tick whose closing pace still gained. A
build with the dent's fix alone stalled seed 59 in the box: a bot turning onto
the jump edge from (4899, -1296, 256) to (4896, -1337, 280) still carried its
190 units/s away from the top, which `Bot::think`'s cue reads as pinned (under
2 units a tick of closing pace), and jumped 17 short with no pace on (INFERRED
from the per-tick dump: the jump key on the second cmd after the waypoint
changed, at 93 then 8 units/s). The cue moved every game and raised the 32
games' stalled bot-ticks from 5917 to 7024, two of its stalls in the box, so
it was dropped. VERIFIED (measured).

Rockets by the muzzle (2026-10-21). INFERRED (reported on another branch's
draws for `four_shooting_uo_bots_end_a_bas_round`, mp_foy seed 7, not
reproduced here): a bot died of its own panzerschreck fired from
`Bot::think_armor` at an enemy vehicle about 1300 off. `Server::armor_view`
checked a clear line from the eye to the hull's middle and a teammate across
it, but the rocket leaves the muzzle along the view, led, and spread from the
hip.

- VERIFIED (`weapons/mp/panzerschreck_mp`, `bazooka_mp`, `panzerfaust_mp` in
  `pakuo04.pk3`): `explosionRadius 256` on all three; `hipSpreadStandMin` 7
  and `hipSpreadMax` 12 for the first two, 5.5 and 7 for the panzerfaust.
- `ArmorView::muzzle_clear` traces the view and eight rays round the cone at
  the next shot's spread (`combat::hip_spread_now`) out to the splash plus
  `ROCKET_CLEAR_MARGIN` (32), against the world, script models and hulls
  (`cone_clear`, the breach stand's sighted check made general). With it shut
  no rocket goes and the keys keep the walk.
- The other rocket paths: a breach (`Bot::breach`) fires sighted only from
  stands whose cone is clear to `BREACH_CLEAR` (320) (`breach_aim`);
  `Bot::trigger` fires no launcher at a player; 1.1's and 1.5's panzerfaust
  has no bot path that fires it (no vehicles, no `bas`).

### 10.7 Two exits on one frame

INFERRED (the stock script, `pakuo01.pk3` `maps/mp/_tankdrive_gmi.gsc`,
and the engine notify rule in cod11-gsc-language.md "Engine notifies and
the trigger queue"): `delayed_process_activate` starts one
`deactivated(activator)` thread per rider (line 280). Each waits for the
tank's `"deactivated"`, and one woken by another rider's exit loops back
to its `waittill` (lines 487-493). `VEH_UnlinkPlayer` raises that notify
inside the leaving client's cmd (coduo-vehicles.md 11.2), and an engine
notify only wakes its waiters; they run at the frame's
`Scr_RunCurrentThreads`. So when two riders leave on one frame, the
thread the first exit woke is not waiting when the second exit's notify
goes out, and the second rider's `process_deactivate` never runs: no
`stop_tank_hud`, `riding_count` not decremented, the seat's field
(`self.driver` or `self.gunner`) left set. The HUD itself goes, off the
player's own `vehicle_deactivated` (`tank_hud_destroy_thread`, line 653),
so the driver's `tank_hud_fireicon_run` lives on and, at the next driver's
shot, reads the destroyed fire icons (lines 856-869) and threads
`fadeoff` on them (827-829): VERIFIED (measured, ours,
`uo_bots_fight_and_sprint_in_tdm` `SEED=15`, 2026-10-21, with the
riders' headway window in and the seat's exit frames not yet) 75 `dead entity is not an object`
aborts from tick 1037, after a driver and a gunner left one tank on tick
938. Not measured on retail, which needs two clients' exits on one
frame. Bots now press use on frames of their own seat's, so none of
theirs coincide.

### 10.8 A driver's memory, 2026-11-14

Retail has no bots; this section is measured on vcod-server only.

`tests/bots.rs` `uo_tdm_games_that_stalled_or_never_sprinted` went red
on master once the CoD1 script draws moved onto retail's `holdrand`
(777a5d9c3, seed 43; at df82d8f0a seed 19): the new spawn picks led the
games into two stalls no commit had made. Each traced per tick, release,
UO, on c6d7e1bd9.

- Seed 19, vehicles on: bot 5 drove tank 191 from (795, -1343, -8) to
  (1437, -1022, 33) and turned the hull in place there for 5 s. Its goal
  flipped every one to three ticks between `Goal::Roam` and the tick's
  noise, (2033, -549, 40) or (3290, -921, 46): `Bot::think` returned
  from `think_vehicle` before `Bot::remember`, so a seated bot's goal
  read `BotView::noise` raw, set only on the tick a sound arrives, and
  a recall from before boarding never ran down. Each flip planned the
  hull a new route (`Server::drive_waypoint`, a roam's a random far
  node), the waypoint swung behind the hull, and a tank turns in place
  past 50 degrees off. The route that held then ran out at the node
  nearest that old recall, (1433, -997, 76), and the driver sat its 100
  idle ticks before getting out: 12 s within 150 units. VERIFIED (trace:
  the seat's keys and route per tick, the goal each replan). The memory
  now runs before the vehicle's think, in a seat and on the walk to one
  (`bots::tests::a_driver_keeps_a_noise_it_heard_as_its_goal`); on foot
  it ran at the same point of the tick before, so a walking bot's think
  is unchanged.
- Seed 43: a bot on foot at mp_cassino's roof jumps (4851, -1296, 256)
  to (4896, -1337, 280) to (4938, -1393, 303). bot-navigation.md "The
  ship's leftovers" has it: a goal far off the graph read as moved
  every tick.

VERIFIED (measured, release, UO, c6d7e1bd9 then both changes): the gate
fails at seed 19 then passes at all eight seeds. `bot_match` `UO=1`
`tdm` `mp_cassino`, 6 bots, 6000 ticks, seeds 1 to 24: stalled bot-ticks
0 then 55 (seed 2, a bot on foot on the roof at (4537, -1296, 256)
walked between plans east and west, its goal between two noises; not
traced further), kills 1061 then 1083. Inside the per-seed spread.

Left: a drive route that ends short of a goal the hull cannot reach
still holds the driver `IDLE_TICKS` (5 s) before it gets out. INFERRED
(the seed 19 trace, read off `Bot::drive`). Closed in 14.10.

### 10.9 A rocket's shooter hunted his own tank kill, 2026-11-16

Retail has no bots; this section is measured on vcod-server only, except
the stock script lines, read out of `pakuo01.pk3`.

`tests/bot_vehicles.rs` `a_bot_fires_rockets_at_an_enemy_tank` went red
at 0f73e6378 (bisected over master's merges from 5e1b4fccb, release, UO):
the tank died and its driver with it, and then the shooter died too,
killed by the world, so stock `tdm.gsc`'s `Callback_PlayerKilled` read
the unset `level.teamkill_penalty` (line 815, coduo-vehicles.md 11.6) and
dropped the `bazooka_mp` the test hands him outside `giveWeapon` (line
836, an item past initialization, cod11-gsc-object-model.md, "M4").

- `_tankdrive_gmi.gsc`'s damage thread ends a hull with
  `radiusDamage(origin + (0, 0, 180), 300, 150, 10, attacker, inflictor)`
  (line 625), and `_tankeffects_gmi.gsc`'s `tank_death` sets off a second,
  `radiusDamage(origin + (0, 0, 25), 300, 150, 10, self)`, once the burn
  ends (line 193), then deletes the hull. VERIFIED (the stock files).
- vcod recorded every script `radiusDamage` as nobody's noise
  (`Server::take_noises`), so the shooter heard the first blast, the one
  his rocket set off, 220 units over the hull. His recall walked him to
  it and he stood under it, 90 to 130 units from the hull's centre, until
  the second blast killed him 214 ticks after his rocket. VERIFIED (trace:
  the shooter's recall, origin and health every 10 ticks).
- Before 0f73e6378 the same recall led nowhere: a goal that far off the
  graph read as moved every tick (bot-navigation.md "The ship's
  leftovers"), the plan was parked each tick, and the shooter turned in
  place out of the second blast's reach. INFERRED (the fix that made the
  walk reach it is that commit's `nav.rs` change; 5e1b4fccb's trace not
  taken).

A blast whose attacker argument (UO's fifth, CoD4's) is a client is now
that client's noise (`GameHost::blast_noises`), which he does not hear
(`bots::loudest`); a hull's own death blast stays nobody's
(`builtins::combat::tests::a_uo_radiusdamage_is_its_attacking_clients_noise`).
VERIFIED (measured, release, UO): `bot_vehicles::` 5 of 5 pass.

Left: any other bot still walked to a burning hull's first blast and
could die in its second; a bot had no rule to keep off a burning vehicle.
INFERRED (the second blast is nobody's and goes off where the first
did). Closed in 10.10.

### 10.10 Bots keep out of a burning hull, 2026-11-17

Retail has no bots; this section is measured on vcod-server only, except
the stock script lines, read out of `pakuo01.pk3`.

- A hull's `death` starts `_tankeffects_gmi.gsc`'s `tank_death` (line
  161), which on `allow_explode` waits 0.5 s, clears the hull's contents
  and runs `radiusDamage(origin + (0, 0, 25), 300, 150, 10, self)` (line
  193), then deletes the hull. `allow_explode` comes from
  `_tankdrive_gmi.gsc`'s `tank_respawn` after `wait self.delay` (line 146;
  10 s, coduo-vehicles.md 15.2). `_jeepeffects_gmi.gsc` does the same
  with `radiusDamage(origin + (0, 0, 25), 300, 80, 0)` (line 170).
  VERIFIED (the stock files).
- Between the two the hull stays in the vehicle pool, dead: its health
  is under 1 and `vehicle_damage` raised its `death`
  (`game::vehicle::Vehicle::dead`). `Server::park_vehicles` records each
  such hull once, where it stands, with the graph's nodes within
  `bots::WRECK_REACH` (360) across and up or down of its origin, until
  the delete takes it out of the pool. 360 is the blast's 300 met by a
  body's 15-unit half width, plus 45 for the walk's slack. INFERRED (the
  radius is the script's; the slack is vcod's).
- A bot on foot sees every burning hull (`BotView::wrecks`). Inside one's
  reach its goal is away from the hull, ahead of every goal but a plant
  or defuse under way, a give-way and a live frag, and its keys keep to the graph's way out through a fight, as for
  a `bas` charge about to go (`clearing`). Its follower plans round the
  hull's nodes more than 48 units nearer the hull than its feet, so the
  way out does not run past the hull. Outside every reach the follower
  plans round all of their nodes, and a point goal inside a reach (the
  first blast's noise, 180 over the hull) reads as a hold. A destination
  on a blocked node takes the nearest clear one within 6 grid steps, else
  13 (`nav::CLEAR_STEPS_FAR`), past the 360 at the finest 32-unit pitch.
- Measured, release, UO mp_cassino `tdm`
  (`tests/bot_vehicles.rs` `a_bot_keeps_out_of_a_burning_hull`): a lone
  bot set down 600 behind the first Panzer IV as the test wrecks it hears
  the first blast and walks toward it. Before this change he came within
  87 units of the hull's origin and the second blast, 212 ticks on, took
  him from 100 health to 2. Now he comes no nearer than 379, and is
  unhurt. VERIFIED (the runs).
- In matches (`examples/bot_vehicles`, `ON_ONLY=1`, seeds 1 to 13 odd,
  six shooting bots, mp_cassino `tdm`, 3 min each), the damage lines whose
  attacker is the world, the hull's own blasts: before this change 9 hits
  and 2 kills over 9 wrecks, after 2 hits and no kill over 7. Kills 187
  before, 184 after, within the run-to-run spread of 10.6. VERIFIED (the
  runs).
- 1.1 and 1.5 have no script vehicles, so no wrecks: their bots read an
  empty `wrecks`. INFERRED (the vehicle pool is filled only by a
  `script_vehicle` spawn with the vehicle files loaded, `game/spawn.rs`).
- Since 2026-11-29 a noise inside a hull's reach is not remembered and a
  remembered spot inside one is let go (`Bot::remember`): remembered, the
  first blast's noise held a bot short of the hull for its whole memory,
  a 12 s stall (bot-navigation.md 3.13.12).

### 10.10.1 A wrecked tank's duplicate read as a wreck, 2026-11-26

- `tank_respawn` (`_tankdrive_gmi.gsc` 142-160) waits `self.delay`
  after the `death`, then `spawnduplicate`s the hull where it spawned
  and threads `wait_for_safe_respawn` on the duplicate, which unlinks it
  and only after `scr_tank_respawn_wait` and a clear `verifyposition`
  runs `init_tank` (223). `init_tank` threads `init_tank_hud`, whose
  first lines set `health` to 2900 (549-554), and `tank_death` and
  `tank_respawn`, the hull's `death` waiters, in the same call.
  VERIFIED (the stock files, `pakuo01.pk3`).
- `uo_tdm_games_that_stalled_or_never_sprinted` seed 13 on this branch:
  Panzer IV 186 died at 51.3 s, 38 units off its spawn point; its
  duplicate 307 took `MOD_COLLISION` 329999 at 61.4 s with `health` 0,
  before its `init_tank`. `vehicle_damage` raised its `death` (nobody
  waited on it) and set `Vehicle::dead`, and nothing cleared it: the
  script then gave 307 its health and it stood usable, but
  `ParkedVehicles` recorded it as a burning hull at its spawn for the
  rest of the game. Bot 4, walking to board it, met the wreck's reach:
  inside it its goal was away from the hull, just outside the goal was
  the hull itself, which reads as a hold inside a reach (10.10). Each
  hold reset the flight's plan, so it turned on the reach's edge, 12 s
  within 150 units of (4353, -1919, 27). VERIFIED (per-tick traces of
  the bot's goal, the vehicles it saw and the wreck records).
- Now a hull struck to 0 before the script gave it health is not
  `dead`: the `death` notify and the riders' exits stand as before,
  only the bots' wreck flag waits for a hull with health. Seed 13
  passes; `a_wrecked_tanks_duplicate_is_no_wreck` (`tests/bot_vehicles.rs`)
  wrecks mp_cassino's first tank and finds no wreck 30 s on, where
  before the fix the duplicate stood as one at (4676, -1979). VERIFIED
  (the runs).
- The run-over numbers in 10.12 were measured before this fix. Whether
  retail's duplicate, unlinked, takes that collision at all is not
  checked. Open.

### 10.11 A tank's shell over the hull it aimed at, 2026-11-23

Retail has no bots; this section is measured on vcod-server only.

- VERIFIED (trace, debug, UO, master 37fc04040,
  `bots::uo_bots_fight_and_sprint_in_tdm` seed 1, mp_cassino `tdm`): the
  tank at (1034, -1384, 58) laid its gun on the other side's tank at
  (2290, -2433, 84), 1640 units off, and fired from 37.85 s for over 40
  s. Every shell struck the wall at (2960, -2903, 233), 800 units past
  the hull: the gun's line (`GunSight::dir`) climbed 4 to 6 degrees
  while the view lay 1.2 degrees down, and the shell flew over the
  hull. The eye's trace to the hull's middle was clear, the gun's yaw
  was within 4 degrees: nothing tested where the shell went. Those
  blasts are 14.14's heard spot.
- The rule: `Server::armor_view` traces the shell a tank's gun fires
  now along its arc, as a `bas` base's (`shell_strike`, the chords of
  `shell_lands`), out past the hull's far side, through the world and
  the script models and hulls but its own. `ArmorView::shell_on` is set
  when it strikes the target's hull, or the world within 24 units of
  its box (`hull_met`). `think_seat` fires at the hull only then. A line
  that stays off `SHELL_WAIT_TICKS` (10 s) ends the hold: the tank drives
  its route, the gun still on the hull, and fires once the line meets
  it (`a_tank_gun_with_no_line_on_an_enemy_hull_holds_its_fire`,
  `a_shell_over_the_hull_or_into_a_wall_is_not_on_it`). The cost is 8
  missile traces, and the model clips along them, a tick for each tank
  driver with an enemy hull in view; the models are posed once a tick
  when any tank driver has a gun sight, as for a rocket on foot.
- VERIFIED (trace, as above, the rule on): the tank held its fire 10 s,
  drove on, and from 48 s its shells struck the hull at (2229, -2368,
  95) and (2234, -2366, 95); no shell struck the wall.
- VERIFIED (measured, release, `examples/bot_vehicles`, `ON_ONLY=1`,
  seeds 1 to 13 odd, mp_cassino `tdm`, 3 min each, master 37fc04040
  then the rule): seeds 3, 5, 7, 11 and 13 play the same. Seed 1 kills
  23 → 25, gun kills 10 → 8, gun hits 8 → 9, wrecks 0 → 1; seed 9 kills
  20 → 23, gun kills 5 → 4, gun hits 10 → 5. All seeds: kills 176 →
  181, gun kills 43 → 40, wrecks 4 → 5, stuck drivers 0 both.

### 10.11.1 The tank's gun aims from the chase camera, 2026-11-23

Retail has no bots; this section is measured on vcod-server only.

- The driver's view was laid from the bot's own eye, but the reader
  stores the aim point along the view from `tag_chasecam`, and the shell
  bends toward it (coduo-vehicles.md 13.1, "The readers"). From a camera
  above and behind the hull, a view laid from the eye passes over the
  target, and the shell bends up toward the wall behind it (10.11). The
  driver now lays the view from `GunSight::eye`, led by the shell's
  flight, as `bas` does onto a base (`think_seat`;
  `a_tank_gun_aims_at_a_hull_from_the_chase_camera`). A gunner's seat and
  a passenger aim from the eye as before.
- VERIFIED (measured, release, `examples/bot_vehicles`, `ON_ONLY=1`,
  seeds 1 to 13 odd, mp_cassino `tdm`, 3 min each, master 10284e659
  then the change). `held` is bot-ticks a tank's driver held its fire on
  an enemy hull with no shell's line on it (`BotBody::shell_held`, the
  example's last column). Master's totals differ from 10.11's: the
  vehicle pushes of coduo-vehicles.md 17.6 merged between.

  | Seed | Kills | Gun kills | Gun hits | Wrecks | Stuck drivers | Held |
  |---|---|---|---|---|---|---|
  | 1 | 25 → 20 | 4 → 11 | 4 → 8 | 1 → 2 | 0 → 0 | 634 → 231 |
  | 3 | 24 → 27 | 13 → 5 | 24 → 4 | 1 → 0 | 1 → 0 | 41 → 0 |
  | 5 | 27 → 27 | 10 → 13 | 8 → 14 | 2 → 2 | 0 → 0 | 25 → 94 |
  | 7 | 24 → 28 | 2 → 14 | 3 → 6 | 0 → 1 | 1 → 0 | 0 → 403 |
  | 9 | 25 → 25 | 8 → 5 | 9 → 9 | 0 → 1 | 0 → 0 | 34 → 0 |
  | 11 | 28 → 22 | 6 → 9 | 6 → 13 | 1 → 2 | 0 → 0 | 469 → 18 |
  | 13 | 22 → 32 | 3 → 5 | 5 → 5 | 1 → 1 | 0 → 0 | 0 → 9 |
  | All | 175 → 181 | 46 → 62 | 59 → 59 | 6 → 9 | 2 → 0 | 1203 → 755 |

  Boardings 83 → 89, seated bot-ticks 38958 → 38188, distance driven
  96396 → 93487, crushes of a teammate 15 → 12. The games diverge from
  the first shot, so a seed's row moves both ways; the totals are the
  measure. Kills and gun kills rose, stuck drivers and teammate crushes
  fell, and the seated ticks and distance driven fell 2 % and 3 %.

### 10.12 A jeep's driver runs an enemy over, 2026-11-26

The first step on the vehicle leftovers (no vehicle graph, no seat
changes, no turret skill). Before it a four-wheel's driver followed its
route to an enemy goal and crushed whoever stood on it. Now, with an
enemy on foot in sight within 500 units and 90 degrees of the bonnet,
it steers at him instead of the route's waypoint, ahead along his
velocity by the time the hull takes to reach him at its speed (no less
than 150 units/s), the throttle open (`vehicle::run_over`). A tank
keeps its hold for the gun (10.3); the crowd rule still lets the keys go
for a teammate.

VERIFIED (measured, ours, release, UO stock paks, `bot_vehicles
ON_ONLY=1 VEH_LOG=1 MAP=mp_kharkov`, `tdm`, 6 bots, 3 min, seeds 1 to
239 odd, 120 games; crush kills off the `K;` lines with
`MOD_CRUSH_JEEP`):

| | kills | jeep crush kills, enemy / teammate | jeep crush hits, enemy / teammate | gun kills | stuck kills | boardings | units driven |
|---|---|---|---|---|---|---|---|
| route only | 783 | 3 / 2 | 12 / 6 | 73 | 13 | 1295 | 2 058 831 |
| run-over | 787 | 13 / 2 | 10 / 7 | 69 | 11 | 1290 | 2 088 615 |

- The run-overs a jeep kills with go from 3 to 13 in 120 games, with
  teammates crushed and drivers stuck as before. Kills overall move by
  4, inside the spread: a jeep's driver has no gun, so a run-over is
  the one kill it makes, and its enemy was the route's goal already.
  VERIFIED (the table). Kept.
- mp_kharkov's `tdm` runs jeeps beside its Panzer IV, Elefant and
  SU-152 (the crush lines' weapons), which is why it, not mp_cassino,
  measured this. VERIFIED (the `VEH_LOG` lines). The run-over is rare
  on any map: under one kill in eight games.
- Left: a graph of the hull's own, seat changes (`G_VEH_CycleSlot`,
  coduo-vehicles.md 11.3: a gunner left in an undriven hull gets out
  rather than move to the wheel) and an aim error by skill on the seat
  guns. Open.

### 10.13 A hull's route keeps to open ground, 2026-11-26

Retail has no bots; this section is measured on vcod-server only. It
takes the first "Left" item of 10.12, a graph of the hull's own, from the
nav build the walk already has rather than from a second census.

- The hull's own collision is six probe boxes, 48 across and 11 high,
  swept from its origin to points ahead and behind (`physics.rs`
  `PROBES`, the vectors at 0xa6660, coduo-vehicles.md 12): a Panzer IV's
  front probes reach 129 ahead and its back ones 136 behind, 70 to each
  side; a jeep's 84 ahead and 45 to each side. The route's fit (10.3)
  tests a square of 0.75 of the half width, 52.5 for a tank, so a node
  it passes can stand a tank's length from a wall it meets. VERIFIED (the
  vehicle files in `pakuo*.pk3`: `collisionFrontDist` 105,
  `collisionBackDist` 112, box 70 for `panzerIV_mp`; 60, 46 and 45 for
  `willyjeep_mp`).
- What a driven hull struck, logged at each strike over mp_kharkov seeds
  1 to 7 odd: 282 strikes, 84 % on the world and 16 % on another
  vehicle's collmap; 73 % on a front corner probe (0 or 2), 94 % 20 to 60
  units over the origin. VERIFIED (the runs, a temporary log in
  `Physics::collide`).
- The stall window misjudged a tank's turns. It opened on the first
  keyed tick and was judged after 30 ticks by the last tick's keys: a
  tank that turned in place for 25 ticks and drove for 5 read as
  stalled on ground, and one that drove and then turned in place on a
  bend read as stalled on its turn. Of 111 stall back-offs over
  mp_kharkov seeds 1 to 15 odd, 40 were such windows. VERIFIED (the runs,
  a temporary log of each back-off's keys, ground and turn). Now a
  change between the two opens a new window
  (`a_tank_that_pivots_and_then_drives_off_is_no_stall`).
- The rule: `plan_route` tests two more boxes at a node as it first
  comes off the heap, the full half width and the half length (the
  farther probe reach plus 24, `HullSize`). Each is cached as the fit is
  (10.3) and warmed with it. Entering a node with no room for the half
  width costs `TIGHT_STEPS` (2) grid steps more; one with room for that
  but not for the length costs `NARROW_STEPS` (1) more. A node's cost is
  found as it comes off the heap, so it goes back on and waits its turn.
  The fit stays the only hard test, so every route found before is
  still found, but round open ground where there is some
  (`a_route_keeps_off_a_node_with_no_room_for_the_full_width`).
- VERIFIED (measured, ours, release, UO stock paks, `bot_vehicles
  ON_ONLY=1`, `tdm`, 6 bots, 3 min; mp_kharkov seeds 1 to 239 odd, 120
  games; mp_cassino seeds 1 to 59 odd, 30 games; a temporary measuring
  arm, taken out before the commit). "Contact" is the share of driving
  bot-ticks whose hull had struck something within the second
  (`SeatView::contact_ms` over 0). "Stall exits" are rides the driver
  ended on 8 s without 300 units or on four back-offs. "Routes driven
  out" are routes driven to their last node, of all planned; most are
  planned again first (a goal that moves 300, 15 s). "Vehicle kills" are
  `K;` lines off a tank's gun or MG, a jeep's gunner or a crush.

  mp_kharkov:

  | | kills | vehicle kills | stuck kills | contact | back-offs | stall exits | routes driven out | seated bot-ticks | units driven | teammate crush hits |
  |---|---|---|---|---|---|---|---|---|---|---|
  | master | 854 | 79 | 9 | 28.3 % | 2303 | 904 | 60 of 4452 | 412 096 | 2 086 223 | 26 |
  | stall window | 804 | 100 | 15 | 28.8 % | 1994 | 903 | 79 of 5377 | 469 363 | 2 423 048 | 25 |
  | and room costs 2 / 1 | 722 | 188 | 19 | 16.4 % | 1625 | 773 | 162 of 5408 | 664 281 | 3 835 850 | 54 |
  | and room costs 4 / 2 | 697 | 194 | 16 | 15.3 % | 1641 | 735 | 159 of 5537 | 739 962 | 4 424 032 | 51 |

  mp_cassino:

  | | kills | vehicle kills | stuck kills | contact | back-offs | stall exits | routes driven out | seated bot-ticks | units driven | teammate crush hits |
  |---|---|---|---|---|---|---|---|---|---|---|
  | master | 809 | 292 | 3 | 19.1 % | 309 | 135 | 100 of 2031 | 153 503 | 412 131 | 50 |
  | stall window | 804 | 332 | 1 | 19.9 % | 221 | 127 | 107 of 2007 | 164 024 | 427 504 | 43 |
  | and room costs 2 / 1 | 793 | 349 | 2 | 9.5 % | 139 | 100 | 122 of 2071 | 175 654 | 514 452 | 55 |
  | and room costs 4 / 2 | 797 | 353 | 3 | 9.4 % | 150 | 106 | 133 of 2160 | 178 663 | 523 290 | 57 |

- Both kept, the costs at 2 / 1. On both maps the hull's contact share
  halves, back-offs and stall exits fall, more routes are driven out,
  and the vehicle kills rise (on mp_kharkov the tank kills go from 73 to
  177 and the jeep kills from 6 to 11). Costs of 4 / 2 move nothing past
  the run-to-run spread and make longer detours. VERIFIED (the tables).
- mp_kharkov's kills fall by 132 as the rides grow longer: seated
  bot-ticks rise from 16 % of all bot-ticks to 26 %, and a bot in a hull
  is out of a rifle's reach, so the fights on foot lose victims as well
  as shooters. Kills per seated bot-tick rise from 1.9 to 2.8 in 10 000;
  on foot they fall from 3.6 to 2.8. INFERRED (from the table: the
  vehicle kills over the seated ticks, the rest over the rest). Stuck
  kills and teammate crushes grow with the driving: per driving bot-tick,
  stuck kills go from 2.6 to 3.3 in 100 000 and teammate crush hits from
  7.4 to 9.4. VERIFIED (the table).
- The cost: a plan's mean time on mp_kharkov rose from 3.6 to 5.4 ms and
  its longest from 83 to 106 ms (seeds 1 to 31 odd, the costs at 0 / 0
  against 2 / 1), and the warm pass takes 0.43 s a game for three radii
  per hull kind, where it took one. VERIFIED (the runs). The longest plan
  is a cold cache's at the game's start, as before (10.3).
- Left: no plan reads another vehicle's collmap (16 % of the strikes
  above). Testing the box against the live collmaps at plan time,
  skipping the hull's own, would cover them. Open.

### 10.14 A rider takes the empty driver's seat, 2026-11-26

Retail has no bots; this section is measured on vcod-server only, except
the seat change itself, read out of the UO game module.

- `nextvehslot` and `prevvehslot` run `G_VEH_CycleSlot` (coduo-vehicles.md
  11.3; game.mp.uo 0x8da1e). The Windows module does the same:
  `uo_game_mp_x86.dll` names the two commands at 0x2007553c and
  0x20075530, whose handlers 0x20024e90 and 0x20024eb0 call 0x2004a910.
  There a free-seat search from seat 0 (0x20047390) that finds none ends
  the change. A tank (vehicle type 2 at +0x22c) on its first change since
  the entry (the count at client +0x4730) clears its stamp (+0x468c). A
  stamp later than `level.time - 250` refuses the change, with
  `e "GMI_GAME_VEHICLE_DELAY_IGNORE"` at most every 500 ms (+0x4690).
  Otherwise the change counts, unlinks the rider (0x20048020), searches
  from his seat (+0x614), links him there (0x20047bb0) and stamps
  `level.time + 1500`. VERIFIED (the instructions, 0x2004a910 to
  0x2004aa4c). The search steps forward, or back for `prevvehslot`,
  wrapping 6 to 1 (`seat::next_free_seat`, 0x88c78), so `prevvehslot`
  from seat 2 takes an empty seat 1 at once.
- Before this change, a gunner or passenger whose driver died or got out
  sat out 2 s idle (`UNDRIVEN_TICKS`) and got out too (10.4; 10.12
  lists it as left).
- The rule: a rider in seat 2 or up, with the driver's seat empty, sends
  `prevvehslot` (`Bot::take_seat_change`, sent as a client command as
  `kill` is): in a tank always, as its driver lays the main gun too; in a
  four-wheel only with nobody to shoot, as the gunner's MG is the jeep's
  only gun. It asks at most every 2 s (`CYCLE_TICKS`, past the change's
  1750 ms), three times a seat (`CYCLE_TRIES`), and while it asks the
  undriven seat's 2 s does not get it out. Not while it leaves, in a
  wedged hull, with `vc_bot_vehicles 0`, or with no more than
  `CYCLE_TICKS` of its headway window (10.4) left: the window carries
  into the seat (bot-navigation.md 3.13.20). A tank's driver alone keeps
  his seat: the gunner's MG has no shell for an enemy hull and no
  wheel (`a_gunner_moves_to_an_empty_drivers_seat`).
- VERIFIED (measured as 10.13, the same seeds, on top of its two rules):

  | | kills | vehicle kills | stuck kills | seated bot-ticks | driving bot-ticks | changes asked | changes made |
  |---|---|---|---|---|---|---|---|
  | mp_kharkov, 10.13 | 722 | 188 | 19 | 664 281 | 573 579 | | |
  | mp_kharkov, the rule | 727 | 200 | 19 | 674 569 | 585 645 | 46 | 42 |
  | mp_cassino, 10.13 | 793 | 349 | 2 | 175 654 | 114 358 | | |
  | mp_cassino, the rule | 827 | 363 | 3 | 174 824 | 116 208 | 59 | 59 |

  "Changes made" are seat 1 taken from a higher seat: 42 of 46 asks on
  mp_kharkov and 59 of 59 on mp_cassino; the four that did not go
  through are not traced. Kills and vehicle kills move up, inside the
  spread: the case comes up once in three games on mp_kharkov and twice
  a game on mp_cassino. Kept.
- Left: a driver who moves to the gunner's seat for an enemy on foot
  the jeep cannot run over, and a passenger who takes a free gun. Open.

### 10.15 A seat's gun reacts and settles by the skill, 2026-11-26

Retail has no bots; this section is measured on vcod-server only. It
takes the last "Left" item of 10.12, an aim error by skill on the seat
guns.

- Before it a seat's gun went at a target the tick it came in sight,
  laid on the lead exactly: `think_vehicle` drops the target on foot
  (`Bot::disengage`) every tick in a seat, so the reaction delay and
  the aim error of bot-combat.md 3 never reached it, and every level
  gunned alike.
- The rule: a seat keeps its own target (`SeatAim`, `Bot::seat_track`),
  an enemy's slot or an enemy hull, through `forget_ticks` out of sight.
  A new one waits `reaction_min + rand(reaction_spread)` ticks with the
  gun not laid on it and no round fired. Then the miss is bot-combat.md
  3's, `(error + across * track_lag) * (1 + range / error_range) *
  moving`, with the hull's speed for the body's in `moving`; the error
  starts at `error_start` and decays by `error_decay` a tick to
  `error_floor`, its direction drawn again every 4 to 8 ticks
  (`Bot::seat_miss`). The flick and drift of the aim on foot
  (bot-combat.md 18) are left out. The miss turns the view off the lead,
  from the chase camera for a tank's main gun and from the eye for an MG
  or a passenger's weapon, and the gun fires once it lies within
  `LAID_DEG` of that view, as before. A `bas` base takes no miss: it is
  no player (`a_seat_gun_reacts_and_settles_by_the_skill`,
  `a_tank_gun_holds_through_the_reaction_delay`).
- VERIFIED (measured, ours, release, UO stock paks, `bot_vehicles
  ON_ONLY=1 MAP=mp_cassino SKILL=N`, `tdm`, 6 bots at one level, 3 min,
  seeds 1 to 239 odd, 120 games a row; master 86fcd256d, then the rule).
  The kills are the `K;` lines: a crush's means is `MOD_CRUSH_*`, a
  shell's weapon a tank's `<tank>_turret_mp`, an MG's a vehicle's
  `<mg>_tank_mp`. "On foot" counts those three whose victim sat in no
  seat the tick before. A row's sum of 120 games spreads by about 25 for
  the MG kills and 45 for the three together (one standard deviation).

  | Level | kills | shell kills | MG kills | crush kills | vehicle kills | of them on foot |
  |---|---|---|---|---|---|---|
  | 0 | 2890 → 2830 | 940 → 987 | 490 → 372 | 3 → 3 | 1433 → 1362 | 1187 → 1085 |
  | 1 | 3241 → 3184 | 937 → 997 | 504 → 385 | 8 → 5 | 1449 → 1387 | 1199 → 1111 |
  | 2 | 3321 → 3407 | 987 → 1004 | 509 → 458 | 9 → 2 | 1505 → 1464 | 1261 → 1181 |
  | 3 | 3348 → 3453 | 901 → 981 | 481 → 487 | 5 → 6 | 1387 → 1474 | 1124 → 1191 |

- The MG kills rise with the level now, 372, 385, 458 and 487, where
  master's sat between 481 and 509 at every level; the vehicle kills
  run 1362 to 1474 and those of victims on foot 1085 to 1191, where
  master's had no order. VERIFIED (the table). Kept.
- The shell kills rise at every level, by 17 to 80. Not traced.
  INFERRED: an enemy the MG no longer kills at once is left for the
  main gun, whose splash forgives most of a miss; the shell's line onto
  a hull (10.11) holds the round until it meets the hull, so a miss
  there costs time, not the shot.
- Crushes are too few to read (2 to 9 a row). How a level plays from a
  seat against a human is a hand check.

### 10.16 A hull's route keeps off the other vehicles, 2026-11-26

Retail has no bots; this section is measured on vcod-server only. It
takes the "Left" item of 10.13: no plan read another vehicle.

- What a moving hull struck, counted on this branch with 10.15's rule
  on (a temporary count of each strike in `Physics::collide`, by its
  `HitEntity`: the world, a vehicle moving faster than 10 units/s, one
  slower), 120 games a map: mp_cassino 5527 on the world, 254 on a
  moving vehicle and 543 on a still one; mp_kharkov 8281, 1076 and 1101.
  So 13 % and 21 % of the strikes are on a vehicle, about half of them a
  still one. VERIFIED (the runs). A strike here is each think whose
  probes meet something, so a hull pressed on a wall counts once a frame.
- The rule: `plan_route` takes every live vehicle but the driver's own
  where it stands at the plan (`Server::other_hulls`), with a reach of
  its box's farthest corner across plus the driver's half width, 224 for
  two Panzer IVs. Entering a node within that reach across and 128 up or
  down (`OTHER_HULL_RISE`) costs `OTHER_HULL_STEPS` (2) grid steps more,
  on top of 10.13's room costs. It is a cost, not a fit, so every route
  found before is still found (`a_route_keeps_off_another_vehicle`). A
  moving vehicle is planned round where it stood; the route goes again
  on 10.3's clock (a goal moved 300, 5 s with no headway, 15 s).
- VERIFIED (measured, ours, release, UO stock paks, `bot_vehicles
  ON_ONLY=1`, `tdm`, 6 bots at level 1, 3 min, seeds 1 to 239 odd, 120
  games a row, on 10.15; a temporary measuring arm, taken out before the
  commit). "Back-offs" are a driver's stall and contact back-offs,
  "stall exits", "contact" and "vehicle kills" as 10.13's; "stuck
  drivers" are `bot_vehicles`' 12 s spells within 150 units of one spot
  with no enemy in range.

  mp_cassino:

  | | strikes on the world | on a moving vehicle | on a still one | back-offs | stall exits | contact | stuck drivers | stuck kills | kills | vehicle kills |
  |---|---|---|---|---|---|---|---|---|---|---|
  | none | 5527 | 254 | 543 | 608 | 417 | 12.6 % | 5 | 10 | 3184 | 1387 |
  | 2 steps | 6260 | 171 | 377 | 584 | 409 | 12.2 % | 6 | 13 | 3199 | 1411 |
  | 4 steps | 6302 | 188 | 341 | 585 | 402 | 12.3 % | 5 | 13 | 3252 | 1414 |

  mp_kharkov:

  | | strikes on the world | on a moving vehicle | on a still one | back-offs | stall exits | contact | stuck drivers | stuck kills | kills | vehicle kills |
  |---|---|---|---|---|---|---|---|---|---|---|
  | none | 8281 | 1076 | 1101 | 1700 | 789 | 16.9 % | 3 | 16 | 740 | 180 |
  | 2 steps | 8415 | 784 | 982 | 1604 | 774 | 16.1 % | 5 | 18 | 770 | 142 |
  | 4 steps | 9104 | 779 | 916 | 1605 | 765 | 16.1 % | 2 | 20 | 754 | 141 |
  | 2 steps, own side's and empty hulls only | 8384 | 784 | 979 | 1601 | 773 | 16.0 % | 5 | 18 | 767 | 140 |

- Kept at 2 steps. The strikes on another vehicle fall by 31 % on
  mp_cassino and 19 % on mp_kharkov, both the moving and the still ones;
  back-offs fall 4 % and 6 %, and the contact share by under a point.
  The strikes on the world move both ways by more than that (one game
  pressed on a wall adds hundreds), so they read as spread. 4 steps
  moves nothing past 2. Leaving out hulls with an enemy aboard changes
  nothing: few plans meet one. VERIFIED (the tables).
- mp_kharkov's vehicle kills fall from 180 to 142 under each variant
  (its shell kills 161 to 130), two standard deviations of the
  difference (a row's sum spreads by about 14); mp_cassino's rise from
  1387 to 1411. Traced: the drop does not reproduce on other
  seeds, and nothing in the hulls' play moves with it (10.16.1).
  Closed.
- The cost: a loop over the live vehicles at a node's first pop, and the
  detours' extra expansions. Not timed.
- Left: a yield for a moving vehicle met on the way, which the plan sees
  only where it stood. Open.

### 10.16.1 mp_kharkov's vehicle kills under the cost, 2026-11-26

- Measured as 10.16, at master 012b9fd21, the cost at 0 and at 2 steps
  on the same seeds, three more sets of 120 seeds after 10.16's (a
  temporary measuring arm, taken out before the commit). The 1 to 239
  rows give 10.16's 740 and 180, 770 and 142 again, so a game replays
  from its seed. VERIFIED (the runs).

  | seeds, odd | vehicle kills, 0 → 2 | shell kills, 0 → 2 |
  |---|---|---|
  | 1 to 239 | 180 → 142 | 161 → 130 |
  | 241 to 479 | 137 → 127 | 126 → 118 |
  | 481 to 719 | 151 → 162 | 132 → 139 |
  | 721 to 959 | 171 → 152 | 153 → 135 |
  | 241 to 959 | 459 → 441 | 411 → 392 |
  | all 480 | 639 → 583 | 572 → 522 |

  The seed-by-seed difference of a 120-game row's sum spreads by about
  14 (one standard deviation). The three new sets together fall by 18,
  under one deviation of their sum (about 25); 10.16's 180 is the
  highest of the four rows at cost 0, which run 137 to 180. VERIFIED (the
  table).
- What the hulls did, all 480 games, cost 0 → 2. "Enemy hull in reach"
  counts a tank driver's bot-ticks whose `BotView::armor` (the nearest
  enemy-crewed hull in a clear line) stands within `GUN_RANGE` (3000);
  "enemy on foot in reach" the same for `BotView::enemy`; "shells" are
  `launch_shell` calls; "shell hits on a hull" are `vehicle_damage` calls
  past the immunity with a `MOD_PROJECTILE` means and a seated attacker,
  not splash. VERIFIED (the runs):

  | | 0 | 2 |
  |---|---|---|
  | tank driver bot-ticks | 1 832 340 | 1 862 478 |
  | enemy hull in reach | 46 530 | 50 680 |
  | enemy on foot in reach | 85 683 | 84 830 |
  | units driven | 15 747 488 | 15 881 319 |
  | shells | 1416 | 1322 |
  | shell hits on a hull | 491 | 430 |
  | shell kills per shell | 0.40 | 0.39 |
  | shell kills of a victim on foot | 479 | 443 |
  | stuck drivers | 8 | 11 |
  | plans | 22 740 | 22 183 |

  The hulls meet enemy armour as often or more, drive as far, and kill
  as much per shell; the kills follow the shells fired, whose drop
  (paired z 1.4) is inside the spread like the kills' own.
- The plans, read in the same game state: after each plan with the cost
  the arm ran the same `plan_route` with no other hulls, on a copy of
  the rng. Of 22 183 plans, 5720 (26 %) took another route; those ran
  43 units longer on average, 0.2 % over all routes. No plan reached
  the 30 000 expansions (`PLAN_EXPANSIONS`) either way, and none the
  cost lost or found. VERIFIED (the runs). So the cost blocks no street
  or bridge on mp_kharkov and sends no hull the long way round; it
  shifts a quarter of the routes by about a grid step.
- Kept at 2 steps. Not excluded: a drop under 5 % (the three new sets
  give 3.9 %, at their spread), which 360 games a row cannot resolve.

### 10.17 A driver at the end of its route to the objective, 2026-11-30

Retail has no bots; measured on vcod-server only.

14.10 left a driver whose route runs out by its goal, not short of it,
the 5 s idle wait (`IDLE_TICKS`); bot-navigation.md 3.13.20 gave a
remembered or heard spot its exit (`Bot::hull_at_recall`). The other
point goals a driver can hold, read in `Bot::goal_any`. INFERRED (the
code):

- A health item never: `Bot::heal_goal` returns `None` for a bot in a
  seat.
- `BotView::post` is CoD4's mounted gun and is never set on UO. An
  objective's guard post (`Bot::post`, 13) is the objective's goal, as
  are its lane, stand, zone, flag and the `Hold` of a bot at it.
- So the objective's goal (`Bot::objective_goal`) is the one left.

VERIFIED (a temporary print of each driver's idle wait with its goal's
kind, release, UO, mp_kharkov, mp_cassino and mp_foy, 10 bots, 3600
ticks, seeds 0 to 15; and mp_cassino `tdm` 1800 ticks seeds 0 to 127):
every wait that ran its 100 ticks out was on the objective's goal, a
`Hold` in the zone or by the post, or a `To` 53 to 558 units off: 29 in
`dom`, 4 in `ctf`, 4 in `bas`. `tdm` ran none out.

The objective's spot is a body's: a zone is held, a post guarded and a
flag taken on foot, and a vehicle is a ride to an objective far off
(10.2). The rule: a driver with no waypoint, not holding and not short,
whose goal is the objective's `To` or `Hold`, gets out once the hull
rolls under 30 units/s (`STALL_SPEED`) and walks on
(`bots::tests::a_driver_at_the_end_of_its_route_by_the_objective_gets_out`).
Out at once, the hull rolled on undriven: on mp_foy's zone at (1050,
-5140) bots on foot then pressed toward a stand the parked hull stood
over, and `dom`'s `stalled` rose 676 to 1004 over the four rows below.
VERIFIED (the runs, a temporary per-tick print of bot 3 on seed 39).

Measured, release, the setting above with seeds 0 to 39 (and 40 to 79 for
`dom`), each with its `REDRAW=1` control. The "before" build is master
with the fix of bot-navigation.md 3.13.23; "after" adds the rule. `bas` plays on mp_foy
only (the other two maps end on the first frame) and its kill count
reads 0 on both builds; 10.18 says why. One standard error of captures 41 to 54 in
`dom`, 7 in `ctf` and `bas`; of kills 56 to 62. VERIFIED (the runs):

| Set | Build | stalled | captures | kills |
|---|---|---|---|---|
| `dom` 0-39 | before | 267 | 1454 | 1706 |
| `dom` 0-39 | after | 102 | 1488 | 1682 |
| `dom` 0-39, redrawn | before | 148 | 1469 | 1613 |
| `dom` 0-39, redrawn | after | 186 | 1438 | 1616 |
| `dom` 40-79 | before | 117 | 1560 | 1683 |
| `dom` 40-79 | after | 67 | 1573 | 1684 |
| `dom` 40-79, redrawn | before | 144 | 1452 | 1736 |
| `dom` 40-79, redrawn | after | 144 | 1505 | 1740 |
| `ctf` 0-39 | before | 1420 | 50 | 2007 |
| `ctf` 0-39 | after | 1729 | 48 | 2010 |
| `ctf` 0-39, redrawn | before | 1025 | 47 | 2016 |
| `ctf` 0-39, redrawn | after | 1025 | 46 | 2020 |
| `bas` 0-39 | before | 1504 | 36 | |
| `bas` 0-39 | after | 1491 | 37 | |
| `bas` 0-39, redrawn | before | 4871 | 39 | |
| `bas` 0-39, redrawn | after | 4925 | 39 | |

- `dom`'s `stalled` falls 676 to 499 over its four rows; captures move
  +34, -31, +13 and +53, each under 1.5 standard errors. `ctf`'s plain
  +309 is 0.4 of its standard error (755), mostly mp_cassino seed 20.
  VERIFIED (the runs).
- `tdm` has no objective: mp_cassino seeds 0 to 31 read the same
  `DIGEST` lines with and without the rule. VERIFIED (the runs).
- Kept.

Left open: a hull parked over an objective's stand blocks it for the
bots on foot (the zone above), with or without this rule. 10.20 found
the guard post under it.

### 10.18 What `bot_match` read in `bas`, 2026-11-30

Both oddities of 10.17's `bas` rows were the measurement's, and the
stock script's; neither was the server's.

The kills. VERIFIED (`maps/mp/gametypes/bas.gsc` in `pakuo01.pk3`,
`Callback_PlayerKilled`, lines 1388-1524): `lpselfnum` and `lpselfguid`
start as the victim's, and for a kill by an enemy before the round ends
(1458-1495) the script sets them to the attacker's
(`lpselfnum = attacker getEntityNumber();`, 1471-1472), then logs `K;`
with them (1524). `lpselfteam` and `lpselfname` stay the victim's. So an
enemy kill reads `K;<killer guid>;<killer num>;<victim team>;<victim
name>;<killer guid>;<killer num>;<killer team>;...`, where `bot_match`
saw a suicide (`anum == vnum`). VERIFIED (a `VERBOSE=1` run, mp_foy seed
0: `K;0;1;allies;[BOT] Spawn Camper;0;1;axis;[BOT] NadeSpammer;...`).
VERIFIED (a grep of every gametype in `pakuo01.pk3`): no other UO
gametype sets `lpselfnum` from the attacker. INFERRED: a retail
`games_mp.log` carries the same lines, since the script writes them.

`bot_match` now reads a `K;` line whose two numbers match and whose two
teams differ as a kill, and finds the victim's number by his name among
the bots. A suicide keeps one team on both sides; a world death logs
`-1`.

The first frame. VERIFIED (`bas.gsc` `main`, 104-118;
`_spawnlogic_gmi.gsc` `InitSpawnPoints`, 6-16, in `pakuo01.pk3`;
`maps/MP/gametypes/_callbacksetup.gsc` `AbortLevel`, 102-115, in
`main/pak8.pk3`): a map with no `mp_gmi_bas_allies_spawn` or
`mp_gmi_bas_axis_spawn` runs `AbortLevel`, which sets `g_gametype` to
`dm` and calls `exitLevel(false)`. VERIFIED (`mp/CoDmaps.arena` in the UO
paks): the stock maps whose `gametype` lists `bas` are mp_foy, mp_italy,
mp_kursk, mp_ponyri and mp_rhinevalley; mp_cassino and mp_kharkov are
not among them. vcod-server does what the script asks. `bot_match` now
skips such a map with a line on stderr (`g_gametype` read back after the
load differs from the one asked for) and leaves it out of the totals.

Measured, release, mp_foy, 10 bots, 3600 ticks, seeds 0 to 5, after the
fix. VERIFIED (the runs):

| Gametype | kills | ended |
|---|---|---|
| `bas` | 1, 5, 4, 6, 1, 3 (20) | 0 of 6 |
| `dom` | 8, 6, 13, 7, 13, 6 (53) | 4 of 6, at 2350 to 2430 ticks |

`bas` kills stay low. VERIFIED (`bas.gsc` 184-185 and 2356-2402; the
level restart at tick 305 on seed 0): the first round starts after the
15 s `scr_bas_startrounddelay` and its `map_restart`. VERIFIED (the
seed 0 run): 62 `bas_attacked` lines against one kill. Why the bots
seldom met: 10.19.

### 10.19 Where a `bas` round's time went, and defenders at home, 2026-11-30

Retail has no bots; measured on vcod-server only.

Where the time went. VERIFIED (a throwaway per-bot print every 20 ticks
of the position, seat, enemy in sight, target, goal and objective target,
release, UO, 10 bots, 3600 ticks, seed 0 on mp_foy, mp_italy, mp_kursk,
mp_ponyri and mp_rhinevalley, 8950 samples, dead bots among them):

| What the bot was doing | share | an enemy within 2000 units | an enemy in sight |
|---|---|---|---|
| walking to a breach stand | 40.0% | 15.9% | 2.1% |
| fetching a launcher | 26.6% | 10.2% | 0.3% |
| in a seat | 19.0% | 8.7% | 1.2% |
| before the round (`scr_bas_startrounddelay`) | 7.8% | 1.1% | 0 |
| firing at a base | 5.3% | 3.8% | 0.8% |
| guarding or at a charge | 1.3% | 0 | 0 |
| all | | 11.0% | 1.2% |

- Every objective was the other side's: 7.2's defender attacked while no
  base of its side was breached, so all five bots of a side went for the
  other side's three bases. VERIFIED (each map's base origins off the
  same print): a side's bases stand in a row across the map, 6000 to
  11000 units from the other side's. The two sides passed each other on
  the way out (on mp_foy every sample within 2000 units of an enemy fell
  in ticks 1200 to 2700) and then shelled bases nobody kept.
- A bot on foot that saw an enemy tracked it. VERIFIED (the print): of
  106 samples with an enemy in sight, 20 had no target, all of them tank
  drivers, whose fight is the seat's (10.4, `Bot::seated_fight`).
- The gametype asks for defenders. VERIFIED (`bas.gsc` in `pakuo01.pk3`):
  a kill earns `scr_bas_defend_score` and logs `bas_defend` when the
  victim was planting, struck a base within 10 s (`lastattacktime`, set at
  3959-3960 on each `MOD_PROJECTILE*`, `MOD_GRENADE*` or `MOD_ARTILLERY*`
  hit) or stood within 1000 units of the killer's live base
  (`close_to_an_enemy_base`, 4236-4252), lines 1474-1489; every player's
  HUD shows each base's health as a bar (`BaseAssault_base_health`,
  3815-3840, redrawn every 0.5 s; made at 2767-2797). So a side sees which
  base takes fire.

The rule: a defender that shoots keeps a breached base's charge room as
before; with none breached, the base of its side's whose health fell in
the last 15 s (`BAS_HIT_MS`, `Server::track_bas_hits`), else one by rank.
(`bots::objective::tests::a_bas_defender_keeps_its_bases_the_one_under_fire_first`.)

Measured, release, UO, 10 bots, the five maps. VERIFIED (the runs). 3600
ticks, seeds 0 to 5; "before" is master's rule, "by rank" a first form
that guarded a base by rank only, "far" the same from the ways in
(`GuardHold::Far`), "after" the rule:

| Map | kills before | by rank | far | after | breached before | after |
|---|---|---|---|---|---|---|
| mp_foy | 20 | 49 | 41 | 45 | 4 | 0 |
| mp_italy | 30 | 32 | 32 | 41 | 2 | 0 |
| mp_kursk | 49 | 24 | 24 | 32 | 2 | 2 |
| mp_ponyri | 16 | 35 | 35 | 47 | 8 | 0 |
| mp_rhinevalley | 15 | 32 | 28 | 35 | 2 | 0 |
| all | 130 | 172 | 160 | 200 | 18 | 2 |

- One standard error of the 30-match kill total: 14.7 before, 8.2 after. `bas_attacked` fell 1994 to 1278 and `bas_defend` rose 5 to 20.
- mp_kursk alone lost kills (13, 8, 5, 7, 6, 10 before; 8, 5, 5, 5, 3, 6
  after): its sides met on the way out more than on the other maps
  (21.5% of the seed 0 samples within 2000 units, 4.1% to 15.6%
  elsewhere), and with two of five bots home fewer made the trip.

The rounds, 12000 ticks (10 min), seeds 0 and 1. VERIFIED (the runs):

| Build | kills | ticks played | kills a 1000 ticks | bases destroyed | rounds won |
|---|---|---|---|---|---|
| before | 159 | 104660 | 1.52 | 38 | 8 of 10 |
| after | 297 | 117740 | 2.52 | 28 | 2 of 10 |

- Kept. A base now falls at 0.24 a 1000 ticks against 0.36: a breach is
  contested. VERIFIED (`bas.gsc` 152-153, 161-162): a round runs 30 min
  by default and `scr_bas_scorelimit` is 3, so a stock round still has
  room.
- The 15 s start delay is the script's (10.18), 7.8% of a 3600-tick match.

Left open: a fetch walks to the nearest launcher lying about, often by its
own side's bases and away from the target, then crosses the map (26.6% of
the time above).

### 10.20 A guard post under a parked hull, 2026-12-01

Retail has no bots; measured on vcod-server only.

What pressed the hull on mp_foy's zone (807..1225, -5192..-4752) was
a guard post, not the stand. VERIFIED (a temporary per-tick print of
bot 8's goal, post and body, release, UO, mp_foy `dom`, 10 bots, seed
35, ticks 2840 to 3300): the bot's objective was the zone (`Occupy`),
and with tactics on its goal was the post 13.2 dealt it at (1055.9,
-5139.9, 17.4), inside the zone 16 in. A hull parked over the zone's
built stand, (1007.4, -4992.0), covered the post's node too
(`blocked_near`, bot-navigation.md 3.5). The follower's plan ended at the clear node
nearest the post, (1152, -5140), and from there the body walked at the
post's point with no waypoint (`Follower::clear_near`'s point goal),
into the hull: from tick 2884 it went back and forth between (1080,
-5272) and (1247, -5133), taking the unstick heading again and again,
and `bot_match` counted it stalled three times. At tick 3229 it was
dealt the next post, (1152.0, -5083.6), and held it at once. INFERRED
(the post's walk time): the 20 s an unreached post is kept
(`posts::WALK_MS`) ran out there.

The stand alone blocks nothing. A zone is held from anywhere 8 in from
its sides (`inside_site`), and a bot walking at a covered stand enters
the zone on the way. INFERRED (the code). VERIFIED (the setting below,
`dom` seeds 0 to 39, a temporary print per bot and tick while a zone's
stand node was blocked): of 131 205 such bot-ticks of the side that did
not hold the zone, 2.2% stood within 160 of its stand and 3.5% inside
the zone. Moving a covered stand to the clear node in the zone nearest
its middle was tried first: captures 1526 to 1525, kills 1675 to 1675,
`stalled` 183 to 246 over the `dom` 0-39 set below. The trace above is
of that build: the guards' posts still lay under the hull. VERIFIED
(the runs). Dropped.

The rule: a post on a node the guard's own follower keeps off
(`BotWorld::blocked_nodes`: a parked hull's nodes, and a burning hull's
reach, 10.10) is neither dealt to him nor kept by him, whatever its
hold or walk time left (`posts::assign`'s `covered`), inner posts and
outposts alike (`deal_far`). With every post covered he gets none and
makes for the objective itself. Off UO no node is ever blocked, so
1.1, 1.5, CoD2 and CoD4 deal as before. INFERRED (the code).
`posts::tests::a_covered_post_is_neither_dealt_nor_kept`.

Measured, release, the setting of 10.17 (UO, 10 bots, 3600 ticks;
`dom` and `ctf` on mp_kharkov, mp_cassino and mp_foy, `bas` on mp_foy),
paired per match, `dom` 0-39 also with its `REDRAW=1` control (10.17).
"Before" is the same binary with the rule switched
off, whose matches read the same lines as the build without it.
"Covered" counts the guard-ticks whose dealt post a parked or burning
hull covered. Standard errors are of the paired sums. VERIFIED (the
runs):

| Set | Build | stalled | captures | kills | covered |
|---|---|---|---|---|---|
| `dom` 0-39 | before | 183 | 1526 | 1675 | 30 840 |
| `dom` 0-39 | after | 20 | 1517 | 1686 | 0 |
| `dom` 40-79 | before | 63 | 1595 | 1659 | 29 762 |
| `dom` 40-79 | after | 6 | 1598 | 1642 | 0 |
| `dom` 0-39, redrawn | before | 198 | 1462 | 1617 | 26 850 |
| `dom` 0-39, redrawn | after | 117 | 1446 | 1613 | 0 |
| `ctf` 0-39 | before | 2218 | 51 | 2012 | 7143 |
| `ctf` 0-39 | after | 1808 | 51 | 2001 | 0 |
| `bas` 0-39 | before | 1789 | 7 | 0 | 0 |
| `bas` 0-39 | after | 1789 | 7 | 0 | 0 |

- `dom`'s mp_foy `stalled` goes 163 to 0, 57 to 0 and 84 to 3;
  mp_cassino's 20, 6 and 114 stand, mp_kharkov reads 0 throughout.
  `ctf`'s fall is mp_cassino, 441 to 31; mp_kharkov's 951 and mp_foy's
  826 stand. The paired standard errors, in the table's order:
  `stalled` 100, 57, 68 and 352; captures 12.3, 14.4, 16.4 and 1.4;
  kills 8.0, 14.0, 10.2 and 11.0. Captures move -9, +3, -16 and 0,
  kills +11, -17, -4 and -11, each within 1.5 of them. mp_foy alone
  carries the capture moves, -16, -1 and -20 (standard errors 9.9, 14.0
  and 15.8): -37 of 1848 over the three `dom` sets, 1.6 standard errors
  of the sum.
- `bas` deals no covered post on mp_foy and reads the same lines.
- Kept.

### 10.21 A `bas` launcher fetched on the way, 2026-12-01

Retail has no bots; measured on vcod-server only.

10.19 left a fetch that walked to the nearest launcher lying about. The
rule: an attacker with no rocket takes, of the launchers 7.2 lets it
fetch, the one with the least straight-line distance from the bot to
the launcher plus from the launcher to its breach stand (`Bot::breach_stand`,
the base itself with no stand). The stand is where the bot walks once
armed, so this is the launcher the walk bends least for.
(`bots::objective::tests::a_bas_attacker_fetches_the_launcher_on_its_way`.)
INFERRED (the code): only the pick changes; the 300-unit bunker filter, the
shunned launchers (`FETCH_STALL_TICKS`, `LAUNCHER_TAPS`) and the dry and
unarmed fetches (`DRY_FETCH`, `ARMS_FETCH`, still nearest) stay as they were.

The other half of the question, a tank in place of the fetch, is already
the rule: a bot fetching a launcher boards a tank within 900 units (7.2,
"Tanks"; `Bot::think_boarding`). INFERRED (the code). Not changed here.

Measured, release, UO, 10 bots, the five stock `bas` maps, on the branch of
10.19 before and after the rule. The "before" rows read 10.19's "after"
numbers to the unit (200 kills, 1278 `bas_attacked`, 2 breached; 297 kills
in 117740 ticks, 28 destroyed, 2 rounds won). VERIFIED (the runs).

3600 ticks, seeds 0 to 5. VERIFIED (the runs):

| Map | kills before | after | `bas_attacked` before | after | breached before | after |
|---|---|---|---|---|---|---|
| mp_foy | 45 | 50 | 81 | 124 | 0 | 0 |
| mp_italy | 41 | 48 | 217 | 291 | 0 | 2 |
| mp_kursk | 32 | 37 | 244 | 205 | 2 | 1 |
| mp_ponyri | 47 | 57 | 427 | 330 | 0 | 0 |
| mp_rhinevalley | 35 | 46 | 309 | 383 | 0 | 1 |
| all | 200 | 238 | 1278 | 1333 | 2 | 4 |

- One standard error of the 30-match kill total: 8.3 before, 8.5 after;
  of the per-match difference summed, 6.4, so the +38 is about six.
  `bas_defend` rose 20 to 29. VERIFIED (the runs).

12000 ticks (10 min), seeds 0 to 3. VERIFIED (the runs):

| Map | kills before | after | `bas_attacked` before | after | breached before | after | destroyed before | after | rounds won before | after |
|---|---|---|---|---|---|---|---|---|---|---|
| mp_foy | 130 | 136 | 476 | 522 | 11 | 11 | 3 | 5 | 0 | 0 |
| mp_italy | 104 | 105 | 751 | 780 | 20 | 20 | 15 | 13 | 2 | 1 |
| mp_kursk | 105 | 85 | 529 | 604 | 18 | 20 | 10 | 12 | 0 | 1 |
| mp_ponyri | 127 | 119 | 689 | 651 | 17 | 19 | 15 | 13 | 1 | 1 |
| mp_rhinevalley | 102 | 116 | 659 | 652 | 19 | 18 | 14 | 14 | 1 | 2 |
| all | 568 | 561 | 3104 | 3209 | 85 | 88 | 57 | 57 | 4 | 5 |

- Ticks played 236900 before, 236340 after: 2.40 and 2.37 kills a 1000
  ticks. One standard error of the summed per-match kill difference is
  37: the long rounds read even. Seeds 0 and 1 alone read 297 to 285
  kills, 28 to 25 destroyed and 2 to 1 rounds won; seeds 2 and 3, 271 to
  276, 29 to 32 and 2 to 4. VERIFIED (the runs).

Where the time went. VERIFIED (a throwaway count of each live bot-tick on
foot at the objective step by its target, release, the 3600-tick set
above, totals read at the last multiple of 20000):

| Target | before | after |
|---|---|---|
| fetching a launcher (`ObjTarget::Pickup`) | 149318 (19.1%) | 248124 (33.5%) |
| to or at a breach stand (`ObjTarget::Breach`) | 291070 (37.3%) | 169655 (22.9%) |
| anything else (guard, defuse, plant, before the round) | 339612 (43.5%) | 322221 (43.5%) |
| all | 780000 | 740000 |

- The fetch and the walk to the stand together fell 440388 to 417779
  bot-ticks, 5.1%. The fetch takes longer, since the launcher now lies
  toward the other side, and the walk on from it is short. VERIFIED (the
  count). INFERRED: more of the trip runs through the middle where the
  sides meet, which is where the 3600-tick kills come from.
- Kept: the short matches gain kills on every map and breaches overall
  (2 to 4), and the long rounds lose none of their breaches or destroyed
  bases.

### 10.22 A vehicle walked to past the pick's reach, 2026-12-01

Retail has no bots; measured on vcod-server only.

bot-navigation.md 3.13.28 saw seed 377's bot on foot swap its goal every
20 to 40 ticks between a tank to board and another spot, on a build since
changed; master 9747fbbdd reads seed 377 `gated` 0. Traced on master with
a temporary print of each pick and drop of `Rider::target` and each tick
of the bots near a vehicle, `bot_match UO=1 MAPS=mp_cassino GAMETYPE=tdm
TICKS=1800`, release. VERIFIED (the print):

- Seed 92 (`gated` 31): bot 0 at (4093, -2030) picks the tank at (3138,
  -2296) at a gap of 898 to 900 from its box. The walk's waypoint to it is
  (4130, -2063), east, away from it; six ticks on the gap is 905 and
  the tank drops out of `BotView::vehicles`, which lists only boxes
  within 900 across. The goal falls back to a remembered spot, the
  waypoint to (4031, -2064), west, and the gap comes back under 900: the
  tank is picked again. Seven picks and drops over ticks 626 to 706,
  each walk 4 to 9 ticks long.
- Over seeds 0 to 127, 426 drops of a walked-to vehicle: 400 within 900
  (taken, driven off or no longer usable) and 26 at 900 or more, the
  list's cut.

A drop resets the walk's counters, so its 20 s give-up (`SEEK_TICKS`)
never ran out. INFERRED (the code, `Bot::think_boarding`).

The fix: the server lists the vehicle a bot walks to board whatever its
gap, while `seat::usable` passes (`Server::bot_vehicle_views`); the walk
gives it up at 20 s as before
(`bot_vehicles::a_bot_walking_to_a_tank_keeps_it_past_the_pick_s_reach`,
UO). A new pick still reaches 900, and one past it gives way to the
nearest vehicle within it (`Bot::think_boarding`;
`bots::vehicle::tests::a_vehicle_in_reach_wins_over_one_walked_to_past_it`):
kept over it, `tank_bots_lay_their_guns_on_an_enemy`'s second crewman,
set down beside the crewed tank, walked on to the other one. VERIFIED
(the gate).

Measured with bot-navigation.md 3.13.30's fixes, in its tables. Drops at
a gap of 900 or more over seeds 0 to 511 (some still come: a vehicle
taken or driven off while far). VERIFIED (the print):

| Build | plain | redrawn |
|---|---|---|
| master | 113 | 133 |
| fix | 30 | 14 |

- Seed 92's 31 reads 0. Over seeds 0 to 255, the listing alone (before
  the in-reach rule): `gated` 102 to 75, `stalled` 31 to 4, kills 3235 to
  3239. VERIFIED (the runs).

### 10.23 A hull with no room to turn sets off ahead, 2026-12-02

Retail has no bots; measured on vcod-server only. bot-navigation.md
3.13.36 traces the cases and holds the `bot_match` tables.

- A hull with no room for the box of its half length where it stands sets
  off ahead: its plan first shuts out the nodes behind it within the
  look-ahead's 220, and keeps that route when it reaches the goal. A new
  route behind such a hull began 17 of the 40 contact clocks that reached
  5 s with a turn in place in them. VERIFIED (3.13.36's print).
- `bot_vehicles` (`ON_ONLY=1`, mp_cassino `tdm`, 1800 ticks, seeds 0 to
  127, on master be591124c): kills 1781 to 1793, vehicle kills 685 to
  733, ground driven 1 304 322 to 1 336 350, stuck kills 3 and 3.
  VERIFIED (the runs).
- Measured and not kept: a tank faster than 120 units/s lets the throttle
  go while its waypoint is more than 20 degrees off its nose. A Panzer IV
  at 210 units/s and 50 degrees/s turns on a radius of about 240 and ran
  wide off bends onto mp_cassino's raised ground. INFERRED (the numbers).
  The rule cut those contact clocks 23 to 9, but it moves the UO bots
  gate's seed 17 into 3.13.22's roof dent fall. VERIFIED (3.13.36's runs
  and gate).

### 10.25 A `bas` round that runs out its clock logs no `W;`, 2026-12-09

Retail has no bots; the round's end is the stock script's, checked
against retail's own log.

- mp_kursk seed 3 (`bas_rounds`'s knobs, the held out-of-rockets
  branch's `bot_match`) logs no `W;` because its 30 min round clock ran
  out at tick 36299, 214 ticks before the allies' last base fell.
  VERIFIED (the run, with a copy of `bas.gsc` that `logPrint`s at
  `endRound`, `RestartMap` and the spawns, in a pk3 loaded after the
  stock ones): `endRound("draw")` at 36299, past its wait into
  `RestartMap` at 36499, the restart at 36800.
- VERIFIED (`bas.gsc` in `pakuo01.pk3`): `startRound` (2049-2114) waits
  `scr_bas_roundlength` minutes (30 by default, 152-157), then counts
  each team's `gmi_base` entities and ends the round for the team with
  more, else as `"draw"`. A destroyed base stays an entity:
  `BaseAssault_KillBase` (3475-3544) sets its `alive` to 0 and deletes
  only its targets. VERIFIED (the BSP entity lumps): mp_foy, mp_italy,
  mp_kursk, mp_ponyri and mp_rhinevalley hold three `gmi_base` a side.
  So on the stock maps a clock run out is a draw whatever has fallen.
  INFERRED (the two above).
- VERIFIED (`bas.gsc` 2209-2403): `endRound` writes `W;` and `L;` only
  for `"allies"` and `"axis"` (2270-2303). A draw writes neither, waits
  `scr_bas_endrounddelay` (10 s), reaches no limit and threads
  `RestartMap`, whose `map_restart(true)` comes `scr_bas_startrounddelay`
  (15 s) later. `dom.gsc` (2754, 2771) and `ctf.gsc` (2036, 2050) in the
  same pak write `W;` only for a winner too. VERIFIED (the scripts).
- VERIFIED (retail's log,
  `crates/server/tests/fixtures/gametypes/mp_foy-bastime-log-uo.txt`, UO
  1.51b, `probe_bastime`): the round clock runs out with three bases a
  side and the log holds no `W;` or `L;` line before
  `ExitLevel: executed`. `uo_base_assault_round_clock_and_round_limit_match_retail`
  replays it on vcod-server (coduo-diff.md 22.2).
- The base that fell at 36513 fell after the round. VERIFIED (the
  script): `BaseAssault_GMI`'s base loop ends on `round_ended` (4093),
  but the bomb's countdown (`BaseAssault_bomb_countdown`, 3586-3664) does
  not, so the plant still blows, its `radiusDamage` kills, and
  `BaseAssault_KillBase` still adds the point (3490-3493). VERIFIED (the
  run): the `bas_destroyed` and both allies' `MOD_EXPLOSIVE` deaths at
  36513, the axis at 3. The blast did not cause the missing line.
- vcod-server and its script host do what retail does; `bot_match` read
  only `W;` lines. It now counts a restart past the map's first with no
  `W;` since the last as a round end: `draw` in `wins`, at the restart's
  tick, 15 s past where a `W;` would stand (`Rounds` in
  `crates/server/examples/bot_match.rs`). The first restart starts the
  match, a map load resets the count, and `RESTART=` turns it off.
  VERIFIED (the runs, release, this branch): mp_kursk seed 3 with
  `SET=scr_bas_roundlength=2`, 6000 ticks, reads `wins {"draw": 1} at
  [3200]`; mp_foy seed 2 (`bas_rounds`'s knobs) still reads
  `wins {"axis": 1} at [14639]`, and 1.1 mp_carentan `sd` seed 1 six wins
  and no draw.

### 10.26 CoD2 and CoD4 round ends in `bot_match`, 2026-12-12

10.25's rule, checked against the other two games' stock round
gametypes.

- VERIFIED (`sd.gsc` in CoD2 1.3's `iw_15.iwd`): `endRound` (1010)
  writes `W;` and `L;` only for `"allies"` (1060-1061) and `"axis"`
  (1077-1078). Its draws write neither: the round clock run out with a
  side missing (953), the match resuming once both sides exist again
  (987), and both sides dead with no bomb down (1388). Each round then
  waits 7 s (1081) and ends in `map_restart(true)` (1164).
  `checkMatchStart` (961) ends the round that starts the match as
  `"reset"`, which writes no `W;` either.
- VERIFIED (`ctf.gsc`, `hq.gsc`, `tdm.gsc`, `dm.gsc`, the same iwd): no
  `map_restart`. Their one `W;` is the match's, before `exitLevel`.
- VERIFIED (the 277 rawfiles of CoD4 1.7's `common_mp.ff`, dumped with
  `rawfile_dump`): no `W;` anywhere. `_globallogic.gsc` `logPrint`s only
  `J;` (3987), `Q;` (4335), `D;` (4657) and `K;` (5070). A round's end
  and the match's go to `logString` (248-419, 1471), which 12.1 reads as
  writing nothing.
- VERIFIED (the scripts): a CoD4 round's winner lands in
  `game["teamScores"]`. `sd_endGame` (`sd.gsc` 355-361) adds 1 to it
  before `endGame` (`_globallogic.gsc` 1173), whose round arm ends in the
  one `map_restart(true)` (1374). `war.gsc`'s and `sab.gsc`'s
  `onEndGame` (153-157, 756-760) add 1 for a winning team. `game[]`
  carries the scores over the restart; `Callback_StartGameType` (3478)
  zeroes them only for a new match (3732-3735) and shows them through
  `updateTeamScores` (3866) before any wait.
- So `bot_match` CoD2 counts `W;` lines (it counted none) and 10.25's
  restart rule (`Rounds`); a restart or a load now also restarts its read
  of the level's log, which a new level starts empty. CoD4 has no line to
  read: a level that reached `postgame` counts a round won by the side
  whose team score rose more over the level, from the scores the level
  started on, else a `draw` (`round_winner`); `dm` counts none. The
  restart rule alone would read every CoD4 round as a draw. VERIFIED (the
  runs below).
- One case each rule misses. A CoD2 `sd` round clock running out with
  only one side present is a draw at every restart, the map's first
  included, since the match never starts; `Rounds` takes that first one
  for the match's start. INFERRED (the script above). A match's last
  CoD2 `sd` round, drawn and ended by `exitLevel`, has no restart to
  count, as on CoD1. INFERRED (`endRound` 1083-1103: a limit reached
  threads `endMap`, 1167, and returns before the restart).
- VERIFIED (the runs, release, this branch, seed 1, `SET=` now applied
  on CoD2 too): CoD2 mp_toujane `sd`, 1 bot,
  `SET=scr_sd_roundlength=0.25`, 3000 ticks: six restarts 438 ticks
  apart, `wins {"draw": 5}`. The same with 4 bots, 4000 ticks: the reset
  restart at 144, then nine `W;` rounds, `wins {"allies": 1, "axis":
  8}`, no draw. CoD4 mp_crash `sd`, 4 bots, `SET=scr_sd_timelimit=0.5`,
  6000 ticks: six restarts, six levels at `postgame`,
  `wins {"allies": 3, "axis": 3}`. CoD4 mp_crash `war`, 2 bots,
  `SET=scr_war_timelimit=0.1`, 1500 ticks: no kill, two tied matches,
  `wins {"draw": 2}`; with 6 bots, `scr_war_timelimit=0.5`, 3000 ticks:
  `wins {"allies": 2}`.

## 11. CoD2's `sd`, `ctf` and `hq`

CoD2 bots (`crates/server/src/bots/cod2.rs`) play the three with the
brain of sections 3 and 7.2. The server half reads the stock scripts
(`maps/mp/gametypes/*.gsc` in `iw_15.iwd`, line numbers below) in
`crates/server/src/game/cod2_objectives.rs` and deals the views as the
CoD1 driver does (rank, lead, cover; section 9).

### 11.1 What the scripts ask of a player

- VERIFIED (`sd.gsc` `bombzones`, 1433-1551; the mp_toujane ents lump):
  the sites are the `trigger_use_touch` entities with targetname
  `bombzone` whose `script_bombmode_original` key is set (the
  `level.bombmode` 0 default; `_single` for 1, `_dual` for 2), A and B by
  `script_label`. The defuse trigger `bombtrigger` is a
  `trigger_use_touch` too, sent away by `triggerOff` (1572) and moved
  onto the bomb at the plant (1754).
- INFERRED (`bombzone_think`, 1638-1700, branch conditions): a plant
  starts on the zone's `"trigger"` from an attacker on the ground, and
  runs while he stays alive with use held: the `"trigger"` is the use
  press's, the touch trigger's -256 score in the use list
  (`game/cod2_use.rs`), so the view does not matter. The script then
  `linkTo`s him to the zone (1697). The defuse (`bomb_think`, 1863-1917)
  is the same on `bombtrigger` with no `isLookingAt`.
- VERIFIED (`sd.gsc` 1768, 1943): a plant and a defuse log `A;...;bomb_plant`
  and `A;...;bomb_defuse`, what `bot_match` counts.
- VERIFIED (`ctf.gsc` `initFlags`, 1051-1083; the mp_toujane ents
  lump): each flag is a `trigger_radius` (radius 48, height 128),
  targetname `allied_flag` or `axis_flag`, carrying `team`, `atbase` and
  `home_origin`.
- INFERRED (`ctf.gsc` `flag`, 1095-1166, branch conditions): an enemy's
  touch takes the flag; its own team's touch returns it when not
  `atbase`, and, when `atbase`, captures the other flag if the toucher
  carries it (`.flag`). `pickupFlag` (1176) moves the trigger 10000 down
  while carried; `dropFlag` (1204) puts it where the carrier fell.
- VERIFIED (`hq.gsc` 1096-1128, 214, 226): the radios are `level.radio`,
  each with `team`, `hidden` and `radius` (`level.radioradius` 120), and
  `level.zradioradius` is 72, the fields United Offensive's `hq.gsc` has,
  so `ScriptRuntime::uo_objectives("hq")` reads them unchanged.

### 11.2 What the server tells the brain

- `sd`: `SdView` as in section 2, off the zones above; the standing
  point is `NavGraph::zone_stand`, the CoD1 `site_stand` rule.
- `ctf`: `UoView::Ctf` (section 7.2). A flag's `home` is its trigger
  while `atbase` and carried by nobody, `dropped` while not `atbase` and
  carried by nobody, and its `goal` the other flag's trigger at its
  `home_origin`: a carrier captures at his own flag, which must be home.
- `hq`: `UoView::Hq`, off `uo_objectives`.
- `linked`: `pm_type` 1. VERIFIED (measured, ours, mp_toujane `sd`, two
  bots shoot off, 2026-10-22): before this change vcod-server's CoD2
  level never drained the script's `linkTo` and `unlink` of a player
  (`GameHost::client_link_ops`), so the plant ran (the zone's `planting`
  read 1) while the bot, seeing no link after 20 ticks, let go. The level
  now sets `pm_type` 1 on a link and 0 on an unlink (`Cod2Level::
  apply_link_ops`); the body is not carried with its parent.

### 11.3 Measured

`bot_match` with `GAME=cod2`, docs/bots.md "CoD2": with six shooting bots
over seeds 1 and 2, mp_toujane `sd` planted 14 times and defused 6, and
`ctf` and `hq` scored where the bots without objectives scored nothing.
`bots::cod2::tests::cod2_bots_plant_and_defuse_on_mp_toujane` holds the
plant and the defuse with two bots that do not shoot.

### 11.4 The stall census over six seeds, 2026-10-27

The census of 12.12 on CoD2: `bot_match` (`GAME=cod2`, six shooting bots,
`TICKS=6000`, `STALLS=1`, default limits) on the 15 stock maps under `dm`,
`tdm`, `sd`, `ctf` and `hq`, seeds 1 to 6, 450 matches a setting. `bot_match`
counts a bot the script froze (`pm_flags` 0x8000) as held, as CoD4's does, and
with `STALLS=1` prints a stalled bot-tick's spot. Each stall spot in 11.4 to
11.8 was read off a per-tick trace of the bot's body, cmd and follower, and
each reading carries its label.

Noise: one setting's kills move by 50 a seed (standard deviation over the six
seeds), the per-seed difference between two settings by 31. VERIFIED (the
runs).

Current numbers, after 11.8. VERIFIED (the runs):

| gametype | kills | stalled bot-ticks |
|---|---|---|
| dm | 5572 | 213 |
| tdm | 5046 | 72 |
| sd | 1989 | 0 |
| ctf | 3252 | 318 |
| hq | 3472 | 216 |
| all | 19331 | 819 |

Totals by round, each VERIFIED (the runs): before 11.4, 19028 kills and 19843
stalled bot-ticks; after 11.4, 19220 and 4315; 11.5, 19340 and 1856; 11.6,
19389 and 1786; 11.7, 19242 and 1639; 11.8, 19331 and 819. No match is without
a kill.

The fixes of this section, all on CoD2's side of the bots:

- A mantle onto a ledge too low to stand on. CoD2's pmove raises
  `EV_STANCE_FORCE_CROUCH` through the climb (cod2-movement.md 9) and the
  client holds crouch after it. A bot now does too, standing once a standing
  box fits on the ground (`Cod2Bots::forced_crouch`). Before, an mp_breakout
  `sd` bot mantled from (5843, 4944, 12) and ended standing at (5809, 4944,
  96), off the ground with no velocity, for the round (2600 stalled bot-ticks,
  seed 2); now it crouches, drops to 68 and runs on. mp_dawnville's (1810,
  -16280, 62), a bot as still in the air, is likely the same. INFERRED (the
  traces).
- A ladder whose rungs let go only past their top. CoD2's ladder takes no flat
  move into the face (cod2-movement.md 11), so a climber leaves the rungs only
  above them. A CoD2 view (`BotView::tops_out`) climbs on to any head across
  the face; CoD1, UO and CoD4 keep the half-body rule (`Bot::steer` backs onto
  a waypoint below on the rungs unless it lies within half a body across).
  Before, on mp_matmata's ladder at (5025, 6749), rising to a roof at 169 with
  the graph (proved under 1.5's rules) stepping off to the floor at 130, 77
  across, the bot went up and down between 45 and 138 (1590 stalled bot-ticks
  in `dm`, more elsewhere). INFERRED (the traces).
- Mantle edges landing past the follower's off-path reach.
  `BotWorld::LONG_MANTLES` is on for CoD2, as for CoD4 (12.4). Before,
  mp_brecourt's mantle from (-528, -816, 1) to (-340, -813, 0), 192 across,
  had the follower clear the path at its foot every tick (1942 stalled
  bot-ticks in `hq`, more in `ctf`, `tdm`, `sd`). INFERRED (the traces).
  bot-combat.md 17.1 had kept it off because it grew mp_toujane's roof stall;
  on this code mp_toujane `hq` (1200, 1900, 70) reads 45 with it, 3017 before.
  The first two fixes alone gave 19204 kills and 10847 stalled bot-ticks,
  mp_brecourt and mp_decoy `hq` at 2195 and 2020, and one mp_harbor `tdm` seed
  rose from 31 to 1100 at (-6857, -7359, 37). VERIFIED (the runs).

No nav graph code changed in 11.4 to 11.7, so the `nav_build` digests stand:
the fixes are in the brain and the follower's driver. INFERRED (the diffs).

### 11.5 Teammates parted, 2026-10-28

CoD4's rules for a still teammate in the way (12.7, `BotWorld::PARTS_MATES`:
`mates_in_way` plans round him, `give_way` steps him aside) are on for CoD2;
`YIELDS` stays off. The stall it fixed: on mp_decoy `tdm` two bots of one side
at (8600 to 8690, -12540 to -12590, -530), 30 units apart, one waiting at a
jump edge's foot (node 9194, jump to 8202 at (8607, -12583, -492)), the other
running through him, the two swapping the foot (seed 6 788 stalled bot-ticks,
seed 1 527). INFERRED (the traces).

Before is 11.4's after. VERIFIED (the runs):

- Stalls 4315 → 1856, kills 19220 → 19340; per-seed kill difference (28, 51,
  23, 19, -3, 2) inside the noise. `dm` has no teammates and its lines are
  byte-identical.
- Down: mp_decoy `tdm` 1629 → 254, mp_decoy `hq` 441 → 0, mp_breakout `ctf`
  338 → 0, mp_brecourt `sd` 286 → 0, mp_toujane `tdm` 219 → 0, mp_trainstation
  `sd` 194 → 0.
- `YIELDS` on as well gave back most of the gain (all 4174, `hq` 2175), as
  bot-combat.md 15 found.

New or grown, mp_trainstation `hq` 221 → 442, mp_leningrad `ctf` 0 → 152,
mp_farmhouse `tdm` 0 → 98, mp_breakout `hq` 0 → 91, went to 11.6. INFERRED
(the stall lines). The diff is CoD2's `BotWorld` consts; CoD1, UO and CoD4 run
as before.

### 11.6 The radio's stand, a bot hung on a teammate, 2026-10-28

- The radio's capture. CoD2's is a 3D distance within `radio.radius` and a z
  difference within `level.zradioradius` (72); United Offensive's height is 50.
  VERIFIED (`hq.gsc` 214, 226, 1255, iw_15.iwd:
  `distance(players[i].origin, radio.origin) <= radio.radius`, the z
  difference `<= level.zradioradius`).
- A CoD2 radio carries `HqRadioView::height` 72 and a stand,
  `NavGraph::radio_stand`: the node of `zone_stand`'s component nearest the
  radio within 88 across and 56 up or down (`zone_stand` split into
  `stand_where`, its pick unchanged). The brain counts a bot inside 104 across
  and 56 up or down, which retail's check holds (118 at most). United
  Offensive keeps 50 and the radio's own point. Before, mp_trainstation's
  first radio at (7680.83, -3602.28, 18) (`maps/mp/mp_trainstation.gsc` 23),
  50 over the floor at -32, drew bots to its nearest node 6479 on a platform
  at (7577, -3549, 10), 116 across, where they paced 100 to 130 off it for
  minutes (442, seeds 1 to 3); now the stand is on the floor
  (`bots::cod2::tests::a_cod2_radio_stand_is_inside_the_capture`). INFERRED
  (the traces).
- A bot hung on a teammate. With CoD2's `BotWorld::PARTS_MATES_ALOFT`, a body
  off the ground and off a ladder beside a still teammate counts as held up;
  off for CoD1, UO and CoD4. Before, on mp_leningrad `ctf` (152, seed 1) an
  allied carrier waited in his capture zone at (-569, -626, 18), a teammate
  hung on the step below at (-598, -617, 14) with his capsule on the
  carrier's, off the ground nearly every tick, so `mates_in_way` (which asks
  the held-up bot to stand) never counted him, and a third queued behind; now
  he plans round and the carrier gives way. INFERRED (the traces).
- Not fixed: a bot pressing a mantle edge it never climbs until the follower
  goes round, mp_farmhouse `tdm` (98, seeds 4 and 5; 6541 → 6843 from (-2304,
  294, -29) to (-2208, 285, -26)) and mp_breakout `hq` (91, seed 5; from
  (5799, 4930, 40) down to (5856 to 5888, 4930, 10)). No teammate in either.
  INFERRED (the traces). 11.8 has where it went.

Before is 11.5's after. VERIFIED (the runs):

- Stalls 1856 → 1786, kills 19340 → 19389; per-seed kill difference -8, -6,
  33, -6, 14, 22. `dm` and `sd` byte-identical.
- Down: mp_trainstation `hq` 442 → 0, mp_leningrad `ctf` 152 → 0, mp_burgundy
  `hq` 120 → 0, mp_breakout `hq` 91 → 10, mp_decoy `tdm` 254 → 36, mp_toujane
  `ctf` 30 → 0.
- New: mp_brecourt `hq` 0 → 419 (seed 1, (-1444, -568, 28), no teammate within
  1400), mp_decoy `hq` 0 → 364 (seeds 1, 5, 6 at (8650, -12570, -530), off the
  ground, alone at 11.5's jump foot), mp_toujane `hq` 0 → 154 (seed 4, (1540,
  922, 71)), mp_trainstation `ctf` 47 → 83. None within 300 of a radio: the
  `hq` bots walk to other points and the matches run other routes. INFERRED
  (the stall lines against the radios).

### 11.7 A jump edge's top read off the path, the climbs 1.5 proved, 2026-10-29

- A jump edge at the edge of reach. With CoD2's `BotWorld::FOOT_SLACK` a
  waypoint up to `REACH` (24) past the build's off-path reach
  (`OFF_PATH_STEPS` grid steps, 4 times 48, 192;
  `NavGraph::drop_out_of_reach`) stays on the path (`Follower::foot_slack`);
  off for CoD1, UO and CoD4. Before, mp_brecourt's jump edge from (-1440,
  -570, 28) to (-1250, -576, 21), 190.4 across, put a body passing 3 short of
  the foot 193 off the top; the follower cleared the path every tick and held
  the bot for the rest of the match (`hq` 419, `tdm` 560). INFERRED (the
  traces).
- mp_decoy's pit (8650, -12570, -530), 35 to 55 under the ledges round it,
  left only by edges 30 to 39 up: 11.7 read it as CoD2's jump cap (the
  airborne step capped by `Jump_GetStepHeight` 0x80dc73a, a step over the top
  reverted by `Jump_IsPlayerAboveMax` 0x80dc7c8, cod2-movement.md 6). INFERRED
  (the traces), and wrong: 11.8 found the edges were leaps. mp_toujane `hq`
  (1552, 922, 72), a bot hanging on a lip under a node 18 up, went to 11.8.
  INFERRED (the traces).
- mp_farmhouse `tdm` (-2275, 300, -29): the bot on mantle edge 6541 → 6843 is
  pinned at x -2275.1, view yaw -8 to -18, and never gets the hint (mantle
  flags 0x5, no 0x8); `mantle_walk` over the bare world there climbs at yaw
  -13 and -20, not -8 or 0. INFERRED (the traces). 11.8 has the cause.
- Rejected: walking every jump edge and every edge rising more than 12 again
  under CoD2's pmove (`Cod2Walk`) after the build, dropping the ones no aim
  lands (75 to 128 a map). The traced spots went to 0 to 46, but mp_decoy
  `tdm` 36 → 683, mp_railyard `ctf` 0 → 322, mp_toujane `ctf` 0 → 303, and
  every graph changed, `dm`'s too; with the slack, 19344 kills and 1793
  stalled bot-ticks. VERIFIED (the runs).

The slack alone, before is 11.6's after, reproduced to the tick. VERIFIED (the
runs):

- Stalls 1786 → 1639, kills 19389 → 19242; per-seed kill difference -83, -40,
  -34, 14, -34, 30, inside the noise but for seed 1.
- Down: mp_brecourt `tdm` 560 → 0 and `hq` 419 → 0, mp_trainstation `ctf` 83 →
  0, mp_farmhouse `tdm` 98 → 55, mp_harbor `tdm` 33 → 0.
- Up: mp_decoy `hq` 364 → 535 and `tdm` 36 → 371 (the pit), mp_toujane `ctf` 0
  → 303 (seed 1 at (50, 910, -14), both arms), `hq` 154 → 185 (the lip),
  mp_trainstation `dm` 0 → 66. The slack changes every route, `dm`'s too.
  INFERRED (the stall lines).

### 11.8 The pit's leaps, the climbs' re-walk, the mantle strip, 2026-10-29

- A CoD2 graph is built without the lip (`bots::cod2::LIP`, as
  `bots::cod4::LIP`): leaps are cleared before `NavGraph::reprove_jumps` walks
  each again as a plain jump edge, edges past the follower's reach are
  dropped, and the mantle probe runs again off the floors the last mantles
  reached (`NavGraph::build_opts`). Every map loses its leaps (mp_decoy 162,
  mp_burgundy 346), gains 0 to 120 mantle edges (mp_farmhouse 785 → 905) and
  keeps every spawn in its component (`nav_build GAME=cod2`, `GAMETYPE=tdm`).
  VERIFIED (the builds). CoD1, 1.5 and UO build with the lip, so their
  `nav_build` digests stand.
- Why: the edges out of mp_decoy's pit (6408 → 9194, 6407 → 9193, 6407 → 9459
  on seed 2) were leaps (`NavGraph::link_leaps`), and the bot never pressed
  jump on one (buttons 0 all run at the ledge), falling back off the face.
  INFERRED (the traces). A bot jumps a leap only when `BotView::lip` says the
  lip is ahead, filled only on a route with pmove probes; CoD2's has
  `BotWorld::PMOVE_PROBES` off, so a CoD2 bot never jumps a leap (as 12.14
  found for CoD4).
- Why 11.7's re-walk moved the stalls: it walked each leap again as a leap
  (`Gait::Leap`), which lands, so the leaps stayed (built with the lip,
  mp_decoy `hq` 535 → 78 but `tdm` 371 → 683); and it walked only the climbs,
  pushing routes onto edges proved under 1.5's rules alone. On mp_railyard
  `tdm` and `ctf` (seed 6, 0 → 397 and 322) a bot paced (-1150, -462, 20): a
  CoD2 body run west from (-1120, -450, 14.5) along the plain edges to (-1216,
  -479, -9) stops at x -1150.9 on the level's collision, where 1.5's walk went
  on. VERIFIED (measured, ours, `vcod_cod2::pmove::player_step` over the bare
  world).
- Rejected, the graph stays proved under 1.5's rules: the climbs' re-walk
  without the lip (819 → 1585 stalls over the census), and the whole build
  under CoD2's step (`Cod2Walk` as the build's `WalkStep`: 1891,
  mp_trainstation `tdm` and `dm` 579 and 466). VERIFIED (the runs).
- mp_farmhouse's mantle strip (-2275, 300, -29), edge 6541 → 6843: no script
  brush or entity stands there (the bare world from the live playerstate gives
  the same flags, 0x5), and it is not the yaw. A step from rest at x -2275.1
  gets the hint only on y 262 to 286 of that wall, at every yaw from -40 to 40.
  The probe climbed at yaw -45 (`link_mantles` tries eight compass ways)
  from the foot (-2304, 294), sliding along the wall into that strip; a bot
  runs at the top (-2208, 285), meets the wall at y 307, slides south under 30
  units/s, slower as it turns square, and gives up at y 290, 4 short. VERIFIED
  (measured, ours).
- Rejected: running a rising mantle edge along its probe's heading from the
  foot (987 stalls against the no-lip graph's 819). Without the lip the routes
  no longer stop there: mp_farmhouse `tdm` 55 → 0, mp_breakout `hq` 14 → 0.
  VERIFIED (the runs).

The graph without the lip, before is 11.7's after, reproduced to the tick.
VERIFIED (the runs):

- Stalls 1639 → 819, kills 19242 → 19331 (the current table in 11.4); per-seed
  kill difference 41, 48, 33, -83, 20, 30 (standard deviation 45), inside the
  noise but for seed 4.
- Down: mp_decoy `hq` 535 → 0 and `tdm` 371 → 8, mp_farmhouse `tdm` 55 → 0,
  mp_leningrad `ctf` 39 → 0, mp_matmata `tdm` 27 → 0.
- Up: mp_trainstation `dm` 66 → 201 (seed 4, one bot at (6629, -2565, 128)),
  mp_brecourt `tdm` 0 → 64, mp_trainstation `hq` 0 → 31.

Left. INFERRED (the stall lines and a trace of seed 5):

- mp_toujane `ctf` 303, seed 1, two teammates 30 apart at (54, 911, -14).
- mp_toujane `hq` 185, the lip at (1470 to 1550, 925, 57 to 74): a jump edge
  from (1472, 932, 57) to (1470, 901, 82) the bot jumps and hangs on. The
  climbs' re-walk drops it (185 → 0 with the lip, 17 without) but is rejected
  above.

## 12. CoD4's `sd`, `sab`, `dom` and `koth`

CoD4 bots (`crates/server/src/bots/cod4.rs`) play the four with the
brain of sections 2, 3 and 7.2. The server half reads the stock scripts'
game objects (`maps/mp/gametypes/*.gsc` and `_gameobjects.gsc` from the
zones) in `crates/server/src/game/cod4/bot_feed.rs`
(`Cod4Level::objectives`) and deals the views as the CoD1 driver does
(rank, lead, cover; section 9). What the engine had to do for a player to
take, plant, defuse and capture at all is `cod4-gsc.md` 9.

### 12.1 What the scripts ask of a player

- VERIFIED (`sd.gsc` `bombs`): the bomb is a carry object on the
  `sd_bomb_pickup_trig` trigger, carried by the attackers only
  (`allowCarry("friendly")`); the zones are use objects on the
  `bombzone` triggers keyed to it (`setKeyObject(level.sdBomb)`), so only
  its carrier plants, with `briefcase_bomb_mp` as the use weapon and
  `level.plantTime` (5 s by default) as the use time. The
  plant moves each zone's `bombDefuseTrig` onto the bomb as the defuse
  object (`level.defuseTime`, 5 s by default, `briefcase_bomb_defuse_mp`) and
  disables the other zones.
- VERIFIED (`sab.gsc` `bombs`, `createBombZone`, `onPickup`, `onUse`):
  one neutral bomb (`sab_bomb_pickup_trig`, `allowCarry("any")`) and a
  zone per team, `level.bombZones[team]` its own, planted at by the
  other side; the plant turns the same zone into the defuse
  (`setUpForDefusing`), `level.bombPlantedBy` names the planters, and a
  defuse hands the bomb to the defuser.
- VERIFIED (`dom.gsc` `domFlags`): each flag is a proximity use object on
  a `trigger_radius` (`flag_primary`, `flag_secondary`), taken in 10 s
  (`setUseTime(10.0)`) by a team standing in it with nobody of the other
  team in it (`_gameobjects.gsc` `updateUseRate`).
- VERIFIED (`koth.gsc`, the radio loop): `level.radioObject` is the radio
  up now, a proximity use object on its `radiotrigger`; for
  `level.hqSpawnTime` after it is picked its trigger is disabled (sent
  50000 down by `updateTrigger`), then any team takes it by standing in
  it and the other side destroys it the same way.
- VERIFIED (`_gameobjects.gsc` `useObjectUseThink`, `useHoldThink`): a
  use object starts on its trigger's `"trigger"` from a player on the
  ground whose team may use it and who carries its key object, links him
  to the trigger, switches him to the use weapon and fills only while it
  is in hand and use stays held.
- VERIFIED (`_gameobjects.gsc` `createCarryObject`, `setPickedUp`,
  `setDropped`): a carry object's `carrier`, `curOrigin` (where it lies)
  and `interactTeam` are fields on its struct, and `updateTrigger` sends a
  trigger no team may use 50000 down.
- INFERRED, not yet confirmed on 1.7 (`ScrCmd_LogString` reads its
  string and writes nothing): `logString` logs nothing, and vcod's CoD4
  builtin is a no-op, so a CoD4 level logs no `A;` action; `bot_match`
  counts the objectives' changes off the scripts instead.

### 12.2 What the server tells the brain

- `sd`, `sab`: `SdView` as in section 2. A team attacks (its zones are
  the sites) while it carries the bomb or may take it lying, and defends
  the zones the other side plants at otherwise; once the bomb is down the
  planters guard it and the other side's bot nearest it is the lead that
  defuses. The bomb is a key object, `SdView::key` (`KeyBomb`): the
  team's playing bot nearest the bomb lying walks into it
  (`ObjTarget::Deliver`; the touch takes it), only the carrier plants
  (and keeps for its site through a fight, as a carrier does, section
  9), the other attackers guard their site. A plant and a defuse hold use
  for the script's use time plus 2 s, the briefcase's switch. CoD1's and
  CoD2's views carry no key and play as before.
- `dom`, `koth`: `UoView::Dom` (section 7.2), each flag or the radio a
  zone off its trigger's bounds (a round trigger's inner square). A radio
  not up yet reads as held, so the bots wait round it.
- A script's `switchToWeapon` reaches a bot as `a <weapon>` in 1.7's
  numbers; the bot asks for it in the cmd's weapon byte until it is in
  hand, past the brain's own weapon numbering (`bots::cod4::Arms`).

### 12.3 Measured

`bot_match` with `GAME=cod4` (docs/bots.md "CoD4"): six shooting
bots, `TICKS=6000` (5 min, the prematch and intermission included),
seeds 1 and 2 summed per map, 2026-10-25, the stock limits (`sd` and
`sab` a match of rounds, a round over at its end). Before is e6c7bf06
(no touch pass, no use key: nothing could be taken or planted), after is
this change; `bot_match` read the objectives' changes off the scripts
for the after arm only, so the before arm's zeros are by construction.
A run of this change with `OBJ=0` (bots off the objectives, the engine
fixes in) matches the before arm's kills, levels and stalls on every
`sd`, `sab` and `koth` run, and picked the bomb up 2 to 10 times a map
and took 1 to 4 `dom` flags in passing.

Before, every objective count was 0. After, summed over mp_backlot,
mp_crash and mp_strike (VERIFIED, measured): `sd` 33 pickups, 17 plants,
4 defuses, 7 explodes, 11 of 22 levels ended by the bomb; `sab` 45
pickups, 14 plants, 7 defuses, 7 explodes, 7 levels ended, all by the
bomb (none before); `dom` 29, 28 and 33 captures; `koth` 7, 1 and 8
captures. Stalls rose in `sd` (mp_crash 954 to 3571, mp_strike 0 to
4142), resolved in 12.4. 12.4's table carries the per-map counts forward.

- `sd`: every map plants and the bomb blows up or is defused; 6 of 10
  levels on mp_backlot, 3 of 6 on mp_crash and 2 of 6 on mp_strike end
  on the bomb rather than a team's last death. Rounds run longer (the 45 s bomb timer, the walk to
  the bomb), so fewer end in the 5 minutes on mp_crash and mp_strike.
- `sab`: each map ends at least two matches on an explosion; before,
  no `sab` level ended in 5 minutes.
- `dom`: 28 to 33 captures a map against none.
- `koth`: the radio is taken on every map but rarely on mp_crash, where
  both sides reach it and stand in it together, which holds the capture
  (`updateUseRate`) until one side is dead. Fewer bot-ticks play
  (mp_backlot 65 726 before, 50 443 after); not looked into.
- The stalls left in `sd` are defenders short of a zone's stand: on
  mp_strike seed 2 every stalled sample was two axis bots at
  (1573, 643, 16), 114 units outside zone B's box, out of reach of a
  stand inside it. Resolved in 12.4: they were dead bots following a
  teammate.
- `cod4::bots::tests::cod4_bots_take_plant_and_defuse_the_sd_bomb` and
  `_the_sab_bomb` (two bots that do not shoot, mp_crash),
  `cod4_bots_capture_dom_flags` (mp_crash) and
  `cod4_bots_capture_the_koth_radio` (one bot, mp_backlot) hold each
  objective on a live level.

### 12.4 Followers, mantles, the radio's floor and frags

What held the bots of 12.3 back, each read off a traced `bot_match` run
(`GAME=cod4`, seeds 1 and 2):

- The `sd` stalls were not bots. A spectator following another client
  is sent that client's playerstate whole, `pm_type` 0 and origin with
  it (`game::cod4::level`'s follow, cod4-hud.md 5.1), so a dead bot read
  as playing where the teammate it followed stood guard, was dealt a
  role and counted as stalled. Both mp_strike axis bots at (1573, 641,
  16) followed the defender guarding zone B. The feed and `bot_match`
  now count a client as playing only with `POF_PLAYER` (4) in its own
  `otherFlags`. INFERRED (the bots' playerstates at the stalled ticks).
- mp_crash's `sd` stalls were a mantle the follower dropped: the edge
  from (291, -1439, 84) lands at (385, -1307, 128), 162 across, past the
  follower's off-path reach of four grid steps, so the path was cleared
  every tick and the bot stood at the edge's foot heading for zone B. On
  CoD4 a mantle edge is now followed to its landing however far it lies
  (`BotWorld::LONG_MANTLES`; off on CoD2, whose `bot_match` digests it
  moved; 56 of
  mp_crash's 1222 mantle edges are longer than the reach, 12 of
  mp_backlot's 1498, 2 of mp_strike's 615). INFERRED (the follower's
  state at the stalled ticks; `nav_build`'s `ROUTE=` with `GAME=cod4`).
- On mp_crash `koth` nobody took the radio because nobody touched its
  trigger. The radio at (310.5, 1267, 303) has its `radiotrigger` (`*25`,
  z 271..393) over a stair whose nodes at 201..209 were the zone's
  stand; the brain read a body there as in the zone (its box top reaches
  the trigger's bottom), the stock script never counted one
  (`numTouching` stayed 0 for the whole match). The two teams never
  stood in it together, so there was no contest to fight out. A `dom`
  or `koth` site now starts a standing body's height (70) over the
  trigger's bottom: its stand and its test are feet on a floor inside the
  trigger. VERIFIED (`level.radioObject.numTouching` read each tick of
  the run); `_gameobjects.gsc` `triggerTouchThink` counts a body only
  while `isTouching`. The holders cannot respawn while they hold it
  (`koth.gsc`), so a koth level with the radio taken has fewer kills.
- No frag ever left a bot's hand on purpose: the feed read 1.7's
  `OFFHAND_HOLD` (17) as the pin out, but `PM_Weapon_OffHandHold` moves
  to `OFFHAND_START` (18) once the pin is out and the release goes
  through 17 (vcod_cod4's `pmove::weapon`, CoD2's names swapped). The
  brain waited for the pin and put the frag back.
- The kill rate. Six bots, 6000 ticks, seeds 1 and 2 summed, kills per
  playing bot-minute: CoD2 `tdm` on mp_toujane 2.59 (140 kills); CoD4
  `war` on mp_crash 1.27 before, 1.50 after. CoD4's bots fire more
  rounds (1286 against CoD2's 817) and land 0.23 of them, at 3.7 hits a
  kill (100 health against 30-40 a round), so the gap left is the
  weapons' damage, not the feed. CoD2's `bot_match` counts its hits off
  `D;` lines its scripts log only on some hits (133 hits for 140 kills),
  so the two hit counts do not compare. On both games the view follows
  the brain's aim to within 0.003 degrees (median), and every weapon of
  the five classes, the frag and the offhands, takes a brain number.
  INFERRED (the brain's `RUST_LOG=vcod_server::bots::engage=trace` lines
  and the feed's weapon list, mp_crash seed 1).
- CoD4's `positionWouldTelefrag` now sees a body spawned this frame: 1.7
  writes `pm_type` in `ClientSpawn` and reads alive as below `PM_DEAD`
  (7). It moved no number here (the `sd` overlaps were followers).
  INFERRED (`GScr_positionWouldTelefrag`).

Before is 91bcd359, after is this change, `bot_match` as 12.3 (six
shooting bots, `TICKS=6000`, seeds 1 and 2 summed, 2026-10-25). The
after arm counts no follower as playing, so its playing bot-ticks drop
where the dead wait (`sd`, `koth`) and its stalls with them.

Per-map table (91bcd359 to this change) superseded by 12.5's; VERIFIED (measured) headlines: throws 0 to 2 a map before, 6 to 36 after; `sd` mp_crash 9267 stalled bot-ticks to 595; `koth` mp_crash captures 1 to 7.

- Frags fly on every map (0 to 2 a map before, 6 to 36 after).
- `sd` mp_crash: 9267 stalled bot-ticks to 595 and twice the kills.
- `koth` mp_crash: the radio taken 7 times against once; its holders
  wait dead, so kills fall from 86 to 15 and the playing bot-ticks from
  60 942 to 41 008. mp_crash's koth stalls (851) are attackers short of
  the radio room: bots wedged on a window sill, 12.5.
- `sab` mp_strike's suicides rose from 4 to 14: frags cooked off in the
  hand of a bot killed mid-throw, and the bomb, 12.5.
- `cod4::bots::tests::cod4_bots_capture_the_koth_radio_on_mp_crash`
  holds the radio's floor on a live level.

### 12.5 The sill, the stance events and the frag after a death

Read off traced `bot_match` runs (`GAME=cod4`, `STALLS=1` prints a
stalled sample's spot, `pm_flags`, ground and mantle state):

- The mp_crash `koth` stalls of 12.4 were bots wedged in a window sill
  of the radio room, at (-536, 1952, 290) for the rest of the match. The
  sill (brushes x -528..-520, y 1924..2052, top 290, a lintel over it) is
  a `MANTLE_OVER` east to west, which the graph has as the mantle edge
  (-504, 1919, 251) to (-544, 1953, 254). A bot came down from the climb
  in the air 8 past the landing, turned back for the node, and its feed
  pressed the jump key on the hint the sill's west face offered: a climb
  onto the 8-unit top with `flag::CROUCH`, the standing box not fitting
  under the lintel. The bot kept standing and ended all in solid, in the
  air with no velocity. INFERRED (the follower's path and the bot's
  playerstate each tick); VERIFIED that a standing body at the spot
  starts all solid and a crouched one 0.125 up does not, and that 1.7's
  pmove ends the climb from the west on the sill's top (the clip map
  traced and stepped through `vcod_cod4::pmove`).
- So the feed climbs a mantle edge once: the jump key goes on the hint
  only until `PMF_MANTLE` was seen on that edge
  (`bots::cod4`'s `climbed`). INFERRED.
- And a bot honours `EV_STANCE_FORCE_CROUCH` (7) in its own ring as the
  client game does a player's (`CL_SetStance(CL_STANCE_CROUCH)`,
  `CG_EntityEvent`): it holds crouch until a standing body fits
  where it stands on the ground. Stepped through 1.7's pmove from (-566,
  1952, 254) at the sill, a body that crouches on the event walks off the
  top and down the far side, one that does not stays wedged. VERIFIED (the
  clip map stepped); that 1.7's client game does the same is INFERRED.
- The `sab` suicides of 12.4 were frags cooked off in the hand, each by
  one bot every 268 ticks: a bot killed mid-throw read its frag as the
  weapon in hand (the feed reports the frag in hand while its key is held,
  `offhand_cmd`), which became the brain's armed weapon, so the next life
  asked for the frag from its first cmd, held its key with the pin out
  and never pressed the trigger, the brain's throw having ended with the
  death, until `EV_GRENADE_SUICIDE`. The feed now reports the frag in
  hand only while the brain is in its throw (`Bot::in_throw`), and a
  body out of play presses no frag key. Over `sab` on the three maps,
  seeds 1 to 8: 23 `MOD_SUICIDE` frag deaths before, none after; frag
  splash on the thrower 3 before, 6 after; throws 222 before, 265 after.
  INFERRED (each bot's cmd and playerstate per tick).
- The other `sab` "suicides" are the bomb: `sab.gsc` passes
  `level.bombowner` as the blast's attacker, which no stock script sets,
  so its `radiusDamage` kills with the world as attacker
  (`MOD_EXPLOSIVE`). VERIFIED (the script); retail's as ours.

Before is d9584100, after is this change; `bot_match` as 12.3 (six
shooting bots, `TICKS=6000`, seeds 1 and 2 summed, 2026-10-25):

Per-map table (d9584100 to this change) superseded by 12.6's; VERIFIED (measured) headlines: `war` mp_crash 2577 stalled bot-ticks to 57, `koth` mp_crash 3105 to 569, `sab` mp_crash 715 to 0, `war` mp_strike 820 to 0; `sab` suicides 15 to 4 over the three maps.

- `war` mp_crash 2577 stalled bot-ticks to 57, `koth` mp_crash 3105 to
  569, `sab` mp_crash 715 to 0, `war` mp_strike 820 to 0 (mp_crash's
  were the sill; mp_strike's were not traced). What stalls on mp_crash now is a bot pacing a few
  steps round its spot: a defender at (745, 965, 174) in `sd`, which
  climbs to a ledge and drops off it again, and the bots waiting
  round the first radio before it is up in `koth`. Not looked into.
- `sab`: no frag goes off in a hand; mp_strike's kills 63 to 85.
- The 3.7 rounds that hit a kill of 12.4 are not the weapons' damage:
  ours deals the stock files' numbers, 30 to 56 a round against 100
  health, and the kill gate matches retail's health after every round;
  the rounds that hit a body that lives are spent, as health comes back
  5 s after the last hit (cod4-combat.md 4). VERIFIED (the weapon files,
  the scripts, `cod4_combat_ab`).

### 12.6 Mantles a bot can climb, contested zones, frozen bodies

Read off traced `bot_match` runs (`GAME=cod4`, `STALLS=1`) on 71a62e20:

- The `sd` stall on mp_crash (12.5's defender "pacing" at (745, 965,
  174)) is attackers at the foot of a mantle edge, (672, 964, 174) to
  (800, 964, 139) and its neighbours off (704, 964) and (736, 967). The
  graph's probe found the climb facing 315: its walk bounced along a
  stair and met the wall at y 959, where `Mantle_Check` offers it. A bot
  runs straight at the landing, facing 0 to 2 degrees, and at y 964 to
  965 the hint never came: it ran at the wall, fell back off the stair
  and tried again until the round ended. VERIFIED (1.7's pmove stepped
  over the clip map from those spots: facing 315 off (676, 964, 174)
  climbs, facing the landing does not). The probe now keeps a climb only
  when the walk again facing its landing, as a bot follows the edge,
  climbs it and lands within a grid cell of it (`bots::cod4`'s
  `climbs_facing`): 1222 mantle edges to 1079 on mp_crash, 1498 to 1347
  on mp_backlot, 615 to 508 on mp_strike, every spawn still in one
  component. A stricter test (the walk from 4 units either side too)
  left 862, 1053 and 400 and moved the jams elsewhere: `sd` mp_crash 486
  stalled bot-ticks against this one's 25, attackers queued in a door
  behind teammates standing guard. INFERRED (that run's trace).
- With the mantle change alone `koth` stalled 1001 bot-ticks on
  mp_backlot (5 before) and 961 on mp_crash (630): on mp_backlot two
  axis bots at (534, -470, 204) in the door of the radio's L-shaped room (`radiotrigger` `*14`, two
  brushes), behind an axis teammate standing in one leg of it while an
  allies bot stood in the other. Both teams touched the trigger, so
  `_gameobjects.gsc` `updateUseRate` held the capture at 0, and neither
  bot saw the other round the corner, for the rest of the match. A
  player in the zone sees his capture bar stop. The feed now reads the
  game object's `numTouching` for both teams (`Zone::contested`), and a
  bot in a contested zone walks to the zone box's far side and back
  until the contest ends (`Bot::sweep_contested`; `DomFlagView::contested`,
  never set on United Offensive). VERIFIED (`koth.gsc`,
  `_gameobjects.gsc` `updateUseRate`, the trigger's brushes off the clip
  map); the stand-off INFERRED (each bot's view and the others' bodies
  per tick).
- `bot_match` counted a body `freezeControls` holds (`pm_flags`
  `FROZEN`, 0x800: an `sd` or `sab` round's end) as stalled. It counts
  it as held now: 145 of mp_crash's 946 `sd` stalled bot-ticks, all of
  mp_strike's 67 and `sab`'s 44 and 122. VERIFIED (the stalled samples'
  `pm_flags`).
- `koth` raised no script error on any level: the bots' 3 s wait before
  their first spawn holds (cod4-gsc.md 8). VERIFIED (the runs below).

Before is 71a62e20 with the `FROZEN` count (the `sd` and `sab` rows) or
without it (the others, where nothing is frozen in play), after is this
change; six shooting bots, `TICKS=6000`, seeds 1 and 2 summed,
2026-10-26:

Per-map table (71a62e20 to this change, `war`, `dm`, `sd`, `sab`, `dom`, `koth` on mp_backlot, mp_crash, mp_strike) superseded by 12.7's; VERIFIED (measured) headlines: `sd` mp_crash 801 stalled bot-ticks to 25, `koth` mp_crash 630 to 0, mp_strike 227 to 2, mp_backlot 5 to 74; mantles climbed fell on most maps (mp_crash `war` 138 to 79).

- `war` kills 229 to 260 over seeds 1 and 2, 268 to 269 over 3 and 4;
  `dm` 332 to 317, 316 to 301 and, over seeds 5 to 8, 647 to 641: 2.8%
  fewer `dm` kills over eight seeds, within the spread between seeds
  of one arm (mp_crash seed 1 against seed 2 differs by 20%).
- What stalls is left: `koth` mp_backlot's 74 and `sd` mp_crash's 25
  are bots behind teammates in a door, which the follower's crowd cost
  does not part. Not looked into. The contested walk moved no `dom`
  number: no run had both teams in a flag out of each other's sight.

### 12.7 Teammates held up behind a still one, the mounted guns

Read off traced `bot_match` runs (`GAME=cod4`, `STALLS=1`, whose stall
lines now name the nearest teammate, its distance and speed) on
b7630cbb, six shooting bots, `TICKS=6000`, seeds 1 and 2:

- What stalled was not where 12.6 put it. `sd` mp_crash's 25 is an
  allies bot mantling at (760, 894, 232) with its nearest teammate 697
  units off. `koth` mp_backlot's 74 is an axis bot upstairs at (-1129 to
  -1041, -564, 258) walking round two still teammates 32 to 42 units
  off, `koth` mp_strike's 31 one beside a teammate 159 off. INFERRED
  (the stall lines).
- With a bot that plans round a still teammate it is held up by
  (below), `koth` mp_crash seed 2 stalled 310 bot-ticks: two axis bots
  stood still in the radio room's door at (1653, -1762, 226) and (1683,
  -1758, 226), inside the zone, and a third paced between the door and
  the stairs down at (1650, -1900, 202) for the rest of the match. No way
  round the two reached the zone, so the plan went through them again.
  INFERRED (the stall lines, each bot's goal per tick).
- So two rules, CoD4 only (`BotWorld::PARTS_MATES`): a bot fighting
  nobody that has been slower than 60 units/s for 20 ticks with a still
  teammate (under 10 units/s) within 48 units toward its path's next
  node plans round the nodes still teammates stand on for the next 200
  ticks, or to a clear node beside its destination when one stands on
  it (`bots::driver`'s `mates_in_way`, through
  `Follower::blocked`); let go at once, the bot walked back into him
  and paced. And a still bot whose node a held-up teammate within 96
  units plans round steps 64 units away from him, its post or zone
  spot notwithstanding (`give_way`, `BotView::give_way`). VERIFIED (the
  runs below).
- `bot_match` before is b7630cbb for the objective gametypes and b7630cbb with the walk to
  a gun on another floor (bot-combat.md 23) for `war` and `dm`;
  after is both rules:

Per-map table (b7630cbb to both rules) superseded by 12.8's; VERIFIED (measured) headlines: `koth` mp_backlot 74 stalled bot-ticks to 0, mp_strike 31 to 0; `war` mp_crash 0 to 52; `dm` unchanged.

- `dm` does not move (no teammates). The first rule fired 14 times over
  three `war` mp_crash seeds, yet any firing sends a match down another
  course: over `war` mp_crash seeds 1-8 kills went 364 to 341 with it.
  `war` mp_crash's new 52 is an allies bot climbing at (-91, -897, 141
  to 233), its nearest teammate 750 off; `sd` mp_crash's 25 is still
  the mantle. `koth` lost kills on mp_backlot and mp_strike (78 to 52
  over both seeds) with the captures unchanged: not looked into.
  INFERRED (the stall lines).
- mp_backlot's two SAWs: bot-measurements-cod2-cod4.md 5 has the cause
  and the walk over the graph to a gun on another floor, with its
  numbers.

### 12.8 A mantle's landing, the shipment yard's stand

Read off traced `bot_match` runs (`GAME=cod4`, `STALLS=1`, the
follower's path per tick) on 8e1d545d:

- `sd` mp_crash's stall at (745, 964, 174) (12.5 to 12.7) is the mantle
  edge from (704.1, 964.3, 173.9) to (800.0, 964.4, 139.0) and its
  neighbour off (736.1, 967.0, 174.2). The graph's probe climbs off the
  first facing 315 and lands at (787.6, 953.1, 140.3), in the column of
  the node at (800, 964); 12.6's check ran the walk again facing that
  landing, which climbs. A bot follows the edge at its node, and run at
  (800, 964) from 96 spots between (690, 950) and (745, 985), 5 are
  offered the climb; run at the landing, 52 are, every one north of y
  964, where the bots come from. VERIFIED (1.7's pmove stepped over the
  clip map, `a_mantle_edge_keeps_the_landing_its_probe_climbed_to`). The
  graph now keeps each mantle edge's landing (`nav::Edge::land`)
  and a CoD4 bot on the edge runs at it until it stands within 24 units
  of it, then on to the node (`BotWorld::MANTLE_AIMS`). INFERRED (the
  runs below).
- mp_shipment's `koth` and `dom` stalls are axis and allies bots pressed
  against the yard's south wall at y -617. Their goal was the radio's
  stand, (2.8, -672, 192), behind that wall. mp_shipment's graph is two
  floods that never meet: the yard the spawns stand in (1771 nodes,
  x -733..709) and, larger, the out-of-bounds grounds round it (3048
  nodes, x -1244..1187), flooded from a ladder's ends at (62, 927, 192)
  to 320 with no edge either way. `NavGraph::zone_stand` took its stand
  from the largest component, the grounds, so every zone's stand fell
  outside the yard, at the node nearest its middle. VERIFIED (the
  graph). A zone's stand, and the roams' safe component, now come from
  the largest component a spawn's seed lies in (`NavGraph::seeds`); on
  a graph whose largest component holds a seed nothing moves.
  VERIFIED (`a_zone_stand_comes_from_the_floor_the_spawns_flood`, and
  the mp_crash and mp_strike rows below, the same with and without it).

Six shooting bots, `TICKS=6000`, default limits, seeds 1 and 2 summed,
2026-10-27; before is 8e1d545d, after is both changes:

Per-map table (8e1d545d to both changes, 15 pairs) superseded by 12.9's census; VERIFIED (measured) headlines: `koth` mp_shipment 3177 stalled bot-ticks to 0 (kills 169 to 282), `dom` mp_shipment 3219 to 0 (captures 23 to 70), `sd` mp_crash 25 to 0.

- 1401 kills to 1596, 6476 stalled bot-ticks to 138. mp_shipment's
  `koth` and `dom` carry most of both: the bots now meet in the yard's
  middle. `war` mp_shipment does not move (no zone, no mantle).
- With the short limits the map sweep runs (`scr_sd_timelimit 0.5`, one
  round, `sv_mapRotation` the one level), `sd` mp_crash seeds 1-4
  stalled 862 bot-ticks before the landing aim, 0 after; kills 18 to 20.
- What stalls on mp_crash now (60 in `sab`, 78 in `koth`) are single
  samples at other spots: an axis bot beside a still teammate at (-138,
  1457, 232), climbs at (-79, -914, 173), (521, 1388, 181) and (1541,
  -1951, 114). Not looked into. INFERRED (the stall lines).

### 12.9 The stall census, a curb's border, jumps CoD4 does not make

A census: `bot_match` (`GAME=cod4`, six shooting bots, `TICKS=6000`,
seeds 1 and 2, default limits, `STALLS=1`) on all 21 stock maps under
`war`, `sd`, `koth`, `sab` and `dom`, 210 pairs, on 8a947914 and on this
change, 2026-10-27. VERIFIED (the runs):

| gametype | map | kills | stalled bot-ticks |
|---|---|---|---|
| sab | mp_carentan | 63 → 80 | 4073 → 0 |
| koth | mp_killhouse | 123 → 123 | 1245 → 1245 |
| sab | mp_cargoship | 54 → 54 | 1052 → 1052 |
| sab | mp_creek | 65 → 56 | 858 → 0 |
| koth | mp_cargoship | 74 → 74 | 725 → 725 |
| koth | mp_crash | 80 → 74 | 660 → 140 |
| koth | mp_crossfire | 71 → 71 | 301 → 301 |
| dom | mp_broadcast | 42 → 42 | 264 → 264 |
| war | mp_cargoship | 71 → 71 | 178 → 178 |
| war | mp_creek | 57 → 74 | 125 → 0 |
| dom | mp_showdown | 139 → 154 | 80 → 0 |
| sab | mp_farm | 62 → 56 | 73 → 0 |
| war | mp_bloc | 88 → 85 | 0 → 166 |
| koth | mp_crash_snow | 80 → 80 | 31 → 129 |

All 210 pairs: 8718 kills to 8674, 10120 stalled bot-ticks to 4606.
Every other pair moved by under 50 stalled bot-ticks, most by none (a
map whose bots never meet the new arm replays to the tick).

- `sab` mp_carentan's 4073 was one allies bot for the rest of a match
  at (881, 1857, -48), in the air with no velocity: it had walked south
  along x 881 into the terrain, whose 8-unit curb from (871, 1886) to
  (912, 1872) rises to -39.75, and ended 8 units inside it, all solid.
  The capsule sweep from (881, 1913) to (881, 1857) passed through: the
  curb's triangles face away or along the sweep, and its partition's
  border was met only where its top lay within the capsule's straight
  part, while this one lies 26 under the centre, beside the lower
  sphere. VERIFIED (the clip map traced). 1.7 meets such a border with
  the end sphere (cod4-collision.md 2), and the
  CoD4 sweep now does (`Cx::border_sphere`). `sab` mp_creek's and
  `koth` mp_crash's stalls were the same, bots wedged in terrain at
  (540, 4554, -41) and (62, -640, 313). INFERRED (their stall lines
  gone with the change alone).
- What is left: mp_killhouse `koth`'s 1245 is an axis bot jumping again
  and again from a crate top at (1280, 2532, 60) for the jump edges up
  to (1310, 2557, 97) and (1310, 2586, 97), 37 units; mp_cargoship's
  is allies bots at (1346, 36, 52) jumping for (1313, 36, 80), 28 up,
  rising to 91 and falling back to the foot. The graph's walks proved
  them under CoD1's pmove (`GRAPH_RULES`); its CoD4 body does not make
  them as the bot takes them. INFERRED (the follower's path per tick).
  Pruning every jump edge up more than a step that a CoD4 body could
  not land (a probe like the mantle's, run as the bot jumps: pinned two
  ticks or right under the top) cleared mp_killhouse but pruned 875 of
  mp_cargoship's 1179 such edges and left its `sd` bots never meeting
  (32 kills to 0); a lenient probe (any jump tick) kept the bad ones.
  Not taken. A CoD4 walk step for the graph (`nav::WalkStep`, as
  CoD2's `Cod2Walk`) is the root fix. INFERRED (those runs).

### 12.10 The graph walked under CoD4's pmove

`bots::cod4::Cod4Walk` is a `nav::WalkStep` as CoD2's `Cod2Walk` is:
each walk's body is a 1.7 playerstate stepped by
`vcod_cod4::pmove::player_step` over the level's clip map, its cmd
through `to_cmd4` (weapon 0, so the graph's 190 units/s), read back into
the CoD1 body the walk tests. The graph build and the bots' pass
(`NavGraph::moving`) both take it with `VC_NAV_COD4=1`; it is off by
default. Graphs move by under 5% of their edges and every map's spawns
stay in one component. VERIFIED (`nav_build GAME=cod4` on the 21 maps,
both arms).

The census of 12.9 (210 pairs, seeds 1 and 2, `TICKS=6000`), CoD1's
walks (12.9's after) against CoD4's, 2026-10-27. VERIFIED (the runs):

| gametype | map | kills | stalled bot-ticks |
|---|---|---|---|
| koth | mp_killhouse | 123 → 142 | 1245 → 1752 |
| sab | mp_cargoship | 54 → 49 | 1052 → 158 |
| koth | mp_cargoship | 74 → 67 | 725 → 250 |
| koth | mp_crossfire | 71 → 73 | 301 → 9 |
| dom | mp_broadcast | 42 → 30 | 264 → 465 |
| war | mp_bloc | 85 → 74 | 166 → 0 |
| koth | mp_crash_snow | 80 → 97 | 129 → 341 |
| sd | mp_cargoship | 32 → 0 | 0 → 531 |
| dom | mp_cargoship | 151 → 71 | 0 → 552 |
| sd | mp_bloc | 29 → 26 | 61 → 437 |

All 210 pairs: 8674 kills to 8335, 4606 stalled bot-ticks to 5460, so
it stays off.

- mp_killhouse `koth` seed 1 runs clean under it (0 stalled), seed 2
  stalls 1752 at the crates. INFERRED (the stall lines).
- On mp_cargoship the CoD4 walks prove none of the deck's jump edges
  up 28 to 36 that the CoD1 graph had and live bots take, so the
  attackers' plan goes over the rail by the mantle edges down to the
  dock at 16, where each follower re-proof (`Follower::flings`,
  `backs_short`, CoD1 walks of a drop) avoids the edge and the next
  plan takes its neighbour: `sd` ends every round on time with no kill.
  Exempting mantle edges from those re-proofs sent the bots over the
  rail and stalled them on the dock instead (`sd` mp_cargoship 2991
  stalled bot-ticks over the two seeds). INFERRED (the follower's path
  per tick).
- The walk reads a CoD4 body back into CoD1's shape; a mantle the CoD4
  body starts on a pinned jump moves it along the climb's scripted
  path, which the walk's arrival and fall tests were not written for.
  That is the likeliest reason a CoD4 walk proves fewer of the jumps a
  live bot takes. Not looked into. INFERRED.

### 12.11 What the CoD4 walks missed, and the census again

Per rejected edge, the CoD4 walk's body (`Cod4Walk`, per tick) against
the live bot's path on the same edge (`bot_match` traces), 2026-10-27:

- The guess of 12.10 was half right. A pinned jump at a wall that
  offers the climb starts a mantle in 1.7's pmove, and the walk's body
  takes it: off mp_cargoship's deck at (2467, -384, 176) toward the rail
  top at 212, the jump became a `MANTLE_OVER` (`trans_index` 3) over the
  rail and down to the dock at 16, so the CoD1 graph's jump edge onto
  the rail went unproved. A live bot that jumps there mantles over too,
  so that edge was right to go. INFERRED (the walk's per-tick body).
- What broke `sd` and `dom` mp_cargoship was not the walk's graph: both
  graphs route the attackers over the rail by the same mantle edge,
  (2498, 384, 176) down to (2400, 390, 16), and the same 150 nodes. It
  was the bots' own pass, whose re-proofs ran under the CoD4 step once
  the graph carried it (`NavGraph::moving`). A mantle down deeper than a
  jump read as a drop to back down: the brain backed the bot into the
  rail (`BotView::run_off` false), where no mantle starts, and the
  creep's re-proof (`Follower::backs_short`) under 1.7's pmove never
  arrived, so the follower avoided each rail edge in turn. Under a game
  step a mantle edge down now comes to rest at its foot once and is
  taken facing the wall (`Follower::mantle_rests`, set only where the
  graph carries a step; `BotView::run_off` on a mantle edge). INFERRED
  (the follower's path per tick).
- The walk clipped the clip map alone; the live body also clips the
  linked `script_brushmodel`s. mp_cargoship's `pipe_shootable` (`*76`
  at (1300, 61, 104)) caps the head of a jump up the deck's step from
  (1345, 36, 52) to (1313, 36, 80): the walk's body landed on the step,
  live bots rose to 91 and fell back for a whole `war` or `sd` match.
  The walk now clips the map's `script_brushmodel`s where they stand at
  load (`bots::cod4::map_brushes`). VERIFIED (the entity and the walk
  with and without it); that the pipe is the cap is INFERRED.
- The walk's slope read under a body in the air
  (`bots::bridge::read_walk_body`) traced the standing box over the clip
  map alone, so a body sliding on a brush entity's steep face read as
  falling. Since 2026-11-19 it traces the stance's box over the clip map
  and the brushes, as the step's pmove does: a body on the pipe's facet
  at (1340, 61, 114) reads sliding. VERIFIED (the walk, both ways). The
  `VC_NAV_COD4=1` graphs of mp_crash, mp_killhouse, mp_cargoship and
  mp_bloc build the same, digests and mantle counts, on both. VERIFIED
  (`nav_build`, both arms).
- Left: mp_killhouse's crate jumps from (1279, 2496, 60) up 37 to
  (1310, 2556, 97). The CoD4 walk proves them with a running start
  aimed 8 units aside; a bot that comes to rest at the foot (the jump's
  wait, `Follower::jump_wait`) jumps from a standstill and falls back,
  and the follower cycles through four parallel edges. INFERRED.

The census of 12.9 again, default (CoD1's walks) against
`VC_NAV_COD4=1` with the three changes, 210 pairs, seeds 1 and 2,
`TICKS=6000`, 2026-10-27. VERIFIED (the runs):

| gametype | map | kills | stalled bot-ticks |
|---|---|---|---|
| koth | mp_killhouse | 123 → 136 | 1245 → 1088 |
| sab | mp_cargoship | 54 → 72 | 1052 → 0 |
| koth | mp_cargoship | 74 → 70 | 725 → 807 |
| koth | mp_crossfire | 71 → 78 | 301 → 0 |
| dom | mp_broadcast | 42 → 44 | 264 → 43 |
| war | mp_bloc | 85 → 96 | 166 → 498 |
| koth | mp_crash_snow | 80 → 84 | 129 → 13 |
| sd | mp_cargoship | 32 → 36 | 0 → 0 |
| dom | mp_cargoship | 151 → 176 | 0 → 0 |

All 210 pairs: 4606 stalled bot-ticks to 3255, 8674 kills to 8622, no
pair without a kill. The stalls fall by 29%, the kills by 0.6%, inside
what two seeds move a row (12.6), but not a win on both, so the
default stays CoD1's walks.

### 12.12 The kill gap over six seeds, killhouse's crate jumps

- mp_killhouse `koth`: per tick, a bot that lands from a jump onto the
  crate tops at z 60 carries 1.7's `PMF_JUMPING` with `pm_time` 1800,
  the jump penalty, and waits it out at the foot (`Follower::jump_wait`,
  `nav::jump_ready`). Once it is ready the plan has moved on to a drop
  off the crates, which it backs toward (`forwardmove` -127, `pm_flags`
  0x20) past the jump edge's top and off the ledge to 28, and the round
  starts again. INFERRED (each cmd and playerstate per tick). Two fixes
  measured on seeds 1 and 2, neither kept: a wait 48 units back from the
  foot for a running start (`koth` mp_killhouse 0/1088 stalled bot-ticks
  to 1362/0), and jump edges re-proved from rest under a game step
  (no change: the walk from rest lands them too). INFERRED (the runs).
- `war` mp_bloc's new stalls are two allies bots holding each other at
  (350, -5700, -24); `koth` mp_cargoship's are both teams on the stair
  at (2830, -100, 280) by the radio, as under CoD1's walks. INFERRED
  (the stall lines).

The census of 12.9 on seeds 1 to 6 (630 matches a setting), CoD1's
walks against `VC_NAV_COD4=1`, 2026-10-27. VERIFIED (the runs):

Over seeds 1 to 6, all: kills 25866 → 25969, stalled bot-ticks 12783 → 13159 (VERIFIED, measured; per-seed rows dropped).

- One setting's kills move by 50 a seed (standard deviation over the six
  seeds); the two settings' per-seed difference by 117. The walk's kills
  are 0.4% up, its stalls 3% up: the 12.11 result on seeds 1 and 2 was
  seed 1's luck. Most of the walk's stalls are `koth`: mp_killhouse 1526
  → 4157, mp_carentan 375 → 1824, mp_crash 274 → 1227, mp_bloc 5 → 954.
  `dom` mp_cargoship 554 → 0 and no pair without a kill.
- So `VC_NAV_COD4` stays off and the nav_build digests stand.

### 12.13 Holding the plan through the jump penalty, not kept

The reading of mp_killhouse `koth` (12.12) traced again per tick
on seed 1 with the follower's plan, its avoided edges and each reset's
call site, 2026-10-27. INFERRED (the trace):

- The plan does not move on by itself while the penalty runs. A bot
  that lands from `J296` (1247, 2524, 60) on the crate top holds still
  at the next node (1242, 2496, 60), `PMF_JUMPING` set; after 20 ticks
  beside a still teammate `mates_in_way` (`PARTS_MATES`, 12.7) plans it
  round him, and `give_way` steps it off. Elsewhere the wait reaches
  `STUCK_TICKS` (40) with no progress and the follower avoids the edge
  under way. Either new plan starts with a drop off the crate.
- What it waits for then fails. With the penalty spent, the jumps from
  the crate top up 37 to (1310, 2557, 97) and (1310, 2586, 97)
  (`J3298`, `J3299`) and from the floor at 28 up 32 to (1280, 2532, 60)
  (`J177`) rise beside the ledge and fall to 28: the follower's
  "fallen off the path" check avoids the edge, the next plan takes a
  parallel one, and the bot cycles. Allies slot 1 stalls there with no
  penalty and no teammate in play.

The change tried: on the CoD4 path only (`BotWorld::HOLDS_PENALTY`),
a bot on the ground under `jump_penalty` whose current or previous edge
is a jump counts no idle ticks toward `STUCK_TICKS`, is not held up by
a teammate for `mates_in_way` and gives no way. The census of 12.12
(630 matches a setting, CoD1's walks, `VC_NAV_COD4` off), 2026-10-27.
The base arm reproduced 12.12's default column to the match. VERIFIED
(the runs):

Over seeds 1 to 6, all: kills 25866 → 25837, stalled bot-ticks 12783 → 14617 (VERIFIED, measured; per-seed rows dropped).

- Kills hold: the per-seed difference's standard deviation is 29, the
  total 0.1% down. Stalls rise 14%. `koth` mp_killhouse 1526 → 2693
  (per seed 1009, 236, 0, 0, 281, 0 → 2088, 380, 0, 0, 225, 0);
  `koth` mp_cargoship 1478 → 829 and mp_crossfire 302 → 91 fall;
  `koth` mp_overgrown 0 → 726 and `dom` mp_showdown 14 → 716 rise.
  No pair without a kill.
- So the hold is not kept. Kept on its plan, the bot only waits longer
  before the same failed jump. The fix is in the jumps: edges up more
  than a step that a body at rest on 1.7's pmove does not land, here
  `J177`, `J3298`, `J3299` (12.9, 12.11's "Left"). INFERRED.

### 12.14 No leaps on CoD4's graph

Why the graph kept mp_killhouse's crate jumps of 12.13. INFERRED (each
edge's flags and walks in the graph, 2026-10-27):

- The edges up 37 from the crate tops at z 60 to (1310, 2557, 97) and
  (1310, 2586, 97) were leaps (`NavGraph::link_leaps`): proved from a
  standstill with a jump on the tick the body would lose the ground
  (`nav::lip_ahead`). A bot jumps a leap only when `BotView::lip` says
  the lip is ahead, and the driver fills it only on a route with pmove
  probes (`BotWorld::PMOVE_PROBES`), which CoD4's has off. So a CoD4 bot
  on a leap never jumps: it runs off the foot and lands on the floor at
  28, the fall that 12.13 read as a failed jump.
- Walked as plain jumps, the way a bot without the lip takes them (a
  pinned jump, `nav::PinJump`, `nav::as_a_bot`) and aimed at the top,
  all five leaps off the crate tops fall back to 28, under CoD1's walk
  and under `bots::cod4::Cod4Walk` alike. Aimed 8 units beside the top
  (`nav::SIDESTEP`), the one from (1242, 2496, 60) lands, and the build
  keeps it as a plain jump with that aim
  (`bots::cod4::tests::a_cod4_graph_keeps_no_leap_its_bots_cannot_jump`). The plain jumps onto the crate tops from
  the floor (J177's kind, up 32) land under both; they were not the
  cause.
- `NavGraph::reprove_jumps` skipped leaps, so no build ever tried them as
  plain jumps.

The change: a CoD4 graph clears its leaps after `link_leaps`, before
`reprove_jumps`, which walks each again as a plain jump edge and drops
those that fall (`bots::cod4::LIP`, `NavGraph::build_opts`,
`NavJob::start_opts`; its cache key carries "(no lip)"). Every CoD4 map
loses its leaps; the 21 maps' graphs lose 1 to 108 edges each
(mp_killhouse 23901 → 23890, mp_creek 56985 → 56877), no spawn leaves
its component. `build_with` and `start_with` pass the lip, so the CoD1,
1.5, UO and CoD2 graphs and their `nav_build` digests do not change.
VERIFIED (`nav_build GAME=cod4`, the census's graph lines, the 1.1 and
UO digests).

The census of 12.12 (630 matches a setting, CoD1's walks, `VC_NAV_COD4`
off), the same tip with and without the change, 2026-10-28. VERIFIED (the
runs):

Over seeds 1 to 6, all: kills 25363 → 25307, stalled bot-ticks 14182 → 11811 (VERIFIED, measured; per-seed rows dropped).

- Stalls fall 17%, kills by 0.2% (the per-seed difference's standard
  deviation is 45). `koth` mp_killhouse 1707 → 20 (per seed 644, 13, 0,
  1050, 0, 0 → 0, 13, 0, 7, 0, 0) with kills 418 → 444; `koth` mp_creek
  180 → 0 and mp_broadcast 221 → 104. No pair without a kill.
- Rises: `koth` mp_crash 403 → 727 and mp_crash_snow 905 → 958, all
  gametypes on mp_crash 301 and mp_crash_snow 284, mp_cargoship 99. Not
  traced. INFERRED.
- The base arm here differs from 12.13's before column (25866 kills,
  12783 stalls): the tip moved by CoD4 combat changes between the two,
  so this table compares two builds of the one tip.

### 12.15 A ladder's top, edges past the follower's reach, brush entities

The rises of 12.14 (`koth` mp_crash and mp_crash_snow, `war`
mp_cargoship) traced per tick with the follower's plan on seeds 1 to
6, `STALLS=1`, 2026-10-28. The tip reproduced 12.14's after column to
the match on the ten pairs run (`koth` mp_crash seeds 1, 4, 6,
mp_crash_snow 3 to 6, `war` mp_crash_snow 4, `sab` mp_crash_snow 6,
`war` mp_cargoship 3), so that column is the before here. VERIFIED (the
runs).

- The ladder at (-91, -890) on mp_crash and mp_crash_snow, foot at 122,
  roof at 272: a bot climbed to 278, its waypoint on the roof 5 under
  its feet and 60 to 126 across the face, and `Bot::steer` backed it
  down (a waypoint below on the rungs is backed onto unless it lies
  within half a body across, 11.4); at 200 the waypoint was above again
  and it climbed. Up and down for the rest of a match (229 stalled
  bot-ticks in `war` mp_crash_snow seed 4, more in `koth` and `sab`).
  INFERRED (the follower's path per tick). 1.7's `PM_LadderMove` is
  CoD2's: the climb is the forward key times the view's pitch, the
  strafe along the face, no flat move into it
  (`vcod_common::pmladder::ladder_move`, cod4-pmove.md 7), so the
  rungs let go only past their top. INFERRED. The CoD4 view
  now sets `BotView::tops_out`, as CoD2's does: a head across the face
  is climbed on to.
- mp_crash's roof at (64, -643, 313), reached by a mantle from 272:
  `NavGraph::link_back` walked the mantle edges onto it back as jumps
  158 across to (160, -518, 304) and (-32, -518, 304). The follower
  reads a waypoint more than four grid steps off (128 at spacing 32) as
  a body knocked off its path and plans again, so a bot at the roof's
  node planned the jump, dropped the plan and planned it again, every
  tick, until the match ended (401 stalled bot-ticks, `koth` seed 4).
  INFERRED (the follower's path per tick). The 21 maps' graphs held 61
  such jumps (mp_convoy 13, mp_crash 12, mp_crash_snow 11, mp_carentan
  6, mp_broadcast 5, mp_crossfire and mp_killhouse 4, mp_showdown 3,
  mp_backlot 2, mp_citystreets 1) and 3 such walks (mp_bog, mp_convoy,
  mp_crossfire). VERIFIED (the graphs). A CoD4
  graph now drops every edge but a mantle that long, after
  `reprove_jumps` and before `link_pockets` (`NavGraph::drop_out_of_reach`,
  under `NavGraph::build_opts`' `lip` off, which only CoD4 sets);
  mp_crash's roof keeps its drops to 272.
- mp_cargoship's deck step at (1346, 36, 52): the jump to (1313, 36,
  80) under `pipe_shootable` of 12.11, rising to 91 and falling back.
  The bots' world clipped the clip map alone. It now clips the level's
  solid brush entities too, read once the level has run a frame, when
  the gametype has deleted the other gametypes' objects
  (`bots::cod4::BrushedClip`, `Cod4Level::brushes`, as
  `game::cod4::clip::Cod4Clip` clips a body's pmove). The graph's cache
  key carries the set. VERIFIED (the jump edge gone,
  `a_cod4_graph_clips_the_brush_entities_its_bots_clip`). mp_countdown's
  `war` graph drops from 8499 nodes to 7028: its exploder 500 debris
  (`*2` to `*22` round (-500, 2910)) and `missile06` stand solid at
  load, since `maps\mp\_load::setupExploders` hides and unsolids only
  the `exploder` and `exploderchunk` targetnames. VERIFIED (the stock
  script, the graph lines); that those nodes stood on or behind them is
  INFERRED. `nav_build` builds over the clip map alone, so its digests
  are not the live graphs on maps with brush entities.
- mp_vacant `sd` (cod4-map-sweep.md "Left" 1): 0 stalled bot-ticks on
  all six seeds, before and after. VERIFIED (the runs).

The census of 12.12 (630 matches a setting, CoD1's walks, `VC_NAV_COD4`
off), 12.14's after column against the three changes, 2026-10-28.
VERIFIED (the runs):

Over seeds 1 to 6, all: kills 25307 → 25531, stalled bot-ticks 11811 → 4272 (VERIFIED, measured; per-seed rows dropped).

- Stalls fall 64%, kills rise 0.9% (the per-seed difference's standard
  deviation is 57). By gametype, stalls: `war` 859 → 185, `sd` 949 →
  394, `koth` 5924 → 2844, `sab` 3530 → 366, `dom` 549 → 483. By map,
  all gametypes: mp_cargoship 4623 fewer (`sab` 3235 → 0, `war` 287 →
  0), mp_crash_snow 1051, mp_bog 854, mp_crash 452. No pair without a
  kill.
- Left: `koth` mp_cargoship 1229 (seed 3 833), `koth` mp_showdown 529 →
  935 (seed 5 769), `sab` mp_bloc seed 2 0 → 317. Not traced.
  INFERRED.

### 12.16 A pool left by a mantle, a stair's guard, a roof's parapet

12.15's three pairs traced per tick with the follower's plan,
`STALLS=1`, 2026-10-29. The tip reproduced 12.15's after column on all
three (833, 769, 317 stalled bot-ticks). VERIFIED (the runs).

- `sab` mp_bloc seed 2: an axis bot in the empty pool at (160, -5540,
  -24) with its goal at the bomb zone (-864, -6044, 0) planned nothing
  for 300 ticks: the graph held the pool's 132 nodes as a pocket with
  edges in (walks down off its rim at 24) and none out. VERIFIED (the
  graph). The rim is ringed by mantle strips 12 wide at (168, -5756),
  (168, -5310) and (378, -5536), tops at 28, which 1.7's pmove climbs
  from the floor (row 1, flags 4, 700 ms; `cod4_mantle_spots`) and the
  graph's probe climbs too from the pool's nodes. VERIFIED (the
  probe from those nodes). The probe ran once, before the flood off the
  mantles' tops had found the pool, so no node there was probed. A CoD4
  graph (`lip` off) now probes again off each flood's new nodes until a
  round finds none (`NavGraph::build_here`, `link_mantles`' `from`);
  mp_bloc's `sab` graph goes from 6082 nodes to 6039, 649 mantles to
  700, and the pool reaches the zone and back
  (`a_cod4_graph_mantles_out_of_mp_blocs_pool`). VERIFIED (the graph).
  A probe aimed at the nearest mantle face within 45 degrees, tried
  first, found no climb the straight one missed and moved `koth`
  mp_bloc's radio stand out of its zone (seeds 3 and 5, 0 to 1126 and
  392 stalled bot-ticks); not kept. INFERRED (the runs with it on and
  off).
- `koth` mp_showdown seed 5: allies bots on the roof at (708, 608, 192)
  planned the mantle edges over the parapet down to (709, 672, 50); the
  creep's re-proof (`Follower::backs_short`) under CoD1's walks never
  arrived down one, so the follower avoided each in turn, then the jump
  `(763, 512) -> (796, 512, 224)`, which fell back, and the roof held
  them for 600 ticks. INFERRED (the follower's path per tick). 12.11's
  rest-and-go on a mantle down (`Follower::mantle_rests`), set only under
  a game step, is now on for CoD4 under CoD1's walks too
  (`BotWorld::MANTLE_RESTS`).
- `koth` mp_cargoship seed 3: axis bots queued on the stair at (2820,
  -97, 296) to (2848, -103, 288) for the radio at (3032, 0, 367), each
  walk on proved under both CoD1's and 1.7's pmove from where they stood.
  VERIFIED (`walk_as` both ways). The way was held by a teammate
  guarding the zone from the stair's top at (2844, -65, 336), 40 over
  and 30 across: 50 in three dimensions, past `mates_in_way`'s 48, so
  no one was ever held up by him and nobody planned round. INFERRED
  (the stall lines' nearest still mate). On CoD4 a still teammate now
  counts by his distance across, within 64 up or down
  (`BotWorld::PARTS_MATES_FLAT`). With it off, the other two changes
  kept, `koth` mp_cargoship seeds 1, 3, 4, 5 and 6 stall 1606
  bot-ticks; with it on, 726. VERIFIED (the runs).

The census of 12.12 (630 matches a setting, CoD1's walks, `VC_NAV_COD4`
off), the same tip with and without the three changes, 2026-10-29.
VERIFIED (the runs):

Over seeds 1 to 6, all: kills 25559 → 25927, stalled bot-ticks 4359 → 2031 (VERIFIED, measured; per-seed rows dropped).

- Stalls fall 53%, kills rise 1.4% (the per-seed difference's standard
  deviation is 81). By gametype, stalls: `war` 185 → 232, `sd` 394 →
  730, `koth` 2906 → 712, `sab` 396 → 132, `dom` 478 → 225. The three
  pairs: `koth` mp_cargoship seed 3 833 → 0, `koth` mp_showdown seed 5
  769 → 0, `sab` mp_bloc seed 2 317 → 0. No pair without a kill.
- Left: `sd` mp_bog seed 5 5 → 632, one axis bot pacing round a still
  teammate at (4312, 338, -6) by the bomb zone; `koth` mp_showdown seed
  1 108 and mp_cargoship seed 5 49. Not traced. INFERRED.

### 12.17 Two guards a node apart, and the gap between their boxes

12.16's `sd` mp_bog seed 5 traced per tick with the follower's plan and
the live clip, 2026-10-29. VERIFIED (the runs).

- The axis bot in slot 1 was held up in front of two still teammates
  guarding the bomb zone, slot 3 at (4312, 338, -6) and slot 5 at (4239,
  345, -6), 73 apart. With `PARTS_MATES_FLAT` on it was held up by the
  near one (it was not before, at 58 in three dimensions), and
  `mates_in_way` blocked the node nearest each guard (484 and 870). The
  plan went round through node 1111 between them; the body pressed on
  slot 3's and slot 5's boxes there at (4282, 368, -6), 1.7's pmove
  clip naming each in turn (fraction 0.0001, entity 3 then 5), and
  paced back round when the hold ran out, 632 stalled bot-ticks.
  VERIFIED (the per-tick trace). On CoD4 the way round a still teammate
  now keeps off every node within a box's width (30) across of him on
  both axes and a step (18) up or down, not only the nearest
  (`BotWorld::PARTS_MATES_BOX`, `NavGraph::nodes_in_box`). Up to
  `MATE_RISE` (64) instead blocked a mantle's foot 57 under a guard on
  mp_crash's ledge at (1414, 208, 183): `war` seed 4 went 0 to 334;
  with the step, 0. VERIFIED (the runs).

The census of 12.16 (630 matches, CoD1's walks, `VC_NAV_COD4` off),
12.16's tip against it with the box, 2026-10-29. VERIFIED (the runs):

| gametype | kills | stalled bot-ticks |
|---|---|---|
| `war` | 5990 → 5955 | 232 → 156 |
| `sd` | 2371 → 2346 | 730 → 174 |
| `koth` | 6080 → 6125 | 712 → 650 |
| `sab` | 4241 → 4272 | 132 → 152 |
| `dom` | 7245 → 7214 | 225 → 295 |
| all | 25927 → 25912 | 2031 → 1427 |

- Stalls fall 30%; kills hold (-15, the per-seed difference's standard
  deviation 78). `war` and `sd` are under 12.15's 185 and 394 again.
  `sd` mp_bog seed 5 632 → 78; 12.16's three pairs stay at 0.
- `war`'s other rise in 12.16 (mp_countdown 6, mp_carentan 1,
  mp_showdown 4, 12 to 40 each) and `sd`'s (mp_bog 1, mp_bloc 2 and 6,
  25 to 40) were single episodes of one or two stall lines with no
  teammate in the way, gone or moved in this census. INFERRED (the
  stall lines).
- `dom` rises 70 over five matches of 40 to 86 each; not traced.

### 12.18 Jump edges on CoD4, and goals no body reaches, 2026-10-29

12.17's `dom` rise (225 → 295) traced per tick with the follower's plan,
`STALLS=1`, 2026-10-29. The tip reproduced 12.17's after column on every
`dom` and `koth` pair. VERIFIED (the runs).

- The rise is two pairs that moved, not one new spot: mp_pipeline seed 6
  (0 → 86) and mp_broadcast seed 2 (14 → 36), against mp_broadcast seeds
  1 and 5 (48 → 36, 26 → 0). VERIFIED (the census lines). Every `dom`
  stall of 12.17's census sits on a run of jump edges: mp_pipeline's
  crates at (-48, 3262), rising 38 and 31 to 32 and 63; mp_broadcast's
  crates at (-1250, 340), rising 35 and 38 to 208 and 182, and the step at
  (160, -709), 38; mp_showdown's stair at (1055, 630), 20 to 35 a step.
  There bots jumped from rest at the foot and fell back, waited out 1.7's
  jump slowdown at the foot (`Follower::jump_wait`; 1.2 to 1.8 s,
  cod4-pmove.md 10), queued behind a teammate waiting so, and missed a
  jump down onto a crate's top for the floor beside it. INFERRED (the
  follower's path per tick). On mp_pipeline the way round slot 4
  waiting at the crates' foot was planned by 12.17's box
  (`PARTS_MATES_BOX`) but the plan under way kept its node.
  INFERRED (the same trace). Of `koth`'s largest pairs mp_showdown seed
  1, mp_crash seed 3 and mp_carentan seed 6 sit on the same kind of
  edges, mp_crash seed 4 behind a still teammate and mp_overgrown seed 1
  at a mantle. INFERRED (the stall lines).
- Three ways round the jumps, measured, none kept. VERIFIED (the runs):

| arm | `war` | `sd` | `koth` | `sab` | `dom` | all | kills |
|---|---|---|---|---|---|---|---|
| tip (12.17) | 156 | 174 | 650 | 152 | 295 | 1427 | 25912 |
| every jump edge 64 longer in A* | 276 | 550 | 469 | 373 | 67 | 1735 | 25956 |
| jump edges rising 30 or more, 64 | 158 | 342 | 671 | 960 | 99 | 2230 | 25997 |

  A third, a jump under the slowdown taken once the cut jump
  (`vcod_cod4::pmove` `jump_curve`'s 39 over the curve) clears the
  edge's rise by 4, ran only on the 66 stalled `dom` and `koth` pairs:
  `dom` 295 → 30, `koth` 624 → 721 (mp_overgrown seed 4 0 → 277).
  Each arm takes 12.17's pairs to 0 or near it (all of `dom`'s, `koth`
  mp_crash seeds 3 and 4, mp_showdown seed 3) and opens others; the kill
  difference's per-seed standard deviation is 64 and 52.
- What the new stalls were, traced: the two A* arms' three worst pairs
  (`sab` mp_overgrown seed 5 765, `sab` mp_bog seed 6 247, `koth`
  mp_bloc seed 5 196) are one shape: a bot whose plan has run out (the
  path done, the goal its waypoint) circling 50 to 80 units off its
  goal for 20 to 50 s, the goal a spot no body
  stands on (the `sab` bomb lying at (872, -3841, -152) on mp_overgrown,
  at (2655, -158, -8) on mp_bog; `koth`'s radio at (-2112, -4470, 52) on
  mp_bloc, two bots circling it). The tip shows it too (`koth` mp_convoy
  seed 4 at (134, -451)). INFERRED (the follower's state on each stall
  line). The others: a bot on mp_crash's ladder at (-91, -890) again
  (`war` seed 4, 74), one held in the air with no speed at (1174, -141,
  45) on mp_cargoship (`war` seed 2, 165), teammates at an `sd` zone.
  INFERRED (the same).
- One match swings the census by hundreds (765 above), so a change that
  moves every trajectory needs more than six seeds to show a drop under
  1427. INFERRED (the per-seed totals: 108 to 560 and 20 to 925 against
  177 to 304).

### 12.19 Goals a plan's end leaves out of reach, the jump cost again, 2026-10-30

12.18's two unreachable goals traced per tick with the follower's plan
and the objective's trigger, on 12.18's tip with every jump edge 64
longer in A*, `STALLS=1`, 2026-10-29. VERIFIED (the runs).

- What the stock scripts take. VERIFIED (`maps/mp/gametypes/*.gsc` in
  1.7's `common_mp.ff`): the `sab` bomb is a carry object on its
  `sab_bomb_pickup_trig`, a `trigger_multiple` (`createCarryObject`,
  `allowCarry("any")`), taken by any live player of a team that may
  carry it whose `"trigger"` it hears (`carryObjectProxThink`), not
  while the bomb `isResetting`, while he throws a grenade, or while
  `canPickupObject` is off, which `pickupObjectDelay` holds until a
  player who just dropped it is 64 from where he dropped it. A drop
  moves the trigger to `playerPhysicsTrace` from 20 over the carrier to
  2000 under him (`setDropped`), and `pickupTimeout` sends it home after
  `autoResetTime` (60 s, `sab.gsc` `onPickup`). The `koth` radio is a
  use object on its `radiotrigger`, a `trigger_multiple`, counting a
  player only while he `isTouching` it (12.1). Neither accepts a body
  near the trigger: the bomb wants the touch, a zone the body inside the
  volume, which `inside_site` already tests (12.4).
- `sab` mp_bog seed 6 (247 stalled bot-ticks): an allies bot with the
  bomb, its goal the axis zone's stand at (2656, -158, -8) inside
  `sab_bomb_axis` (`*46`, x 2543..2705 here), paced at (2725..2790,
  -260..-130) for 14 s, east of the zone. Its follower had counted the
  plan walked at (2762, -75) (`Follower::arrival`) and the bot ran at
  the stand over the mantle edge at the zone's east side (1968 to 1214,
  (2720, -96) to (2656, -120)) it never climbed, back and forth into
  the crates. INFERRED (the follower's state per tick).
- `koth` mp_bloc seed 5 (196): the radio's `radiotrigger` (`*19` at
  (-1977, -4462, 116), bounds x -2085..-1869, y -4647..-4277) holds no
  node of the graph, so its stand (`NavGraph::zone_stand`'s fallback)
  is node 5599 at (-2112, -4470, 52), 27 west of the trigger. Two allies
  bots walked out their plans there and circled the stand, each pushed
  off it by the other, for 11 s. VERIFIED (the zone's stand and
  `nav_build` `NEAR=` round the trigger); why the room's floor (z 52,
  open from x -1990 to -1830 under a 30-wide box) has no node is not
  traced.
- On CoD4 a bot whose follower walked out its plan to an objective's
  point (`Follower::walked_out`) and comes no 16 units nearer it in 3 s
  (`SHORT_TICKS`, `SHORT_GAIN`), the objective not reached, gives the
  point up for 15 s (`SHY_TICKS`): the objective reads as a guard round
  the point (`Bot::track_reach`, `BotWorld::GIVES_UP_GOALS`), held as
  any guard is, then it walks at the point again. A guard ring and a
  breach stand are never given up. With the jump cost on, mp_bog seed
  6 247 → 0 and mp_bloc seed 5 196 → 2. VERIFIED (the runs). The bomb
  is not taken any sooner by this; the plan's end short of a mantle and
  the radio room's missing nodes are left.

The census (630 matches a setting, CoD1's walks, `VC_NAV_COD4` off),
seeds 1 to 12 (1260 matches), 2026-10-29 and 30. The tip is 12.18's
(seeds 1 to 6 are 12.17's after column), the fix is the give-up, and
the third column the give-up with every jump edge 64 longer in A*
(`BotWorld::JUMP_COST`). VERIFIED (the runs):

| seed | kills tip → fix → +jump cost | stalled bot-ticks |
|---|---|---|
| 1 | 4402 → 4399 → 4333 | 212 → 212 → 108 |
| 2 | 4329 → 4328 → 4347 | 212 → 212 → 450 |
| 3 | 4251 → 4254 → 4304 | 276 → 276 → 71 |
| 4 | 4342 → 4344 → 4408 | 177 → 150 → 236 |
| 5 | 4263 → 4263 → 4304 | 246 → 246 → 116 |
| 6 | 4325 → 4325 → 4257 | 304 → 304 → 313 |
| 7 | 4314 → 4328 → 4411 | 987 → 968 → 157 |
| 8 | 4291 → 4291 → 4482 | 322 → 322 → 70 |
| 9 | 4359 → 4359 → 4343 | 338 → 338 → 318 |
| 10 | 4306 → 4306 → 4368 | 335 → 335 → 95 |
| 11 | 4221 → 4231 → 4411 | 225 → 225 → 139 |
| 12 | 4245 → 4245 → 4325 | 493 → 493 → 287 |
| all | 51648 → 51673 → 52293 | 4127 → 4081 → 2360 |

| gametype | kills tip → fix → +jump cost | stalled bot-ticks |
|---|---|---|
| `war` | 11797 → 11797 → 11970 | 282 → 282 → 440 |
| `sd` | 4673 → 4670 → 4788 | 1032 → 1032 → 881 |
| `koth` | 12211 → 12237 → 12323 | 1654 → 1608 → 815 |
| `sab` | 8530 → 8532 → 8678 | 399 → 399 → 157 |
| `dom` | 14437 → 14437 → 14534 | 760 → 760 → 67 |

- The give-up alone moves 9 of 1260 matches (`koth` mp_convoy seeds 4
  and 7, 27 and 19 → 0, the rest kills only): without the jump cost the
  unreachable goals are rare. Kept. INFERRED (the matches that moved).
- With the jump cost on top stalls fall 42% and kills rise 1.2%, 9 of
  12 seeds lower (the per-seed kill difference's standard deviation 77,
  the stall difference's 244). `dom` falls 760 → 67 and `koth` halves;
  `war` rises 282 → 440. VERIFIED (the runs). The earlier wins hold but
  one: `koth` mp_cargoship seed 3, mp_showdown seed 5 and `sab` mp_bloc
  seed 2 stay 0, `sd` mp_bog seed 5 is 92 (78 on the tip), and `war`
  mp_crash seed 4 goes 0 → 74: an axis bot on the ladder at (-91, -884,
  192..237) whose plan, made on the rungs, starts at (-31, -868, 272)
  off the ladder's top at (-63, -895, 319), so it climbs and slides on
  the rungs for 4 s. INFERRED (the follower's path per tick; 12.18 saw
  the same bot under this arm). So the jump cost stays 0 until that
  ladder plan is fixed; the switch is in. The largest stalls left with
  it on: `sd` mp_crash seed 2 234, `war` mp_cargoship seed 2 165 (12.18's
  body held in the air at (1174, -141, 45)), `koth` mp_crash_snow seed
  12 155. Not traced.
- 2026-12-01: the ladder plan is fixed, the jump cost is 64 and the
  radio room holds nodes (bot-navigation.md 3.13.31).

### 12.20 A mantle onto a body on the ledge, 2026-11-21

- bot-combat.md 20's seed 1 stall, traced again with `STALLS=1`: axis
  slot 3 climbs west from (1410..1442, 171..192, 126) onto the ledge
  its teammate slot 1 stands still on at (1403, 196, 188), the climb
  ends in him (`pmf` 0x4, timer 700 of 833), the two boxes push apart
  and the climber is back under the ledge at z 127 by the next sample,
  then climbs again. Four mantle edges end on the two landing nodes
  there (2959 and 3752 to 8345, 3779 and 4140 to 8352). VERIFIED (the
  run, ours).
- Why pmove offers the climb with him standing there: 1.7 does too.
  `Mantle_CheckLedge`'s traces read `pm->tracemask` (pm+0x44) afresh
  each time (`cod4_lnxded` 0x805181d, 0x805189c, the crouch fit at
  0x80519eb before "Mantle Failed: Player can't fit crouched on ledge"
  0x820a878), and `PM_GroundTrace` (0x805ae58), which runs just before
  `Mantle_Check` (0x805d226, `jmp` to the call at 0x805bffc), clears
  `CONTENTS_BODY` there when its trace starts in a body (`and
  [pm+0x44], 0xfdffffff` at 0x805b0c8, 0x805b5cc, 0x805b686, 0x805b74f,
  after adding the body to the touch list). VERIFIED (the
  instructions). Under the ledge the climber's box (to z 196) reaches
  into the teammate's (from z 188), up to 25 apart in y and 30 in x, so
  the ground trace starts in him and the fit test no longer sees him.
  INFERRED (the positions above against the 30 by 70 box). Where the
  boxes do not meet, the fit test does see a body on the ledge and 1.7
  refuses. vcod's pmove is the same (`Pmove::trace_box`, cod4-pmove.md
  17.1), so `Follower::mantle_held` stays: the bot's answer, not
  pmove's. Re-run on fix/server-cleanups (no pmove or bot change), `war`
  seeds 1 and 3 keep the after digests below, 51dfa08218229289 and
  496428420667275d. VERIFIED (the runs).
- The rule, vcod's own (retail has no bots): a CoD4 bot on the ground
  (or, since bot-navigation.md 3.15, in the jump that starts the climb)
  more than a step under the landing of the mantle edge it follows
  (the probe's, else the edge's end node), within 96 flat of it, with
  another body slower than 10 units/s within two half-widths and a
  margin (32) flat and a step up or down of the landing, gives the edge
  up (`Follower::mantle_held`, then `Follower::stuck`: the edge is
  avoided for 200 ticks, twice is dead) and plans round it
  (`BotWorld::MANTLE_YIELDS`, CoD4 only). INFERRED (the runs below).

`bot_match GAME=cod4 DIGEST=600 TICKS=6000`, release, mp_crash, before
is master e5cdb4ddd, after is the rule. VERIFIED (measured, ours):

| `war` seed | Digest before | Digest after | Kills | Stalled |
|---|---|---|---|---|
| 1 | 0cf2dbc2e1a49354 | 51dfa08218229289 | 40 to 47 | 140 to 0 |
| 2 | a00fb1c9c848a566 | a00fb1c9c848a566 | 46, 46 | 0, 0 |
| 3 | cbe5fb740f169797 | 496428420667275d | 43 to 45 | 0, 0 |
| 4 | 0c7f90ceceac11dc | 0c7f90ceceac11dc | 48, 48 | 0, 0 |
| 5 | ea3033598c029a7f | ea3033598c029a7f | 52, 52 | 0, 0 |
| 6 | f94a4d3efa993cab | f94a4d3efa993cab | 52, 52 | 0, 0 |
| 11 | 5ecfd746b5d32c3d | e9145f301a5bd131 | 51 to 42 | 0, 0 |

- Seed 1 gives an edge up 13 times, each one of the ledge's four:
  slot 3 ten times, slot 1 three. Seeds 3 and 6 give up a mantle at
  (1063, -839..-799, 70) onto node 7756 (twice and once), seed 11 the
  ledge's edge from 2959 once, at (1408, 157, 126). Seed 6's give-up
  moves no body the digest reads. VERIFIED (the runs, a trace line per
  give-up).
- `koth`, `sd`, `sab` and `dom`, seeds 1 to 4, after: stalled 0 in all
  16. The rule fires once, `sab` seed 3 at (1063, -786, 71) (kills 40
  to 45, digest de802dcc48a92739 to 472735189b58397f; `sab` seeds 1, 2
  and 4 the same before and after) and in none of the other 12, where
  the check reads and writes nothing. VERIFIED (the runs).

## 13. Posts, lanes and a site under attack (2026-11-14)

A playtest report: on objective gametypes the bots clumped. Attackers went
to the site together in nearly one line, stood in one place after the
plant and waited; defenders stood clumped on the site; the same in `ctf`
and `hq`. vcod's own rules, with nothing on retail to measure against;
`bot_match`'s near-objective counts (below) are the yardstick. One layer
in the driver serves every game through `BotWorld` (`bots/posts.rs`,
`driver::deal_posts`, `driver::deal_hot`), computed once a tick in the
deal pass, before any bot thinks.

### 13.1 Why they clumped

- A guard (`ObjTarget::Guard`: a site's defender, the bomb's guards after
  a plant, a planter's cover, the `re` goal ring, a `ctf` defender, the
  `hq` radio's holders, a `bas` charge room) held still the first tick
  it stood inside its ring (`Bot::at_objective`, 250 units). Teammates
  coming the same way crossed the ring's edge at the same place and stood
  there together until a fight moved them. INFERRED (code).
- A zone's takers (`Occupy`: a `dom` flag, a `ctf` goal; `Radio`: the
  `hq` radio) all walked to the zone's one stand (`NavGraph::zone_stand`,
  `radio_stand`). INFERRED (code).
- The route spreading of section 9 (crowd cost, route noise, the S&D
  flank) ran only where `BotWorld::YIELDS` holds: CoD1, 1.5 and UO.
  CoD2's and CoD4's attackers planned the one shortest way. INFERRED
  (code, `driver::route`).

### 13.2 The rules

- Survey (`posts::survey`, once per objective and graph, cached in
  `BotDriver::posts`). A flood along the graph from the objective out to
  its reach plus 700 units. The ways in: per eighth of the compass round
  the objective, the node nearest 400 units past the reach along the
  graph. The posts: graph nodes where the objective asks (a ring 48 to
  400 units round a guarded point and 160 up or down, a zone's bounds
  16 in, a radio's radius and height less 16), reached along the graph
  within 1.6 times their distance across, thinned to 40 apart, at most 48;
  in a ring, only those from whose crouched eye the point's middle (40
  over it) is in line. Each post scores the share of the ways in from
  whose standing eye a crouched body there (eye 40, chest 26.7) is hidden;
  hidden from half or more, the bot crouches there.
- Posts (`posts::assign`). Each side's guards of one objective, in slot
  order, keep their post until 8 to 16 s after reaching it (a draw per
  bot and post), or 20 s unreached, or a teammate earlier in slot order
  stands within 128 units of it; then each takes the best post 128 or
  more from its teammates' and 64 off its last, by score, plus a draw of
  up to 0.35, less a unit per 1500 of distance. More guards than posts
  that far apart share, and keep the shared post (4.2.7). On it the bot holds, crouched where the post
  hides it, looking within 60 degrees of the objective (`Bot::watch_heading`).
  Not for a moving point: an `re` carrier's escort and a `ctf` carrier's
  are `ObjTarget::Escort` and hold the 250-unit ring as before; nor a
  `bas` charge's blast clearing.
- Lanes (`posts::lanes`). A bot 1200 or more from a site to plant, a
  zone or a radio it makes for is dealt one of the objective's ways in
  whose detour by straight lines is at most 1.3 times the direct line,
  the most direct first, in turn by slot among its side's bots for that
  objective. It walks there first, and on to the objective once within
  160 of it, nearer the objective than it, or 30 s on.
- A site under attack (`driver::deal_hot`, `SdView::hot`). Before a
  plant, a site with an enemy one of the defenders sees within 1000
  units of its stand is under attack for 10 s past the last such
  sighting, and every defender guards it instead of its own site.
- CoD2's and CoD4's routes pay the crowd cost and plan with the route
  noise and flank of section 9 (`BotWorld::SPREADS`), without the yields.
- Each rule has its own switch (`Bot::tactics` for posts and the
  CoD2/CoD4 route spreading, `Bot::converge`, `Bot::lanes`), and
  `bot_match` its arm (`TACTICS=`, `CONVERGE=`, `LANES=`; on CoD2 and
  CoD4 `TACTICS=0`, `CONVERGE=0`, `LANES=0` turn one off for all bots).

### 13.3 Counts

`bot_match` prints a line per team (`obj`) over the playing bot-ticks
within 800 units of the point the bot's objective centres on
(`Bot::objective_point`: the site, the bomb, the zone, the radio, the
goal): `mate` the mean distance to the nearest playing teammate,
`packed` the share with two or more within 400, `still` the share
within 32 units of where the body stood 2 s before, `exposed` the mean
share of the objective's ways in with a line to the body's eye or
chest (sampled every fifth tick, `BotView::exposure`), `cover hold` the
share on a fight's cover spot (bot-combat.md 4).

### 13.4 Measured: CoD1 1.1 `sd`

`bot_match`, `GAMETYPE=sd`, 10 bots, mp_carentan, mp_harbor,
mp_dawnville, mp_brecourt, mp_depot and mp_pavlov, seeds 1..=4, 6000
ticks (24 matches a row). Before is every new rule off (`TACTICS=none
CONVERGE=none LANES=none`, which plays master's moves); allies attack but
on mp_pavlov. Rows are the totals; the spread is over the 24 matches'
own before-and-after differences (mean difference, its standard error,
and the matches that went down). VERIFIED (measured, ours, release,
`feat/bot-objective-tactics`):

| Run | attackers mate | packed | still | exposed | defenders mate | packed | still | exposed | plants | defuses | allies W | axis W |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| before | 155 | 78.4% | 52.4% | 31.5% | 202 | 50.7% | 64.2% | 35.9% | 98 | 40 | 59 | 50 |
| posts | 187 | 75.4% | 41.4% | 24.1% | 267 | 45.8% | 49.8% | 28.3% | 93 | 35 | 56 | 47 |
| posts + converge | 185 | 74.9% | 29.2% | 25.2% | 242 | 50.6% | 44.8% | 27.6% | 81 | 33 | 63 | 58 |
| all three | 208 | 68.8% | 32.4% | 24.4% | 234 | 53.1% | 44.1% | 28.3% | 86 | 23 | 67 | 54 |

(Columns by team: allies, the attackers but on mp_pavlov; axis.)

Per match, before against all three:

| Count | allies | axis |
|---|---|---|
| mate | 154 → 221, +67 ± 12, lower in 2 of 24 | 203 → 235, +32 ± 10, 5 of 24 |
| packed | 77% → 64%, -13.5 ± 3.4 points, 19 of 24 | 51% → 54%, +3.1 ± 1.7, 9 of 24 |
| still | 53% → 32%, -21.3 ± 2.0, 24 of 24 | 62% → 42%, -20.0 ± 0.9, 24 of 24 |
| exposed | 36% → 31%, -4.3 ± 1.2, 19 of 24 | 37% → 29%, -7.3 ± 0.9, 24 of 24 |
| cover hold | 10.0% → 13.2%, +3.2 ± 1.5 | 6.8% → 8.8%, +2.0 ± 1.0 |

- VERIFIED (the tables): time standing still near the objective falls by
  a fifth of all bot-ticks on both sides in every match, and the
  ways in see less of the bots; the attackers stand half as far again
  from their nearest teammate and pack 13 points less. The defenders'
  packing does not fall: they still meet at a site, now the one under
  attack.
- VERIFIED (the tables): the rounds' split holds: allies 54% of 109
  rounds before, 55% of 121 after. More rounds end on eliminations
  before a plant (98 plants in 109 rounds, 86 in 121: -0.50 ± 0.20 a
  match), and a planted bomb is defused less (40 of 98, 23 of 86:
  -0.71 ± 0.24 a match). INFERRED (the posts and converge rows): the
  converging defenders cost plants (93 → 81 with converge on), as
  section 9.2 expected of them; the bomb's guards on posts cost
  defuses. Both are the other side's objective working, and neither
  moves the round share, so all three ship.

### 13.5 Measured: United Offensive `ctf` and `hq`

`bot_match`, `UO=1`, 10 bots, mp_arnhem, mp_berlin, mp_cassino and
mp_sicily, seeds 1..=4, 6000 ticks (16 matches a row), before with every
new rule off. UO's `hq.gsc` logs no `A;` action; its score is the
radio's points, both teams summed. VERIFIED (measured, ours, release):

| Count, per match | `ctf` allies | `ctf` axis | `hq` allies | `hq` axis |
|---|---|---|---|---|
| mate | 287 → 306, +20 ± 26 | 258 → 387, +128 ± 44 | 233 → 279, +45 ± 40 | 283 → 301, +18 ± 51 |
| packed | 17% → 19%, +1.9 ± 2.7 | 16% → 18%, +2.3 ± 2.2 | 67% → 60%, -6.6 ± 5.6 | 61% → 57%, -3.8 ± 7.4 |
| still | 87% → 68%, -18.5 ± 1.9, 15 of 16 lower | 87% → 66%, -21.1 ± 2.5, 15 of 16 | 54% → 36%, -17.3 ± 4.3, 15 of 16 | 48% → 34%, -14.5 ± 5.7, 13 of 16 |
| exposed | 44% → 33%, -10.9 ± 1.8, 14 of 16 | 60% → 54%, -6.4 ± 1.9, 13 of 16 | 38% → 25%, -12.7 ± 2.7, 16 of 16 | 40% → 31%, -8.6 ± 3.3, 13 of 16 |

| Run | `ctf` takes | captures | returns | defended | stalled | `hq` score | stalled |
|---|---|---|---|---|---|---|---|
| before | 19 | 3 | 1 | 44 | 916 | 1465 | 1747 |
| after | 26 | 6 | 6 | 41 | 3765 | 2035 | 173 |

- VERIFIED (the tables): still time near the objective falls by 15 to
  21 points of bot-ticks in both gametypes, nearly every match, and the
  ways in see less of the bots. `ctf` guards were not packed before (one
  or two bots a flag); the `hq` radio's zone packs the takers by the
  script's rule, and its packing moves inside the spread.
- VERIFIED (the tables): `ctf` takes, captures and returns rise (+0.44 ±
  0.33, +0.19 ± 0.14 and +0.31 ± 0.20 a match), `hq`'s score rises by
  36 ± 16 a match (12 of 16 higher).
- `ctf` stalls rose, all but 174 of them in two matches. VERIFIED
  (measured, a temporary trace of the bot's goal, waypoint and cmd):
  mp_cassino seed 2's 2400 are one bot (slot 7) from about tick 2500 at
  (5779, -1990, 82), walking to its post at (5136, -1967, -8), its keys
  at forward 115 toward the waypoint (5766, -2016, 82), no unstick spell
  firing, and held there after its objective moved across the map to
  (-192, 1): pinned whatever the goal. Before, seed 4's 916 were one bot
  at (1098, -105, 128), another spot. INFERRED: the posts walked a bot
  onto a pin the follower already had; it is the movement's, not the
  posts', and stays a follow-up (seed 1's 1191 not traced).

### 13.6 Measured: CoD4 1.7 `sd`

`bot_match`, `GAME=cod4`, 8 bots, mp_crash, mp_backlot and mp_strike,
seeds 1..=3, 6000 ticks (9 matches a row), before with `TACTICS=none
CONVERGE=none LANES=none`. VERIFIED (measured, ours, release):

| Count, per match | allies | axis |
|---|---|---|
| mate | 193 → 304, +111 ± 22, higher in 9 of 9 | 185 → 288, +103 ± 18, 9 of 9 |
| packed | 37% → 31%, -6.0 ± 9.6 | 33% → 37%, +3.4 ± 4.7 |
| still | 60% → 33%, -27.2 ± 2.4, lower in 9 of 9 | 60% → 39%, -20.9 ± 2.1, 9 of 9 |
| exposed | 47% → 34%, -12.5 ± 1.8, 8 of 9 | 44% → 38%, -6.3 ± 2.3, 7 of 9 |

| Run | pickups | plants | defuses | kills | levels ended | stalled |
|---|---|---|---|---|---|---|
| before | 63 | 35 | 21 | 188 | 36 | 0 |
| after | 61 | 34 | 15 | 240 | 41 | 0 |

- VERIFIED (the tables): still time near the objective falls by a fifth
  to a quarter of bot-ticks and the nearest teammate stands 100 units
  farther in every match; pickups and plants hold. Defuses fall (-0.67 ±
  0.24 a match), as on CoD1 (13.4): the bomb's guards hold covered posts
  round it. CoD4's routes now pay the crowd cost and the route noise
  (`BotWorld::SPREADS`), part of the spread.
- `dm`, `tdm` and the arms off play master's moves: VERIFIED (measured,
  `bot_match DIGEST=1` against a build of the base, c6d7e1bd9): UO `tdm`
  mp_cassino seeds 9, 19 and 43 (1800 ticks) and 1.1 `sd` mp_carentan and
  mp_harbor seeds 1 and 2 with `TACTICS=none CONVERGE=none LANES=none`
  (3000 ticks) print the same digests.

### 13.7 Measured: CoD2 1.3 `sd`, `ctf` and `hq`

`bot_match`, `GAME=cod2`, 10 bots, mp_toujane, mp_burgundy, mp_carentan
and mp_matmata, seeds 1..=4, 6000 ticks (16 matches a row), before with
`TACTICS=none CONVERGE=none LANES=none`. CoD2's `ctf.gsc` and `hq.gsc`
log no `A;` action: the score is the teams' captures (`ctf`) and the
radio's points (`hq`), summed. VERIFIED (measured, ours, release):

| Count, per match | `sd` allies | `sd` axis | `ctf` allies | `ctf` axis | `hq` allies | `hq` axis |
|---|---|---|---|---|---|---|
| mate | 113 → 239, +126 ± 14 | 179 → 273, +94 ± 18 | 310 → 353, +42 ± 25 | 389 → 371, -18 ± 41 | 189 → 271, +82 ± 22 | 261 → 280, +20 ± 25 |
| packed | 70% → 45%, -25.5 ± 7.3 | 43% → 41%, -1.9 ± 2.3 | 21% → 18%, -2.5 ± 3.1 | 16% → 20%, +4.7 ± 2.5 | 70% → 55%, -15.0 ± 4.8 | 55% → 50%, -4.5 ± 4.2 |
| still | 47% → 29%, -17.6 ± 3.4 | 59% → 30%, -29.2 ± 1.6 | 65% → 55%, -9.8 ± 2.9 | 65% → 51%, -13.4 ± 3.3 | 45% → 27%, -18.2 ± 4.1 | 27% → 24%, -3.5 ± 4.5 |
| exposed | 50% → 44%, -6.5 ± 1.6 | 50% → 44%, -6.6 ± 1.0 | 54% → 51%, -3.1 ± 1.9 | 64% → 47%, -17.7 ± 1.9 | 46% → 39%, -7.4 ± 1.5 | 43% → 43%, -0.8 ± 2.5 |

| Run | `sd` plants | defuses | `ctf` captures | `hq` score | stalled `sd` / `ctf` / `hq` |
|---|---|---|---|---|---|
| before | 64 | 42 | 26 | 2703 | 83 / 0 / 72 |
| after | 76 | 32 | 18 | 2636 | 215 / 0 / 93 |

- VERIFIED (the tables): the `sd` attackers (allies) pack 25 points less
  and their nearest teammate stands twice as far off; every side's still
  time falls but `hq`'s axis. Before, CoD2's routes paid no crowd cost
  (13.1): this is where the route spreading shows most.
- VERIFIED (the tables): `sd` plants rise (+0.75 ± 0.27 a match),
  defuses fall inside the spread (-0.62 ± 0.43). `ctf` captures fall
  (-0.50 ± 0.37 a match, 8 matches lower, 3 higher) and the `hq` score
  (-4 ± 5): both inside two standard errors. INFERRED: both sides play by
  the same rules, so a capture lost is a defence won; a longer run would
  settle `ctf`.
- `sd` stalls: 215 in one match (mp_carentan), not traced.

### 13.8 What is left

- The posts are a node's verdict against eight fixed ways in, not the
  enemy a guard fights: in a fight `cover::find` takes over (bot-combat.md
  4). A guard does not yet move off a post an enemy sees it on before its
  hold runs out.
- Defuses fall wherever bombs are guarded (13.4, 13.6, 13.7). The
  defuser (`SdView::lead`) still walks the straight way in alone.
- Section 14 takes up both: a guard seen or shot on an outpost leaves
  it (14.1), and defuses come back with the outposts (14.3, 14.6).

### 13.9 A body that ducks where it could not stand again

13.5's mp_cassino `ctf` pin, traced per tick (temporary prints of the
brain's stall state, the body's eye and the box fits, release, UO, the
code before this section's merge, seed 2):

- VERIFIED (trace): bot "Lag Leader" jumped the step from (5822, -1960,
  52) onto the ledge at z 82, walked on along its path at 150 units/s and
  stopped at (5788.8, -1972.0, 82.0) on a fight (`engaged`). Footwork
  crouched it, then laid it down (eye 60 → 40 → 11 over ticks 2432 to
  2441). The fight ended, the prone key went up, and the eye stayed at
  11: it crawled at 11 units/s to (5779.0, -1990.0, 82.0) and stopped.
  The stall's unstick spells fired (ticks 2580 to 2690) and no heading
  moved it.
- VERIFIED (measured, a box trace with `MASK_PLAYERSOLID` less bodies and
  UO's patch arithmetic): at both points the standing (70), crouched (50)
  and prone (30) boxes start solid; a box 1 to 12 units across does not,
  nor the standing box 16 units east. A one-unit floor trace there meets
  patch 371 at z 100, over the feet. The node (5760, -1967, 82) on the
  path is clear.
- INFERRED (`pmove::update_stance`, its `fits` test, and the walk): the
  move let the standing body slide into the terrain patch's edge (a
  terrain clip's start in solid never reads all solid, cod11-mantle.md),
  so it stood and walked there, but a prone body rises only where the
  standing or crouched box fits. Neither did, so it stayed prone for good
  (`EV_STANCE_FORCE_PRONE`), and the prone box's own check held its
  crawl. `PM_CorrectAllSolid`'s one-unit nudges free nothing that deep.
  The same rule holds a player there.
- The fix, a bot rule: the driver reads whether the standing box at the
  feet starts clear (`BotView::stand_room`, one box trace a bot a tick),
  and a standing bot on the ground takes no crouch or prone key where it
  does not (`Bot::think`), from footwork, cover, a post or anything else.
  A body already down keeps its keys.
- VERIFIED (measured, release, UO, the same code with the rule): mp_cassino
  `ctf` seed 2's stalls 2400 → 81, seed 1's 1191 → 431.

Again on the tip with section 10.8's two fixes merged and this rule,
before against after as in 13.4 and 13.5, VERIFIED (measured, release):

| Run | still (each side) | exposed | mate | packed | objective | stalled |
|---|---|---|---|---|---|---|
| 1.1 `sd` allies | 53% → 32%, -20.8 ± 1.7, 24 of 24 | 36% → 31% | 154 → 219 | 76% → 67%, -9.3 ± 4.5 | plants 95 → 89 (-0.25 ± 0.26), defuses 46 → 25 (-0.88 ± 0.20) | 61 → 0 |
| 1.1 `sd` axis | 62% → 43%, -19.2 ± 1.2, 24 of 24 | 37% → 29% | 197 → 237 | 51% → 55% | allies W 53 → 70, axis W 54 → 54 | |
| UO `ctf` allies | 87% → 69%, -18.1 ± 1.9, 16 of 16 | 45% → 33% | 241 → 287 | 20% → 17% | takes 20 → 22, captures 2 → 4 | 645 → 121 |
| UO `ctf` axis | 88% → 66%, -21.5 ± 1.2, 16 of 16 | 61% → 52% | 248 → 389 | 19% → 16% | | |
| UO `hq` allies | 51% → 40%, -10.8 ± 4.6, 13 of 16 | 36% → 24% | 217 → 268 | 64% → 66% | score 1888 → 1914 | 1354 → 1046 |
| UO `hq` axis | 56% → 32%, -23.8 ± 5.0, 15 of 16 | 41% → 29% | 219 → 270 | 66% → 57% | | |

- VERIFIED (the table): the `ctf` stalls fall below before's; plants
  and the `hq` score sit inside the spread.
- UO `ctf` captures stay rare either way (2 to 6 in 16 ten-bot matches).
  INFERRED (`Bot::uo_target`, section 7.2): a carrier whose own flag is
  away waits in its goal, and no bot goes for the other side's carrier;
  his flag comes home only when a fight kills him by chance and a
  teammate or the 20 s timer returns it. With two bots (section 7.2's
  80-seed tally, 10 captures) both take a flag and both wait, so a
  capture needs the two to meet. Not traced.

## 14. Holding from the ways in, cues, spread travel (2026-11-14)

A playtest report after section 13: guards of an `sd` site, a `ctf` flag
or an `hq` radio still stood close round it; they should spread far out
into cover, come back with care on a cue (the bomb's plant, a defuse),
and a team on the move should spread more. vcod's own rules, with
nothing on retail to measure against. One layer in the driver for every
game (`bots/posts.rs`, `driver::deal_posts`, `driver::deal_far`,
`driver::deal_hunt`), dealt once a tick before any bot thinks, so the
plans read it alike serial and on threads (`bot_threads`).

### 14.1 The rules

- Who holds far (`GuardHold`, `Bot::guard_hold`). A guard of a point
  that holds still and that its side holds against an attack: an S&D
  site's defender before a plant, the attackers round their planted bomb,
  a `re` objective's guards, a `ctf` defender with its flag home, a `dom`
  flag held and the `hq` radio held. A planter's cover, a `bas` charge,
  the `re` goal ring, a given-up point and a `ctf` goal waiting on a
  flag hold near, as section 13. S&D defenders making for a planted bomb
  hold near too, walking in with care (below).
- Outposts (`posts::outer`, once per objective and graph, cached in
  `Posts::outers`). A flood along the graph from the objective out to
  4000 units; the band runs from 400 units along the graph out to 40%
  of the farthest node reached, clamped to 700..1500 (`OUT_NEAR`,
  `OUT_FAR_MIN`, `OUT_FAR_MAX`). Per eighth of the compass, a lane: the
  shortest way in from the node 400 past the band's edge; lanes whose
  paths pass within 256 at the band's middle are one. Candidates are
  graph nodes in the band within 192 across of a lane's path, 96 apart,
  16 a lane, whose standing eye sees a standing chest on the lane 400
  further out along it. Each scores 1 where a crouched body there hides
  from that point (it crouches there and peeks over), 0.4 in the open,
  0.15 more beside the path than in it. It watches that point, down its
  lane, within 60 degrees (`Bot::watch_heading`).
- Dealing (`posts::assign_by`, `posts::OUTER`). From two far guards of
  a side up, one, drawn per round (`NEAR_SALT`), keeps a post round the
  objective (section 13's); the rest take outposts, at least 400 from a
  teammate's (200, then any, where the lanes leave no room; such a post
  is kept while its teammates stand that far off, 4.2.7), a post on a
  lane a teammate holds costing 0.5, held 15 to 30 s, given up 30 s
  unreached, the next one costing a unit per 600 of walk from the last.
  An outpost held while an enemy is in sight or a hit lands is burnt:
  the guard leaves it at once for one at least 256 off it (`BURN_NEAR`)
  for 30 s (`BURN_MS`), 13.8's open item.
- Cues (`driver::cue_at`, `posts::Cue`). Per side and objective, the
  first of:
  - a sighting: a bot of the side sees an enemy within 900 of the
    objective (`CUE_SEEN`): the call-out reaches the side;
  - gunfire: a shot or blast within 600 of it (`CUE_FIRE`) that a guard
    hears, its own range scaled by the guard's hearing (`loudest`'s);
  - a death: a teammate stopped playing within 700 of it (`CUE_DEATH`)
    with a guard within 1500 (`CUE_DEATH_HEAR`);
  - contact: an enemy stands within 160 of it (`CUE_CONTACT`: the
    defuse, the radio's capture, the flag's touch) with a guard within
    1000 (`CUE_CONTACT_HEAR`).
  A cue a side's bots could not perceive reaches none of them.
- The collapse (`driver::deal_far`). A cue pulls half the outposted
  guards back (`COLLAPSE_SHARE`, at least one), nearest the cue first,
  starts staggered 1 s apart plus a draw of up to 0.6 s
  (`STAGGER_MS`). Each keeps its outpost until its start, then takes a
  post round the objective and walks in by its own route; the rest hold
  their approach. A cue again within 20 s (`COLLAPSE_MS`) holds them
  there; past it they go back out. After a plant the S&D defenders but
  the defuser take posts round the bomb walking in with care
  (`GuardHold::Back`); the defuser goes straight (`SdView::lead`).
- Walking in with care (`GuardPost::careful`, `Bot::careful`). Within
  700 of the objective (`CAREFUL_NEAR`) and off its post, the guard
  walks at half keys looking at the objective while the keys keep the
  path (as a recall look), and crouches the last 300
  (`CAREFUL_CROUCH`); an enemy in sight ends both.
- The `ctf` carrier (`driver::deal_hunt`, `CtfView::hunt`). While a bot
  of a side saw the enemy carrying its flag within the last 5 s
  (`CARRIER_MS`), the two of its bots nearest that sighting (`HUNTERS`)
  chase it, before their own role. 13.9's open item: before, no bot
  went for the carrier.
- Travel (`Bot::travel`). The walk behind a teammate ahead
  (section 9.1) keeps 360 back (`team::TRAVEL_SPACING`, against 200),
  and a way in is dealt from 700 units out (`posts::TRAVEL_LANE_FAR`,
  against 1200).
- Switches: `Bot::far` (outposts, the one near, burnt posts), `Bot::cues`
  (the collapse, the careful walk, the carrier hunt), `Bot::travel`;
  `bot_match` `FAR=`, `CUES=`, `TRAVEL=` (on CoD2 and CoD4 `=0` turns
  one off for all bots). All three off play section 13's moves:
  VERIFIED (measured, `bot_match DIGEST=1` against a build of the base,
  a0eda1a20, 1.1 `sd` mp_carentan seeds 1 and 2, 3000 ticks, the same
  digests).

### 14.2 Counts

`bot_match`'s `obj` line adds, per team: `guard dist`, the mean distance
from the point it guards over a guard's bot-ticks on its post or in its
ring, anywhere on the map (`Bot::guard_point`); `cues`, the collapses a
cue started; `back`, those a pulled-back guard came within 300 of the
objective from (`BACK_NEAR`), and the mean seconds from the cue to it
(`Server::bot_cue_tally`, `Cod2Bots::cue_tally`, `Cod4Bots::cue_tally`).
The `mate` and `packed` columns are section 13.3's, near the objective.

### 14.3 Measured: CoD1 1.1 `sd`

13.4's set: `bot_match`, `GAMETYPE=sd`, 10 bots, mp_carentan, mp_harbor,
mp_dawnville, mp_brecourt, mp_depot and mp_pavlov, seeds 1..=4, 6000
ticks (24 matches a row), before `FAR=none CUES=none TRAVEL=none`
(section 13's moves). Allies attack but on mp_pavlov. Per match, before
against after: the mean difference, its standard error, and the matches
that moved the other way; whole-map mate per map (six). VERIFIED
(measured, ours, release, `feat/bot-objective-spread`):

| Count | allies | axis |
|---|---|---|
| guard dist | 175 → 314, +139 ± 20, lower in 2 of 24 | 168 → 595, +428 ± 42, 0 of 24 |
| mate near the objective | 219 → 274, +55 ± 10 | 237 → 434, +196 ± 27 |
| packed near the objective | 67% → 45%, -22.0 ± 3.0, higher in 2 of 24 | 55% → 29%, -25.3 ± 3.0, 2 of 24 |
| mate, whole map | 256 → 316, +60 ± 7, 6 of 6 maps higher | 247 → 399, +153 ± 33, 6 of 6 |
| cues, back, to the first back | 110, 86, 2.2 s | 139, 34, 5.0 s |

| Run | plants | defuses | allies W | axis W | kills | stalled |
|---|---|---|---|---|---|---|
| before | 89 | 25 | 70 | 54 | 950 | 0 |
| after | 96 | 34 | 61 | 52 | 885 | 4 |

- VERIFIED (the tables): the defenders' guards stand three and a half
  times as far from their site, and both sides pack 22 to 25 points
  less near the objective, in 22 of 24 matches.
- VERIFIED (the tables): defuses rise (25 → 34, +0.38 ± 0.17 a match,
  lower in 3 of 24; axis 21 → 29), back past what 13.4 lost (46 → 25
  there); 14.6 finds it is the outposts' doing, not the walk back.
  Plants hold (+0.29 ± 0.24); round wins move inside the spread (allies
  -0.38 ± 0.25). Kills fall (-2.7 ± 1.2 a match, 7%); why is not traced.

### 14.4 Measured: United Offensive `ctf` and `hq`, CoD4 1.7 `sd`

13.5's and 13.6's sets, before as in 14.3. UO: mp_arnhem, mp_berlin,
mp_cassino, mp_sicily, seeds 1..=4 (16 matches); CoD4: mp_crash,
mp_backlot, mp_strike, 8 bots, seeds 1..=3 (9 matches). VERIFIED
(measured, ours, release):

| Count, per match | UO `ctf` allies | UO `ctf` axis | UO `hq` allies | UO `hq` axis | CoD4 `sd` allies | CoD4 `sd` axis |
|---|---|---|---|---|---|---|
| guard dist | 126 → 435, +309 ± 33 | 157 → 496, +339 ± 37 | 183 → 325, +142 ± 40 | 165 → 307, +142 ± 31 | 160 → 547, +387 ± 67 | 161 → 660, +499 ± 58 |
| packed near | 17% → 5%, -12.3 ± 1.9 | 16% → 8%, -8.7 ± 2.4 | 66% → 46%, -20.5 ± 4.1 | 57% → 44%, -13.2 ± 4.1 | 33% → 26%, -6.0 ± 6.3 | 40% → 26%, -13.8 ± 3.2 |
| mate near | 287 → 630 | 389 → 694 | 268 → 322 | 270 → 379 | 309 → 425 | 286 → 433 |
| cues, back, to back | 27, 18, 7.6 s | 35, 21, 8.3 s | 27, 22, 1.5 s | 20, 15, 4.0 s | 36, 26, 2.0 s | 37, 17, 1.6 s |

| Run | UO `ctf` takes | captures | returns | stalled | UO `hq` score | stalled | CoD4 plants | defuses | stalled |
|---|---|---|---|---|---|---|---|---|---|
| before | 22 | 4 | 3 | 121 | 1914 | 1046 | 34 | 14 | 0 |
| after | 19 | 4 | 5 | 63 | 1483 | 5289 | 31 | 15 | 0 |

- VERIFIED (the tables): guards stand two to four times as far off in
  every game and pack less; `ctf` captures, CoD4's plants and defuses
  and the stalls of `ctf` and CoD4 hold.
- UO `hq`: the score falls inside the spread (-27 ± 18 a match). The
  stalls' rise (+265 ± 238) is one match, mp_arnhem seed 3 (4747 of
  5289). VERIFIED (trace, a temporary print of the brain's goal, post
  and waypoint): the stalled bots circle under the held radio at
  (144, 1959, 154), their waypoint the goal (86, 1875, 128) that the
  body does not reach; the same match with the three rules off stalls
  three bots in the same room from tick 4895 (912 bot-ticks).
  INFERRED: the collapse brings more guards into that room sooner; the
  pin is the movement's, as 13.5's was, and stays a follow-up.
- `ctf` captures stay rare (4 in 16 matches) with the carrier hunt on.
  INFERRED (13.9): a carrier is seen and chased only when the hunters
  meet his way home.

### 14.5 Measured: CoD2 1.3 `sd`, `ctf` and `hq`

13.7's set: `GAME=cod2`, 10 bots, mp_toujane, mp_burgundy, mp_carentan,
mp_matmata, seeds 1..=4, 6000 ticks (16 matches a row), before as in
14.3. VERIFIED (measured, ours, release):

| Count, per match | `sd` allies | `sd` axis | `ctf` allies | `ctf` axis | `hq` allies | `hq` axis |
|---|---|---|---|---|---|---|
| guard dist | 174 → 306, +132 ± 31 | 171 → 741, +570 ± 47 | 147 → 361, +215 ± 23 | 147 → 406, +260 ± 53 | 152 → 439, +288 ± 38 | 135 → 454, +320 ± 77 |
| packed near | 46% → 24%, -22.3 ± 5.1 | 43% → 21%, -21.8 ± 2.1 | 17% → 14%, -3.7 ± 2.3 | 16% → 10%, -5.9 ± 1.9 | 51% → 43%, -8.6 ± 4.6 | 56% → 40%, -16.4 ± 4.3 |
| mate near | 249 → 345 | 273 → 429 | 333 → 489 | 374 → 490 | 273 → 323 | 257 → 332 |
| cues, back, to back | 63, 63, 0.9 s | 109, 55, 6.9 s | 81, 52, 5.7 s | 81, 52, 6.3 s | 46, 41, 1.3 s | 32, 29, 1.1 s |

| Run | `sd` plants | defuses | `ctf` captures | `hq` score | kills `sd` / `ctf` / `hq` | stalled `sd` / `ctf` / `hq` |
|---|---|---|---|---|---|---|
| before | 69 | 34 | 20 | 2778 | 703 / 1073 / 1193 | 235 / 0 / 266 |
| after | 66 | 41 | 15 | 2736 | 645 / 1125 / 1168 | 98 / 0 / 6 |

- VERIFIED (the tables): guards stand two to four times as far off, and
  `sd` packs 22 points less on both sides. Defuses rise inside the
  spread (+0.44 ± 0.45 a match), plants hold (-0.19 ± 0.31). `ctf`
  captures fall inside it (-0.31 ± 0.33, 6 matches lower, 4 higher), the
  `hq` score holds (-2.6 ± 6.4). Stalls fall in `sd` and `hq`.

### 14.6 Each rule alone: CoD1 1.1 `sd`

14.3's set, each row the shipped build with one rule's arm off, or
only `FAR` on. Columns the totals and, against the shipped row, the
per-match difference that names the rule's own count. VERIFIED
(measured, ours, release):

| Run | allies gdist | axis gdist | allies packed near | axis packed near | allies whole-map packed | plants | defuses | kills | stalled |
|---|---|---|---|---|---|---|---|---|---|
| before | 175 | 168 | 67% | 55% | 62% | 89 | 25 | 950 | 0 |
| `FAR` alone | 347 | 625 | 51% | 26% | 52% | 102 | 39 | 891 | 0 |
| `CUES=none` | 428 | 622 | 40% | 29% | 41% | 94 | 35 | 885 | 0 |
| `TRAVEL=none` | 285 | 604 | 56% | 29% | 56% | 96 | 33 | 919 | 37 |
| all three | 314 | 595 | 45% | 29% | 44% | 96 | 34 | 885 | 4 |

- VERIFIED (the table): the outposts carry the spread round the
  objective and the defuses: `FAR` alone stands the defenders 457 ± 36
  farther off and raises defuses 25 → 39.
- VERIFIED (the table, `CUES=none` → all three): the cues bring guards
  back in (guard dist -114 ± 24 allies, -27 ± 11 axis, 19 and 20 of 24
  matches lower; still -4.3 ± 1.8 and -2.1 ± 0.9). Defuses do not move
  with them (35 → 34): the walk back on a plant (`GuardHold::Back`) is
  part of `CUES`, and with it off the defenders still go to the bomb, as
  section 13 had them, from posts farther out. Why the outposts raise
  defuses is not traced.
- VERIFIED (the table, `TRAVEL=none` → all three): the attackers' whole
  map packs 11.9 ± 3.5 points less (6 of 6 maps) and their nearest
  teammate stands 42 ± 11 farther (per map); near the objective they
  pack 11.0 ± 3.2 less (18 of 24).
- Kills fall about 7% with the outposts (-2.5 ± 1.0 a match `FAR`
  alone), the round share stays inside the spread in every row. All
  three ship.

### 14.7 What is left

- UO `hq`'s radio room on mp_arnhem pinned bots under the radio (14.4);
  14.8 traces it to a health item no body reaches and closes it.
- A collapse is per objective: a sighting near site A pulls A's guards
  only, and in `ctf` the hunters chase a seen carrier but nobody looks
  for an unseen one (the compass shows none, 7.1).
- Outposts score cover against the one lane point they watch, not the
  whole lane; a guard in the open is burnt off it once seen.

### 14.8 A health item no body reaches, 2026-11-14

Retail has no bots; this section is measured on vcod-server only.
14.4's mp_arnhem `hq` seed 3 stall, traced per tick (temporary prints of
the brain's goal and its source, the follower's destination, and box
traces at the goal; release, UO, 6773f08d8):

- VERIFIED (trace): the stalled bots were not after the radio. Each was
  hurt, and its goal was `Bot::heal_goal`'s, a health item at (86.2,
  1875.0, 128.9) in the radio's room. A standing (70) and a crouched
  (50) box at the item start solid (brushes 11065 and 11066), and the
  nearest graph node stands 120 off it at (199.6, 1920.0, 128.1).
- INFERRED (the box traces, cod11-items.md 1: a touch needs the origin
  within 36 across): the item lies where stock `dropHealth` let it
  fall, out of every body's reach.
- VERIFIED (trace): the plan to the item ended at node (97, 1968, 154),
  97 off it and within `RETARGET`, so the follower read the goal as
  unmoved, walked the plan out (`Follower::walked_out`) and headed
  straight at the item. A body that stepped off the node's ledge fell 26,
  under `ARRIVED_DROP`, so no plan came again: it pressed at (44, 1992,
  128) against brush 581 while the item lay. Bots 2, 3 and 7 stalled on
  it, the first from tick 2610 (`STALLS=1`).
- The fix, a bot rule (`Bot::track_heal`): a hurt bot whose follower
  walked out the plan to its health item (`Bot::heal_walked`, set by
  the driver's route) and that comes no `SHORT_GAIN` (16) nearer it in
  `SHORT_TICKS` (3 s) passes the item over for `SHUN_TICKS` (60 s): the
  driver leaves it out of `retreat::nearest_pack`
  (`bots::retreat::tests::a_health_item_no_body_reaches_is_passed_over`).
  CoD2 and CoD4 bots walk to no health items and play as before.

VERIFIED (measured, release, UO, 14.4's `hq` set, 6773f08d8 then the
rule): stalled bot-ticks 5289 → 436, mp_arnhem seed 3 4747 → 23 and
seed 4 139 → 0; the other 14 matches play the same to the bot-tick.
The 4724 one match drops is more than any other match of the set
stalls (204). With the three rules of section 14 off (`FAR=none
CUES=none TRAVEL=none`) the same match stalls 912 → 10 (INFERRED: the
same item; not traced). The `hq` score
1483 → 1604 (+7.6 ± 5.1 a match), kills 789 → 803: inside the spread.
UO `ctf` (14.4's set) and 1.1 `sd` (14.3's) play the same to the
bot-tick. With 14.9 and 14.10 as well, `hq` stalls 5289 → 26 (mp_berlin
seeds 1 and 3, 150 and 204, go too), the score 1483 → 1635 (+9.5 ± 12.1),
kills 789 → 807.

### 14.9 The mp_ship shelf ladder loop, 2026-11-14

bot-navigation.md "A goal far off the graph, the ladders again" left the
shelf ladder at (5352, -70): a bot up the ladder, along the shelf at 448,
down to the slot at (5403, -160, 396), off the drop for the stairwell
floor at (5405, -192, 204), landed on the ledge at 336 to 352, and back
up the ladder for the same drop. Retail has no bots; measured on
vcod-server only. Traced per tick (temporary prints of the goal, the
waypoint, the follower's plan and the rules that reset it), release,
1.1 `tdm` 10 bots, on 6773f08d8:

- VERIFIED (trace, seed 7 bot 7, t5500 to t5745): the bot's goal, a
  remembered noise round (4800, -300, 96), moved by more than
  `RETARGET` while it fell off the slot (tick 5580, from (4829, -340)
  to (4810, -307)). The follower planned again in the air, so on landing
  at (5389, -201, 352) the plan under way had no drop edge and the
  partway rule (`a_drop_that_lands_partway_down_is_planned_again`)
  never fired; the plan from the ledge went back up the ladder. On the
  second loop the rule fired and planned again with the edge kept, as
  it was written to: the plan from the ledge took the ladder and the
  same drop.
- VERIFIED (trace, seed 21 bot 5, ticks 200 to 440): with the drop
  avoided on landing, the goal moved and came back within `PARK_TICKS`
  and the plan parked before the landing was taken up, the avoided drop
  in it, at (5345, -149, 352); the bot ran the loop again.
- INFERRED (the same trace once parked plans were dropped, read off
  `Follower::plan`): avoided, the drop still came back. A plan round an
  avoided edge also leaves out every risky drop, none reached the goal,
  and the fallback search round the dead edges alone took the drop.
- The fix, in the follower: the drop edge under way when the body
  leaves the ground is kept through a plan made in the air
  (`Follower::falling_off`). Landed more than a jump over the drop's
  foot, within `REACH` of it across and more than a jump under its top
  (`Follower::landed_partway`), the follower plans again round the
  drop, which it marks dead for `AVOID_TICKS` (10 s) so the fallback
  search does not take it either; and avoiding an edge drops a parked
  plan through it (`Follower::avoid_edge`)
  (`nav::follower::tests::a_drop_landed_partway_down_is_not_taken_again`). A body
  standing partway with no fall read keeps the edge, as before. Seed
  1409 of `ship_stalls`, 2026-10-18b's trap for avoiding this drop,
  plays the same with the rule.

VERIFIED (measured, release, 1.1; `bot_match` `tdm` `mp_ship` 10 bots
12 000 ticks seeds 1 to 72, `STALLS=1`; "the others" is this branch
with this section's landing rule taken out, sections 14.8 and 14.10 and
the parked-plan drop kept):

| build | stalled bot-ticks | kills | 12 s windows at the shelf ladder and slot |
|---|---|---|---|
| 6773f08d8 | 1 384 | 11 403 | 21, in seeds 7, 16, 21, 26, 30, 41, 55 |
| the others | 987 | 11 280 | 17, in seeds 13, 15, 19, 21, 26, 30, 46 |
| this branch | 556 | 11 277 | 0 |

- VERIFIED (the table): the shelf loop goes. The landing rule alone
  takes stalls 987 → 556 (-6.0 ± 2.7 a match, 12 of 72 lower, 6 higher),
  kills -0.04 ± 1.03; the branch against 6773f08d8 -11.5 ± 4.6 stalled
  bot-ticks a match, kills -1.75 ± 1.57 (-1.1%, inside the spread).
- VERIFIED (measured): `ship_stalls` `dm` 10 bots 4000 ticks seeds 1 to
  127 odd, stalled / falls / deaths / edges given up / those by a body /
  bot-ticks held up by a body: 0 / 1 / 0 / 364 / 101 / 21 060 on
  6773f08d8's moves (a build of this branch with the landing rule
  switched off; a shoot-off `dm` drops no health item and has no
  vehicle), 0 / 0 / 0 / 359 / 98 / 21 010 on this branch.
- VERIFIED (measured): 14.3's 1.1 `sd` set on this branch against
  6773f08d8: stalled 4 → 3, plants 96 → 93, defuses 34 → 36, kills
  885 → 902 (+0.71 ± 0.57 a match), all inside the spread.

### 14.10 A drive route that ends short of its goal, 2026-11-14

10.8's leftover. Retail has no bots; measured on vcod-server only.

- INFERRED (`Server::drive_waypoint`, `Bot::drive`): a goal no node a
  hull fits on reaches routes to the fitting node nearest it. Driven
  there, the route has no node left and the waypoint is `None`, read as
  idle: the driver sat up to `IDLE_TICKS` (5 s) and only then got out,
  unless its goal moved first and a new route took the hull on toward
  the same unreachable spot.
- VERIFIED (measured, a temporary per-tick print of the driver's seat
  at a route's end short of its goal, release, UO, `bot_match` `tdm`
  `mp_cassino` 6 bots 6000 ticks seeds 1 to 24): 15 such spells, 542
  driver bot-ticks; two sat the whole 100 ticks.
- The fix: a route whose last node stands more than `PASS` (110) off
  its goal is short (`DriveRoute::short`); run out, it marks the seat
  (`SeatView::short`), and the driver gets out at once and walks on
  (`bots::tests::a_driver_short_of_a_goal_it_cannot_reach_gets_out`). A
  route that ends on its goal keeps the idle wait.

VERIFIED (measured, release, UO, the same set, the rule off then on):
the spells' bot-ticks 542 → 38 (17 exits, each its use press's frames);
stalled bot-ticks 55 → 55, kills 1083 → 1077 (-0.25 ± 0.37 a match).
`bot_vehicles` `ON_ONLY=1` seeds 1 to 47 odd (24 games): kills 624 → 615
(-0.38 ± 0.22), boardings 246 → 260 (+0.58 ± 0.31), bot-ticks seated
113 773 → 114 434, stuck drivers 2 → 1; 19 of the 24 games play the same
to the bot-tick. The drivers' idle time goes; every outcome count moves
inside the spread. On the branch, UO `ctf` (14.4's set) stalls 63 → 247
(+11.5 ± 11.5): all of it mp_cassino seed 2, where one driver's exit
early on changes the match, and bot 0 paces the steps between the
floors at 208 and 240 at (150 to 195, 1000 to 1290) after a respawn,
its goal a chase moving every second (VERIFIED, trace, positions and
goals only); not traced further.

A plan toward a goal that finds no route at all (its only node the
hull's own) is kept too, with the start node, goal node, fit key and
fit link epoch it failed on (`PlanInputs`): until one of them moves, or
`HEADWAY_MS` or `REPLAN_MS` runs out, the driver does not plan again.
The same inputs replay the same A* over the same cached fits, so the
answer cannot change. Before, the A* ran again every tick, up to
`PLAN_EXPANSIONS` each. VERIFIED (measured, a temporary print per plan,
release, UO, `bot_match` `tdm` `mp_foy`, `mp_kursk`, `mp_cassino` 12
bots 6000 ticks seeds 1 2, 2026-11-21): failed goal plans 80 → 2,
found ones 516 → 516, every `DIGEST` line unchanged
(`server::bot_vehicles::tests::a_failed_plan_stands_while_its_inputs_do`).

Such a failed plan ends short when the node the hull stands by is more
than `PASS` off the goal, and its driver gets out at once; one nearer
leaves the driver as near as the hull goes, and a remembered or heard
spot it drove to is passed over (bot-navigation.md 3.13.20); a driver there on
the objective's goal gets out once the hull stops (10.17).

### 14.11 The `ctf` carrier home, 2026-11-14

A playtest report: a carrier reaches its base and waits there for its
own flag; captures are rare (13.8, 14.4). INFERRED (7.1 and 11.1, branch
conditions): in both games the capture wants the carrier's own flag
home, United Offensive's `flag_carrier_atgoal_wait` passing over a touch
while it is `moved`, CoD2's `flag` capturing only on the own flag's
trigger at base. The waiting is the script's; how the bot spends it is
vcod's. VERIFIED (the pk3s' `maps/MP/gametypes/`): CoD1 1.1 and 1.5
ship no `ctf`.

- The view. VERIFIED (measured, a temporary per-think print of every
  carrier's place and view, release, UO, 14.4's set, seeds 1..=8, the
  rules below off): mp_arnhem seed 3's carrier took the flag at tick
  2919 and was killed at 2984, and his view went on reading him as
  carrying; respawned, he walked to his goal and stood 1 unit off it,
  never capturing, while both sides read the flag as carried, not
  lying, so nobody went to return or take it until `flag_timeout`
  sent it home. 11 of the 39 carries the views read (these included)
  ended within 400 units of a goal with the own flag home, 3 of them in
  a capture. INFERRED (7.1):
  `ScriptRuntime::uo_objectives` took `carried_by` for the carrier, which
  `drop_flag` leaves set. It now takes him only while his `hasflag` is
  the flag (`a_fallen_uo_ctf_carrier_leaves_the_flag_lying`). CoD2's
  reader goes by the player's `flag`, which `dropFlag` clears.
- The carrier (`Bot::ctf_carry`). Through a fight it keeps for its goal
  with the keys on the path, the gun on the enemy (`Bot::carrying`, the
  `re` carrier's rule, 9). Its own flag away: lying within 1000 units
  (`CTF_RETURN_NEAR`) it walks over it, a return; else it takes a post
  round the goal (`GuardHold::Near`, section 13's: in cover from the
  ways in, the goal in sight), and walks onto the goal once its flag is
  home. Teammates go for a flag lying out and for a seen carrier as
  before (7.2, 14.1). Off (`bot_match` `CARRY=`), it closes on what it
  sees and stands in the goal.

VERIFIED (measured, ours, release): `bot_match` `GAMETYPE=ctf`, 10 bots,
6000 ticks, seeds 1..=8. UO: mp_arnhem, mp_berlin, mp_cassino and
mp_sicily (32 matches); CoD2: mp_toujane, mp_burgundy, mp_carentan and
mp_matmata (32). Per match, the mean difference against before, its
standard error, and the matches higher and lower:

| Run | UO takes | captures | returns | kills | stalled | CoD2 captures | kills | stalled |
|---|---|---|---|---|---|---|---|---|
| before | 39 | 3 | 17 | 1251 | 722 | 34 | 2207 | 162 |
| the view alone | 42 | 5 | 31 | 1252 | 287 | | | |
| after | 42 | 6 | 22 | 1230 | 90 | 57 | 2178 | 0 |

- VERIFIED (the table): CoD2's captures rise +0.72 ± 0.14 a match
  (higher in 19, lower in 1); its kills hold (-0.91 ± 1.03), its stalls
  fall. The view does not touch CoD2 (above): with `CARRY=none` CoD2
  plays the base's moves. VERIFIED (measured, `bot_match DIGEST=1`
  against a build of the base, 9e558bb32, mp_toujane `ctf` seeds 1 and
  2, 3000 ticks, the same digests).
- VERIFIED (the table): UO's returns rise with the view (+0.44 ± 0.14,
  11 higher, 1 lower), a flag now read as lying; its captures move
  inside the spread (+0.09 ± 0.07 before to after, 4 higher, 1 lower),
  kills hold (-0.66 ± 0.63). Stalls fall inside the spread (-19.8 ±
  16.5): 512 of the before's 722 are one match, mp_cassino seed 3, not
  traced.
- VERIFIED (the trace, after): of UO's 42 carries 34 end more than 400
  units from the goal, the carrier dead on the way; 8 come within 400,
  6 capture, and 3 carriers waited within 400 units of their goal
  for their flag (2660 bot-ticks). INFERRED: on UO's maps a capture is held back by
  the run home (4000 to 5000 units on mp_berlin, alone), not the wait;
  an escort that walks ahead of the carrier, or a route the enemy does
  not hold, is the next step (14.12 measures both).

### 14.12 The carrier's run home, 2026-11-14

Four rules for a `ctf` carrier's run home, each on its own switch and
`bot_match` arm. None raised captures or the carrier's survival past the
seed spread in both games, so all four are off by default
(`Bot::ctf_escort`, `ctf_route`, `ctf_hold`, `ctf_sprint`; an arm given
turns its rule on, bot-combat.md 1). vcod's own, with nothing on retail
to measure against.

- Escort (`ESCORT=`, `driver::ctf::deal_escort`). With no flag of the
  side lying out and the carrier more than 800 units from his goal: of
  the attackers not hunting, the 3 nearest within 1500, and with the own
  flag home one of its holders when there are two or more, the nearest.
  The one nearest the point 700 units along the carrier's path walks for
  it (`CtfView::lead`, an `ObjTarget::Escort`); the rest for points 200
  behind him and 200 to his left and right, snapped to the graph.
- Route (`ROUTE=`, `driver::ctf::danger`). The carrier's plan pays
  `nav::DANGER_COST` (2) more on the edges out of nodes within 600 units
  of where his side saw an enemy in the last 8 s, and within 300 of the
  outposts round the flag he took (`posts::outer`, section 14.1), in
  place of the crowd cost, with his route noise. A new marked edge on his
  way ahead drops the plan, at most every 40 ticks.
- Hold (`HOLD=`, `Bot::holding_ahead`). An enemy in sight within 1500
  units and 60 degrees of his way: the carrier takes the retreat's cover
  from him (bot-combat.md 5) for 3 s, then runs on for at least 5 s.
- Sprint (`SPRINT=`, `Bot::flees`, United Offensive). An enemy in sight
  not within 60 degrees of his way: the carrier keeps his keys on the
  path and sprints while he has the breath, instead of turning the gun on
  him.

`bot_match` counts each carry (`ctf_carries`, off the flags each tick,
`CtfCarries`) and how it ends: a capture (the side's score rose), a death
or drop within 600 units of the goal, one farther out (on the run), or
the match's end; and the carry ticks with a teammate playing within 500
units. `CTF_TRACE=1` prints each end with the killer's distance and the
cosine of his bearing against the way home.

What the carriers die of. VERIFIED (measured, ours, release, the rules
off, UO's set below, `CTF_TRACE=1`): 30 of 36 carries that ended fell,
every one to a killer the trace placed; 13 stood behind the carrier
(cosine under -0.5), 12 beside him and 5 ahead, from 52 to 1481 units off
(median 605). 19 of the 36 carries never had a teammate within 500 units,
and 44% of all carry ticks had one (8009 of 18077). INFERRED (code,
`Bot::uo_target`): once their flag is carried the other side's holders
leave for the goal its carrier makes for ("carried off: hold the goal"),
so they run the carrier's way, behind him; the two nearest a sighting
of him hunt him (14.1).

VERIFIED (measured, ours, release): `bot_match` `GAMETYPE=ctf`, 10 bots,
6000 ticks, seeds 1..=8. UO: mp_arnhem, mp_berlin, mp_cassino and
mp_sicily (32 matches); CoD2: mp_toujane, mp_burgundy, mp_carentan and
mp_matmata (32). Each rule alone, the others off. Totals, and for
captures, carrier deaths on the run and kills the mean difference per
match against before, its standard error and the matches higher and
lower. Near: deaths within 600 of the goal.

| UO | carries | captures | on the run | near | returns | kills | stalled |
|---|---|---|---|---|---|---|---|
| before | 42 | 6 | 28 | 2 | 22 | 1230 | 90 |
| escort | 43 | 9, +0.09 ± 0.09, 2/1 | 29, +0.03 ± 0.16 | 1 | 26 | 1258, +0.88 ± 0.72 | 74 |
| route | 51 | 6, +0.00 ± 0.08, 3/3 | 28, +0.00 ± 0.13 | 4 | 25 | 1240, +0.31 ± 0.48 | 135 |
| hold | 44 | 6, +0.00 ± 0.06, 2/2 | 32, +0.12 ± 0.12 | 0 | 30 | 1232, +0.06 ± 0.47 | 69 |
| sprint | 48 | 11, +0.16 ± 0.10, 4/1 | 26, -0.06 ± 0.13 | 1 | 18 | 1243, +0.41 ± 0.53 | 373 |
| all four | 46 | 5, -0.03 ± 0.07, 2/3 | 23, -0.16 ± 0.12 | 9 | 26 | 1203, -0.84 ± 0.57 | 132 |

| CoD2 | carries | captures | on the run | near | kills | stalled |
|---|---|---|---|---|---|---|
| before | 219 | 57 | 130 | 22 | 2178 | 0 |
| escort | 226 | 54, -0.09 ± 0.23, 8/11 | 138, +0.25 ± 0.61 | 22 | 2147, -0.97 ± 1.46 | 176 |
| route | 231 | 55, -0.06 ± 0.20, 10/10 | 106, -0.75 ± 0.50 | 48 | 2043, -4.22 ± 1.27 | 143 |
| hold | 240 | 43, -0.44 ± 0.24, 7/15 | 164, +1.06 ± 0.51 | 15 | 2206, +0.88 ± 0.90 | 93 |
| escort, route, hold | 217 | 46, -0.34 ± 0.22, 8/12 | 113, -0.53 ± 0.64 | 35 | 2095, -2.59 ± 1.32 | 82 |

- VERIFIED (the tables): no rule moves captures past two standard
  errors in either game. UO's sprint and escort rows gain 5 and 3 of 6
  captures inside the spread; CoD2's hold loses 14 and puts more carriers
  down on the run (+1.06 ± 0.51), the hold giving the chasers time.
- VERIFIED (the tables): CoD2's route keeps carriers alive on the run
  (-0.75 ± 0.50; the versions below, about -1.9) but more of them
  fall near the goal (22 to 48), waiting there for their own flag
  (14.11), and the kills fall past the spread (-4.22 ± 1.27). INFERRED:
  the escorts keeping by him (section 9) follow him round, out of the
  fights.
- VERIFIED (the tables): the stalls rise in most rows, each inside the
  spread (sprint's, the most, +8.8 ± 6.6 a match); one UO match of the
  route's earlier versions stalled 4046 ticks (below).
- VERIFIED (measured, the build with the rules off against a build of
  the base, fdbe1e34f, with the counters, the same runs): every count
  matches, both games.

Versions measured before these, VERIFIED (measured, the same runs and
build line):

- Escort with the flankers 200 ahead and to the sides, attackers alone:
  UO captures +0.06 ± 0.06, CoD2 +0.25 ± 0.22. Flankers behind, attackers
  alone: UO +0.16 ± 0.08 (4 higher, none lower), CoD2 -0.09 ± 0.21 and its
  carries down (-1.28 ± 0.50). The holder walking out raised the escorted
  share of carry ticks from 42% to 48% (8985 of 18584).
- Route on the sightings alone, dropping the plan on every new marked
  edge: CoD2's carriers on the run -1.81 ± 0.59, its kills -6.91 ± 1.65,
  and one UO match (mp_cassino seed 4) 4046 stalled ticks. With the
  40-tick wait: CoD2 -1.94 ± 0.55 and kills -5.66 ± 1.65, so the kills do
  not fall for the replans; the UO match stalled as before, bot 3, not a
  carrier, at (5882, -2038, -8) short of the edge (5909, -1973, -8) to
  (5911, -2019, 22) from tick 1954 to the end: a divergence onto a trap
  the rule did not make, not traced. With the outposts that match no
  longer reaches it (most stalled in a match: 66).
- Escort and sprint together on UO: captures +0.03 ± 0.08.

What does move UO's captures. VERIFIED (measured, the same runs):
`FAR=none`, the guards holding round their flag instead of out on its
ways in (14.1): 54 carries and 14 captures against 42 and 6, +0.25 ± 0.09
a match, 7 higher and none lower; kills +0.59 ± 0.93, stalls 194. INFERRED:
the outposts the carrier passes on the way out see his back. That is
section 14's rule, not the carrier's, and is left as it is here; a `ctf`
outpost that turns to the carrier going out is the next step.

### 14.13 A `ctf` flag's guards once it is taken, 2026-11-14

14.12 found `FAR=none` lifting UO's captures past the spread and read it
as the outposts round the flag seeing the carrier's back on his way out.
Three rules for the guards of a `ctf` flag, each on its own switch and
`bot_match` arm, off by default (`Bot::ctf_watch`, `ctf_close`,
`ctf_near`; an arm given turns its rule on, as 14.12's). vcod's own, with
nothing on retail to measure against.

- Watch (`WATCH=`, `driver::ctf::deal_take`). When the flag leaves home
  carried, each guard of it (a bot ranked to defend, 7.2) within 2000
  units of its home takes the outpost round the home (14.1) within 800 of
  him, 200 from another watcher's, that sees the graph's way from the
  home to the carrier's goal 200 to 1500 off, the nearest; it looks at
  the way's nearest node it sees on the home side of the way's node
  nearest it (`CtfView::watch`, `GuardHold::Watch`), for 15 s.
- Close (`CLOSE=`). The same guards walk for the node of that way
  nearest them that the carrier, reckoned at 170 units a second from the
  take, has not passed, as a hunt (`CtfView::hunt`), for 15 s.
- Nearer (`NEAROUT=`, `posts::CTF_NEAR_BAND`). A `ctf` flag at home dealt
  outposts from 300 along the graph out to a quarter of its run, clamped
  to 600..800 (`GuardHold::FarNear`), against 14.1's 400 and 700..1500.

A seen carrier sends the two nearest after him first, as 14.1.
`CTF_TRACE=1` adds the killer's slot, his role (a guard of the flag by
rank, else a taker) and his distance from where the carry started.

Who kills the carriers. VERIFIED (measured, ours, release, the rules
off, UO's set below, seeds 1..=16, `CTF_TRACE=1`): of 76 carries that
ended, 14 captured and 62 fell to a killer the trace placed: 32 to the
flag's guards (12 behind the carrier, cosine under -0.5; 15 beside; 5
ahead), 21 of those within 1000 units of the flag's home; 30 to its
side's takers (9 behind, 13 beside, 8 ahead), 9 within 1000. Seeds
1..=8 alone: 11 guards, 19 takers.

`FAR=none` again. VERIFIED (measured, the same runs): on this tip (the
base of 14.12 with master merged, 5bcf662f4) `FAR=none` lifts UO's
captures 7 to 11 over seeds 1..=8 (+0.12 ± 0.10 a match, 7 higher, 3
lower) and 14 to 18 over 1..=16 (+0.06 ± 0.06), inside the spread both
times. 14.12's +0.25 ± 0.09 does not hold up past its own build and
seeds.

VERIFIED (measured, ours, release): `bot_match` `GAMETYPE=ctf`, 10 bots,
6000 ticks, seeds 1..=16. UO: mp_arnhem, mp_berlin, mp_cassino and
mp_sicily (64 matches); CoD2: mp_toujane, mp_burgundy, mp_carentan and
mp_matmata (64). Each rule alone. Totals, and the mean difference per
match against before, its standard error and the matches higher and
lower.

| UO | carries | captures | on the run | returns | kills | stalled |
|---|---|---|---|---|---|---|
| before | 92 | 14 | 60 | 44 | 2495 | 243 |
| watch | 75 | 17, +0.05 ± 0.05, 7/4 | 45, -0.23 ± 0.14 | 42 | 2499, +0.06 ± 0.33 | 323 |
| close | 78 | 14, +0.00 ± 0.05, 5/5 | 50, -0.16 ± 0.14 | 41 | 2497, +0.03 ± 0.31 | 231 |
| nearer | 71 | 18, +0.06 ± 0.07, 9/7 | 46, -0.22 ± 0.18 | 39 | 2431, -1.00 ± 0.48 | 388 |
| `FAR=none` | 90 | 18, +0.06 ± 0.06, 10/6 | 55, -0.08 ± 0.19 | 48 | 2458, -0.58 ± 0.58 | 410 |

| CoD2 | carries | captures | on the run | kills | stalled |
|---|---|---|---|---|---|
| before | 448 | 135 | 241 | 4366 | 53 |
| watch | 415 | 123, -0.19 ± 0.19, 22/24 | 242, +0.02 ± 0.30 | 4243, -1.92 ± 0.67 | 0 |
| close | 472 | 121, -0.22 ± 0.19, 20/27 | 283, +0.66 ± 0.36 | 4377, +0.17 ± 0.71 | 7 |
| nearer | 444 | 107, -0.44 ± 0.20, 19/31 | 285, +0.69 ± 0.38 | 4387, +0.33 ± 0.75 | 14 |
| `FAR=none` | 389 | 120, -0.23 ± 0.18, 20/25 | 217, -0.38 ± 0.40 | 4265, -1.58 ± 0.84 | 246 |

- VERIFIED (the tables): no rule moves UO's captures past the spread; the
  watch takes the guards' kills of the carrier from 21 to 10 over seeds
  9..=16, but the carries fall with it (-0.27 ± 0.15, 6 higher, 11
  lower), not traced. CoD2's captures
  fall past two standard errors with the nearer band (-0.44 ± 0.20) and
  its kills with the watch (-1.92 ± 0.67). All three stay off.
- VERIFIED (measured, the build with the rules off against the base's,
  `bot_match DIGEST=1`, mp_toujane `ctf` seeds 1 and 2, 3000 ticks; UO's
  set, seeds 1..=8, every count): the same.

The mp_cassino seed 4 trap (14.12). VERIFIED (measured, ours, a
temporary per-tick print of the bot, `ROUTE=all` on a build of the base
with the route's outposts left out, 14.12's earlier version, which
reaches it): bot 3 stood on step node (5911, -2064, 22) for 40 ticks failing the
climb to (5861, -2064, 52), gave the edge up and replanned through
(5857, -2016, 52); the diagonal crossed a dent in the stepped block, and
he fell in at (5879, -2036). The dent is 30 deep, about a body across,
off the graph: box traces from inside are blocked all round at a lift of
0.5 and 18 (0 to 4 units) and open east at 31. INFERRED
(`NavGraph::walkable_start`, its branch conditions): each replan's start
tried the 8 nearest nodes, all on the -8 floor beyond the walls, which a
bot's walk reaches only with a jump; the jump start took only a node
more than a step above the feet, and the rim's nodes at 22 sat outside
the 8 by the score's height term, so the start fell back on the nearest
with no jump, the walk pressed the wall, the stuck check rested him and
the plan began there again to the match's end. The jump start now takes
any of the 8 a bot's jump from rest reaches. VERIFIED (measured, the
same build with the fix): that match's stalls 4046 to 8, the bot out
with a jump at t88200; the 128 matches above and the CoD2 digests
unchanged (the case never comes up on them). Not traced: why the climb
to (5861, -2064, 52) failed, and the graph's edge over the dent.

### 14.14 A heard spot no body reaches, 2026-11-21

Retail has no bots; this section is measured on vcod-server only.
`bots::uo_bots_fight_and_sprint_in_tdm` at its default seed 1 (UO,
mp_cassino `tdm`, vehicles on) failed once CoD1's draws moved to glibc's
`rand()` (`cod11-map-cycle.md` 4.8.1): bot 2 held 12 s at (2878, -2855,
1) from tick 1166. Traced per tick (temporary prints of the brain's goal,
its recall and the noises heard, debug, UO, 8afc118ad merged in):

- VERIFIED (trace): the goal was `Bot::recall_goal`'s, a heard spot at
  (2957.7, -2900.4, 273.2), not a seen enemy's. Its source was bot 5 in
  tank 191's driver seat at (1032, -1381, 58), laying the main gun on an
  enemy hull (`think_seat`'s `armor`) and firing every 61 ticks; each
  shell struck a wall 272 units over the floor and its blast (radius
  1500) renewed the spot's `noise_ticks`. The shells flew over the hull
  they aimed at; the gun holds such a shot now (10.11).
- VERIFIED (trace): the plan to the spot ended at node (2929, -2880, 1)
  on the floor under the blast, `Follower::walked_out` held, and the
  body walked straight at the spot into the wall, its unstick spells
  bringing it back, from tick 940 to the gate's end.
- The fix, a bot rule (`Bot::track_recall`), the heard-spot twin of
  14.8's: a bot whose follower walked out the plan to its remembered or
  heard spot (`Bot::walked_to`) and that comes no `SHORT_GAIN` (16) nearer
  it in `SHORT_TICKS` (3 s) drops the spot and passes it over for
  `SHUN_TICKS` (60 s), a noise heard there again included
  (`bots::sight::tests::a_heard_spot_no_body_reaches_is_given_up`).

VERIFIED (measured, release, 8afc118ad merged with this branch, the rule
off then on, `bot_match`, 6000 ticks a match on mp_cassino and the
default 12000 on mp_carentan): UO mp_cassino seeds 1-8 play
the same to the score (axis 170, allies 190, stalled 0 both); UO
mp_carentan seeds 1-4 score 196-266 → 201-279, kills 464 → 483, stalled 0
both; 1.1 mp_carentan seeds 1-4 205-314 → 223-306, kills 519 → 529,
stalled 0 both. The gate passes at seed 1 again, and the ignored `bots::`
set at 1.1 and UO.

### 14.15 A lone `ctf` carrier, 2026-12-01

Retail has no bots; this section is measured on vcod-server only.

The 80-seed tally of 7.2 (`uo_bots_take_and_capture_a_flag_on_cassino`'s
set: two shooting bots on mp_cassino, a pickup within 3000 ticks and a
capture within 4000 more, the even seeds 2 to 160), rerun by build.
VERIFIED (measured, the test profile, a scratch test running that set):

| Build | taken | captured | distinct pickup ticks |
|---|---|---|---|
| a76984bc2 (2026-10-22) | 80 | 38 | 71 |
| e361d074a (2026-11-13) | 80 | 46 | 61 |
| 777a5d9c3 (2026-11-13) | 80 | 9 | 43 |
| c6d7e1bd9 (the 7.2 tally) | 80 | 10 | 43 |
| 704bb7638 (2026-11-14) | 80 | 72 | 42 |
| fdbe1e34f (14.11) | 80 | 10 | 42 |
| master 9747fbbdd | 80 | 39 | 71 |
| master, `ctf_carry` off | 80 | 64 | |
| this rule | 80 | 60 | |

- The fall to 10 that 7.2 recorded is 777a5d9c3, which moved the
  script's draws onto `holdrand` (cod11-map-cycle.md 4.8). VERIFIED
  (measured, a first-parent bisect of the tally from a76984bc2 to
  c6d7e1bd9). `holdrand` is seeded from the level seed alone, which
  `Server::test_seed_rng` does not reach, so every seed of the set draws
  the same spawns. VERIFIED (measured, a per-40-tick print of the bots,
  master): at tick 120 seeds 2, 4, 6, 8, 136, 144, 150 and 156 all stand
  the axis bot at (-145, 774, 52) and the allied one at (5815, -1921,
  52). Since then the set measures one spawn layout under 80 bot draws,
  not 80 layouts, and a bot change moves it by as much as 62 of 80
  (704bb7638 to fdbe1e34f). Left as it is here; the 1.1 tests that
  stood on the old picks pin theirs (cod11-map-cycle.md 4.8).
- What held captures down on master. VERIFIED (the print, seed 40):
  each bot takes the other's flag, the two pass each other on the way
  home with no kill, and each then waits on a post round his own goal
  for his flag (14.11), the axis one round (-150, 0) and the allied one
  round (4950, -2000), from tick 2900 to the window's end. Nobody else is
  on either side to bring a flag back, so neither capture can come.
  INFERRED (`Bot::uo_target`, `deal_hunt`): the wait leaves the return
  to teammates, and the hunt that sends them takes no carrier.
- The rule. A side's only player (`CtfView::alone`: no other slot on its
  team, humans counted) carrying the other flag returns his own lying out
  from any distance, not only within `CTF_RETURN_NEAR`; with it carried,
  he is one of `deal_hunt`'s hunters, and with no fresh sighting he walks
  out to the goal their carrier captures at and back to his own, turning
  at each end (`ObjTarget::Sweep`, `Objective::ctf_back`;
  `a_lone_ctf_carrier_goes_for_his_own_flag`). VERIFIED (the code).
  Sent only to their goal, the two lone carriers of seed 40 swapped
  bases and waited there instead (39 of 80, the same as without). VERIFIED
  (measured, the print). Walking back and forth, they meet: seed 144's two
  passed each other on different ways three times before the kill at
  tick 4613. VERIFIED (the print).
- With a teammate on the side nothing changes: `alone` is false, and
  the wait, the near return and the hunters are as before. VERIFIED
  (the code). `bot_match`'s `ctf` sets (14.11 to 14.13) run 10 bots and
  never meet the rule.
- The test seed reaches `holdrand` since 2026-12-01: `Server::test_seed_rng`
  xors it into each later load's script seed as into its `srand`
  (`Cod1Module::test_rand_seed`, `Server::load_scripts_with`), and a server
  not under test keeps 0 there. VERIFIED (the code;
  `a_test_seed_reaches_the_scripts_draws`: seeds 1 and 2 draw the script's
  first `randomInt`s apart). Every seeded bot gate passed the reshuffle at
  both installs with no seed re-picked. VERIFIED (measured: `--ignored
  bots:: bot_vehicles::` and the non-ignored seeded tests, 1.1 and UO).
  Run one seed at a time, seeds 1 to 16 of
  `uo_bots_take_and_capture_a_flag_on_cassino` captured on 10 (not on 6,
  8, 9, 11, 14 or 15). VERIFIED (measured, a scratch override of the
  test's seeds). `bot_match`, `ship_stalls`, `obj_watch` and the
  `bot_vehicles` example seed through it too, so a seed table measured on
  an earlier build does not replay on a later one.

### 14.16 A health item on a floor the graph does not reach, 2026-12-01

Retail has no bots; this section is measured on vcod-server only.

bot-navigation.md 3.13.29's row for UO `ctf` mp_foy seed 36 (349 stalled
bot-ticks, then 193 on 81fdb693b) read as a `Far` guard post at (180.4,
481.0, 176.9). Traced per tick on 81fdb693b (temporary prints of bot 9's
goal and its source, the follower's plan, and the graph's reach from the
body's node; release, `bot_match 36 MAPS=mp_foy GAMETYPE=ctf UO=1
BOTS=10`):

- VERIFIED (the trace): the goal is `Bot::heal_goal`'s, a health item at
  (180.4, 481.0, 176.9); the guard post dealt then was (192, 2.8, 0.1).
- VERIFIED (the trace): the item's goal node 3110 at (192.0, 480.5,
  176.1) is the only node within 24 of it, and no node the body stood
  nearest (6091, 6089, 4927, 3881) reaches it (`NavGraph::reaches`). The
  plan ends at the reached node nearest it, 6089 at (136, 384, 144), up a
  jump edge from (96, 390, 86) (`NavGraph::nearest_reached`).
- VERIFIED (the trace): from 6089 the follower walks at the item
  (`Follower::walked_out`), the body runs off the ledge and lands at z
  17 to 20 round (130..153, 503..509), and it plans again: a cycle of
  about 70 ticks from tick 1990 to 2340.
- INFERRED (the code): 14.8's `Bot::track_heal` never gives the item up.
  Its count runs only on ticks the plan is walked out, about 10 a cycle,
  and starts over on every tick it is not.
- The rule (`retreat::nearest_pack`): with the graph, an item whose goal
  node (`NavGraph::goal_node`) the body's nearest node does not reach is
  neither picked nor held
  (`bots::retreat::tests::a_health_item_the_graph_does_not_reach_is_not_picked`).
  14.8's rule stays for an item whose node is reached but whose spot no
  body fits. CoD2 and CoD4 bots walk to no health items. VERIFIED (the
  code).

Measured, release, UO, 10 bots, 3600 ticks, seeds 0 to 39, `ctf` on
mp_foy, mp_cassino and mp_kharkov (bot-navigation.md 3.13.29's set),
master ac91ddb57 then the rule. VERIFIED (the runs):

| Map | stalled | held | captures | kills |
|---|---|---|---|---|
| mp_foy | 276 → 83 | 76036 → 76423 | 43 → 42 | 671 → 673 |
| mp_cassino | 214 → 214 | 249776 → 249837 | 9 → 9 | 873 → 873 |
| mp_kharkov | 9 → 9 | 384553 → 384553 | 0 → 0 | 409 → 409 |

- 4 of 120 matches read another line: mp_foy seed 36 (stalled 193 → 0,
  allies' captures 1 → 0, kills 14 → 15), seeds 3 and 31 (edge stalls and
  kills only) and mp_cassino seed 39 (held only). VERIFIED (the runs).
- Kept. The mp_foy stalls left are seeds 4 (60) and 21 (23), round
  (4070..4232, -3024..-2803, 6..10): not traced.
