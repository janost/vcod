# Traps already paid for

Each entry below cost a debugging session. Read All games and the section
for the game and area you are touching before you change it. The research
section an entry names holds the evidence.

Research docs also mark a trap inline as `Trap:`, beside the fact it rests
on. Most of CoD2's and CoD4's sit there: their sections below point at them
by doc and section. Grep `Trap:` in the subsystem doc you were sent to.

- [All games](#all-games): script host and VM, assets, shaders, net, bots
- [CoD1 1.1 and 1.5](#cod1-11-and-15) (UO shares these unless its section
  says otherwise): wire, map cycle, movement and collision, combat and items,
  script, assets and rendering
- [United Offensive 1.51](#united-offensive-151): wire, vehicles, movement,
  rendering and sound, bots
- [CoD2 1.3](#cod2-13): wire, map cycle, movement, combat, script,
  rendering, bots
- [CoD4 1.7](#cod4-17): wire, map cycle, movement, combat, script, HUD,
  rendering, bots

## All games

### Floats

- Simulation code calls the host's libm for every transcendental except
  `sinf` and `cosf` (`vcod_common::libm`, glibc 2.28's, cod4-pmove.md 13.2).
  The Windows and macOS builds therefore run movement and combat on another
  libm than the gates ran on, and a glibc update can move a gate by a bit.
  Pin a function the same way before a gate depends on its last bit.
- Every `vs_main` position is `@invariant`, so Mesa computes each operation
  it reads unfused, and an operation it shares with another output rounds
  that output differently in every game. A CoD1-only sprite step that read
  the entity's world normal moved CoD4 lighting by a byte at scattered
  pixels (GPU kit pack 8). Keep a new position term off the other outputs'
  operations; `renderer::tests::the_entity_position_reads_no_world_normal_operation`
  holds it for the normal.
- One builtin can round differently per build: `closer` keeps 1.1d's second
  distance on the x87 stack, rounds both on 1.5b, UO and CoD2, and neither
  on CoD4 (`CloserRounding`, cod11-gsc-object-model.md 9.2). Read every
  build's handler before binding a shared one by name.

### Script host and VM

- A game version's rule in the host, spawn, item, vote, field and print code
  reads a named `HostProfile` field (`game::profile`), never `profile.game`.
  The VM's rules go through `VmProfile` (`Vm::apply_profile`). The load picks
  the profile and `GameHost::new` takes it. A test that switches version calls
  `GameHost::set_profile`: a write to `defs` alone leaves the builtins and
  rules on the old version. `host.cod2()` panics on another game's host;
  `GameHost::new` and `set_profile` pick the `HostExt` arm off the game.
  Only files whose path names the game call it; shared code takes
  `as_cod2()` / `as_cod4()` (`shared_code_reaches_game_state_without_panicking`),
  and a builtin set's handlers run only on a host of the set's game.
- A builtin turns an entity into a client slot through
  `ClientSlot::of_entity` (`game::slot`), never by casting its number: a
  script entity's number is past the client arrays, and a command queued
  for it panicked the engine's drain (CoD2 `updateScores`). A queued server
  command takes a `Recipient`, so it can only name a real slot or every one.
- gsc folds case for identifiers, fields, paths and event names, not for
  string values or array keys. A misrouted event name hangs its `waittill`
  silently.
- Unary `!` and a condition read a string as the number it spells (`!"0"` is
  1, `if ("1")` passes). `""` or `"a"` there is fatal.
- A float prints `%g`-style (`1e-05`, `1.23457e+06`), not Rust's format.
- A `case` is not `==`: it matches a key of its own type exactly, so
  `switch ("1")` misses `case 1:`, and a float key or an int past
  -0x7e0000..0x7fffff (the lower bound is per game) is an error but on 1.5b.
  A repeated label, `default` too, does not compile (`Op::SwitchKey`,
  `compile_switch`, cod11-gsc-object-model.md 9.3.1).
- An array is a value on every engine: `b = a; b[k] = v` leaves `a` alone.
  The VM flags an array stored a second time and copies it at the next write
  (`Heap::share`, `Heap::own`). A write path that skips the
  `EnsureArray*`/`OwnLocal` ops writes into every holder. CoD4's
  `CountPlayers` shared `level.players` that way and flooded
  `spawnPerFrameUpdate` (cod4-gsc.md 10). `a[0] = a` owns `a` before it
  reads the value, so `StoreIndex` stores a deep copy (`Heap::snapshot`)
  when the value holds the target: no array cycle exists. A struct cycle
  (`s.a = s`) is legal; the level carry (`lift_array`) and `scriptUsage`
  take each object once.
- The heap is swept at the end of `Vm::run_frame` (`Vm::collect`): a struct
  or array nothing reaches is freed and its id goes to the next allocation.
  A host that keeps one between frames names it in `Host::roots`; one left
  out later reads as some other object. `GameHost::roots` walks the object
  table (script structs, engine and client fields) and the two queued
  notify lists. A host holding an id in a Rust local across `run_frame`
  has the same bug.
- The same sweep frees strings built with `+` that nothing names
  (`Interner::intern_temp`, cod2-gsc-diff.md 3.7). One turns permanent when
  the host is handed it: a builtin's argument, an entity field write, a read
  through `Cx`. A host may keep any `Atom` it got that way. It must not keep
  one read through `Vm::heap()`, which does not pin. A builtin named in
  `GameHost::reads_text_only` gets its arguments unpinned, so its handler
  must not keep an argument's atom. A new VM path that hands a value to the
  host pins it (`Interner::pin`), or a host's cached atom later names other
  text.
- `Cx::spawn` runs a script thread before the calling builtin's next
  instruction. `Cx::spawn_then` adds `Host::spawn_returned` once that thread
  first suspends. Only a `Cx` handed to a builtin (or to `spawn_returned`)
  honours either: a spawn through `get_field`, `set_field` or `Vm::with_cx`
  is dropped, so test such a builtin through `ScriptRuntime`.

### Assets

- A map's records may all name one large run, and a load copies or walks the
  run once a record. A loader that reads a new run holds its sum with
  `treecheck::check_runs` before it loops over the entries. Not a CoD2
  surface's vertex run or a CoD4 surface's `vertexCount`: stock maps give
  each surface the whole batch.
- The CoD2 loads read ahead on every core (`assets::DecodedImages::prefetch`,
  `Pk3Fs::read_unflagged`). A read that must set a pak's referenced flag goes
  through `Pk3Fs::read` or `mark_read`, never the unflagged read alone.
- A load made faster must keep the texture digest and the marked paks
  `cod2_load_profile` prints ([testing.md](testing.md#performance)). One
  that stops uploading an image nothing binds moves the digest; the frames
  must stay byte for byte and the marked paks the same (a skipped read
  marks its pak through `Pk3Fs::mark_read`).

### Shaders

- Never index an array inside a struct copied by value with a run-time
  index in WGSL: read it from the buffer or uniform where it lives
  (`light_sets[i].lights[k]`, `u.lights.lights[k]`). On RADV the entity
  shaders' `LightSet` copies (656 bytes) went to scratch memory, 40960
  and 81920 bytes a wave at 232 and 256 VGPRs, one wave a SIMD, and a
  `switch` of constant picks still held the whole set in registers. A body
  filling the screen cost 27 ms of GPU on a Renoir iGPU.
  `wgsl_indexes_no_array_value_at_run_time` (`renderer/tests.rs`) fails
  on the pattern. Check a shader change with `RADV_DEBUG=shaderstats`;
  matching its blocks to entry points: cod4-client-perf.md 46.1.
- A pixel shader that writes `@builtin(frag_depth)` turns off the early
  depth test: every covered fragment runs, however much of it lies
  behind. The sun shadow's casters ran 17.4M fragments into a 1024
  square. When the depth written is never less than the rasterized one,
  say so with `@early_depth_test(greater_equal)` (the
  `SHADER_EARLY_DEPTH_TEST` feature; strip the attribute where the
  device lacks it) and draw nearest first. cod4-client-perf.md 47.
- On RADV (Mesa 26.3.1, measured), a table read at a flat index in a
  fragment stage compiles to a per-lane load, and each image read by a
  handle to a loop. The likely cause is that a pixel wave can hold
  several primitives, so the compiler cannot treat a flat varying as
  uniform (inferred, not measured). Read the record in the vertex stage
  and hand its fields on flat (`cod2_world.wgsl`'s `load_flat`).
  cod4-client-perf.md 54.9.

### Net

- The CD key goes to the authorize server on its own socket and thread
  (`net::cdkey::request_authorization`), never through the connection's
  transport, and never into a log: `CdKey`'s `Debug` hides it. 1.1, 1.5 and
  UO send the bare key. CoD2 and CoD4 add `PB <md5>`, an MD5 from
  Activision's own initial state over the upper-cased (CoD2) or lower-cased
  (CoD4) key, the same hash their `getchallenge` carries
  (cod11-server-handshake.md, "CD key authorization (the clients)").
- A float off the wire or out of a file can be NaN, infinite or 1e30. Clippy
  refuses `f32::clamp`, which panics on crossed or NaN bounds:
  `vcod_common::fguard::clamp`. Retail's `while a > 180 { a -= 360 }` folds
  never end on such an angle: take `fguard::turns` (or `near`) first, and
  `fguard::wrap_unit` before a clip time's wrap by 1. A number in a file's
  text goes through `text::float_prefix`: Rust's own parse drops `12;` and
  takes `nan`. The playerstate readers (`predict::from_wire`, CoD2's and
  CoD4's `PlayerState::from_wire`) zero non-finite floats, and CoD4's folds
  its angles.
- A wire or level clock wraps as retail's `int` does, and a dev build traps
  where release wraps. Snapshot and frame times are `net::Msec` in all four
  games: `+`, `-` and `since` wrap, `<` is retail's plain signed compare.
  A clock still held as `i32` (usercmds, trajectories, pmove) takes
  `wrapping_*` for any sum or difference off the wire. So does a sequence
  number before its range check: a demo record's sequence and a server's
  `reliableAcknowledge` are any word, and the snapshot's
  `messageNum - deltaNum` is `wrapping_sub` in all four games.

### Bots

- A bot probe or predictor calls the engine's own step, as
  `Missiles::predict_flight` does on CoD1. Where it cannot, a test runs the
  real thing and the probe side by side and compares the ends.
- The per-tick driver (`bots::driver::step`) reads and writes the game only
  through `BotWorld`, one call per point of the tick, in CoD1's old
  `step_bots` order. A call moved across another moves rand draws, the enemy
  cache and the plan budget. Its state (`BotDriver`) stays in the game for
  the tick: the view builders, the vehicle code and the admin read `bots`,
  `nav` and `paths` mid-tick. All three games run it in one order. What a
  game's route leaves out the trait carries as a const (`YIELDS`,
  `SHUNS_BODIES`, `PMOVE_PROBES`; CoD1 true, CoD2 and CoD4 false), and flipping one moves
  that game's draws. A per-game step goes in a hook (`feel`, `pre_route`,
  `routed`, `pre_think`, `keeps_alive`, `cmd`, `tick_done`), not in `step`.
- A quick message holds the stock scripts' one `menuresponse` loop through
  its `wait 2`, dead or alive, and any menu answer sent meanwhile is lost
  (cod11-quick-chat.md 5). After a yell a bot's menu answers and its team
  moves wait (`yell::Gate::holds_menus`, `BotWorld::menu_wait_ms`): a new
  `mr` of a bot's needs the same check. Lost after `scr_teambalance` moved
  the bot, the weapon answer left it dead for good; lost in `bel` behind
  a yell just after the kill that made the bot allied, it kept the bot out
  for 6 s more.
- A bot answers a menu again once another was opened in between
  (`Bot::answered`). Answered once a level, the weapon menu of a bot that
  `scr_teambalance` moved there and back stayed open, and the bot dead.
- Nav build: `Prim::Tri` is terrain only, and `under_ground`'s ray counts
  terrain only, or a patch spar overhead makes a ladder foot read as
  underground. Minefields, United Offensive's `deepwater` triggers and
  `trigger_hurt` brushes are excluded. While the deep water was not, half
  of mp_sicily's nodes lay on the sea bed, and bots walked in and drowned.
  So is their brink, any spot whose body 16 units aside comes to rest in
  one (`nav::build::deadly`): with nodes on the lip of mp_sicily's quays,
  bots that stopped or turned there fell in.
- A goal off the graph is walked to in a straight line from the graph's
  last node, so an item lying in a hazard must be no goal
  (`ScriptRuntime::in_hazard`): hurt bots walked into the sea after the
  packs the drowned had left.
- After a tick that spent the plan budget (`PLAN_BUDGET`), the bots of pass
  3 take their turns, and with them the budget, in `driver::plan_turns`'
  order, not by slot: the longest wait for a plan, then the bots with no
  search under way, then the searches under way, newest first. The cmds
  still land in slot order. In slot order the low slots' plans ate the
  budget every tick, and at 60 bots slots 50 to 59 waited 4 to 12 times as
  many ticks for a plan as slots 0 to 9, in every game. With the oldest
  first throughout, a bot held up in its room's door planned again behind
  the whole round's first plans: 16 mp_rhinevalley `dom` matches stalled
  4439 bot-ticks to slot order's 746.
- A body walks on while its plan is searched for, so a long plan can start
  over `OFF_PATH_STEPS` behind it. The next plan then only leads onto the
  found one (`Follower::tail`). Planned afresh, a bot on mp_rhinevalley
  threw 20 plans of 120 000 expansions away in 60 s, half the budget all
  the while.
- A* is resumable under a shared per-tick expansion budget, so a plan can
  take several ticks, and the body may have left the start's floor when it
  lands (`Follower::proved_start`). A start `walkable_start` falls back to
  in the air is not proved: counted as proved, bots that fell beside
  mp_ship's mast walked at a node 496 over them until the plan gave up.
- A plan round still bodies starts off them (`Follower::starts_clear`),
  but not by a ladder: at mp_ship's crow's nest head the plan through the
  climber just off the rungs is what makes the bot give way to him
  (`shun_through`, read by `Follower::stand_aside`), and planned round him
  the climber was pressed back down the hatch.
  `walkable_start` looks past `keep` when no node it keeps is walked or
  jumped to: mid-way down mp_arnhem's one-wide stair no node is within a
  step of the feet, and the start kept was behind the stair's wall.
- A still bot gives way to a teammate held up behind it (`give_way`): on
  CoD2 and CoD4 when `mates_in_way` blocks its node, on CoD1 when the
  teammate's follower shuns it (`Follower::shuns`), but not by a ladder
  (`NavGraph::by_ladder`), where it walked a bot off mp_ship's crow's
  nest plate. Without it a CoD1 guard pinned a teammate in
  mp_dawnville's stair nook. Still, and the
  teammate's held up, are read off the origin over half a second
  (`driver::Rest`), not the velocity, and so are `mates_in_way`'s still
  teammate and held up bot: a body pressed into a corner or a teammate
  reads 51 and 6 units/s by turns where it stands, and the give way came
  and went every tick.
- A bot held up on its own way gives way too, to a bot behind it that
  walks the same way: in a queue for a stair the one at the head steps
  aside. Do not take it out: with only guards, holders and fighters giving
  way, mp_ship's lethal falls went 15 to 31 over 216 `tdm` matches (10
  better, 25 worse, p 0.008). An ordered queue in its place, each bot
  standing behind the one ahead, jammed 11 of 32 crowded mp_carentan
  matches against 6 without it: one bot held at the head held them all.
- A give way holds its spot past the bot's first step off its rest
  (`driver::Giving`), and the spot is a node off the teammate's way on
  (`give_way_spot`), not straight away from him. Ended by the first
  step, a bot walked back to its post every other tick; latched with the
  step straight away, a guard at mp_dawnville's stair foot walked up the
  pinned teammate's way out and back. The way is the one he was held up on (`Follower::held_way`),
  not his plan round the bot. The latch ends once the bot has rested
  aside and he is still held up, and a teammate giving way is not given
  way to: held to its ticks, bots on mp_rocket's upper floor gave way to
  each other and to a crowd for 4 s at a time.
- A shun is let go, and the plan made again, once the bodies it keeps
  off have left their spots (`Follower::bodies_in_way`); `stand_aside`'s
  end clears them with the shun. Kept for `SHUN_TICKS`, the pinned bot in
  mp_dawnville's nook stood out a guard who had given way. Not while another bot's plan keeps off
  where this one stood when it was held up (`rounding`): two bots met
  head-on each walked round the other, let go together and met again all
  match. Nor while any body stands on the way it was held up
  on, 160 units along it (`Follower::held_way_taken`): let go as the
  teammate it met shifted on mp_arnhem's one-wide stair, a bot turned
  back to him every 5 to 10 ticks for 12 s. A body walking on
  down the way faster than `BODY_HELD_SPEED` does not count: kept off,
  bots that met a teammate setting off down that stair turned back the
  long way round. Past `LET_GO_REACH` (128) from where it was held, a
  let-go keeps the plan round, as the shun's clock running out does: let
  go 190 units down mp_arnhem's rise, a bot turned back up it to the
  stair.
- The graph has to reach each UO `hq` radio's own floor (`World::nav_goals`).
  Where the flood leaves none there it starts from the radio, and a level
  leap onto that floor is tried too (`NavGraph::link_leaps`). Where the
  spawns do not reach a radio that has nodes, the ways out of its room are
  walked back (`NavGraph::shut_goals`). Off the graph, the goal maps to the
  floor under it: mp_berlin's radio at (-2747, 3485, 1056) lies past a
  36-unit gap, and both sides gathered on the rubble 100 to 170 under it.
  Four stock radios stay out of reach (`nav_census`'s `SHUT_RADIOS`).
- A plan starts at the nearest node only where the body's capsule,
  swept from a step over the feet, reaches it (`straight_sweep`), else at
  `walkable_start`'s node. The stuck arm's walked start lasts one plan:
  in mp_cassino's slot at (945, -775, 64) every new goal's plan started
  past the wall again.
- A plan begun off the rungs plans again once the body is caught on a
  ladder short of its first node, unless that node is an end of a climb
  there (`NavGraph::ladder_ends`). Planned in the air by mp_ship's
  ladder at x 3354 to a crate 60 off the rungs, a bot climbed and let go
  of them for it for 90 ticks.
- A point goal that moves within `RETARGET` keeps its destination node,
  which can stand across a wall from the goal's own node. Where the path
  ends there and the body's capsule does not sweep to that node, the
  follower plans on to it (`Follower::walled_off`). Walked at, documents
  dropped behind mp_rocket's stair wall held an attacker against it for
  22 s.
- A guard keeps its post while the teammates dealt before it stand the
  spread it was dealt at off (`posts::Held::spread`), not the rule's
  first spread. Tested against the first, a post dealt at a looser one
  was dropped the next tick, the pick took the other side of a door, and
  the guard's goal swapped sides every tick.
- The deal makes one anchor's post lists a tick (`posts::Posts::waits`):
  a side whose anchor lacks a list another anchor's build already took
  the tick for goes unposted that tick. Built all on the first tick, the
  two 1.1 mp_carentan sites' surveys, outposts and cover lists made one
  285 M instruction tick a round at 60 bots. A test that deals two new
  anchors in one tick sees the second side's guards unposted on it.
  Surveys are made at once: with them waiting too, the bots of a CoD4
  mp_crash dom flag went up to two ticks at the round's start without
  their ways in, exposure or posts, and the matches ran about 10% more
  kills and 15% more bot instructions a tick (16 of 20 seeds, and 15 of
  18 more).
- A bot busy for long with a goal that comes before the objective gets no part
  from the takers' deal (`takers::dealable`): not a tank's driver with a `bas`
  base left to shell, nor a player's escort. A part goes to the one bot, or the
  two or three, the objective needs, and stays with him while he lives and
  `dealable` lets him have it. The side's others hold posts or play as before,
  so nobody covers for him. Dealt the plant, a driver shells the next base
  until his ride ends, 90 s (`RIDE_TICKS`) or more, and the breached one stays
  bare with two guards in its room. In `dom` one player's two escorts could be
  both takers of a flag. A new goal ranked over the objective needs its line in
  `dealable`.
- A side's deal has one want at a time (`takers::bas_case`), and a part
  whose objective leaves it is gone that tick. In `bas` a charge set on
  the side's own base turns the want from the plant to the defuse: the
  planter was dealt as the nearest, so his rank may pick another base, and
  he walks off a 15 s plant half done. The hold under way therefore goes on
  without the part (`Bot::uo_target`, `obj.held`). A want that can turn
  while its taker holds use needs the same.
- A health item walked to stays picked out to `HEAL_PATH` across
  (`nearest_pack`'s `held`), past the 1200 a fresh pick takes. Dropped at
  the same reach, an item on mp_cassino 1200 off, whose way left away from
  it, went out of reach and back each tick, and the bot paced between it
  and a noise the other way.
- A health item whose goal node the body's nearest node does not reach
  is neither picked nor held (`nearest_pack`). Picked, the plan to one on
  a mp_foy ledge ended a jump below it, the walk at it off the plan's end
  fell back every 3.5 s, and `track_heal`, which counts only walked-out
  ticks, never gave it up.
- A cover spot is let go at a death (`Cover::end_life`). Kept, the next
  life walked straight at it from its spawn, keys off the waypoint into a
  wall, and the server rechecked it as the first spot against the next
  threat whatever its distance.
- A held cover spot and the fight's own keys are off the path
  (`Bot::keys_off`): the walk's stall circle restarts on them and the
  follower judges no progress (`Follower::keys_off`). Read as stuck, both
  gave up the edge under way: a cover hold twice made the one jump out of
  mp_ship's pocket at (5660, -335, 204) dead, and a fight holding its ground gave up one edge every 24
  ticks, 80% of all give-ups on `ship4`.
- The pin check (`Follower::way_out`, the CoD1 family's only) leaves out a
  body lying down, and keeps a look that found no way out for a second for
  a body that stays within a tenth of a unit. Its runs hold one heading each,
  and a lying body turns its view only 85 degrees off the way it lies, 55
  behind the bipod a UO LMG lays it down for: a run past that goes off at
  the cap, so a bot that lay down to shoot well aside of its way read as
  pinned with no way out. Each look then runs 84 moves, and it came on every
  tick: 180 M instructions each at UO mp_rhinevalley's (-1086, -10188, 2217),
  more than the rest of the bots' work put together.
- A body on the last point of a walked-out plan has arrived
  (`Bot::at_goal`): the stall circle restarts there. Its keys jiggle it a
  few units about the point, which read as stuck, and on mp_ship's crow's
  nest head the spell's random heading walked it down the hatch. The drop
  probe there missed the hatch: it feels each octant along its centre
  line only, where the standing capsule rides the plate's edge across the
  hatch, and the heading drawn 10 degrees off that line fell through.
- A climber holds under a still body over its rungs
  (`Follower::under_hold`), but not under one standing on the ladder's
  head: that is the bot waiting aside for it (`Follower::ladder_yield`).
  Each waited on the other until the hold (`RISING_TICKS`) and the wait
  (`YIELD_HUNG`) ran out on the same tick, and the waiter backed down
  mp_ship's crow's nest hatch onto the climber and fell to the deck.
- A drop deeper than a jump off a perch onto a beam's floor over a fall
  that kills is risky (`NavGraph::mark_risky`, `on_a_beam`). Its walks
  from 4 units aside all land, so the aside test passed mp_ship's drop
  from the crow's nest rail onto the spar. Bots that took it slid or
  jumped off the spar to the deck, and one walking from the head to the
  rail crossed the hatch and fell down it. Marking every drop off a
  perch, or every one onto a beam, also caught the rail's drops back
  onto the head, the ladder's head and slopes elsewhere.
- A point goal nearer a live frag than the bot, with the frag past the
  flight's `FLEE_REACH` but within `FLEE_WAIT`, waits for it to go off
  (`Bot::frag_ahead`), and the body stands for it
  (`Bot::waits_on_frag`): a bare `Goal::Hold` takes a wander heading.
  Walked on, a bot on mp_ship's east stair came into the reach, fled,
  left it a tick later and turned back, and the flight's keys ran it off
  the stair; a `Hold` with the heading paced the wait's edge.
- A noise or a remembered spot inside a burning hull's reach is dropped
  (`Bot::remember`), not held as a goal: the hull's reach turns a point
  goal inside it into a hold, and a remembered first blast held a bot
  still for its 9 s of memory.
- A heard spot holds against another fight's noise until for 2 s its own was
  never the noise the bot was given (`sight::loudest`, one a tick), unless
  the other is well nearer or lies on the side a hit just came from
  (`Bot::retunes`): each goal moved past `RETARGET` plans the way again.
  Without the hit, a bot shot from 650 behind walked on toward a fight 1000
  ahead; freed by a hit for any noise, it turned back to that fight at each
  of its shots. With the newest noise taken, two fights that shot in turns
  turned a bot round at mp_toujane's ledge at (1310, 1830) 40 times in 12 s,
  turned climbs round on mp_ship's ladders, and swung a UO tank's route
  every tick or two, its keys flipping against a wall. A 1.1 and UO `tdm`
  bot's heard goal went back to a spot it had just left about 6 to 10 times
  a minute, a CoD2 or CoD4 one's 15.
- The hold on a heard spot needs the walk's look to go to the other fight
  (`Bot::glance_at`). With the goal and the look both on the held one, 17%
  more deaths came from behind in 156 `tdm` and `war` matches (1,301 to
  1,525, p 0.009), most of them within 400 of the spot, where the bot stands
  between the two. There the look goes to whichever shot last, at once; a
  timed glance there got it shot from the fight ahead instead. Letting go of
  the spot there brought all the turns back.
- A walker's looks rank in this order: an enemy in sight, which also ends a
  glance at a noise; the look toward a hit, 1.5 s; the view a run from a
  frag holds; a pre-aim near a site while the held spot's look runs; the
  glance (`Bot::glance_at`); the look at the remembered or held spot; a
  heard step; an escort's watch; any other pre-aim; the side watch; a
  careful walk in; the contact look. A glance that outlived an enemy turned
  the view from where he was lost to the old noise. The glance and the spot's
  look are not under `turn_free`: that gate also drops sprint legs, a fifth
  of CoD4's glances. The glance stays off jumps and runs off an edge by its
  own test.
- A heard spot within 400 of the bot does not move with its fight's shots,
  and one the body gets nowhere toward ends (`Bot::track_headway`): moved,
  two men 361 apart sent a bot to and fro over that ledge for 7 s; held, a
  bot pressed a step on mp_ship at (5201, 4, 414) for 17 s.
- A point goal that moves on parks the plan and plans again
  (`RETARGET`). The new plan keeps the progress of the edge the old one
  was under way on; reset on every replan, a chase never gave up an edge
  it could not climb.
- A body on the rungs off the ground sends three to six cmds a tick, bots and
  the graph's walks alike (`nav::tick_times`). The rungs let go 8 under a
  ladder's top, and whether the step-up clears the lip depends on the frame
  length. A walk that steps a ladder some other way proves edges no bot can
  follow.
- A plan made on the rungs starts at a ladder's end
  (`NavGraph::nearest_ladder_end`): a node an edge that is neither jump
  nor mantle climbs more than a jump from or to. Counted, a CoD4 climber
  on mp_crash's ladder at (-91, -884, 220) planned from a mantle's foot
  at (-31, -868, 272), off the ladder's top, and slid on the rungs. Only the ends of the climbs whose foot the
  body stands over count, where there are any (`NavGraph::ladder_ends`):
  all counted, a climber at 424 on mp_ship's ladder at (3454, 340) planned
  from a ledge beside it at the foot of a 56-unit rise, and pressed for
  it on the rungs while its goal moved. When the plan climbs from there, or from
  another of the ends around the body, the ladder the body is on, the
  bot heads for the far end: from mp_ship's foot at (3370, 508, 56) a
  plan stepped to the foot beside it and up, and the bot climbed down,
  off and up again.
- On the rungs a strafe held under a full-rate climb never turns the sideways
  pace the grab carried in. Only a released key bleeds it, so bots let the
  key go while the body slides away from the rungs' middle.
- On the rungs off the ground no fight, cover or look round takes the
  climb's keys or view (`Bot::think_wander`): the hands are empty there.
  Fighting, climbers hung 90 up mp_ship's hold ladder and held the bots
  under them and at its foot.
- By a ladder's head that a walk leaves down onto a ledge across the
  shaft (`NavGraph::by_ladder_ledge`), with an enemy in view, the last
  keys, whatever set them (footwork, cover, a give way, retreat, flight, a
  duck, a frag's dodge, the route), step no octant where a drop that hurts
  lies (`BotView::brink`, `keep_off_brink` in `Bot::think`). A body moving
  at one over `BRAKE_PACE` brakes against its velocity; one drifting at it
  slower keeps only keys against the drift. Bots strafed, closed in,
  ducked and dodged off mp_ship's deck at x 3354 and fell past the 320
  ledges, and keys only let go at the lip slid a run off it. The brink's
  stop is still the fight's keys (`Bot::fight_left`), so a fight held there
  is no stall. A back down onto the head's own rungs points at the brink
  too and may wait out the enemy. Not at every deep ladder head: there the
  same stop moved 190 of 1120 rows and failed.
- Anywhere else, the fight's footwork keys on the ground turn off any drop
  `nav::drop_ahead` reads along their heading, or along the slide off a
  wall they meet square (`nav::wall_slide`; `turn_footwork` in the driver,
  `fight::turn_off_drop`): the strafe the other way, else the close-in or
  back-off alone, else a strafe alone either way. A body drifting over
  `BRAKE_PACE` more than an octant off the keys at a drop brakes. Only a
  drop every way stands the body. Zeroing both keys instead left bots
  standing at lips and more than tripled the ship sets' stalled total. A
  threshold of a drop that hurts missed runs off mp_ship's slopes launched
  past a 242 drop to a lethal fall; `drop_ahead` alone missed a run into
  the wall on the slope's crest at (4228, 348) that slid off its end.
- A walk up or down more than a step and no more than a jump that passes
  within a half width of a ladder's box is risky (`NavGraph::over_a_shaft`)
  when the box's top is level with the walk and its foot a hurting fall
  under the walk's lower end. The box is the rungs' brush at the shaft's
  wall and the graph keeps no ladder face, so the test cannot tell a walk
  across the shaft from one off the head away from it. mp_ship's
  walks between the decks at 352 and the narrow 320 ledges cross the
  heads' shafts; stops, turns and strays on them fell into the shaft.
  Plans go round them.
- A bot backs down a drop the way `Gait::Creep` walks (`Bot::steer`), not
  `Gait::Backward`. Re-prove a backed drop with the creep.
- A bot on a jump edge jumps by the walk's own rule (`nav::PinJump`: two
  pinned ticks, a bob, or right under the top; no `jump_clear` room test;
  pinned off its pace toward the top and, on the ground, off the distance
  moved too) and steers at `NavGraph::aim`. A bot on CoD1 makes no pinned
  jump where a box traced up from it stops short of the top
  (`nav::capped_under`): under mp_rocket's ceiling at 442 a bot held up by
  a body jumped, fell back and spent its jump. Every non-leap jump edge but
  `link_pockets'` is walked again that way, aimed there
  (`NavGraph::reprove_jumps`, `nav::as_a_bot`); the pockets' come after
  the re-proof. A change to the bot's
  jump goes in `PinJump` or `as_a_bot`, or the bot and the graph part. What a bot's jump adds (no room
  test, the ramp wait) stays out of the flood's walks: in them it reshapes
  the graph. A jump edge is run forward whatever its drop, its jump spent
  too (`Follower::running_off`): only the forward walk jumps, so every
  jump edge was proved that way. Backed once the jump was made, bots
  fell short of mp_ship's stairwell drop into a crease beside the stair.
- A walk edge `link_back` proved only aimed `SIDESTEP` beside its far
  node keeps that aim (`Edge::aim`): the follower's `edge_holds` walks
  every edge at `NavGraph::aim`, and a bot steers there
  (`Follower::walk_aim`). Unaimed, the re-proof walked at the node, pinned
  on UO mp_rocket's door jamb at (9264, 5854, 208), and every bot gave the
  edge to the objective up and looped round the upper floor.
- A leap's top is linked back to its foot by the same standing-start leap
  where three edges of the graph before the leaps don't already join
  them (`NavGraph::link_leaps`): `link_back` runs before the leaps and
  walks, and a walk off a ledge a leap got onto over a low wall meets
  the wall. UO mp_berlin's ledge at (-3361, 2838, 671) had no way down
  but beside a tank's parking spot, and bots that leapt on while a tank
  stood there were penned until it moved. `link_pockets` finds its
  cut-off nodes without these leaps back: counted, they joined pockets
  to the main component, and UO mp_foy and mp_kursk lost the 39 and 34
  nodes that only those pockets' runs found.
- A jump edge whose bot's jump falls from 2 units either side of its foot
  or 4 short of it is dropped where walked edges reach its top in three
  (`NavGraph::drop_shaky_jumps`); one with no way round stays. Kept, the
  jumps up mp_pavlov's slope at UO landed only from their node, and bots
  slid back down the face from theirs, one jump edge after another.
- On CoD1 graphs, a jump edge up more than a step onto a top with less
  than 0.875 of room over a standing box is dropped
  (`NavGraph::drop_capped_jumps`). A body pinned on the face takes the
  jump's step, which stops a unit under the ceiling, so under the top.
  Kept, bots on mp_rocket's tops at 371, under the ceiling at 442, fell
  back from 360 about one jump in seven.
- A point goal is mapped to its node from the floor under it
  (`Follower`'s `goal_floor`), not from the point: a noise is heard chest
  high, and `NavGraph::goal_node` weighs height four times. Mapped from
  the point, a gunshot over UO mp_arnhem's floor sent bots to a dead-end
  top 113 across and level with the chest, onto it, off it toward the
  point and back, until the noise was forgotten.
- A walked edge on one floor whose walk from its foot, 4 units either side
  of it or 4 short of it falls no more than a step into a pocket it leaves
  only by a jump is dropped where walked edges reach its top in three
  (`NavGraph::drop_shaky_walks`); one with no way round stays. Kept, the
  edges by mp_cassino's roof dent at UO, a unit off its corner, dropped
  bots that passed the node a few units off into it, fall after fall.
  Dropping the edges whose walk falls further, off a ledge, raised 1.1
  mp_ship's `tdm` stalls.
- A node is not passed early while a walled-in pocket lies within 2 units
  of the run on from the body and none lies beside the run from the node
  itself (`Follower::pocket_ahead`): the body closes on the node first. A body that passes a unit off a
  pocket's tail arrives or falls in by turns, so no walk from it decides.
  Passed 18 to 21 off, bots turned over mp_cassino's roof dent at UO and
  fell in. Without the wall test, every dip beside a run counted: the
  check fired at mp_ship's ladder heads and stairs and raised its `tdm`
  stalls.
- A jump edge's top is held for the next edge (`creep_top`, `rest_top`)
  only once the jump is made (`Follower::jump_made`). Held from the
  foot's side, bots crept across mp_cassino's roof dent at UO, fell in
  short of the top and jumped straight up with no key, again and again.
- A jump edge whose walk on from where the body passed its first node
  arrives without the jump cues none (`walked_jump`) only while the body
  closes on the top. Held off for good, a bot on mp_chateau's stair at UO
  missed the step that walk took and pressed the riser 29 under the top
  at rest, no jump, until the plan gave up.
  Nor once `jump_wait` has held the body on the foot
  (`Follower::held_for_jump`): the walk on ran at the pace the hold took
  away. Uncued from rest, a bot on mp_ship's stair at (2820, 32, 504)
  walked off the step and stalled under the top.
- A bot's move keys built off a heading go through `walk::full_keys`, the
  larger key at 127. `PM_CmdScale` scales a move by its largest key over its
  length: on a circle of 127 a diagonal runs at 0.71 of the pace.
- A body no walk or bot's jump takes to a node near it reads stranded
  (`Follower::boxed_in`) and asks for a `kill` after 10 s. The mark holds
  through the resets of a moving goal: cleared by them, it never lasted the
  10 s in mp_cassino's pit at (876, -784, 64), and the bot pressed its wall
  75 s.
- A bot's strand count holds on the rungs and in the air, and resets only
  on the ground away from a pit: the pit test reads no node off the floor.
  Reset on each climb, a bot off CoD4 mp_bloc's graph paced a ladder with
  its ends to itself and never asked for its kill.
- On CoD2 and CoD4 ladders whose climb presses into the face, a climber
  more than 8 off the middle of the rungs stops climbing and strafes back
  to within 2 (`Bot::recentring`). The press follows the grab's normal, so
  on a slanted face like CoD4 mp_creek's it slides the body off the edge.
  A climb resumed at 8 slid straight back out.
  A strafe that moves nothing for `LADDER_HELD_TICKS` ends the pause: in
  the corner a grab takes at mp_railyard's four turned ladders the middle is
  10 off and out of reach, and no CoD2 bot got up any of them.
- On 1.1, 1.5 and UO ladders (no `BotView::tops_out`), a climber climbs
  over to a waypoint a step below only when the waypoint lies just across
  the face and within a body's width along it (`Bot::steer`,
  `OVER_TOP_ALONG`). Without the along test, a bot grabbed at the foot of
  mp_ship's ladder at (3454, 340) climbed for the deck's next node 75
  along the face, backed down, and wobbled over the deck at 352 for 2 s.
  CoD2 and CoD4 ladders top out, so there any waypoint across the face is
  climbed over, one up to a jump under the body too: a CoD2 bot on the rail
  21 over the head of mp_matmata's ladder at (3488, 5692) backed off it and
  fell to the foot. Both rules are CoD4's too: from 6 of 15 nodes, then
  from all, a CoD4 bot got up mp_crossfire's ladder at (6235, -1254, 14).
- No pickup side, the middle's either, counts from a floor under a sheet of
  ground (`pickup_reach`, `nav::under_ground`): an eye there sees the middle
  from under the terrain. Counted, mp_pavlov's documents in a crack read
  three sides past the slope's face, and an attacker pressed it 42 s.
- A plan round avoided edges takes no risky edge (`nav::Search`), a drop or
  a walk by a gap. One is taken by a plan that avoids nothing, or by the
  last one, round the dead edges only (`Search::risking`).
- A* never opens an expanded node again (`Search::closed`). Route noise
  costs an edge less than the straight line the heuristic reads; reopened,
  plans across mp_brecourt spent 40 000 expansions on 1 100 nodes and
  failed with a way there.
- A bot at rest in the air for 4 ticks sends its tick as a climber's split
  cmds (`Bot::held`): mp_rocket's crease holds a body under every key in
  50 ms cmds, retail's too. Rest is read off the speed, not the origin: a
  slow slide on mp_rhinevalley's slope, split, ran down it off its way.
- A walk that re-proves an edge from the bot's body sets off at its whole
  velocity on the ground (`Footing::pace`), z too: up a slope part of the
  run is in it. Flattened, the walk up mp_pavlov's slope at UO arrived
  where the bot fell, and mp_ship's dome crest walk landed where the bot
  flew off.
- A following bot runs at the graph's 190 units/s. On the ground its keys are
  cut by the weapon's `moveSpeedScale` (`nav::paced_key`), never on a jump's
  tick, in the air or on the rungs. A probe that runs the bot's own move
  holds the same key.
- `PM_CheckJump` refuses a jump inside 500 ms of the last, and the graph's
  walks set off on every edge with one to hand. A bot on a jump edge waits on
  its foot until the jump is ready (`Follower::jump_wait`), and on 1.5 and UO
  until the jump penalty has run out (`nav::jump_ready`). One already down on
  the top's floor, nearer the top than the foot, walks on: sent back to a foot
  level with its top, it walks off the ledge it jumped onto.
- A plan counts a jump edge down more than a jump at `JUMP_DOWN_COST` (200)
  over its length: the bot takes it from rest on its foot, one body at a
  time. Counted at its length, the jump over mp_carentan's stair rail beat
  the stair for every bot that spawned upstairs, and at 60 bots 6 of 32
  1.1 `tdm` matches jammed on the landing. mp_ship's lethal falls leaned up
  with the cost, 31 to 45 over 432 1.1 `tdm` matches (27 better, 39 worse,
  p 0.088), but it adds no cause of its own: no seed fell in both builds,
  and traced, both fell from the same causes. A mantle down pays nothing,
  though a CoD4 bot comes to rest before one too (`Follower::backs_short`);
  no jam is measured there.
- A bot that comes onto a jump down more than a jump deep, or onto a
  deeper drop's top from the drop's own side, faster than
  `CREEP_TOP_PACE` holds the node (`Follower::rest_top`) and takes the
  edge from rest. Found not to hold only once in reach, the node was
  closed on too late: bots slid off mp_ship's stair top past its jump
  over the rail, and ran off the 320 ledge's lip into the ladder shaft. Only on the node's floor: held from a
  step under it, bots stood still under mp_dawnville's drop at (-1631,
  -18295, 92). Not on the head of a ladder whose fall kills: held on
  mp_ship's crow's nest plate, a bot walked off the nest's rim. Held
  with the body a step over it, the node is closed on to the node itself
  (`Follower::stops_on`): let go 6 short, a bot stood on the step 12 over
  mp_arnhem's stair lip, where the node is not passed.
- A walk off a drop also arrives by flying past the floor, coming down on
  another and running back. Taken so at 190 units/s, 80 to 120 units out,
  bots missed mp_ship's ledges at 480, 415 and 400 and died in the hold.
  Such a drop is keyed down from its top (`Follower::keyed`,
  `nav::drop_move`), and re-proved from the body with the same keys
  (`Gait::Drop`). A run from a live frag takes it at the full pace: keyed,
  the bot closed on the lip at a third of it, in the blast. In the air off
  any keyed drop no other key acts: not a fight's, cover's, a frag's, nor a
  plan's made there (`BotView::down_on`). Keyed only where that walk comes
  down on the floor first: a drop deeper than 250 holds for a run that
  lands halfway (mp_ship's 352 to 56 over the crates), and keyed straight
  down it hurt the bot.
- A drop that kills the bot at its health costs a plan ten times a risky one
  (`Search::falls_killing`, `DEATH_COST`), and one on the way no longer holds
  once it is hurt so far. At the risky price bots at 4 and 6 health took the
  319 off mp_ship's stern platform (4992, 513, 375): the way round has one
  risky edge and is 220 to 440 longer. A back down a ladder is no fall
  (`NavGraph::fall`).
- A goal that moves in the air off a back down waits for the ladder or the
  landing. A body backed off a ladder's head meets the rungs four ticks
  later, and a plan made in between starts at the top: the keys turned round
  and the bot fell past the rungs.
- A health item only a risky edge leads to is not picked
  (`NavGraph::reaches_safely`), as a roam ends at no such node.
- A walk beside a fall that hurts that falls from 12 units off its line is
  risky, level or up as well as down (`GAP_ASIDE`): the gaps between
  mp_ship's crates at 400 and 415. Safer landings on the crates sent more
  bots over them, and falls there more than doubled until the walks were
  marked.
- A body faster than its keys ask for, or running on more than an octant off
  them, brakes where it would coast over a drop (`brake_at_drop` in the
  driver). Friction alone slides a run some 20 units, and nodes stand 3 from
  a lip: bots that stopped or turned there went over. It keeps off a way
  that leads down, a back down always and a run off unless the fall hurts:
  braked short of the lip, bots stood at the heads of mp_ship's hull ladders
  (5240, 425) and (5240, -297), others queued behind them, and stalls rose
  from 784 to 2817 over 632 matches.
- A node a drop leaves from that the body flew over and landed past, more
  than `DROP_PASS` under it and within a step of the next node, is passed
  only while another body stands on the way back up
  (`Follower::overshot`). Passed for every runner, mp_arnhem's stair lip
  moved every run down the stair and twice the matches the narrow pass
  moves; never passed, a runner walked back up the one-wide stair into
  the next one coming down, which planned round the long way.
- A bot comes to rest on a jump edge's foot node itself (`BotView::stop_on`),
  not 6 short as on a leap's foot: from 5 off, a jump up mp_pavlov's slope
  fell that the node's walk made. It jumps a jump edge once, as the walks
  that proved it did, and walks on from where the jump left it
  (`Follower::took_off`): no second cue, no hold on the foot. Held for a
  second jump, or jumping again off the ledge it fell back onto, a UO bot on
  mp_chateau's stair never took the step at 159 the proving walk took after
  its own jump fell back.
- A plan whose first node only a jump reaches (`walkable_start`'s jump flag)
  plans again once the body stands more than a step over where that walk
  set off (`Follower::start_z`). Held there for the jump instead, a UO bot
  that jumped out of mp_cassino's roof dent onto the roof waited out the
  penalty, dropped back off and jumped up again, round and round.
- Every walk's body moves by the rules `nav::with_rules` set on its thread
  (`nav::body`). The build, `par_map`'s workers and every server's bot pass
  set them (CoD2's through its graph's `NavGraph::moving`). A walk that
  builds its `PlayerState` with `PlayerState::spawn` instead proves the edge
  under 1.1's rules. A game's own pmove goes in through `nav::with_step`
  (`nav::WalkStep`); every `player_step` in a walk dispatches to it when one
  is set. CoD2's (`bots::cod2::Cod2Walk`) is off.
  CoD4's (`bots::cod4::Cod4Walk`) is off by default, on with `VC_NAV_COD4=1`.
- The follower pulls its waypoint past grid nodes only along plain edges
  (`Follower::pull`, `NavGraph::plain_edge`), and the walking view turns at
  `Skill::walk_turn_deg` only on a plain run and a wander's heading
  (`Bot::walk_turn`), and where it stands (`Bot::stand_turn`); a stuck
  spell takes its heading at once. Its pitch comes level at two thirds of
  that rate on all three (`Bot::pitch_turn`): pmove flattens the forward,
  so the keys stand. Leave a new
  edge kind or gait the bot must take as its walk proved it out of both, or
  the bot meets it off the line and the view the graph proved it on. A view
  set after the walk's is seen as owned (`Bot::view_owned`); one set before
  it, as the recall look is, flags itself. Let go, it comes back at
  `walk_turn_deg` (`Bot::handing_back`), except where the walk needs the view
  on its path: a jump, a leap, a run off, a ladder, a mantle edge, a UO or
  CoD4 sprint leg. Taken back in one tick, the crosshair jumped off the enemy onto the
  path.
- A slow hand-back once made bots that left cover see the same enemy again
  and dig back in: on mp_depot `tdm` it shows as `bot_match`'s `held`,
  `cover hold` and `re-engaged in 10 s` rising, which `stalled` does not
  count.
- The driver fills `BotView::drop_ahead` only on the ticks `Bot::reads_drops`
  names. A new reader in the brain widens it.
- The graph's cache keys on which submodels clip, and the server rebuilds it
  once the script's brush links (`GameHost::brush_links`) hold still 2 s
  (`Server::relink_nav`). A test that runs two gametypes on one map builds
  two graphs, and one that deletes a brush mid-level waits on a build.
- A rebuild takes each walk, `settle` and `beside_a_fall_that_hurts` of
  the map's last build whose recorded box no changed submodel, instance or
  world copy meets (`nav::memo`, `CollisionWorld::clip_state`). That is a full build's graph only while a
  memoized call reads nothing but its key (its arguments, `BOB`,
  `ROOMLESS`) and the collision through the query entry points that call
  `collision::reach::sweep`. A new input to one of them goes in its
  `memo::Key`, a new query entry point calls `sweep`, a new movable kind
  of clip goes in `clip_state`; `nav::memo::tests` (UO) fails on a leak.
- A graph build answers a sweep it already made from a per-thread table
  (`collision::memoize_traces`), keyed by `trace_shape`'s arguments and
  the world's address. A sweep input that is no argument goes in the
  key, and the build changes no collision: a debug build asserts its
  `clip_state` holds across the build.
- `vcod-server` keeps each graph it builds on disk (`nav::disk`), keyed by
  the map file's checksum (`CollisionWorld::source`), the static models'
  content (`CollisionWorld::statics_hash`; the paks hold them, not the map
  file), the binary's own hash and the in-memory key. A world with no
  source (`nav_build`, a test that builds its world itself) never reads or
  writes one, and the library keeps none until `nav::set_disk_cache` names a
  directory, which only `main.rs` does. A change to the build needs no
  version bump: a new binary misses every file an old one wrote.
- The measuring tools' and the tests' graphs (`NAVCACHE=`,
  `set_disk_cache_by_sources`, `nav::testing::keep_graphs`) are keyed by a
  hash of the graph code's sources in place of the binary's, so they load
  into another build. What a game's graph is built by has to be in its list
  in `crates/server/nav_sources.rs`: a file missing there loads stale graphs
  into a measurement. What a graph reads beside the map file goes into the
  key by content: `MantleProbe` hashes its rules, and CoD2's are the stock
  ones whatever the movement dvars say (`nav::cod2::mantle_rules`).
- A `ctf` carrier waits round his goal for teammates to bring his flag
  back, but not when he is his side's only player (`CtfView::alone`): he
  returns it from anywhere and hunts its carrier. Waiting, two lone
  carriers each held the other's flag at home for good, and sent to the
  other's goal they swapped bases.
- A near miss crouches only a body at rest, under 60 units/s
  (`Bot::hear_near_miss`); a runner keeps its pace and only its standing
  watch turns. Crouched on the run, bots under fire slowed in the
  chokepoints a fight crossed, mp_arnhem's one-wide stair and mp_ship's
  deck ladders and bow ramp, and the teammates behind them jammed there:
  over 480 `tdm` matches on 1.1 and UO, stalled bot-ticks went 138 to 645
  with the duck on, eight matches over 25 against one. None of the stalled
  bots was ducking in its own window; the jam came from the bots round it.
- The tick's noises carry a kind (`NoiseKind`), and every reader takes an
  allow-list of kinds: `loudest` (`BotView::noise`, a goal), the posts'
  gunfire cue (`cue_at`) and `team::answers` read gunfire and blasts only
  (`NoiseKind::fight`), `near_miss` reads only a shot's line, and only
  `heard_step` and the posts' contact cue (`contact_heard`) read steps.
  Only that cue and the eyes hand-back (`deal_posts_in`, `Bot::sees(eyes::Part::Guard)`: a
  guard watching a way in turns back to the objective) read a plant or
  defuse sound (`NoiseKind::Objective`). While the server has a bot, the games
  record steps and `objective_noises` emits those sounds, whatever
  `Bot::steps` (the step look) says: the contact cue never reads where an
  enemy stands. The driver splits the steps and those sounds off before any of them runs
  (`driver::pass`). A new kind, or a new reader, names the kinds it takes:
  a footstep read as gunfire sends a side's bots to every footfall and
  pulls guards back on every enemy walking past.
- CoD1's `client_think` writes each shot's and rocket's line into the
  noises `client_events` pushed for the cmd by index (`land_noises`):
  the n-th loud attack fired takes the n-th noise from the cmd's first.
  A noise of any other kind the cmd makes (its step) waits in a local
  and goes on after the pairing, never between: there it takes a shot's
  line, and the shot after it takes none.
- A walker's look off its path at a heard step (`Bot::step_look`) runs only
  where `walk_turn` would turn the view this tick, read ahead of the jump,
  push off and unpin code that sets its inputs later: never on a jump or
  leap edge, a leap's or creep's foot, a run off, the rungs, a mantle edge,
  a seat, a push off, an unpin, a careful crouch, or a UO or CoD4 sprint
  leg (`sprint_breath` with `SPRINT_ROOM`, `view.sprinting`), never under
  `RECALL_PACE`, and never past `eyes::glance_cap`. Turned keys there
  break the edge the walk proved, and never start the sprint. A side
  watch on the openings beside the path (`eyes::Openings`) runs under the
  same gate, after the step look.
- No look turns a walker's keys on narrow footing (`BotView::narrow`,
  `nav::narrow_footing`: a fall that hurts under the feet or 16 either side
  of the path, here or 32 along it): not the recall look, a heard step's,
  an escort's watch, a pushing attacker's pre-aim, the side watch, the walking
  contact look or a careful walk in. Rekeyed to keep the path, a step
  look still drifted a bot a few units off mp_ship's 4-unit crow's nest
  rail, and it fell to the deck. A look already under way where the
  footing turns narrow ends there: the hand-back takes the path at once,
  as on a mantle edge, and the driver feels the footing on every
  hand-back tick (`Bot::reads_footing`). Rekeyed by `walk_turn`, a look
  started on wide ground handed back onto the beam for 1 to 3 ticks.
- A wander or spell heading with a drop or hazard it shuns in an octant
  beside its own runs on its octant's line (`Bot::pick_heading`): the drop probe
  feels eight lines only, and a spell 18 degrees off one ran a bot off
  mp_ship's crow's nest spar.
- The driver probes the walls a heading draw reads only on a tick the
  think draws (`Bot::reads_walls`, `Bot::reads_watch_walls`), so a gate
  names every tick that resets a held heading. A post's way in that
  changed (`GuardPost::approach`) redraws the guard's watch that tick;
  gated on `heading_ticks` alone, that draw read no walls.
- A bot's look at its side's contact is asked for only in
  `think_wander`'s standing and patrol branches (`Bot::still_yaw`) and,
  for a bot walking to its post or along its lane, in the walk's looks
  (`Bot::walk_look_yaw`). So its end, once the bot neither stands nor
  walks in (`Bot::reads_contact`), is read in `Bot::think` itself.
  `Bot::stands` holds for a plant or defuse (`view.linked`, through
  `objective_standing`): the look leaves that out by name
  (`Bot::still_free`).
- The walk starts a contact look only when it can turn to the cue: within
  the glance cap and, on a whole-key game, where `eyes::whole_look` gives a
  yaw (`Bot::walk_look_yaw`'s `glance`). Started first and tested after, a
  cue out of the cap ran its hold down unseen and then counted as looked
  at, so the guard never faced it on its post; on CoD4 at level 0, whose
  cap is under 45, every walking look went that way.
- `sight::pick_enemy` runs the retarget (an enemy under
  `RETARGET_RATIO` of the target's range) before the switch to a central
  newcomer (`eyes::SWITCH_RATIO`, 1.5). The other way round, a newcomer at
  1.4 times the target's range took the fight from an enemy at 0.3 times
  it, off the central view.
- The driver probes the watch walls before the think
  (`Bot::reads_watch_walls`), and `Bot::stands` can turn on inside it (a
  retreat set by the body). The `enemy_from` heading draw reads the
  probe's decision, taken at the think's start (`Bot::from_probed`), not a
  fresh `stands`: drawn on unprobed walls, a watch can face a wall.
- On a game whose move keys go whole (`BotWorld::WHOLE_KEYS`, CoD4: 1.7's
  wire carries a key's sign alone, `to_cmd4`), a key goes out as its sign
  times 127, so any strafe beside the forward key runs the body 45 off the
  view. A view turned 10 off the path rekeys to (127, 22), goes out as
  (127, 127) and runs the body 35 off the path. There a side watch turns
  the view exactly `eyes::WHOLE_WATCH_DEG` (45) off, where both keys run
  the path; a bot whose glance cap is under 45 does not watch; and on the
  way out and back, under `eyes::WHOLE_FORWARD_DEG` (22.5) off, the
  forward key goes alone (`eyes::whole_keys`: from any view the whole
  keys whose 45-degree octant lies nearest the path). No watch starts while
  another look's view comes back, and a fight, a throw or any other look
  that takes the view from a watch ends it. A new look that turns a
  walker's view off its path on such a game keeps to the same rule. The
  heard step's look and a pushing attacker's pre-aim do
  (`eyes::whole_look`): exactly 45 off for a target past 22.5 off, along
  the path for a nearer one, none where the cap is under 45. The recall look's view stands on the multiple of 45 off the
  path nearest the spot (`eyes::octant_look`). Every hand-back
  (`walk_turn` while a let-go view comes round, a fight's included) keys
  whole: rekeyed, (127, -4) went out as a full strafe. A guard's careful
  walk in looking at its objective and a corner's `walk_turn` still send
  fractional keys (the CoD4 section says why). A watch tick skips the plain
  run's `walk_turn`: under 22.5 off its keys are the plain run's (127, 0),
  and the walk would turn the view a second time at its own rate. That
  second turn only matters for a skill whose walk turns slower than a look
  (`walk_turn_deg` under `turn_deg`); every preset turns the walk faster.
- `Server::test_seed_rng` xors its seed into each later load's script seed
  (`holdrand`, the spawn picks) as well as its `srand`, so each seed of a
  bot tally draws its own spawns. A call after the load reseeds `rand()`
  only. From 2026-11-13 to 2026-12-01 the seed missed `holdrand`, and every
  seed of a tally played one spawn layout.
- CoD1's lob probe keeps each bot's flights (`server/lob_memo.rs`) under a
  key of everything a flight reads: the thrower's muzzle, origin, box,
  velocity and grenade, the clip's links and placements, the base models.
  A new input to anything it keeps (the arc's world legs, `throw_velocity`,
  `predict_flight`, the clear test) goes in that key, or a kept flight
  answers for a world that has moved. A submodel's entity number is not in
  it: only the map spawn sets one, and a level or restart drops the memo.
  The bodies, teammates and target are read fresh each ask. Only the last
  two asks' throws are kept: a still thrower's moving target brings new
  yaws every tick. A moving UO vehicle changes the placements and drops
  every bot's flights: on a 60-bot mp_rhinevalley `dom` 383 of 667 asks
  found the world moved.
- Every engine's bot asks for a lob (`Bot::wants_lob`) only where the answer
  is read: before a throw from a body at rest (`at_rest_to_throw`, the
  check a throw's start makes) or for a held room's wait, and while the frag
  is in hand. A new reader of `BotView::lob` widens that check. Between
  probes the last answer stands for 200 ms while the thrower and the
  target stay near (`Bot::kept_lob`): before a throw only a failed one,
  and the release is always probed afresh. On CoD1 and CoD2 the release
  cmd throws the frag, so it leaves on a lob flown from where it is let
  go. CoD4's leaves `fireDelay` (113 ms for `frag_grenade_mp`) later,
  along the third cmd's view (cod4-combat.md 10.1): the switch back holds
  the view until `GRENADE_THROW` ends (`BotView::grenade_leaving`).
- CoD2's and CoD4's lob probe flies its frag as the missile code does
  (`grenade::flight`): the frame's step, the 1.5 floor snap, the bounce's
  mirror scaled by the surface's `parallelBounce` and
  `perpendicularBounce`, the rest under 20 on a floor. A change to either
  engine's missile step or `bounce_missile` goes into it too; each
  engine's `a_frag_off_a_wall_goes_off_where_the_lob_probe_flies_it`
  throws a real frag and the probe's at a wall and compares the bursts. A
  probe that took the first contact for the burst threw frags that struck
  cover near their target and rolled back onto their throwers. The trace
  is the missile's (CoD2's `Combat::missile_world_trace`,
  `bots::cod4::frag_trace`): the bot world's leaves out the static models,
  and on mp_pipeline a probe threw under a pipe that dropped the frag back
  at its thrower. The throw carries the thrower's pace along the toss, as
  both engines add it (`grenade::launch`): flown from rest, the lobs of
  two bots on the move on mp_toujane struck a wall and a roof the probe
  had passed by. The frag must stay out of its radius of the thrower over
  the whole window it may go off in (`fuse_window`: a CoD4 cook burns an
  unknown part of the fuse), and the throw is aimed by where the frag
  first lands on its whole fuse: aimed by the burst, a cooked steep lob
  that goes off in the air on the way was never thrown, and CoD4 threw a
  third fewer frags. A smoke's flight ends at its first contact
  (`Lob::lands`): one flown on rolled into the foe's box. The probe
  gives a pitch up once its frag can only land out of `LOB_MISS` of the
  target, by the free arc (`grenade::last_by`), or once it comes within the
  thrower's radius in the window, and flies only the nearest pitches'
  neighbours. A change to the step `flight` flies goes into `last_by` too:
  `the_lob_search_finds_what_every_pitch_flown_whole_finds` compares the
  two searches. The tick's CoD2 and CoD4 probes share
  `driver::LOB_TICK_TRACES`, and a bot whose turn comes after it is spent
  gets no lob that tick: a change that keeps more flights alive spends it
  faster.
- A rule for one gametype reads the level's gametype
  (`BotWorld::spawn_gametype`), not the objective views: a level can drop
  them for a while. CoD4 `sd` leaves `BotView::sd` unset while a side has
  no bomb zone and no planted bomb to play (`bots/cod4.rs`), and the
  board-scored roam, gated first on "no objective view", acted there on 7
  of 12 `sd.c4` matches (`driver::roams_by_board`).
- A gunner on a CoD2 or CoD4 mounted gun is off the ground at rest
  (`EF_TURRET`): any "held in the air" test (`Bot::wedged`, `Bot::held`)
  reads `BotView::mounted` as it reads `linked`. Without it every CoD2
  gunner on a target asked for a `kill` after 5 s: all 18 brain kills in
  96 `tdm` matches.
- CoD2's and CoD4's frag is offhand: letting its key go throws it, and
  nothing puts it back (`BotView::frag_put_back` is CoD1's alone). A brain
  rule that ends a throw by the switch back throws the frag wherever the
  view is. So a CoD2 throw turned away is looked for all round
  (`grenade::away`, `BotWorld::FANS_AWAY`): straight up and behind with no
  probe it came back off a wall or a roof, and all 12 own frags in 144
  `tdm` matches were such throws. The probe there reads the other bodies'
  own boxes, not the grown ones. It leaves only once the view is on that
  throw, in twice `AWAY_TICKS` counted from the turn: a held CoD2 frag
  does not go off, and in one `AWAY_TICKS`, partly spent on a blocked lob,
  25 of 447 left off it, one onto its thrower. A cooking frag (CoD4's,
  UO's: `grenade_cooks`) has no fuse left for a turn away: sending it up
  and behind after the wait took CoD4's own frags in 96 `c4.war` matches
  from 8 to 13.
- A steep lob hangs over `FLEE_HEIGHT` for most of its fuse, so a frag the
  bot threw is out of `BotView::frag_near` while the bot walks to where it
  will land. The brain keeps its own (`Bot::mark_own_frag`) for 4 s.
- A run from a live frag keeps to the graph's way out of its reach
  (`Goal::Clear`, `NavGraph::way_out`), past the frag from a dead end, and
  `Bot::flee` keeps the walk's own keys. Run straight away from the frag,
  a bot in a corner pressed at the wall until it went off: 921 of the
  4,279 bots another's frag killed in 208 CoD2 matches had stood so for
  0.6 s. Put at 3,142 random spots on four CoD2 maps with a frag of its
  own in sight, one bot died at 51 on the old keys and at 13 on these.
  (1,745 runs that had each ended in a death in those matches, run again,
  killed it 827 and 269 times. They cannot show a run the old keys
  survived and these do not.) A mantle counts as two seconds on the way
  out: with none counted it was 373 of the 1,745.
- The way out ends clear of every live frag the bot has
  (`BotView::frags`), not only of the nearest, and stays while it does.
  Planned round the nearest alone, it ended by the second frag, and the
  bot turned round each time the other became the nearer: with two frags
  164 died of 1,585, more than the 143 on the old keys, and 37 so. A bot
  that every blast spares already runs through none and stands where there
  is no other way (`Goal::spared`).
- A bot has another's frag from the tick it notices it (`notices_frag`)
  until that one goes off, or lies past 528 units across (`FLEE_WAIT`) or
  160 up or down (`FLEE_HEIGHT`), and only where it last saw it
  (`Bot::keep_frags`). Nothing may tell it of one it never noticed, one a
  killed thrower dropped included, nor where one rolls out of its sight,
  its own as little as another's. With no memory the view, turned along the
  way out, lost the frag within a few ticks, and the bot went back to its
  own goal in the blast. Put at 3,152 random spots on four CoD2 maps with
  another's frag in sight, 694 bots were inside its blast as it went off,
  for 434 on the old keys and 151 with the memory. A bench of the bot's own
  frags shows none of this.
- The server has to plan by the same frags the brain runs from, so the
  driver marks the bot's own one in the view (`Bot::mark_own_frag`).
  Planned without it, the run kept to the way on to the enemy, under the
  frag, and own frags killed 43 bots for 6 in 64 `crowd.2` matches. Nor
  may a rule that stands the body still outrank the run (`Bot::stands`).
- A dead bot leaves the respawn alone until its own frag has gone off
  (`Bot::own_frag`, set too by a death with a live frag up, which drops
  it). The spawn the script picks may lie beside it: 13 of the 15 bots
  their own frag killed in those matches had come back by it with under a
  second left.
- A throw may begin with the hands empty, on the way down from a CoD2
  climb, so the gun to go back to is then the one put away (`Bot::rifle`).
  Left at weapon 0 the brain went on asking for the frag in hand, and the
  bot threw every one it had, unaimed.

## CoD1 1.1 and 1.5

United Offensive shares everything here unless its own section says
otherwise.

### Wire and netcode

- Protocol 6 (1.5) renumbered the top of `pm_flags`. The decoder rewrites it
  into 1.1's layout (`Cod1Wire::pm_flags_to_v1`), so a `PlayerState` never
  holds the raw 1.5 value, and the writer maps it back
  (`Cod1Wire::pm_flags_from_v1`). 1.5-only state (`flags::PMF_MAY_CYCLE`,
  `PMF_MAY_FREE`, `PMF_WEAPON_DISABLED`) sits above 1.1's 19 bits, which a
  protocol 1 wire masks off. 1.5's jump penalty keeps its 0x2000, which 1.1
  never sets, and `predict::from_wire` turns it on under 1.5's rules only
  (`MoveRules::v15()`, which UO's `MoveRules::Uo` keeps).
- A 1.5 body's `eFlags` stance follows the eye's stepped target, so the
  predictor reads 1.5's stance off the flags.
- 1.5 and UO send `B` where 1.1 sends `n` for a `map_restart` that drops
  `pers[]` (`n` for one that keeps it). Their gametypes open
  `serverinfo_<gametype>` before the team menu, so a `t` index is not
  `g_scriptMainMenu`'s.
- vcod-server builds every entity and playerstate in 1.1's numbering
  (events, `eFlags`, an event entity's `eType`) and maps it to the protocol's:
  an entity once a frame (`archive::FrameEntity`, through
  `game::wire::entity_to_protocol`), a playerstate once a snapshot
  (`ps_to_protocol`), baselines too. `pm_flags` maps in the writer. A new wire path that skips
  them sends 1.1 numbers to a UO client.
- Every playerstate field `predict::from_wire` reads, `ClientSim::to_wire`
  has to write. The predictor rebuilds from the snapshot each time, and a
  field left 0 replays differently from the server. A missing
  `iFatigueSoundTime` breathed on every snapshot and played rounds twice
  (coduo-movement.md 15). `predict_ab`'s 1.5 and UO side-by-side gates catch
  the next one.
- The stock pak set is the protocol's (`PakRules::id_pak_numbers`, the
  protocol's `transport.paks`: 1.1 `pak0`..`pak8`, 1.5 `pak0`..`pakf`, UO's
  `pakuo` ones in `uo/` too), not the install's. A retail server streams a
  stock pak anyone asks for.
- A 1.5 match timeout freezes snapshot `serverTime`, so the client clock
  counts snapshots by message number, not by time.
- 1.5 and UO list a stock pak in `sv_referencedPakNames` only when the level
  read a file from it (`Pk3Fs`'s read flags, cleared at each map load), and
  keep a systeminfo past 1023 bytes. 1.1 lists every pak. A load that stops
  reading a file can drop a pak from the list (`Server::level_paks`,
  handshake doc "The four cvars").
- A 1.1 systeminfo change of 1000 bytes or more goes as `x`/`z` pieces
  from retail's server. The retail 1.1 client joins them with a stray `"`
  and dies on a fatal `invalid cvar name string`. `configstring_commands`
  keeps retail's shape; vcod-server sends a client past its gamestate a
  copy trimmed under 1000 instead, a deliberate deviation on protocol 1
  only (`configstrings::mid_level_systeminfo`, handshake doc
  "Configstring 1, systeminfo").
- `entityState.weapon` is 1-based into configstring 7. The ammo and clip
  index tables also start at 1.
- `health`, `ammo[]`, `ammoclip[]` sit in the playerstate array blocks. A
  retail client predicts its ammo counter from the clip it is sent.
- `eventSequence` counts after the write: the new events are `(prev..cur)`.
  An entity entering the snapshot replays its ring from 0 when it is a
  general entity, a missile or a fresh corpse (`CG_ResetEntity`). A shell
  that strikes in its first step is only ever sent exploded.
- The cmd's weapon byte is the client's own selection (`cg_weaponSelect`,
  `play::input::PlayInput::selected`), never an echo of `ps.weapon`.
  `switchToWeapon` and a weapon pickup only send the client `a <weapon>`
  (combat doc 9.8). pmove reads a byte of 0 as retail does, a switch to
  empty hands (1.8), so every caller that steps a player (bots, nav walks on
  a bot's playerstate, test cmds: `common::holding`, `echo_weapon`) sends the
  weapon it holds.
- The first usercmd of a message decodes against a base built from the
  playerstate (sight bit = `fWeaponPosFrac != 0`, stance from `eFlags`), not
  the last cmd sent. vcod's writer sends the full branch every cmd for that
  reason.
- `eFlags` 0x8 flips on every spawn. Leave it pinned and a client smears a
  respawn from the corpse. A respawn clears the event ring.
- A player's entity has a ring of its own (`ClientSim::body_ring`): the copy
  skips `EV_STANCE_FORCE_*`, `EV_STEP_VIEW` and `EV_BULLET_HIT_CLIENT_*`, and
  its count runs on across a spawn (cod11-events-and-fx.md 2.1). Sent the
  playerstate's ring, a retail client logs `just for client N was sent to
  other clients`. The body's `eventParm` takes one parm per copy off a mark
  of its own (cod11-events-and-fx.md 2.1.1). Both marks count as full ints (`EventRing::count`): a
  script's `playSound` loop can wrap the 8-bit sequence between two copies.
- The damage feedback fields never clear. `damageEvent`'s increment is the
  edge.
- A configstring range's first slot comes from its indexer: status icon,
  head icon and script menu scan from 0, localized strings and shaders
  from 1.
- A player's wire `solid` is packed at link time (after each cmd's move, at
  spawn), never at end frame.
- A client's entity goes out as its own end-frame turn copied it
  (`ClientSim::end_frame_entity`). A higher slot's turret round after that
  turn shows its knockback a snapshot later, and a victim it kills is still
  sent that frame (`cod11-turrets.md` 13.3).
- The netchan scramble keeps `%`. The server reads client commands with the
  server-side string reader. The client reader's `%` mapping garbles every
  later message after a chat line containing one.
- Both reliable rings hold the peer's copy, not the text queued: the
  server's as the client reads it (`%` and high bytes as `.`), the client's
  as `write_string` sent it. A raw `%` in the server's ring mis-keys the
  client's moves until the next command is acked (cod11-chat.md 2.2).
- `clc_moveNoDelta` sets the server's delta base to none; a client sends it
  unless its last message held a valid frame (cod11-demos.md 4). Without it
  a mid-level `record` never gets the full frame it waits on.
- A move message's ack is stamped with the newest frame already sent when
  the packet arrived, not the tick time, or loopback ping reads 21-50 ms.
- On a 1.5 server `sv_time_ms` is the game clock (`level.time`, the
  snapshot's `serverTime`) and `svs_time_ms()` the network's. A match
  timeout (`timescale 0`) holds the first only, so whatever paces, pings or
  times a client out reads `svs_time_ms()` (`cod15-protocol-diff.md` 12).
- A cmd's clock is clamped to [-1000, +200] ms around the last frame's
  `level.time`, and the entering cmd seeds `commandTime` inside that window.
- Server commands queue until the next snapshot and squash like
  `SV_AddServerCommand` (rule in `docs/protocol-1.1.md`).
- The frame loop sends a fragmented snapshot, download or gamestate message
  one fragment per tick, as retail does. An off-LAN client waits out its rate
  and its `snaps` interval between messages. A test that reads one tick's
  packets sees only the first fragment of a big message.
- A client not in the world gets a 9-byte bare message on each turn (every
  tick on a LAN, 1 s apart off it), so a test drains those too. That message
  and a zombie's go out on their own slot's turn in the one slot-order pass,
  so a lower slot's precedes a higher slot's snapshot.
- A pure server drops a client that enters the world without a valid `cp`
  (pak checksums keyed with the gamestate's `checksumFeed`). On UO the list
  opens with the paks of `uo_cgame_mp_x86.dll` and `uo_ui_mp_x86.dll`
  (`Cod1Wire::pure_dlls`), not the 1.1 modules its `main/` still holds.
  Extra arguments to `tools/run_server.sh` land after `+map`, so `+set
  sv_pure 1` there leaves `sv_paks` empty yet still drops. Pass it before
  the map (`PRE_MAP_ARGS='+set sv_pure 1'`) to test a pure server.
- Every `L` cvar latches until the next load, so a latched `g_gametype` must
  not reach serverinfo early. `devmap` sets `sv_cheats 1` after the load and
  `map` sets it back.
- The server ignores an OOB `disconnect`. A client honours one only after 3 s
  without a packet.

### Map cycle

- A map change is pull-shaped. The server sends only the OOB
  `loadingnewmap`, and resends the gamestate when a client's next message
  carries the old serverId. Nothing goes on the reliable stream.
- `map <current map>` is a restart, not a spawn.
- A restart sends every configstring the incoming level wrote ahead of its
  `n`/`B`, one `d` per slot after the queue's squash. The fog `G_InitGame`
  clears and the map sets back still goes out, and `ExitLevel` zeroes the
  team scores in the game only, so the next level's `setTeamScore(..., 0)`
  goes out as `d 6 0`. The burst and the frame's diff go in write order, off
  `ConfigStrings::set`'s log. A game write that bypasses `set` is not
  possible (no `DerefMut`); keep it that way (map-cycle doc 4.5).
- `map_restart` keeps the configstring table and the item registry; only a
  map load clears them. vcod's restart also keeps the compiled scripts
  (`Carry::scripts`). A test that swaps a script mid-level goes through
  `Server::overlay_script`, which drops them.
- A map load resumes the last level's gametype compile (`Carry::gametype`)
  once every file its `Loader` read reads the same (`LoaderState::current`).
  The key is that text, the gametype entry and the builtin set. Anything
  else a compile comes to depend on (a cvar, a new `CompileOptions` field)
  goes in `GametypeScripts`' check, or a map change runs the old compile
  (cod11-map-cycle.md 4.7).
- `game[]` and `pers[]` survive only `map_restart(1)` / `exitLevel(1)`, and
  entity handles inside `game[]` never survive. `dm` passes 0, `sd`
  passes 1.
- Under `map_restart(1)` / `exitLevel(1)` a console `set g_gametype` stays
  latched on 1.1 and is dropped on 1.5 and UO, which write the loaded
  gametype back. A restart never loads the pending one (map-cycle doc
  5.5.1).
- A script's `setCvar("g_gametype", x)` is a forced set: no latch, and every
  build's next restart runs `x`. On 1.1 a persisting one loads by the game's
  copy, which takes `x` only at the next game frame's top
  (`Server::update_game_cvars`); 1.5 and UO load `x` (map-cycle doc 5.5.2).
  The script writes only
  its own table; `Server::adopt_script_gametype` carries it to the engine,
  so code that reads the pending gametype calls it first. Gametype compares
  fold case, and 1.5 and UO store the gametype lower case (map-cycle doc
  5.5.2).
- 1.5's and UO's serverinfo is every cvar with `0x4` or `0x2000`, the bit
  `setCvar(name, value, true)` sets and each load clears. Read it through
  `flag::ANY_SERVERINFO`, never `SERVERINFO` alone (map-cycle doc 5.5.2).
- A configstring change goes out as a `d` ahead of the client commands
  that name it: the announcer's `s 4` needs `d 528` first. Retail sends
  `iprintln` as `f` (to all, or to the receiver alone), and the serverinfo
  slot 0 is rewritten whenever a `--set` or script write touches a cvar it
  carries, so replay the `--set` list through `Server::set_cvar`, not
  before it (map-cycle doc 8.2).
- A client's `ClientBegin` runs inside `SV_ExecuteClientMessage`, before
  `G_RunFrame` advances `level.time`. Dispatch the event a frame late and a
  `wait 0` after `openMenu` swallows the menu answer (map-cycle doc 8.3).
- Time and score limits are script. The engine has no `CheckExitRules`;
  nothing reads `g_intermissionDelay` or `nextmap`.

### Movement and collision

- A `func_door` keyed `angles` turns by them on its first move (the key
  stays in `apos.trBase`), and the `angle` key is no field at all
  (cod11-movers.md 26.2, 26.5).
- Movement constants come from retail rodata. Retail 1.1 MP has no mantling,
  no swimming and no water jump.
- One cmd step for every caller: `crates/common/src/pmove/cmd.rs` (`chop`,
  `player_step`). The server, the client predictor and bots wrap it.
- The player is a capsule. A box sits `15 tan` higher on every grade.
- A spectator collides: a (-8,-8,-8)..(8,8,16) capsule under mask 0x800011
  (no playerclip, no bodies), stepping in the air because its
  `groundEntityNum` reads 0 (protocol doc, "Spectator").
- The ground trace runs origin ±0.25. A test that places a player exactly on
  a face lands allsolid and stuck. Place it 0.125 up.
- A brush hit reports the struck side's material (lump 3), not the brush's.
  A caulk brush's faces carry the plaster or rock a surface reads.
- No render soup collides. Model 0 clips through its brushes and lump 24
  (terrain partitions, patch facet grids). A patch's box is its subdivided
  grid grown by a unit, not its control points.
- Static props and 0x2080 kerb brushes clip bullets, blasts, missiles
  (clipmask 0x2802091 on all three) and items, never a moving player.
  `shot_trace`, `missile_trace` and `item_trace` see props, `box_trace` does
  not.
- A submodel's brushes, and the patches and terrain lump 27 gives it (bytes
  32..40, its run in lump 23), clip only while its entity is linked. Script
  `delete`, `notSolid` and `_gameobjects` unlink them. A world no script runs
  on applies the rule through `CollisionWorld::unlink_script_brushes`.
- A brush entity with no `*N` (any script `spawn` of one) links inline model
  0. It clips as a copy of the whole world where it stands, pushes like any
  brush model, goes out with `index` 0 and is clipped by client prediction
  (`CollisionWorld::set_world_copy`, movers doc 19-20). Brush bounds are the
  lump's grown a unit (`bsp::Model::clip_bounds`), before the link's own
  unit.
- A turned copy or submodel is traced in its own frame: the box's centre
  turned, not the origin, so a pitch shifts a player's capsule, and the box
  axial there, not in the world. A capsule meets the axial sides as its
  upright world box, `|turned sphere offset| + r` a side, and a non-axial
  side with the offset's y negated, so on a roll it is not upright.
- The turn takes `AngleVectors`' stored rounding (`x87::rotation_matrix`;
  `x87::angles_to_axis` for `AnglesToAxis`), the same in every engine and
  game module of the three servers, never float products. pmove's turns take
  the move world's `Arith` (`x87::angle_vectors_in`): the Windows cgames
  multiply by a float `pi / 180` and store `sr * sp` (movers doc 22.2.1.1). The servers' x87 runs at 64 bits, so an `f64` sum of
  the turn's triple products lands a float ulp off now and then; the turn
  falls back to `x87::F80` near a float midpoint (movers doc 22.2.1.2).
- A trace an entity's clip cuts short of the world's ends where `SV_Trace`
  puts it, off the unshifted points (`sv_trace_endpos`), not where
  `CM_BoxTrace` would (movers doc 21, 22).
- A fall onto a slope slides as far as its cmd split lets it: a cmd that
  starts within the ground trace's reach turns the fall into ground speed.
  An A/B over one replays the client's three cmds a frame, never one (movers
  doc 21, "The slide down the slope").
- 1.5b's and United Offensive's engines are an unoptimized gcc 3.2.3 build
  that stores every float variable, where 1.1d's keeps them on the stack.
  What stores:
  - A parked vehicle's wheels read the last bit of the terrain point clip
    (`coduo-vehicles.md` 12, the second shove).
  - Patches are built with cracks along other facet seams, which a round
    slips through.
  - The brush clip stores its distances (`bsp-ibsp59-format.md`, "Patch
    collision on 1.5 and UO"), and so do the patch capsule arm, the
    terrain capsule clip and the terrain position test, which read the
    UO-built planes and edge frames.
  - pmove's fall stores its gravity, its tail and the trace's end point, and
    `PM_ClipVelocity`, `VectorNormalize` and `PM_Friction` store theirs
    (`cod15-movement.md` 7).
  - A body's capsule sweep against another (`movetrace::stored`,
    `cod11-player-clip.md` 2.5).
  - A missile's arc and bounce (`Missile::kept`, combat doc 12.5).
  - The locational bone trace (`BoneTraceCtx::arith`, 3.1). Its hit point on
    a body keeps the stack (`combat::trace_point`).

  A 1.5 or UO server sets
  `CollisionWorld::set_arith(Arith::for_protocol(..))`; a replay world in a
  test sets it too. A 1.5 or UO body's bones for a trace or a tag link come
  from the engine's own unnormalized anim records and skeleton build
  (`PoseBuffer::stored_worlds`, combat doc 3.1.2),
  not the glam pose. A 1.1 body's come from 1.1d's
  (`PoseBuffer::kept_worlds`): off the glam pose a tag on two clips at near
  equal weights read 0.25 degrees off retail's (movers doc 15.8.1). A
  `dropItem` starts off its build's records on all three, at the entity's
  own origin, which a `setOrigin` earlier in the thread has moved (items doc
  14.1.1, 14.1.2). The client draws every CoD1 body, 1.5's and UO's too, off
  its records under the clients' one sampler (`Arith::Msvc`,
  `PoseBuffer::locals_from_kept`, 15.8.3), never the slerped blend. The
  client's world runs `Arith::for_client()` on every protocol: the Windows
  clients are one MSVC build that stores some of those and keeps the rest
  (8), so a client replay of a Linux capture corrects in the last bits. It
  sums each dot product in an order of its own per site and builds its own
  terrain records, edge list and edge frames (8.4, 8.5); a UO install's
  client sets `CollisionWorld::set_uo_client`, whose patch build and
  terrain capsule clip can part from 1.5's. Its terrain position test reads
  a triangle of no area as inside (8.5).
- A sweep, point or capsule, that meets a model-0 patch is clipped again in
  retail's BSP leaf order (`leafwalk.rs`). A patch clips only from a leaf on
  the path that lists it: mp_carentan's 69, 109, 283 and 284 are in no list
  and never clip; mp_railyard's 120 is missing from leaves its facets cross.
  A point tests its unpushed fraction against the trace's, so a brush or
  patch from an earlier leaf can keep it out (`bsp-ibsp59-format.md`, "The
  leaf walk"). The leaf order also decides:
  - a sweep whose contact nearly ties another (brushes a float step apart,
    terrain within its 1e-5 back-off of a brush or a partition, a submodel
    against the world);
  - a box stopped at fraction 0, a capsule stopped there on two contacts or
    starting all in solid;
  - a sweep stopped on terrain or a brush no leaf on its walk lists (out of
    the world, or a brush's pushed-out planes overreaching an unbevelled
    edge): it never clips.

  Leaf order names the surface a body standing on two floors steps on.
  Every trace stopped on a model-0 brush replays through the leaf walk;
  a test that skips the replay where a leaf lists the brush moves answers
  (`bsp-ibsp59-format.md`, "The leaf walk").
- A trace whose start is its end is a position test. Terrain reads
  `startsolid` only through `Terrain::position_test`.
- A push's candidate and spot tests are retail's box against brushes, not the
  capsule (`pusher_box_trace`, `box_position_test`). The candidate test is a
  whole trace that must name the pusher: a body in the world, or met first
  by another entity on the area walk, is passed through
  (`push::names_pusher`, movers doc 12). A sine mover never stalls: it
  crushes a player it cannot place (movers doc 21).
- A `Pmove` clips only clients linked in the area tree. A blocked push leaves
  its player out until his own next cmd, and a two-client gate on that orders
  the clients' packets by the capture's `w=` send stamps
  (`push_candidate_ab`).
- One spectator anywhere turns `StuckInClient` off on 1.1 only. 1.5's and
  UO's scans pass over him, so two players set down on one spot part at once
  there, in a `rand()` direction a gate replays from the glibc seed recovered
  off the capture (`Server::pin_stuck_rand`, player-clip doc 13.4).
- `setOrigin` and a teleport link at the unsnapped origin until the next cmd
  relinks.
- A corpse's pmove traces the standing box, 70 high, whatever its stance
  (`PlayerState::corpse`), while UO's vehicle overlap test ahead of it takes
  the stance's 30 or 50: a hull the test misses can still hold a prone
  corpse (`coduo-vehicles.md` 11.6.1).
- A brush model is traced at its live `r.currentAngles`, not its link's. A
  finished rotate leaves them truncated to 65536ths (60 reads 59.99634), so
  the clip turns by that, on all three servers (movers doc 22).
- A cmd's `Pmove` is one `movetrace::Pm`, handed to every chopped step's
  world (`MoveWorld::in_pmove`). 1.5's and UO's `PM_trace` drops bodies from
  its mask for the rest of the cmd once a trace starts in one, and its touch
  list is `ClientImpacts`' `"touch"` on both players, all three patches. Make
  one per cmd, never per step (cod11-player-clip.md 13).
- Wish speed multiplies the weapon's `moveSpeedScale` and the sight, back,
  strafe and lean scales: a plain carbine run is 224, sighted 89.7.
- Every mover's speed is `ps.speed` (`PlayerState::speed`): `g_speed` on 1.1,
  the client's `maxspeed` on 1.5 and UO, 400 for a spectator. A wire
  playerstate built by hand without `speed` predicts a body that never moves
  (cod15-movement.md, "ps.speed"). Gravity is `ps.gravity` likewise,
  `(int)g_gravity` on all three: one built without `gravity` never falls. A
  map load writes `g_gravity` back to 800, so a `+set` of it on retail's
  command line never sticks ("ps.gravity").

### Combat and items

- The spread, melee, recoil, anim picks, pickups, drops, bounces and
  `multi_wait` all step one glibc `rand()` the engine's challenges share,
  `srand`ed at every level load (map-cycle doc 4.8.1). A draw added or
  dropped anywhere moves every later one: a gate that stands on a draw
  pins it or names its seed (`test_seed_rng`, `with_seed`).
- A 1.1 shot, swing or throw starts at the truncated eye over the truncated
  origin. 1.5's and UO's start at the unsnapped origin's eye plus the walk
  bob, never truncated (`combat::muzzle_point_in`, combat doc 2.1).
- A rifle round that went through a player passes only him on its next leg,
  so on 1.1, 1.5 and UO it can wound or kill the player who fired it: two
  bodies in contact, one bullet, attacker and victim the same. Retail does
  it too; CoD2 and CoD4 spare the shooter. Run each leg's damage callback
  before the next leg is traced, or the round meets a player it already
  killed (combat doc 2.4, "A round and its own shooter").
- A static or script model clips a surface at a time, each culled by its
  stored bounds grown 0.001 (`xmodel-v14-format.md` 2.1). A flat surface's
  bounds have no thickness without the growth, and the slab test never
  enters a box whose two faces meet: a cage light's plate goes
  transparent (combat doc 2.7.2).
- `trap_SightTraceToEntity` (the `trigger_damage` walks) clips a brush
  with no `SURFACE_CLIP_EPSILON`: a round's end 1/16 short of a face
  misses. A patch is the other way round: an end up to 0.125 short of its
  face meets it. Test them with `collision::sight_meets_brush` and
  `PatchCollide::sight_point`, never a trace (combat doc 14.8.1, 14.8.4).
- 1.1 MP has no grenade cook; "cooking" in the code means held.
  `grenadeTimeLeft` is `fuseTime` at the pullback and 0 at the throw, and the
  fuse always runs in full from release. UO has a cook (see its section).
- A weapon file key matches in any case and takes its first value, an
  empty one leaving the default; numbers read through `atoi` and `atof`, so
  `40.0` is 40 in an int field (`xmodel::WeaponKeys`, combat doc 0.1).
- A weapon file's millisecond keys are stored truncated (`weapon::stored_ms`:
  1.8 is 1799) on all three Linux servers (`coduo-movement.md` 13). Never
  round one.
- The fuse rides the fire event's parm inside vcod only. The wire ring
  carries 0, as retail sends.
- The explode rides the missile's own entity (`eType` flips to 0), so an
  `eType == 4` filter drops the explode frame.
- A missile's ground snap is a locational trace like its move: a frag rests
  on a player's posed bones with his number as its ground. 1.5 and UO drop a
  resting missile whose ground is not the world once nothing is under it
  (`Missile::falls`, combat doc 12.6); 1.1 leaves it hanging.
- A player's head model and his helmet each carry a `bip01 head` box, and the
  trace scores both. The grafted skeleton keeps an attachment's second box on
  a merged bone as a box-only child (combat doc 3.6).
- A standing body's torso yaw stays where his spawn left it until he moves,
  fires or goes prone (16.4), so a hit-pose capture swings it first.
- The engine's hit-box walk clips each box to the fraction already found. A
  higher priority beats a nearer box only when its bone comes first
  (`bonetrace::bone_trace`'s `limit`, combat doc 3.1).
- The aim block's sight sway reads the last frame's `level.time`, the cmd's
  (15.1).
- A stock frag bounces off a live player: `fraggrenade_mp` has `damage 0`.
  The move trace scores his posed bones under `bulletPriorityMap` and
  reflects off the struck bone's face, not his link box (combat doc 12.4).
  1.1's ground snap then lifts it 1.5 onto his bones. 1.5's and UO's snap
  onto the world only (12.2), and UO's bounce off a body keeps a tenth
  (coduo-diff.md 21). Off a surface 1.1 keeps 0.75 along it and 0.3 off it;
  1.5 scales the whole reflection by 0.5 and UO by 0.4 (12.4).
- On 1.5 and UO a prone body keeps the bend its last airborne cmd sampled
  (cod15-movement.md 4). A gate that drops a prone body sends the net probe's
  16/16/18 ms cmds (`ProbeHold::framed`), or its wire body and every bone
  land a fraction of a unit off retail's. Keep it opt-in: forced on, the UO
  vehicle hit gates and 1.1's prone-rest gate fail.
- 1.5's and UO's `ClientSpawn` thinks on the client's last cmd, not 1.1's
  null one (`ClientSim::spawn_cmd`). A client holding prone lies down along
  the spawn point's yaw before the script turns him, and a spectator flies
  off the spot on his held keys (cod15-movement.md 4.2, "The spawn's
  lie-down"). The think runs twice in vcod, both through
  `ClientSim::spawn_think_on`: on a fresh sim in the `spawn` builtin, for the
  origin the spawning thread reads, and on the real sim in the frame's spawn
  pass. A playing client's `angles` then read (0, the think's view yaw, 0):
  0 on 1.1, the spot's yaw through `SHORT2ANGLE` (180 is -180) on 1.5 and UO
  (cod11-gametypes-re-bel.md 8.6).
- 1.1's legs idle off `viewHeightLerpTarget` and move off the effective
  stance, never `pm_flags` alone (player-model-anim-system.md, "How retail
  picks the movetype"). A test that sets `ps.stance` by hand idles standing;
  `PlayerState::settle_stance` sets the whole stance.
- A blast, the touch pass, the use key and `positionWouldTelefrag` walk
  `crate::area::AreaTree`, retail's entity area tree. Victim and touch order
  is link history, not entity order, and an entity no link put in the tree is
  invisible to all four. A client links through `GameHost::link_client`,
  everything else through `GameHost::link_entity`. An `origin` write on a
  non-client relinks it. A player `setOrigin`, spawn, death or turret release
  (`TeleportPlayer`) is an unlink then a link (combat doc 14.7).
- `positionWouldTelefrag` skips a client by `HostClient::pm_type`, which the
  tick's moves copy in. A playing `spawn` sets it to 0 in the call, as
  `ClientSpawn` does: read stale, two players spawned in one frame took one
  point and stood wedged in each other, and the bots' wedge `kill` sent them
  back together. At 60 bots on 1.1 `tdm` that was most of the suicides.
- Blast victims are measured per turn, after earlier callbacks ran. A client
  killed this frame keeps `takedamage` until its own end frame.
- `ClientEndFrame`'s dead arm (`pm_type` 6, no contents, off the wire) keys
  on `sessionstate` `dead`, not on health. A `suicide()` that stays
  `playing` keeps `pm_type` 0, and a test that kills through the vitals sets
  the session too (`ClientSim::session`, combat doc 5.1).
- `player_die` notifies the victim `death` with the attacker before the
  killed callback. UO's rank icon is destroyed on it (coduo-diff.md 22).
- A killed gunner keeps the turret until its own end-frame turn.
  `player_die` releases nothing.
- A gunner's placement writes `r.currentAngles` (the body's yaw, not the
  view's), which a trace poses him in until his next cmd. The weight step
  that lands his rows runs for every DObj before the entity pass, not in
  his own end frame, so a lower slot's round meets his last placement
  landed (`ClientSim::land_gunner_goals`, `cod11-turrets.md` 13.10).
- `setPlayerIgnoreRadiusDamage` is a level flag read only by the
  `radiusDamage` builtin.
- The body queue is eight entities at 64..71 with no timer. A corpse lives
  until its slot is reused.
- A temp entity takes its number from `G_Spawn`'s first-in-first-out free
  list like a script `spawn`, rides every snapshot, and is freed on the first
  entity pass more than 300 ms past its event (combat doc 14.7.3). Engine notifies raised in the entity pass (`movedone`) wake
  their waiters on the next frame's threads.
- A body's head is a random draw from `xmodelalias/head_*`, and the `a` and
  `b` heads' boxes differ. A gate that reads head cells pins it
  (`probe_turret`'s `probe_head`, `cod11-turrets.md` 13.6).
- A `clipOnly` weapon (the frag) has no reserve entry on the wire.
- A raise out of empty hands leaves the anim conditions on `weapons none`
  for the rest of its cmd; a raise out of a held weapon moves them at once
  (cod11-movers.md 15.8, "The weapon the selection reads"). On 1.5 and UO
  the legs and torso select ahead of `PM_Weapon`, so by the weapon the cmd
  started with either way (`AnimInputs::selects_by`, 15.8.2). A released frag
  throws on the cmd that takes `weaponDelay` to 0, not to 1 (combat doc
  1.14, "The throw's cmd").
- An item's `count` of 0 means unset. A drop writes -1 for empty.
- The drop ring is 1.1d's 32 slots evicting slot 0, but 1.5's and UO's
  `g_maxDroppedWeapons` slots evicting the drop farthest from the playing
  clients. 1.1's rule there frees the newest drop at the next one anywhere
  (`DropRing::claim`, coduo-diff.md 12.1).
- A swap's drop is a `Drop_Weapon` launch (one `rand()`) and then a
  placement. UO puts it on the item's spot only off a dropped item; off a
  placed one it goes on the floor under the player (`DropAt::Swap`).
- A `trigger_lookat` is never touched; it fires off `ClientEndFrame`'s aim
  trace. A `trigger_use` is never touched either (contents 0x200000); it
  fires off the use key's aim pick. A trigger-woken thread runs on the next
  frame's clock.
- A trigger's own `"trigger"` (touch, hurt, lookat, damage) goes through
  `G_RunFrame`'s queue, one per entity a round (`host.trigger_fires`, pushed
  through `GameHost::queue_trigger`, which refuses one past 0x100 for the
  caller to notify on the spot). What retail notifies on the spot (a touch,
  the use key, an item take, a mover's end, a blast's or a round's
  `"damage"` on an entity) goes in `host.engine_notifies`
  (`cod11-gsc-language.md`, "Engine notifies and the trigger queue").

### Script

- A BSP key reaches script only if it is in the entity field table or
  `radiant/keys.txt`. Anything else is dropped silently.
- A brush model's `.model` reads `""` (its `*N` key goes to `s.index`).
- `setTimerUp` has no `> 0` check, unlike the other three timers. `bel`
  starts with `setTimerUp(0)`.
- Threads due in one frame resume newest-queued first. `wait 0` resumes at
  once. A notify's waiters run after the notifier's step, in start order, and
  it reaches only the threads registered when it runs: a thread the notifier
  starts after it keeps its `endon` and its `waittill`.
- The script clock is not `level.time`. A thread due at a frame's
  `level.time` runs the frame after, so a `wait 1` from
  `Callback_StartGameType` at 0 wakes at 1050. Between frames the clock is
  the last frame's `level.time`; `Vm::set_time` starts it at a load. It is
  24-bit (`CLOCK_MASK`, wraps about 4.7 h into server uptime), and `wait`
  refuses a negative wait and one of 16777 s or more.
- A callback a cmd raises (damage, fall, `kill`) runs before the frame and
  reads the last frame's `getTime()`. Nothing on that path may advance
  `host.level_time_ms`.
- A thread's own `notify` doesn't fire its own `endon`.
- A runtime error ends its thread only at `developer 1`, `run_probe.sh`'s.
  vcod-server's default `developer 0` runs on past it as retail does (the
  failed instruction's results undefined, a conditional jump not taken) and
  still lists it in `script_aborts` (cod11-gsc-language.md, "Runtime errors
  below developer 1"). A gate replaying a probe capture that dies sets
  `developer 1`.
- After the bootstrap's first `wait` these are script errors
  (`GameHost::initializing`), even of a name already precached: `loadFx` of
  a new effect, `precacheModel`, `precacheShader`, `precacheString`,
  `precacheItem`, `precacheShellShock`. A test that precaches late fails
  there. So is `RegisterItem` of an item not yet registered (`giveWeapon`,
  `setWeaponSlotWeapon`, a script `spawn` of an item, a drop): a test that
  hands a player weapons by hand registers them first
  (`GameHost::precache_items_for_test`). Menus and icons may precache any
  time.
- Past that wait `setModel`, `attach`, `setViewModel`, `setShader`,
  `setText`, `label` and the objective icons only find a name already indexed
  (`Allocators::index_precached`). `statusicon`, `headicon` and `shellshock`
  never index one, so a test that sets one fills its configstring first.
- `attach` of a pair the entity already carries, or of a seventh model, is a
  script error, and its tag indexes nothing. A player's tags take their
  configstrings at his own end frame (`client_attachments`; object-model doc
  24). `addTestClient` runs the connect callback inside the call and the
  `begin` waiters after the caller's step (25).
- The weapon builtins queue `WeaponOp`s, and any pass may drain them (a
  vehicle round's callbacks drain every slot's). The playerstate's ammo is
  the queue's alone: `self spawn()` queues its emptying as
  `WeaponOp::TakeAll` and the spawn pass keeps `ps.ammo`. A reset of ammo
  outside the queue lands out of order with the loadout; a spawn came up with
  every weapon at 0 rounds (object-model doc 20).
- On 1.5 and UO every script thread runs before the frame's anim update, so a
  script `bulletTrace` poses bodies at the last frame's time
  (`GameHost::dobj_time_ms`). A UO spawn's `setModel` rebuilds the DObj in
  the thread, so its clips run a frame ahead (`ClientSim::dobj_ahead`,
  `cod11-turrets.md` 13.7). The two cancel until clips change.
- A thread due on the last frame's clock runs before the frame's anim update.
  A player bone it asks for keeps that pose, with every bone above it, for
  the rest of the frame (`GameHost::dobj_posed`, movers doc 15.9). Its `bulletTrace` and `radiusDamage` pose
  bodies at that clock too and fix every bone they pose for the frame, as a
  bone ask does (`GameHost::dobj_time_ms`, combat doc 3.6). A gate replaying
  a `--probe-uo-weapon direct` capture sends `ProbeHold::framed` cmds: on
  even ones `leanhit_ab`'s standing cells read 0.1 off. Where a `setOrigin`
  drop lands rides the exact cmd times, which `--probe-uo-weapon` and
  `--probe-vehicle` log as `CMDS` lines and `ProbeHold::times` replays.
- Every trace that poses a player, script or engine, builds his DObj through
  `GameHost::dobj_posed` (`combat::DobjStamps`). Each client packet (on
  retail the bots' pass as one) and `G_RunFrame` start a stamp. On 1.5 and
  UO each build eases the controls a step from the last build's, so a body
  nothing traces keeps its controls. The stamps hold the player's
  `r.currentAngles`, which his script `angles` field reads and writes:
  `setPlayerAngles` or a script write tilts the traced body by its pitch and
  roll until his next cmd (cod11-combat.md 3.7). A new trace that skips the
  stamps poses a body retail never built, at angles 0.

### Assets, rendering, sound

- A coarse xmodel LOD ships no `xmodelparts`: its vertex bone ids index LOD
  0's bones. A model past its last LOD distance is not drawn at all (xmodel
  doc, "LOD selection").
- xanim translation keys are offsets from the bind pose. Root `tag_origin`
  sits at the feet.
- A non-player entity rotates through `AnglesToAxis`: positive pitch is nose
  down.
- A control bone (`back_*`, `neck`, `head`, `pelvis`) turns about the model's
  axes, not its own; about its own Y the body leans sideways. The torso
  pitch, torso yaw and legs yaw swing after the view on both server and
  client, and `tag_origin`'s local tag turns the body by the legs' yaw off
  the view, so a test that poses a turned body must step it to settle
  (combat doc 16.3, 16.4).
- A player's clip plays at the rate its ground speed gives, starts at a phase
  off the clip it replaces or the level time, and blends 120-250 ms (30 into
  a fire anim, a script line's `blendtime` where it has one: 100 into the
  stock jump takeoffs, 50 into two landings; one of 0 or less plays as none,
  and takes a fire anim's 30 away) (`vcod_common::animclock`,
  movers doc 15, 15.8.2). Its clock runs on level time and the slot number,
  so a pose A/B replays cmds on retail's level times. The client runs the
  same clock on render time and measures the rate on the newest snapshot's
  time and `trBase`. Both pose through `playerpose::pose_player`: the torso
  and legs clips blend per bone as two tree nodes, weighted 1 and 0.01 under
  a torso anim.
- A 1.5 or UO server samples a clip at the engine's node time, a float
  stepped by 50 ms frames (`Layer::time`, `PoseInputs::node_time`), not its
  seconds (combat doc 3.1.4). A UO seat's leaves each
  step their own (`SeatRamp::leaf_times`) and stand still with their weights
  while their legs node is faded out (`SeatRamp::fade_held`). An MG42
  gunner's fire group takes its leaves' weighted mean
  (`set_sync_frequency`).
- A gunner's turret group is a node over row nodes (`skeleton::Blend`), each
  row normalized to its weight. On 1.5 and UO its rows and leaves carry their
  weights from frame to frame (`turretpose::GunnerTree`, turrets doc 13.9.4): a trace before the next end frame reads last
  frame's goals, a row or leaf just added at 0.001 times its goal, one just
  dropped at its old weight. A node any setter starts from 0 ramps from
  `0.001 * goal` (`Ramp::raised`), so a clip just set never reads 0.
- The 24/30/32 pt fonts span two or three atlas pages per glyph, named in the
  `.dat`. HUD colours are display values, scaled into the framebuffer by the
  material's gen (`colour_scale`) in the HUD pass.
- The scene target holds retail's framebuffer bytes: textures upload without
  sRGB decode and blends run in byte space. The overbright x2 lives only in
  the gamma pass's ramp, so a pass that draws a display value scales it by
  `identityLight` (0.5 full screen, 1 windowed) first. `vc_hdr 1` swaps the
  world's target for a float one that keeps the same units and is
  tonemapped back to bytes before the HUD (`crate::post`).
- Effect shaders live in `fxshaders/` in `pak5.pk3`. Some map paths have a
  leading slash.
- A level's gamestate prewarms its models, effects and their images
  (`prewarm_level` in `lib.rs`). A new thing the client draws or plays off
  an event goes in that list, or its first use stalls a frame.
- The asphalt sound alias suffix is `asphault`, and vcod uses that spelling
  on purpose.
- The probes' flat floor on mp_carentan (`probe_legs`, `probe_bump`,
  `probe_passthru`, z -151.875 at y -376) is the map's bottom brush, 145
  under the garden terrain. A view from there shows walls floating over sky:
  the town from below, not a culling bug.
- Portal walk: a portal's plane faces out of its owning cell. vcod adds
  over-marking passes in `common/src/vis.rs` for the mp_ship decks; what
  they cost is in bsp-ibsp59-format.md, "How the retail client draws the
  world".
- No cell lists a brush model's soups. `WorldVis` marks them by the model's
  bounds against the frustum, and the renderer keeps only those whose model
  a snapshot entity carries (movers doc, "The client").

## United Offensive 1.51

### UO wire

- A UO script model or turret carries its model in `xmodel`, not `index`
  (`G_DObjUpdate`). A brush model keeps its number in `index`.
- Protocol 22 sends an `eType` 12 entity (a vehicle) through a second
  netfield table behind a select bit after its number. A decoded
  `EntityState` keeps the main table's order whichever table carried it
  (`Cod1Wire::vehicle_field_slots`). Its `bits -100` fields are 16-bit
  angles held as f32 degrees; one equal to its base after quantizing is
  nudged a mantissa bit so a capture re-encodes.
- UO's `eType` 9..15 are its own (`flags::ET_VEHICLE_V22` and kin) and
  `ET_EVENTS` is 16: ask `Cod1Wire::event_of`, never `eType >= ET_EVENTS`.
- Its events, `eFlags`, `pm_flags` and means of death are mapped onto 1.1's
  at decode. The predictor's ring is too (`predict::from_wire`), or every own
  shot plays twice (`coduo-movement.md` 15).
- The configstring blocks and the fixed slots past 11 (UO's fog is 13, its
  start time 14) are `Cod1Wire::cs`, never the `CS_*` constants. The ammo and
  health items follow `Cod1Wire::max_weapons` weapon rows
  (`weapon_table::static_item`: 65..69, UO 129..133).
- UO's own events, its `EV_BULLET_HIT` and its projectile explodes keep their
  UO number under `EV_FOREIGN` (`EV_UO_*`). Its sprinting, winded and
  overheated `pm_flags` sit above bit 23 (`PMF_*_V22`), so a 1.1 handler
  never fires on one (`coduo-diff.md` 19).

### UO map cycle and script

- UO's `map` reads `<map>_<gametype>.cfg` before the load and runs it after:
  the file goes ahead of the console queue (`Server::exec_file`), so its
  `set`s miss the level's init. The gametype is the running one, not
  `cfg.gametype`, which already holds a latched `set` (coduo-diff.md 26).
- 1.1 and 1.5 refuse to compile a script naming a UO-only builtin, so a
  probe shared with them cannot log `getTurretHeat`; UO's measurements of
  such builtins go in a UO-only probe (`probe_turretheat`).

### Movement and weapons

- UO's sprint button is `buttons` 0x8 (`msg::BUTTON_SPRINT_V22`), sent to a
  UO server only.
- UO's `satchel` and `binocular` are slots 6 and 7 of their own. A weapon
  of slot 3..7 swaps only what sits in its slot, never the primary
  (`pickup::empty_slot_for`, coduo-diff.md 12.1).
- An LMG's sight flag is its bipod (`PlayerState::deployed`). Nothing else
  sets 0x20 on one, and the deploy writes the stance itself
  (`coduo-movement.md` 7).
- A bipod weapon (`lmg`, `spotter`) has no sight layer in the view weapon.
  `weapAnim` 0 with `pm_flags` 0x20 is its deployed rest
  (`lmgDeployedAnim`), and 19 and 20 its deploy and breakdown, stretched
  over `adsTransInTime` and `adsTransOutTime`. Read as plain idle, the gun
  sat at the hip between bursts with the button held
  (`coduo-movement.md` 7.1).
- A crouched `trigger_mount` reaches the client as hint 7 with value 0 (the
  server's own contents found it), so the predictor deploys it standing for a
  snapshot, as retail's would (11). The server's pmove point contents meet
  the mount triggers (`MoveWorld::with_boxes`); the client's never do. A
  replay of a capture with a script mount gives its `MoveWorld` the box
  (`moves_ab`'s `script_mounts`, 11.1).
- UO has a grenade cook, started only by the sight button's edge on a pulled
  grenade (`weapon::cook`, `coduo-movement.md` 12).
- UO's prone check traces water (mask 0x810031): a body can't start in it
  and a feet or chest sample on it misses. Water stays out of the world's
  brushes, so only a `MoveWorld` trace whose mask holds 0x20 meets it
  (`coduo-movement.md` 17.1).
- A UO rocket's splash peaks at 100 (the launchers' `explosionInnerDamage`,
  200 on 1.1 and 1.5): only the struck player dies. The direct hit runs
  `Damage_Falloff` over the distance flown and takes the contact as its
  point; only the blast rises 4 off the face (`coduo-diff.md` 21.1.1).

### Vehicles

- A seat's pmove moves nothing. The body is put at the seat tag in
  `ClientEndFrame`, so the predictor keeps the snapshot's origin. The view's
  12000 pitch clamp (16000 on foot) and the jeep passenger's arcs push
  `delta_angles` (`coduo-vehicles.md` 3).
- The server places the rider off the vehicle as posed before the frame's
  step, and the step reads the rider's last run cmd, not the last received
  (`coduo-vehicles.md` 11.4, 12).
- The cmds left in an exit's frame run linked and move nothing (`pm_type` 1
  until `G_RunClient`, 11.2) but stand the rider's legs up: 1.5's and UO's
  `PM_Footsteps` select a linked player's idle, airborne or not (14).
- An undriven vehicle thinks on its own turn in the entity pass, by number,
  the driven ones after it. A pushed vehicle moves the frame after the hit,
  and what is linked to it moves with it (12, "The think's turn").
- A vehicle's `eType` 12 and its sound blends' 9 are not 1.1's types. The
  server builds them with `game::wire::ET_RAW`, so the protocol map leaves
  the type alone and still maps the events.
- Vehicle clip brushes (contents 0x200) are in the collision world; only a
  vehicle's clipmask meets them.
- A vehicle's box sweeps clip brushes through retail's box arm
  (`clip_brush_box`): its leave fraction takes no epsilon. Q3's backed-off
  leave cleared mp_peaks' clip post where retail's probe struck it
  (`coduo-vehicles.md` 17.5).
- A vehicle's step reads its wheel tags off its current model, so
  `setModel` re-reads them (a jeep's wreck settles on its death model). The
  walk of the pool that keeps a resting vehicle stepping runs on each pass
  and sees a push made earlier in the think; read once a think, a wreck's
  duplicate stood on its BSP pose (`coduo-vehicles.md` 17.6).
- A vehicle's collmap clips as that vehicle's own model instance
  (`CollisionWorld::set_model_instance`; one inline model serves every
  vehicle of a kind), passed by its own traces as `Pusher::Copy(entity)`.
  Its brushes clip in lump order and a contact at fraction 0 ends them, so a
  later brush never reads a sweep all solid (`coduo-vehicles.md` 11.7).
- Its hull against rounds, missiles and blast probes is the xmodel's
  collision posed per bone (`vehicle::placed_models`), not the collmap. The
  server poses it with `Scr_Vehicle_Controller`'s controls only
  (`vehiclepose::apply_hull`): the steering wheel and front wheels stay at
  their bind there, unlike the drawn pose. A body's broad box is the fixed
  (-64,-64,-32)..(64,64,72), and a bone past what the trace already met never
  scores (`coduo-vehicles.md` 13, "The silhouette").

### Rendering and sound

- UO's impact tables spell their explode paths with backslashes. `Pk3Fs`
  reads `\` as `/`, as the engine's lookup does (coduo-diff.md 19.1,
  "Backslashed rows").
- A rider poses through the server's `Controllers::rider` and
  `playerpose::seat_inputs` on both sides, but the cgame scales the jeep's
  steer by 1/60 where the server takes 1/45: a drawn seat is
  `BodySeat::drawn` (`coduo-vehicles.md` 9, "Other riders").
- A sound blend entity (`eType` 9) is never drawn, so `step`'s entity
  positions never move its voice. `AudioSystem::set_sound_blends` places it
  on its vehicle every frame (coduo-diff.md 16).
- A stock lmg has no `fireSound`: its shots sound only through the fire
  loop, which arms on a player body's event alone. The own shots come off
  the prediction, so `play::events::game_event` must build them as
  `ET_PLAYER` with the mount and seat bits; with `eType` 0 the own MG was
  silent (coduo-diff.md 19.1, "MG fire loop").

### UO bots

- A bot sprints only along `Follower::straight_run`: level straights
  that turn under 25 degrees into each other, no jump, leap or risky edge.
  A straight under two grid steps, a jog to a parallel lane, is not judged:
  judged, it read as a 45 degree corner once 240 units ran before it.
  A sprint takes no weapon scale, so the graph's 190 is 304 there; a sharp
  turn or a drop at that pace was never proved. The one sprint decision is
  `Bot::is_sprint_leg`.
- `bas` breaches delete a base's walls, so a bot test on a `bas` map runs a
  second graph build.
- The move lets a standing body into mp_cassino's ledge patch where no
  body box fits in place, and laid down there it never rises again. Every
  way a standing bot goes down passes `Bot::no_rise` (`BotView::stand_room`
  clear or not): the stance keys and the LMG's prone deploy, which goes
  down through the sight button. Without it, the deploy held a bot prone
  on the ledge for 77 s.
- The graph is built without the vehicles, and a vehicle's move does not
  rebuild it. Once one holds still 20 ticks its nodes are blocked for the
  followers (`Server::park_vehicles`, `Follower::blocked`), and a bot
  hemmed in by them reads as stranded. A test that parks a vehicle by
  hand waits those ticks before the bots see it.
- A guard post on a node the guard's follower keeps off
  (`BotWorld::blocked_nodes`: under a parked hull, or in a burning one's
  reach) is neither dealt nor kept (`posts::assign`'s `covered`). Dealt
  one under a hull, the follower walked to the clear node nearest it and
  at the post from there into the hull, up to the 20 s a post goes
  unreached.
- A pen (`Follower::penned`) holds through a found plan that starts
  inside it, until the body passes a node outside it, a plan starts
  outside it, the blocked set changes or the goal holds (`Follower`'s
  `Pen`). Cleared by any found plan, it lasted only until an exit's dead
  edge ran out, short of the 10 s a stranded bot waits for its `kill`,
  and a rider let out in front of a parked tank's nose on mp_kharkov
  pressed the hull 51 s.
- A stranded bot gets into a vehicle in its press's reach whatever its
  rest after a ride and its objective (`Bot::way_out`). An exit lands
  where the engine finds room beside the hull, which can be a pocket the
  parked hull itself closes, and the rest kept the bot out of it: on
  mp_berlin a rider let out between a tank and the rubble at
  (-1143, 2872, 449) stood there to its `kill`, and one let out between
  two tanks in `sd`, whose one-life rounds send no `kill`, stood 167 s.
  A second try waits out the strand's ticks (`WAY_OUT_REST`), or a bot
  let out into the same pocket again never came to its `kill`. The wait
  counts stranded ticks only: a tank left rolling is read as a pen once
  it has parked, and counted from the exit the second ride came first.
  A ride that got the hull clear leaves two ticks of it: the first tick
  on foot still reads the old pen, and with none the bot got back in.
  The ride out roams and ends once the hull is `PROGRESS` off: a jeep's
  route to an objective its hull cannot reach ended in the pocket on
  mp_kharkov, and the bot got in and out of it on the spot every 12 s.
  Not inside a burning hull's reach: the wreck's nodes and the bot's own
  parked tank read as a pen for two ticks on mp_cassino, and the bot
  running from the wreck got back into the tank and died with it.
- The vehicle a bot walks to board stays in its `BotView::vehicles`
  past the 900 a pick reaches (`Server::bot_vehicle_views`), until
  another comes within the reach. Dropped at 900, a walk that set off
  away from it swapped the bot's goal with another spot every second.
- A roam's node takes the box of the hull's half length (`roam_node`,
  `HullSize::long`): one with the hard fit only ended routes in pockets
  and by the map's edge, where the next roam turned the hull round
  against the walls.
- A vehicle driver hunts a lost enemy's spot itself, never the vantage
  over it (`Bot::hunts_vantage`): the vantage is a walker's node 160 to
  480 across from the spot, and an enemy coming in and out of sight
  swung a driver's goal between him and it, past `RETARGET` each way.
- A hull passes its route's nodes from 110 (`PASS`), out of a body's
  64-unit `arrived`: a driver is at its goal when the drive route runs
  out, never by `arrived`. A rider's counters (`Rider`) carry across a
  seat change.
- A tank's yaw rate ramps: a turn in place keyed at speed brakes and
  swings its spin round first, so a stall window opened then reads an
  open turn as a wedge. `Bot::drive` judges it from where the hull
  stops, out of contact.
- In contact a wedged hull bounces, so its speed never settles: a stall
  window reopened while it rolls there never closed, and the turns sat to
  the contact back-off. A tank in contact is judged over its ticks of
  contact instead, whatever its keys, and the contact back-off counts from where
  the last back-off ended. The hull's clock runs on through a back-off
  that grinds; read whole, the next back-off came at once, never trying
  the turn. A turn blocked again after a
  back-off that made no ground in contact gets the driver out: backed
  off again, the riders sat to the 5 s of contact.
- A tank's turn in place starts past 50 degrees off its waypoint
  (`TURN_IN_PLACE`) and ends inside 30 (`TURN_IN_PLACE_END`). With one
  edge, a hull that coasted into a wall as its turn began sat on it: the
  wall bounced the nose back across, and the keys flipped between the
  turn and a drive into the wall every 10 to 20 ticks. The coast is
  not a brake to add: a tank with its throttle let go already slows at
  its full `accel` (the physics' `targets`), so no key stops it sooner.
- A tank driven into a face backs off steered, and its far end can
  swing into the walls beside it: the contact runs on through the
  back-off, and the next contact back-off, counted from its end, comes
  after the riders' 5 s exit. A straight back-off was measured and not
  kept. Every probe sweeps every think
  whichever way the hull moves, and a hull whose two passes strike faces
  on opposite corners keeps its committed pose under every key.
- A hull with no room for the box of its half length where it stands
  plans first with the nodes behind it within `LOOK_AHEAD` shut out
  (`plan_route`'s `behind`). Set off behind, it turned in place in
  mp_cassino's lane and on its raised road against the walls to the 5 s
  of contact. Backing to a waypoint behind,
  steered by the back, a look-ahead cut short at a bend, and braking into
  bends at speed were measured and not kept; the braking moved a seeded
  mp_cassino match into the roof dent fall. Measured
  again later, the braking, a brake on tight nodes ahead and a shut-out
  widened to 50 degrees off the nose cut no contact clocks.
- A hull whose probe strikes an underside (normal straight down) stands
  dead under every key: `collide` puts back the committed pose and
  velocity and pushes along the normal only. The fit's box (18 to 66
  over a node) does not reach what a pitched hull's probes reach, so
  mp_cassino's hill under a building's overhang holds tanks that leave
  their route for it. The suspension's wheel
  ray starts 100 over the wheel: a wheel under an overhang lower than
  that reads its top as ground, and the tilt it eases toward lifts that
  side's probes into the underside every think. Routes that refuse the
  edges where a tilted hull's probes strike from above cut no clocks:
  the hulls reached the hill off their route.
- A node with no room for the full half width costs `TIGHT_STEPS` to
  enter, so a route into a corridor of them takes the fewest: on
  mp_cassino's raised road, where no x has room for the hull, that is a
  diagonal into the corridor's mouth, and the hull entered at 45 degrees
  and ground there to the 5 s of contact. A further cost on a node with
  two or more such neighbours, `CORRIDOR_STEPS` (held), cut the road's
  clocks but no stalls and is not merged.
- A roam's drive route keeps to the nodes with room for the full half
  width as far as they go, and a route short of its goal ends where that
  room does (`plan_route`); a route that reaches its goal is unchanged.
  Searching the roomy nodes first for every goal cut more clocks but
  doubled the worst drive-plan tick on mp_kharkov, and cutting a roam
  short instead left it ending within `PASS` and planning again each tick,
  the hull sitting still. mp_cassino's lane from (3024, -719) to (2736,
  -429) has room for the hard fit only, a wall on one side and a parapet
  on the other: hulls sent down it on a roam or toward a spot past it
  struck at its first bend, by (2850, -550), and the next goal behind
  turned them round between the walls to the 5 s of contact.
- UO's friendly fire is on in every stock gametype: UO's `default_mp.cfg`
  sets `scr_friendlyfire 1`, and `_teams.gsc`'s `"0"` applies only to an
  empty cvar (coduo-vehicles.md 13.10). A tank's shell takes the teammates
  within its splash with the enemy, so a driver holds the gun while one
  stands within the splash of the shell's path, not only round its end
  (`Server::friend_in_shell_splash`): a shell grazing a slope a degree
  lower than the traced line burst 185 units out on mp_berlin, by a
  teammate the line passed over.
- A tank driver sees from the chase camera, and the shell leaves the
  muzzle, lower and ahead of it: a clear view of an enemy is no clear line
  for the shell. A driver fires at a hull when the shell's path meets it
  (`ArmorView::shell_on`) and at an enemy on foot when the path strikes
  him or the blast could hurt him (`SeatView::shell_on`). On the gun's yaw
  alone, a fifth of the shells at enemies on foot burst on the world short
  of the splash. The distance alone is no test either: a shell into the
  low wall he looks over bursts within the splash and takes nothing off
  him, so the burst needs a line to him (`combat::can_damage`).
- A turret's yaw (`angles2[1]`) and its gunner's (`origin2[1]`) are kept in
  the hull's own frame (coduo-vehicles.md 2). Added to the hull's yaw they
  give the gun's world yaw on level ground only: on a hull tilted 20 degrees
  the sum is 4 to 5 degrees off, past what a bot fires at (`LAID_DEG`), and
  a driver sat silent with his shell's line on an enemy tank. Turn the gun
  out of the hull's frame (`Physics::world_yaw`).
- A tank's driver holds for a shot at enemies on one clock
  (`Rider::silent`), however many the gun goes after in it, and only a shell
  that leaves starts it again. A clock a target began again with each change
  of target, and a teammate in the line or a trigger held while the gun
  reloads (`SeatView::loaded`) counted on none. Once the hull has moved, a line on an enemy starts a new
  hold, or he drives past enemies he could shell. With a `bas` base in shot
  the driver's goal is where he stands, so the end of a hold there got him
  out of the tank: the gun goes to the base instead. The base counts on a
  clock of its own (`Rider::base_silent`), or the time spent on it is taken
  from the next enemy and the driver gets out in front of him.
  Stock `tank_capture_think` holds the other side's tank 15 s for its new
  driver, and that silence is right.
- A launcher's hip cone barely closes on the move: UO's bazooka adds 2.3
  a second for the keys and decays by 2.5, and drawing it opens the cone to
  its 12 degrees. Level ground meets that edge inside the rocket's splash,
  so a bot that walked until the cone was clear walked up to the tank
  without a shot. Whether to stand for a rocket is read off the settled
  cone (`ArmorView::rest_clear`), whether to fire off the cone as it is
  (`ArmorView::muzzle_clear`). Nothing ends the stand but the shot, so the
  bot takes it only with no teammate in the rocket's line.

## CoD2 1.3

### CoD2 wire and netcode

- The server builds its entities in CoD2's numbers as it builds them
  (`HostProfile::entities`, `cod2_wire::COD2_ENTITY_NUMBERS`: types,
  `eFlags`, `trType`s, ring events), held in vcod's `EntityState` over 118's
  table (`Cod2Wire::as_cod1_shim`, identity maps) until the engine takes
  `EntityState2`. `cod2_wire::to_cod2_entity` only copies, so a CoD2 builder
  that writes a 1.1 number sends it as is (cod2-protocol.md 15.9).
- Voice packets carry the qport, and retail's `SV_VoicePacket` reads it as
  a signed short: a client on qport 0x8000 or more is never heard. A probe
  or client that talks keeps its qport below that, and two clients of one
  process need two qports (cod2-voice.md 3, 6).
- Inline: `cod2-protocol.md` 4.4 (a primed client's first cmd is its
  last thought), 15.6 (empty clip names number the weapon slots), 15.7 (a
  dropped spectator's slot and the restart's waiters), 17.5 (download
  names), 18.2 (the client keeps sending through an outage),
  18.4 (the net line's ease); `cod2-killcam.md` 1.1 (the skip key).

### CoD2 map cycle

- A `fast_restart` (every script `map_restart`) restarts in place whatever
  `g_gametype` reads: the running script runs again under the new value.
  Only `sv_maxclients`' modified bit spawns: any write that moved it since
  the last spawn, set back or not, the spawn's own raise to the clients
  included. A test that wants the new
  gametype's script runs `map_restart` or `map`. `cfg.gametype` is the
  running script; serverinfo and `getinfo` read the dvar
  (`cod2-protocol.md` 15.4.1.3).
- `EngineCore::clients` follows the live `sv_maxclients`: a spawn lifts
  the dvar to the highest slot in use and resizes; between spawns the
  slots past it (a script's `setCvar`, an in-place restart's latch) wait
  in `Cod2Game::past_maxclients`, outside every engine loop. Index a slot
  through `clients.len()`, never `cfg.max_clients` from startup (15.4.1.3,
  15.4.1.4).
- Configstrings 0, 1 and the dvar mirror change only at the next frame's
  head, and only when a write changed a dvar with bit 4 (or a script's
  mark), 8, or a mirrored one (`Cvars::take_modified_flags`); `getstatus`,
  `serverinfo` and `systeminfo` read the live dvars. A test that writes a
  dvar ticks a frame before reading configstring 0. A load clears a
  script's `setCvar(.., true)` mark only on dvars sorted at or past
  `sv_cheats` (`cod2-protocol.md` 15.4.1.5). A fresh `makeCvarServerInfo`
  dvar reaches the mirror only with the next mirrored write, and then in
  the block's first empty slot, not its sorted place: mid-level the block
  is not sorted, only a spawn sorts it.

### CoD2 movement and collision

- Inline: `cod2-movement.md` 7 (`0.2f32`), 10 (stance and eye), 11 (the
  ladder), 17.2 (the captures fixed).

### CoD2 combat and items

- A weapon file key takes its first value: appending `\key\value` to a
  stock file whose key is already there, empty, changes nothing
  (`weapon::parse`).
- A script model clips a surface at a time under its stored bounds, as on
  CoD1: a clip of every triangle at once stops a round short of retail
  (`cod2-combat.md` 2.4.2).
- Inline: `cod2-combat.md` 6.3 (the client ignores `a`), 9.1 to 9.5 (the
  weapon replay's numbering, damage directions, a blow on a dead body, the
  gunner's angles in `f32`, round starts, the stumble blend, a resting
  frag, the hit pose); `cod2-turrets.md` 11 (a round on a body);
  `cod2-player-anims.md` 1 (indexing the models).

### CoD2 script

- A dvar registered with a domain (`COD2_DVARS`, `cod2::oob`'s
  `SV_INIT_DOMAINS`) refuses a `set` off it with only a log line: a test
  that wants `g_maxDroppedWeapons 0` gets the value it had. Set it before
  the load, where the registration clamps it (`cod2-combat.md` 6.3.1.1),
  with two exceptions. A cheat-flagged one (`jump_*`, `player_*`, `bg_*`,
  `g_friendlyfireDist`, `g_mantleBlockTimeBuffer`) resets to its default
  there while `sv_cheats` is 0, even on its domain. `timescale` and
  `dedicated` are registered in `Cod2Server::new`, before the command line,
  so they refuse it. A value it takes reads back rendered: `07` reads `7`,
  `7.50` reads `7.5`, a bool's `5` reads `1` (`cod2-protocol.md` 15.4.1,
  15.4.1.1).
- The console's `set` (`exec("set ...")`, rcon) is not the script's: it
  refuses read-only, write-protected and, with `sv_cheats` 0, cheat dvars,
  and `sv_maxclients` and `g_gametype` wait for the next load (`set
  g_gametype sd` reads the old value until a `map_restart`, `map` or
  `fast_restart`). A test that wants a value now calls `set_cvar`
  (`cod2-protocol.md` 15.4.1.2).
- `cod2-efx.md` 6.6 (script effects on the server: the `_union.scale`
  word) sits between script and rendering.

### CoD2 assets, rendering, sound

- A player's muzzle flash is not `CG_FireWeapon`'s: it only sets a flag,
  and `CG_AddPlayerWeapon` plays it on the gun's `tag_flash` at the next
  draw (the view weapon's for the playerstate's events). The view
  weapon's tags exist only once the gun is placed, after the view
  effects, so `cod2_client` spawns the view's flash and brass in its
  `view` step, not with the other effects (cod2-efx.md 6.8).

### CoD2 bots

- A CoD2 bot's jump at a `MANTLE_OVER` wall is a mantle past the top, as
  on CoD4 ([CoD4 bots](#cod4-bots)), and the graph's jump edges cannot say
  so: 644 of the 13,316 up more than a step, on 14 of the 15 stock maps,
  carry the body over (`mantle_walk` along each). `BotWorld::climbing`
  tells the follower of the climb, so it plans again from behind the wall
  (`Follower::carried_over`). Without it a bot on mp_burgundy climbed the
  wall at (-188, 2304, 40) to and fro for its top, 13 s in `tdm`. A goal on
  such a top still sends it to and fro: the next plan takes the jump edge up
  the wall's back. Avoiding the edge there (`Follower::avoid_edge`) left 154
  of 161 loops over the 644 edges, avoiding every jump edge onto the top 131.
- The jump key of a CoD2 mantle edge goes down in the air only before the
  edge's climb (`Cod2Bots::cmd`, `Follower::mantle_climbed`). The climb
  over lets a body down in the air past the edge's node; it turns back for
  the node there, and pmove offers it the wall's back. Pressed from the
  ground alone, 23 of mp_rhine's 918 mantle edges were never climbed: pmove
  offers those only to a body in the air. It stays up while the bot's keys
  are off the path (`Bot::keys_off`) or a frag is up: on mp_toujane a bot in
  a fight held the back key under the ledge at (1539, 1696, 66), climbed it
  and came off backwards six times in 5 s.
- The walk rules (`Cod2Walk`) are under [Bots](#bots) in All games.

## CoD4 1.7

### CoD4 wire and netcode

- Configstrings 0, 1 and the dvar mirror change only at the next frame's
  head, and only when a write changed a dvar with bit 4 (or a script's
  `setDvar(.., true)` mark), 8, or a mirrored one
  (`Cvars::take_modified_flags`); `getstatus`, `serverinfo` and
  `systeminfo` read the live dvars. `set_cvar` no longer rewrites them: a
  test that sets a dvar ticks a frame before reading configstring 0. A
  fresh `makeDvarServerInfo` dvar reaches the mirror only with the next
  mirrored write (`cod4-handshake.md` 2.1), and then in the block's first
  empty slot: mid-level the block is not sorted, only a spawn sorts it. A
  mirrored value that is a constant configstring's text skips the block
. The engine mirrors 90 dvars; `scr_*` and `ui_*` are there only
  once a script makes them, so a probe level's slots differ from
  the stock `war`'s.
- A gamestate keeps the old level's snapshots in `Client::snapshots`
  until the new level's come. Read the level through
  `Cod4Session::level_snapshot`, as the cmd clock, the cmd and `spawn()`
  do: a clock off the old level's newest snapshot stopped the cmds that
  take a primed client into the world, and a test reading
  `snapshots.last()` for a spawn on the new level passed on the old
  level's body (`cod4-netfields.md` 14.3.2).
- A CoD4 cmd's stamp is not unique: the client makes one each frame,
  stamped 0 until the level's first snapshot and again at the clock's
  hold or cap, and the server thinks the first of a stamp only. Its
  `last_cmd_time` is the old level's until the new level's first move
  takes the client into the world with that move's first cmd
  (`cod4-netfields.md` 14.3.3). Prediction skips a cmd at or before the
  predicted `commandTime`, not the snapshot's. Frames that make no cmd
  send no move, so the server's delta base stands still. On a map of
  90 or more entities the snapshots then push that base out of the
  client's parse rings, and the client refuses them
  (`cod4-map-sweep.md` 7).
- Inline: `cod4-handshake.md` 9 (the kick string's format);
  `cod4-netfields.md` 12 (the watched view takes the entity's angles);
  `cod4-client-view.md` 2 (the camera's pitch limit) and 17 (the gun hangs
  on `ps.viewangles`, not on the swaying view); `cod4-demos.md` 1
  (which demo player opens).

### CoD4 map cycle

- A CoD4 bot never writes a message, so the commands it reads must be marked
  sent (`reliable_sent`) as well as acknowledged. 1.7's
  `SV_AddServerCommand` squashes only unsent ones; a squash of one already
  read moved the next level's team menu under the acknowledge, so no bot
  played past a map change.
- The console's `set` of `g_gametype` and `sv_maxclients` waits for the
  next spawn, `fast_restart` included. A test that wants a value now calls
  `set_cvar`; one that runs a line which `exec`s calls `run_line`, not
  `exec`, which leaves the file's lines in `EngineCore::inserted`
  (`cod4-handshake.md` 14.5).
- A `fast_restart` keeps the registered weapons (`Carry::cod4_weapons`)
  as it keeps the configstrings. A restart that registers them again from
  `defaultweapon_mp` sends 2258 and 2314 to every client; retail sends
  neither (`cod4-handshake.md` 2.1.3).

### CoD4 movement and collision

- Inline: `cod4-gsc.md` 9 and 9.4 (the use key, the linked player's frame,
  `linkTo` on a tag).
- Every point 1.7's server rebuilds off a trace (the script traces, a
  round's leg, the melee, a missile's step and floor snap, the gunner's
  z, `StopFollowing`) is `start + (end - start) fraction` kept and rounded
  once: `x87::lerp_stored`. glam's `lerp` rounds `start (1 - f) + end f`
  in floats and parted from retail on 218 of the bullet take's 400 points
  (`cod4-collision.md` 3.4.1).
- 1.7's position test, the server's and the client's, passes a brush the
  box only touches (`cod4-collision.md` 3.3). A test that looks for free
  room with `ClipMap::trace(p, p, ..)` takes a box flush with a wall as
  room, and the box is the trace's capsule: its radius is the lesser of
  the x and z halves, so a 72 by 72 by 56 box tests a 56-unit cube.
  `part_edges`' step search took mp_crash's doorway threshold that way,
  and the cylinder props dropped there at 45 degrees came to rest sunk 3
  to 7.5 units into it. Retail sinks them the same: the cylinder
  collider gives no contact when the side line falls off the face, and
  the sweep holds the body (`cod4-gsc.md` 3.6.10). The search grows the
  box by 0.125.
- A ragdoll's joints are built in the model's base pose under the
  corpse's entity, before the bodies are placed at the snapshot, so their
  limits are the base pose's; and the build's 15-times friction never
  reaches a step, state 4's update resets it first: kept for the first
  step, it puts the bodies 60 times further off retail's capture
  (`cod4-player-anims.md` 10.7). Built at the origin, the first step
  lands 13 times further off.
- The bones a ragdoll does not set take the death anim's locals of the
  frame under the ragdoll's, and the anim plays on after the build: feed
  the corpse's pose every frame. Fed only until the slot simulated, a
  foot was drawn 27 degrees off retail's once the anim ended
  (`cod4-player-anims.md` 10.7.2).
- A trace's owner tests read the engine's `r.ownerNum` (missiles,
  turrets, a player in a vehicle), never a script's `ent.owner`: 1.7 has
  no such field, and a script model is passed as the pass entity alone.
  `bulletTrace` (`SV_Trace`) also passes what shares the pass entity's
  owner, a thrower's other grenade; `bulletTracePassed` and
  `sightTracePassed` (`SV_TracePassed`) do not (`cod4-collision.md`
  3.4.1.3). A model-less script model is a point, not its ±1 link box,
  and the passed traces' sight kernel stops every line aimed at it within
  1, short of it or past: its backoff is a length, the trace's a fraction
  (`cod4-collision.md` 3.4.1.6). They meet a client's body through the
  same kernel: a line aimed at its capsule blocks within 1 of its box
  (`cod4-collision.md` 3.4.1.7). A static model's contact takes its surface's contents, not the world
  trace's; the bullet take compares them (`cod4-collision.md` 3.4.1,
  3.4.1.2).

### CoD4 combat and items

- Cmds are thought on arrival, so a hit lands between the victim's cmds of a
  frame as the two clients' packets arrived. A gate replaying two retail
  captures sends each frame's packets in the order retail got them
  (`cod4::capture_ab`); a fixed order read as damage applied a frame late
  (cod4-combat.md 15). Two probes' sends can tie to the ms: the pair's
  `ties` names retail's order off its snapshots (cod4-gsc.md 9.1.1).
- A killcam's archived playerstate is coded against a raw keyframe, one
  every `sv_fps + 1` frames counted from the first `SV_Frame`: the spawn
  frames archive nothing. Coding every frame once, or counting the spawn
  frames, reads a negative angle a short nearer zero (cod4-combat.md 7.2).
- 1.7 snaps with `(int)` casts, which give +0 where Rust's `trunc` gives
  -0, and a -100 angle field sends -0 as the smallest float: snap with
  `as i32 as f32` (cod4-gsc.md 9.1.1).
- The end frame's swing reads the `MOVETYPE` the frame's cmds wrote, as on
  CoD2: call `PlayerBody::script_movetype` ahead of `animate`. Without it
  a strafe's legs swing a frame late and the head reads 0.05 units off
  (cod4-player-anims.md 8.1).
- An entity no client sees still takes a number: the battlechatter's
  `playSoundToTeam` on `begin_firing` spawns a temp entity no snapshot
  carries, and the claymore it speaks for lands one number up
  (cod4-combat.md 10.2.2).
- An entity the touch pass or the use key takes goes through `free_next`,
  not `free_entity`: `engine_notifies` reach only live entities, so an item
  freed in the pass drops its own `touch` and `trigger` (cod4-combat.md
  6.2.1).
- A blast walks 1.7's world sector tree, whose lists ascend by number, but
  a probe that logs each victim from its own `waittill` thread prints them
  newest notify first. Read a take's `damage` lines in reverse before
  pinning a walk order (cod4-collision.md 3.4.1.5.1).
- A `fast_restart` (every script `map_restart`) keeps 1.7's sector tree,
  its static models where the last round's push-downs left them; only
  `SV_SpawnServer` builds a fresh one. `Cod4Level::take_carry(true)` hands
  it on, and round 2's blast order depends on it (cod4-collision.md
  3.4.1.5.1.1).
- A dead player's end frame still runs `BG_PlayerAnimation` with his
  death anim, so the next spawn starts the idle at 0. A clone's copied
  clips miss the step of its first frame (its DObj is built after the
  step pass): hold them a frame. Either slip moves a fresh corpse's hit
  boxes by up to a unit in its first frames (cod4-collision.md 3.4.1.8.2).
- A corpse's drag sums `base + forward x + left y` on the x87 stack and
  stores once, the left's x unstored (`CorpseWorld::drag`). Storing after
  the forward term, as CoD2's `drag_stored` does, put a dragged clone up
  to 2 ulps off retail's origin (cod4-collision.md 3.4.1.8.2.2).
- Inline: `cod4-combat.md` 3.2 (the eye and gun angle bytes), 5 (the
  corpse's bit, `suicide`, the end-frame draw), 6.2 and 6.2.1 (1.7 takes a
  dropped weapon in the next frame's touch pass, falling or at rest, within
  36 across and 18 below to 88 above the origin), 7.1 (the last-cmd word),
  10.2, 10.2.1, 10.2.2, 10.3, 10.8, 10.10 (missiles, sticky grenades and
  claymores, the burst,
  flash and concussion, `radiusDamage`), 13 and 13.1 (rounds on script entities), 14 (entity
  numbers).

### CoD4 script

- A level load puts every cheat protected dvar of `game::cod4::dvars`
  (`jump_*`, `player_*`, `bg_*`, `perk_*`) back to its default while
  `sv_cheats` is 0, a `--set` before the load too, and a write off the
  dvar's domain is refused with only a log line. A test sets one with
  `set_cvar` after the load, or sets `sv_cheats` 1 first
  (`cod4-handshake.md` 14.5).
- `CountPlayers`' shared `level.players` array is under
  [Script host and VM](#script-host-and-vm).
- `G_ClientDoPerFrameNotifies`' waiters (`weapon_change`, the firing,
  night vision and sprint pairs) run in the same `G_RunFrame`'s last
  thread pass, after the entity pass. Left for the next frame's pass, the
  night vision take's prints read 50 ms past retail's (`cod4-combat.md`
  10.2.3.1).
- Inline: `cod4-gsc.md` 3.1, 3.2, 3.4 (`ET_FX` fields, hardpoint models,
  `linkTo`), 8 (brush entities on the running level), 10 (`level.players`
  string keys).

### CoD4 HUD

- Inline: `cod4-hud.md` 5 (hudelem bars), 7.1 (chat scrolling), 12 (script
  menus and the qport), 15.2 (action slots), 15.8 (the minimap after a
  rotation), 16.4 (death icons), 20 (the cursor hint's font), 23 (bars, the
  board's menu, the top bar); `cod4-front-end.md` 10.2 (`LEFT` and
  `RIGHT`).

### CoD4 assets, rendering, sound

- A CoD4 player's control bones turn in `tag_origin`'s frame, not the
  model's as CoD1's do (`vcod_cod4::skel::player_mats`, both the server's
  hit poses and the client's drawn bodies). `PoseBuffer::bone_worlds` of a
  CoD4 body still holds CoD1's turn: a body strafing 45 degrees has its
  head 5 units off (cod4-player-anims.md 8).
- `iw3mp.exe`'s x87 runs at double precision, not Direct3D's single: it
  creates its device with `D3DCREATE_FPU_PRESERVE` over the CRT's `_PC_53`
  (cod4-player-anims.md 11). A port of the client's arithmetic keeps
  doubles between the binary's stores; its stores are not the server's.
- A trace the client runs (the physics worlds' after-frame sweep, the
  ragdolls) goes through `ClipMap::trace_client`: `iw3mp.exe`'s brush,
  triangle, edge, corner, border and cull kernels store values
  `cod4_lnxded`'s keep, and the server's trace put a swept body a z ulp
  off retail's (cod4-collision.md 2, 3).
- 1.7's position test of a cube in a triangle meets the point nearest
  `2 v0 - p`, not `p`, on the client (0x4f0b70) and the server (0x81156c1)
  alike (cod4-collision.md 3.1). It is retail's arithmetic, kept on
  purpose; `pos4`'s vectors fail on the textbook closest point.
- `tools/re/x87emu.py` defaults to the client's 53 bits: a `cod4_lnxded`
  kernel run there answers as an `f64` port does, not as the server, and
  vectors taken so pass a port that parts from the server. Run the server
  at `prec=64`; its vector scripts keep the 53-bit answer beside it where
  the two part (cod4-collision.md 3, 3.1).
- A live body the view cannot reach is stepped, not posed
  (`Cod4Players::posed_where`, cod4-client-perf.md 51): it has no tags
  or head until `Cod4Players::finish` or `head` poses it. A new reader
  of `Cod4Players::tags`, `heads` or the client's `weapon_tags` finishes
  the bodies it reads first, as `sound_and_fx`, `effects_frame` and
  `names_frame` do.
- The sun's colour (`sunDiffuse`, `sunSpecular`) is `GfxWorld::sunLight`'s,
  not the comworld primary light's. The primary light is 1.2 to 1.7 times
  brighter, and the film's light tint widens the gap: sunlit bodies and
  walls drew too bright (cod4-world.md 9.6.1). The direction agrees.
- Inline: `cod4-player-anims.md` 8 and 9 (aim and lean, the corpse's
  models); `cod4-world.md` 9.4, 9.7, 9.9 (lighteners, reflection probes,
  the cell walk); `cod4-effects.md` 2; `cod4-client-perf.md` 18, 20, 23
  (hidden parts, configstring 1, the resident set).

### CoD4 bots

- A CoD4 nav graph clips the brush entities standing once the level has run a
  frame (`nav::cod4::BrushedClip`), and its cache key carries their set. A
  level on the same map keeps the world and graph only while that set reads
  the same after its first frame: another gametype rebuilds them. A test's
  `bot_world(.., Vec::new())` and `nav_build` clip the clip map alone.
- The graph floods on into each stock objective trigger (`koth` radio,
  `dom` flag, bomb zones, `sab` bomb) its spawns' flood left without a
  node (`World::nav_goals`, `NavGraph::flood_goals`); `link_pockets`
  joins that floor and `walk_into` walks its way out back in. mp_bloc's
  radio room opens only by a door off every lattice line, and without it
  the stand fell outside the room's wall.
- A jump edge adds 64 to a plan (`BotWorld::JUMP_COST`): at 0, `dom` and
  `koth` bots stalled on runs of jump edges they jumped from rest and
  fell back from.
- Jump edges stay as CoD1's walks prove them. Walked again under 1.7's
  pmove and dropped where it missed, the spawns stayed joined, but bots
  stalled by the dropped edges: 276 to 920 stalled bot-ticks over the
  census.
- A CoD4 cmd's move keys go out whole (`to_cmd4`, the wire's sign), so keys
  the brain mixes off its view run a multiple of 45 degrees from it.
  Sent as signs, (127, -30) ran bots 32 degrees off their path and off
  mp_overgrown's slope, 105 stalled bot-ticks in one match. Keying the
  walk's turned views whole was measured and held, because the census's
  stalls rose. Measured one look at a time over the census (360 matches),
  the recall look and every hand-back keyed whole cut stalled bot-ticks
  (195 to 35 and to 39 alone, to 52 together as kept) with no measure
  worse match by match. The careful walk in raised them to 354 and leaned
  worse on deaths over kills (29 better, 49 worse matches against the
  narrow-footing fix alone), and every
  `walk_turn` keyed whole, corners included, to 440: those two stay
  fractional.
- 1.7's `kill` wants `sv_cheats`, so a CoD4 bot held in a crease leaves
  through the team menu (`BotWorld::respawn`): `spectator`, then its team
  once the level has it spectating. The stock menu thread waits on one
  `menuresponse` at a time, and a second `mr` in the same frame is lost.
  After a yell of the bot's own these answers wait (All games, "Bots"),
  40 frames here. A bot that comes free or dies meanwhile no longer
  leaves (`Cod4Bots::take_rejoins`).
  A dry bot's `kill` still goes out and is refused. mp_strike's crease at
  (-1763.1, -905.7, 22.0) holds a body on retail too. Each such respawn
  adds a suicide.
- A CoD4 bot on a mantle edge runs at the probe's landing until it stands
  within `MANTLE_LANDED` of it, flat, and up within `STEPSIZE` of its
  height (`mantle_landed`). Under a thin lip the foot is already near
  flat: on mp_carentan's wall at (1071, 155, 27..68) a flat test alone
  sent a bot at the foot at the node over its head, not into the face.
  The height test moves 1014 of the census's 1260 matches.
- A CoD4 bot's jump at a `MANTLE_OVER` wall is a mantle, and whether it
  ends on the top or on the floor behind turns on a few units along the
  wall: mp_bloc's at (2212, -6672, 35) alternates every 20 or so. The
  graph's jump edges onto such a top cannot say which; a climb that left
  the body past the top and under it plans again from there
  (`Follower::carried_over`).
- A CoD4 bot held at rest in the air jumps when pmove offers a mantle
  (`BotView::climb_offered`, the mantle hint). mp_citystreets' curb pin
  at (4735.4, 612.6, -3.6) holds a body under every move key, on retail
  too, and lets it go only up the mantle north of it. Its
  `groundEntityNum` reads 1023, `ENTITYNUM_NONE`: the body is off the
  ground.
- A CoD4 sprint runs on after its key comes up and ends on a fresh press
  (`cod4-pmove.md` 11.1), so `bots::cod4::sprint_key` holds the key to
  start one, lets it up while it runs and presses it to end it. Held
  through, as UO's key is, it ends no sprint at the run's tail or on
  sight of an enemy. The ask holds only with the forward key alone: keys
  go whole, so a strafe beside it runs at full. The decision is UO's
  (`Bot::is_sprint_leg`, `BotView::breath`); a gun lowered for the
  sprint reads busy for its `sprintOutTime` (`gun_busy`), so the trigger
  waits for it.
- The walk rules (`Cod4Walk`, `VC_NAV_COD4`) are under [Bots](#bots) in
  All games.

### CoD4 tests

- The live tests' clock, `run_held` and memory: `docs/dev/testing.md`, "CoD4
  live tests".
- `tools/run_probe_cod4_gsc.sh` installs the probe as `war.gsc`, so no
  `_gameobjects` pass runs and every `script_gameobjectname` entity (the
  S&D bomb objectives among them) stands. A test replaying such a take
  loads the probe as the gametype (`Cod4Server::set_script_overrides`),
  not stock `war`, or a trace meets the floor under a deleted model
  (`cod4-collision.md` 3.4.1).
