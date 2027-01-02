# Bots

vcod-server can fill a server with bots in all four games: CoD 1.1 and
1.5, United Offensive, CoD2 1.3 and CoD4 1.7. Retail has none, so
everything here is vcod's own. A bot is a real client: it takes a slot,
joins through the game's menus, and shows in the scoreboard and in
`status` like anyone else. Retail clients see bots as ordinary players.

This page covers running bots, [how a bot thinks](#how-a-bot-thinks) and
[what each game's bots do](#per-game).

## Quick start

Six fighting bots:

```
vcod-server mp_carentan --gametype tdm --bots 6 --set rconPassword=secret
```

The same on the other games (the install picks the game, or pass
`--game`):

```
vcod-server mp_cassino --game uo --gametype tdm --bots 6
vcod-server mp_toujane --game cod2 --gametype tdm --bots 6
vcod-server mp_crash --game cod4 --bots 6
```

From the menu: Start New Server has two rows of vcod's own. Fill With Bots
sets `vc_bot_minplayers`, so `6 Players` is you and five bots until a friend
takes a bot's place. Bot Skill sets `vc_bot_skill`. The client keeps both for
the next server. `/rcon addbot 4` works on that server with no password typed.

A server that keeps itself busy: with a floor of 10, an empty server runs
a 5v5 of bots, and each human who joins takes a bot's place.
`--max-clients` defaults to 8, so raise it above the floor.

```
vcod-server mp_carentan --gametype tdm --max-clients 16 --set vc_bot_minplayers=10 --set rconPassword=secret
```

Everything below also works on a running server over rcon, from a retail
or vcod console: `/rconPassword secret` then `/rcon <command>` on CoD1 and
UO, `/rcon login secret` then `/rcon <command>` on CoD2 and CoD4.

## Command line

| Flag | Does |
|---|---|
| `--bots N` | Start with N bots. Each takes a real slot, so N can't exceed `--max-clients`. |
| `--bots-peaceful` | Keep those bots from firing: they walk the map and play objectives but never shoot (`vc_bot_shoot 0`). |
| `--set NAME=VALUE` | Set any cvar below before the first map loads. |

The bots join once the level is up. The navigation graph builds on its
own thread on the first tick, a few seconds on a big map; bots wander
until it is ready. The server keeps each graph it built on disk
(`--nav-cache`, [usage.md](usage.md#server)), so the next start of the
same binary on the same map loads it in milliseconds.

## rcon commands

rcon is refused until the server has a password (`rconPassword`;
`rcon_password` on CoD2 and CoD4). Start New Server gives its server one.

| Command | Does |
|---|---|
| `addbot [allies\|axis\|auto] [count] [skill N]` | Adds `count` bots (default 1). The words can come in any order. `auto`, the default, puts each bot where balance asks. A named team puts the bots there and pins them: `vc_bot_autobalance` never moves them. `skill N` (a decimal from 0 to 3) fixes their [skill](#skill); text that is no number is refused and the bots take `vc_bot_skill`; `vc_bot_skill` then leaves them alone. |
| `removebot [name\|all\|count]` | No argument removes one bot. A name removes that bot (the `[BOT] ` prefix optional, case ignored), `all` every bot, a number that many, lowest score first. CoD2 and CoD4 also take `kickbot`. |
| `listbots` | Every bot's slot, team, score, pin, skill level and name, then the human and bot counts and the `vc_bot_*` values. |

```
/rcon addbot 4
/rcon addbot axis 2
/rcon addbot allies 3 skill 3
/rcon removebot NadeSpammer
/rcon removebot all
/rcon listbots
```

## Cvars

Set them with `/rcon set <cvar> <value>` (or `seta`), or `--set` at start.
A change applies within half a second.

| Cvar | Default | Does |
|---|---|---|
| `vc_bot_minplayers` | 0 | [Minimum player count](#minimum-player-count). 0 is off. |
| `vc_bot_autobalance` | 1 | [Keeps the teams even](#team-balance) in team gametypes. |
| `vc_bot_shoot` | 1 | 0 stops bots firing. `--bots-peaceful` sets it to 0. |
| `vc_bot_names` | 1 | 0 names bots that join from then on `bot<slot>`; bots already in keep their names. |
| `vc_bot_skill` | 1 | The [skill level](#skill), a decimal from 0 to 3, of every bot `addbot ... skill N` didn't set. |
| `vc_bot_retreat` | 1 | 0 stops bots breaking off a fight when hurt or dry and walking to health items; a retreat under way ends. |
| `vc_bot_follow` | 1 | 0 stops bots answering a player's "Follow me" ([Team play](#team-play)). |
| `vc_bot_vehicles` | 1 | United Offensive: 0 keeps bots out of vehicles: none gets in, and a bot already in one gets out. |

## Skill

The skill is a dial from 0 to 3. Its four whole numbers are the presets below, and a decimal sits between its two neighbours: 1.5 is halfway between normal and hard. Whole-tick values (reaction, memory) round up or down per bot, once when the level is applied, so bots of one level differ slightly. Text that is no number leaves the last level applied. The dial sets how fast a bot reacts and turns, how well it aims, how
long it remembers a lost enemy, how far it hears and how wide it sees:

| Level | Name | Reaction | Turn rate | Walking turn | Aim error at first sight, settled | Hearing | Sight cone |
|---|---|---|---|---|---|---|---|
| 0 | easy | 400-650 ms | 200°/s | 360°/s | 64, 5 units | 0.75x | 100° |
| 1 | normal (default) | 200-350 ms | 300°/s | 480°/s | 36, 4 units | 1x | 120° |
| 2 | hard | 150-300 ms | 440°/s | 600°/s | 32, 2.5 units | 1.25x | 140° |
| 3 | expert | 100-150 ms | 600°/s | 720°/s | 24, 1.5 units | 1.5x | 160° |

- The aim error is how far from the aimed point a shot would land on the
  mean. It shrinks every tick the bot stays on the target and grows with
  range and while the bot runs. It drifts slowly round the point rather
  than jumping about.
- The aimed point sits somewhere on the upper body, drawn once per
  engagement. A target running across the view is trailed, and when he
  turns back the aim runs on past the turn for a moment; both shrink with
  skill.
- The turn onto a target is a fast flick that lands a little short or
  past, then a smaller correction. A higher level turns faster and lands
  closer. The turn rate in the table is a wide flick's mean; it peaks
  near twice that. At every level, a flick wider than 8° takes at least
  100 ms, and one wider than 20° at least 150 ms. Even an expert's
  crosshair sweeps onto the target.
- The bot pulls the gun's sway and recoil back part of the way, a few
  ticks late: half of it 200 ms late at easy, 90% of it 100 ms late at
  expert.
- A higher level also moves on its sights more often (a slow strafe, a
  bolt rifle's back-off, a lie-down at range) and remembers a lost enemy
  and a heard shot longer.
- A bot keeps a lost enemy as its target for a moment of its own before
  it turns to look for him, drawn afresh each time: 0.2 to 1 s at normal,
  0.15 to 0.8 s at easy, 0.4 to 2 s at expert. Teammates who lose one
  enemy together, when he dies or steps behind a wall, let go of him
  apart.
- Easy also lets the trigger up for a moment after every burst or shot,
  so it fires a fifth fewer rounds.
- A UO vehicle's guns react and miss by the same numbers, the vehicle's
  speed counting for the bot's run, so a higher level kills more from a
  machine gun seat.
- Easy also makes mistakes that the levels from normal up do not. It
  repeats a peek from the spot and pose of its last one 60% of the time,
  where a wary bot takes the spot's other way out. Half the time a clip
  drops under half in a fight, it reloads in the open with the enemy in
  sight. It turns its walking view to a heard noise about 0.4 s late, but
  at once to the other fight near the one it goes to. Between easy and
  normal these scale with the level: at 0.5, half as often and half as late.
- In S&D a higher level crosses the last stretch to a site quietly in
  more of its lives ([Team play](#team-play)): 60% at easy, 90% at
  normal, 95% at hard, every life at expert.
- A higher level spots an enemy at the edge of its view sooner
  ([Fighting](#fighting)). A bot holding still faces where its side last
  met the enemy for 3 s at easy, 4.5 s at normal, 6 s at hard and 8 s at
  expert.
- Otherwise the levels change only these numbers. Routes and the rest of
  objective play are the same at every level: an expert is faster and
  sharper, not smarter.
- `vc_bot_skill` changes every bot without its own level at once,
  mid-fight included. To mix levels, give each `addbot` its own:

```
/rcon addbot axis 4 skill 0
/rcon addbot allies 4 skill 3
```


## Minimum player count

With `vc_bot_minplayers` at N the server keeps N players in the game,
topping up with bots:

- No humans: N bots, split across the teams.
- A human picks a team: one bot leaves, off the larger team.
- A human leaves: a bot comes back.
- N or more humans: no floor bots.

A human counts only once they pick a team; a spectator or someone in the
team menu does not push a bot out. Bots from `addbot` or `--bots` count
separately: `removebot` lowers that count, but the floor still tops the
server back up to N.

## Team balance

With `vc_bot_autobalance 1`, in every team gametype (all but `dm` and
1.1's `bel`), new bots join the smaller team and bots move so the teams
differ by at most one.

- Humans never move.
- Bots pinned with `addbot allies` or `addbot axis` never move.
- A bot switches only while dead or spectating, never during the
  intermission. In `sd` and `re` a bot killed mid-round switches at once
  and, as a human who changes team while dead, sits the round out and
  spawns on its new team in the next.

These rules are `vc_bot_autobalance`'s. The stock gametype scripts have a
balance of their own, `scr_teambalance` (off by default, none on 1.1). It
moves whoever is newest on the larger team, alive or dead, humans and
pinned bots included. UO's moves only the dead.

## Slots

- Bots never take a private slot (`sv_privateClients`).
- `addbot` may fill every public slot; the minimum player floor always
  leaves one free, so a human can still join and push a bot out.
- `sv_maxclients` (up to 64) counts bots. It is latched, as on retail:
  `/rcon set sv_maxclients 32` then `/rcon map_restart`. Players stay
  connected through the restart.

## Names

A bot is named `[BOT] <name>`, drawn from a pool of over a hundred
(`[BOT] Sir Camps-a-Lot`, `[BOT] NadeSpammer`, `[BOT] PronePatrol`). No
two connected bots share a name; past the pool's unused names a number
is added (`[BOT] NadeSpammer 2`). Every name fits retail's 31-byte limit
with the prefix and a two-digit number. The draw has its own random
generator, so `vc_bot_names` never changes how a seeded server plays.
`status` prints a bot's address in retail's form for a test client.

## How a bot thinks

The brain is hand-written rules, with no learning and no per-map script,
and all four games share it. Retail has no bots, so vcod's own seeded
matches judge a change: it lands only when they show it doing what it is
for, with no more stalls or falls and no fewer kills for the deaths.

Each server frame (50 ms) the server fills a view for every bot, and the
brain answers with one usercmd: move keys, view angles, buttons and the
selected weapon. That cmd goes through the game's own movement code, the
path a human's cmd takes. The brain reads the view and nothing else, so
it cannot see through a wall or skip a physics rule. The view holds the
bot's own state, the enemies a line-of-sight trace reaches inside its
sight cone, the gunfire it hears and the objective's state. A prop with
collision stops that trace: a crate or a truck, and also a railing or a
window bar that a player sees past. Grass and bushes without collision let the
bot see. A hedge wall has no collision either, and stops the trace on every
game but CoD4, though rounds fly through it. A CoD4 round can go through a thin
prop that stops the trace, and the bot does not shoot at a man behind it.

Each tick a bot does the first of these that applies:

1. Dead: it waits 1.5 s, and for a frag of its own to go off, then presses
   use once a second until the stock script respawns it. CoD4's script does
   that with no press, which there only skips the killcam.
2. Spectating or at intermission: it presses nothing.
3. In a UO vehicle seat: the vehicle code drives or guns.
4. Stuck for 10 s where the graph knows no way out (on CoD1 also in a pit
   no walk or jump leaves), or with nothing to fire for 10 s: it kills
   itself to respawn, except where a death sits out the round (`sd`, `re`).
   CoD4's `kill` needs `sv_cheats`, so there the bot picks spectator in
   the team menu, which kills it, and then picks its team again.
5. In a grenade throw: it switches to the grenade, pulls back, cooks
   where the game has a cook, throws and switches back.
6. Otherwise it fights an enemy, plays the objective, or roams toward
   fights.

### Fighting

- It spots enemies inside its sight cone. One in the middle of its view
  it sees at once. One at the edge of its view, or far off while it
  moves, it spots by his motion, stance and range: a man running across
  its view sooner, one walking crouched later. A head over a wall is
  slower to spot than a body.
- It keeps the one it fights while he stays in sight, but turns on an
  enemy who walks into the middle of its view at about its target's range
  or nearer, and does not swing back and forth between two. Whoever just
  hit it comes first, and gunfire it hears draws it from any direction.
- A new target costs a reaction delay. It fires before its aim settles,
  and on CoD1 and CoD2 it aims by where the gun points, pulling sway and
  recoil back late and in part, as a hand does. With a
  teammate in the line of fire it holds its fire and steps aside, from
  the first tick it sees the target. CoD4's bots do neither.
- A bolt rifle has one round a cycle, so the bot waits for a closer line
  than with a semi-automatic, and at times it steps back from an enemy
  within 300 units. With a pump shotgun it does neither.
- Around the shooting it strafes, takes cover behind low walls, retreats when
  hurt, and peeks for or hunts an enemy it lost.
- Its view turns rather than jumps: onto a target, back to its path at
  the walking turn rate once a fight or a look ends, to its path in the
  air and on the way onto a stop, and to each new heading where it stands
  or wanders. Up and down it comes level at two
  thirds of that rate. Running after a lost enemy it looks for him
  at his eye height for 2 to 4 s, and a guard's watch skips a wall
  within 128 units.
- A shot that passes close makes a bot standing still crouch for a moment
  and turn to the shooter. A guard on an outer post leaves it.
- A walker glances into the side streets it passes and keeps walking
  straight. A bot holding still faces where its side last met the enemy,
  or else where the enemy comes from, and a walker glances there. A
  walker that cannot glance there, the spot too far off its path, faces
  it once it holds still. Each bot turns when the news reaches it, so
  teammates do not turn as one.
- It goes to gunfire and blasts it hears, and keeps to one fight. It turns
  to another one when that is much nearer, when it is hit from that side, or
  when for 2 s the first is never the loudest it hears. A fight that two
  teammates nearer to it answer does not count as heard. On its way it
  glances for about 2 s at another fight that is nearer or behind it, and
  near its own fight it looks to whoever shot last. When it stays within 96
  units of one place for 5 s on the way there, it leaves that fight alone
  for 10 s, but not a man in it who hits it.
- It hears an enemy running near it and turns toward him for a few
  seconds: a guard turns its watch, a walker its view. Walking, crouching
  and prone are silent, and teammates' steps turn no bot. On CoD4, whose
  move keys go whole, a walker looks along its path or 45 off it.
- It throws frags at an enemy behind cover or one just lost. One in the
  open gets the gun: the pause while a bolt cycles draws no frag. It runs
  from a live frag near it by the shortest way out of its reach, and waits out of
  its reach for one on its way, its own included while it is in the air.
  It notices another's frag in front of it or close by, and from then on
  remembers it where it last saw it, until that one goes off or is over 528
  units away or 160 up or down.
  With friendly fire on it throws none that would burst by a teammate. On
  CoD2 and CoD4 it follows the frag's bounces to where it goes off and
  throws none that would go off near itself. On CoD2, where a pulled frag
  cannot be put back, one with no clear throw at its target goes behind
  the bot, or by the nearest way round from there that is clear of it and,
  with friendly fire on, of its teammates. With no such way it still has
  to go: by no teammate if it can, then as far from the bot as it can.

### Getting around

- At map load the server builds a navigation graph from every spawn
  point. Each link (walk, jump, drop, ladder, mantle) goes in only after
  a simulated body has travelled it under the game's movement rules.
  On CoD1, 1.5, UO and CoD2 none leads into a minefield, deep water or
  any other trigger that kills.
- A bot follows its path with the keys a player would press. It takes a
  risky link only when every other route is 4000 units longer or there is
  none: a drop or a walk by a gap where a miss hurts, or a climb over a wall
  with a fall behind it that hurts. It jumps a jump link
  once, as the simulated body did, and walks on from where it lands.
- Paths and probes are worked out on up to four threads without changing
  how any bot moves ([usage.md](usage.md#environment-variables)). A tick
  searches only so far, so on a big map with many bots a long path can take
  several ticks. The bot walks on meanwhile, and the bot that has waited
  longest is served first.
- It takes a jump down that is deeper than a jump only where every other
  way (a stair, a plain drop, a ladder) is over 200 units longer, or less
  where its teammates' routes already use that way. It comes to rest before
  such a jump, and bots leaving one floor would queue for it.
- No way ends on a rail, a wall top or a lip whose middle hangs over a fall
  that hurts: the bot stops beside it, and takes no post and no cover there.
- On CoD1, 1.5, UO and CoD4 a hurt bot plans round a drop that kills it at
  its health, and takes one only where nothing else leads on. CoD2 bots
  plan round a drop that kills a whole bot. On CoD1, 1.5 and UO a hurt bot
  leaves a health item that only a risky link leads to.
- On CoD1, 1.5 and UO it leaves a ledge at the pace that lands it on the
  floor below, and in the air it steers for that floor whatever else goes
  on. Running on toward a lip it means to stop or turn at, it brakes.
- It plans round a teammate standing in its way or a parked UO vehicle,
  and on CoD1, 1.5 and UO round any body. Two bots meeting head-on with
  no way round take turns, on a ladder too. On CoD1, 1.5 and UO it gives up
  a jump onto a ledge while somebody stands there whom the push apart would
  throw over a drop that hurts.

### Team play

Each gametype has its own goal: take and carry the bomb or flag, plant
and defuse, capture and hold a flag or the radio. An enemy in sight
takes over, and the bot goes back to the objective after the fight. A
team spreads its bots over different routes.
Guards take their own posts round an objective, most of them farther out
on the ways in, and half walk back in when it comes under attack: an
enemy seen, a shot or a death near it, an enemy's plant, defuse or step
heard on it, or a take the HUD shows. No post stands where a guard's body would close a
door or a corridor one body wide, though a corner guard's step out can,
for the 1 to 3 s it stands there.
A post has cover. A guard crouches there only where it still sees its
way in over the cover, and at a corner it steps out to look and back in.
Guards do not stand still for long: each holds a post for a few seconds,
walks on to the next post along the same way in, and glances at the
other ways in and behind it. Spare guards walk a circuit of the posts.

In `dom` (UO and CoD4), two bots go for each flag their side does not
hold, three on CoD4, the flag nearest the side first. Two more guard
each flag the side holds, a flag being taken first, or with none held
round the nearest open flag, and the rest go to an open flag as before.

In `tdm` and CoD4 `war`, a bot with nothing else to do heads toward
where its side last saw or heard the enemy, and toward where enemies
kept turning up. A spot where teammates already stand draws it less.
Each bot learns of a fight after its own delay, weighs the spots a
little differently and searches for a lost enemy for its own while, so
after a firefight teammates turn up over a while and by different ways,
not all at once.

In S&D, attackers going into a site enter a few seconds apart: one
holds at the way in while a teammate goes through (not on CoD4, see
its Cannot list). On the way in they
look at the spots defenders hold. While one attacker plants, his
teammates watch the ways the defenders come back by. After the plant
one stays at the bomb and the rest watch those ways; with three guards
or more, one of them keeps a line to the bomb from a distance.

With a bomb planted, time on the fuse and three or more defenders
alive, the defenders retake it together over two ways in. Where a spot
behind a way lies out of the attackers' sight, its men gather there for
a few seconds first. Then they go in a moment apart. The defuser sets
off a little later but runs, so he often comes in level with the first
man or ahead of him. With little time left they rush. On a few custom
CoD1 maps the bomb answers only a look somewhere else, so he looks away
from it as he defuses.

In S&D, an attacker within 600 units of a site before the plant, with
no enemy in view and no hit for 5 s, often crouches the rest of the way,
so the defenders hear no step. The bomb carrier does too. It stands for
a jump, a mantle, a ladder or a sprint, and the fight ends the crouch.
How many lives walk in this way depends on the [skill](#skill).

A player who picks "Follow me" from the `V` menu (`B` on CoD4) gets one
escort, two when his side has four or more living bots: the nearest free
bot teammates within 1500 units. A planter, a defuser or a carrier keeps
its job. An escort keeps 150 to 350 units behind the way the player last
walked facing forward, a little to one side, and faces away from where
he looks. Looking about, strafing or backing off moves no escort. A
teammate takes over an escort's part at a flag or a base. An escort
fights an enemy it sees, then falls in again, after its respawn too.
While it is dead, his next call gives its place to a living teammate. It
leaves him after 45 to 90 s, when he dies, or when he gets more than
2000 units away. The first escort answers "Yes sir".

### Yells

A bot yells through the stock quick messages, the rows a player picks
from the `V` menu (`B` on CoD4), so every client hears the team's voice
line, retail ones included: "Follow me!" or "Move in!" as an `sd` or `re`
round starts, "Enemy spotted!", "Grenade!" and "Enemy down!". Not every
time, and one voice a team at a time.

CoD4's menus have no "Grenade!" and no "Enemy down!", so its bots send
neither: the stock battle chatter says both for bots and players alike.
In English CoD4 prints "Follow me!" as "On me!", "Enemy spotted!" as
"Contact!" and "Yes sir" as "Roger.".

### A mod's menus

On a mod with menus of its own a bot reads what a player's client reads: the
`.menu` files on the search path, on CoD4 the menus in the zones and in the
mod's `mod.ff`. It sees the buttons that the cvars show it and presses one
every 0.6 to 1.2 s.

- It gives its stock answer (its team, a weapon, a class) while the menu has
  a button for it. Else it presses the button for its team or
  `autoassign`, or one of the others at random: class, weapon, loadout,
  confirm. A popup that the client opens by itself counts as a menu.
- A button that brought the bot back to the same menu is left alone while
  another is there. After the last it waits 5 s and starts over, then 10 s,
  up to 80 s.
- With no menu open, a bot that spectates presses Escape after 5 s and
  goes on from the menu that the mod put there.
- It leaves a menu alone that opens while it plays.

It cannot answer a class menu that no file or zone on the server holds: a
CoD4 mod whose `mod.ff` is missing.

## Per game

Behaviour differs by game, never by map.

### CoD 1.1, 1.5 and United Offensive

- Gametypes: every stock one, `dm`, `tdm`, `sd`, `re` and `bel`, and
  UO's `ctf`, `dom`, `hq` and `bas`.
- In Retrieval the team escorts the carrier and holds the goal ahead of
  him; of the defenders, the one nearest the goal holds it, until another
  is well nearer, while the rest go after the carrier. A dropped objective
  the use key cannot reach is waited for where it goes back.
- In `bas` the defenders keep their side's bases, the one under fire
  first, while the rest attack. Nothing leads into a base that stands, so
  they guard it from outside. At a breached enemy base one attacker
  plants, and up to two more hold the room round the charge. While a
  charge that can still be defused ticks on their own base, the defenders
  and any bot near it who can get there in time go back: the nearest
  defuses and the others guard the room. Attackers farther off then plant
  without that split. A tank's driver keeps shelling the bases that
  stand, a player's escort stays with him, and bots with `vc_bot_shoot 0`
  do not split up at all.
  A bot throws a frag into a charge room where a teammate just died
  before it goes in, when it finds a lob in.
- A planter or defuser in `bas` whose press starts nothing, because a wall
  of the base or a body stands between him and the charge, steps up to it
  and presses again.
- To breach a `bas` base an attacker fetches a bazooka or panzerschreck, or
  takes a tank, and fires from a spot with a shot at it. The graph is built
  again when the script deletes the breached walls.
- UO grenades are cooked; 1.1 has none to cook. A UO bot sprints on long
  level runs with no enemy in view (a `ctf` carrier also sprints from
  one), and gentle bends and a step aside to a parallel lane do not stop
  it. It hears a sprinting enemy from farther off than a running one.
- A UO bot deploys an LMG's bipod to fire it, and jumps through a window too
  low for a standing body with crouch held in the air.
- On UO's mp_foy a round flies through some haystacks, pines and beds. A bot
  does not see through them: when its target steps behind one, it stops
  firing.
- UO vehicles: a bot with nothing nearer to do boards a vehicle near it.
  One shut in by parked vehicles gets into one at its side, drives it
  clear and walks on.
  Drivers head for the objective or an enemy, wait for a teammate
  walking up, and get out where the hull's route to the objective ends.
  A tank stops to shell enemies, and in `bas` the other
  side's bases. It fires at an enemy on foot when the shell would strike
  him or burst near enough to hurt him with no cover between. After 10 s
  with no shell sent it turns its gun to such a base in shot, or drives on.
  A base has 10 s of its own, and then the driver gets out. A jeep's driver
  runs over an enemy on foot in front of it, and backs round toward a route
  that turns back behind it when the way back is clear. Gunners fire the
  machine gun and take the driver's seat when it empties (in a jeep only
  with nobody to shoot; in a hull that has made no ground for seconds they
  get out instead), and a bot on foot stands still and fires a rocket
  launcher at an enemy-crewed vehicle. It holds the rocket, and walks on,
  where something by the muzzle would burst it on the bot itself or a
  teammate is in its way.
- A bot on foot keeps out of a burning hull's reach until its second
  blast.

Cannot:

- Drive anywhere but along the infantry graph. A hull's route keeps to
  the graph's open ground and off the other vehicles where they stood
  when it planned, but it does not give way to one on the move, so a
  tank can still wedge itself. Its crew gets out before the engine's
  stuck kill, but a tank sliding into a wall with nobody aboard still
  destroys itself.
- Board a vehicle standing off the infantry graph: three of UO
  mp_kharkov's and one of mp_ponyri's stand there where the level places
  them.
- Man a Flak 88. A bot passes it by, except as a way out when parked
  vehicles shut it in.
- Change seats other than to an empty driver's seat, or use the hatch.
- Take four of the stock `hq` radios, each on a floor 88 units or more over
  the ground round it that the graph finds no way up to: one on mp_ponyri,
  one on mp_sicily and two on mp_uo_stanjel. The bots gather under it.
- Fetch a rocket launcher outside `bas`.
- Throw a satchel or call artillery at a `bas` base.

### CoD2

- Gametypes: every stock one, with objective play in `sd`, `ctf` and
  `hq`.
- Menus: it answers the gametype, team and weapon menus, taking the
  weapon the fewest other bots carry. A new level keeps the bots, and
  each answers the menus again.
- Votes: bots never vote and are not counted as voters, so one player's
  `callvote` plus his own yes passes on a server full of bots
  ([research/cod2-protocol.md](research/cod2-protocol.md) section 3.4.2).
- Movement: the graph floods CoD2's collision under 1.5's movement rules
  and adds every mantle CoD2's own pmove climbs.
- Weapons: automatics fire bursts, and a scoped bot holds its breath.
  Frags go through the offhand key. Smoke
  is thrown to cover a plant, a defuse or a retreat. It blocks every bot's
  sight, but not a human's crosshair names.
- It mans mounted guns in `dm` and `tdm`, and its teammates walk round a
  manned gun, not past it. With every gun dry it takes a loaded one lying
  near it.

### CoD4

- While the script freezes it, before and after a match, a bot stands
  still and turns nothing, as a player there.
- Gametypes: `war`, `dm`, `sd`, `sab`, `dom` and `koth`.
- Menus: the team menu, then the class menu with a stock class, the one
  the fewest other bots carry. A new level, round or rotation keeps the
  bots.
- Objectives: the bomb in `sd` and `sab`, the flags in `dom`, the radio
  in `koth`. The S&D team play (Team play) runs in `sab` too.
- Movement: the graph floods the clip map under 1.5's movement rules,
  adds the mantles 1.7's own pmove climbs and floods into every objective
  the spawns' flood missed. It keeps no leap, and a plan takes a jump
  only where the way round runs 64 units longer, 264 for a deep jump down.
- It sprints on long level runs by the UO bots' rule, standing, off the
  sights and with the meter to start one. It ends the sprint on sight of
  an enemy (CoD4 has no `ctf`, so no carrier sprints from one) and fires
  once the gun is back up.
- It throws frags, and throws live ones back.
- It mans mounted SAWs in `war` and `dm`, and a destructible car blocks
  its sight where it would stop a round.

Cannot:

- Stagger an `sd` entry: the first at a site's way in is the bomb
  carrier, who never holds for a teammate.
- Call in hardpoints (UAV, airstrike, helicopter) or use special
  grenades.
- Compensate for gun sway.
- Make a few jump edges the graph proved under CoD1's movement rules; a
  bot tries them until it gives up.

## Known limits

- A bot's glances and looks check no window or upper floor.
- A bot picks cover against the one enemy it fights; another may still
  see it there. It takes no cover while planting, carrying or holding a
  capture zone, nor within 300 units of the enemy.
- Cover is a low wall it ducks behind, never a corner it leans round. It
  swaps between standing and a crouched lean from one peek to the next
  where the spot has both, and sometimes moves to the next spot while it
  reloads. Once its enemy is out of sight it holds the spot for a time set
  by its skill. To chase a lost enemy it heads for a nearby spot that looks
  onto where he was, and gives up sooner the higher its skill. A teammate
  held up behind it makes it leave the spot and step aside, still fighting,
  except by a ladder.
