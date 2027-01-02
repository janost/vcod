# CoD 1.1 MP: item pickup

How a player takes a weapon, ammo or health off an `ET_ITEM` entity: the
walk-over touch, the use key and the candidate it picks, the grab test, the
ammo and health arithmetic, the slot swap, what a pickup writes, how a drop is
launched and how long it lives, what the item carries on the wire, and what
script sees.

No document-level default label: every claim carries its own. VERIFIED is a
byte read out of the module, an asset or a committed capture (an immediate, a
relocation, a string, a store at an offset, a table entry). INFERRED is
anything read off control flow, including the order of two stores, every
branch condition, and what a field means.

Module: `game.mp.i386.so`, the 1.1d Linux dedicated server's MP game module.
Addresses are the module's own VAs as `nm -D`, `objdump` and
`python3 tools/re/annotate_func.py <elf> <symbol>` print them, as in
`cod11-combat.md` and `cod11-gsc-object-model.md`. A Ghidra export that
loads the module at +0x10000 shows each function 0x10000 higher
(`Touch_Item` 0x4d5cc reads `0005d5cc` there). The module is
position-independent: a call or data reference reads only with its
relocation resolved, which `annotate_func.py` does. `Pickup_Weapon` (0x4ccd8)
and `GetFreeCueSpot` (0x4da44) have no dynamic symbol; the names are the
Q3/RTCW ones for what the bytes do.

Offsets. `ent` is a gentity (stride 0x314), `cl = ent+0x158` its client, and
the playerstate sits at `cl+0`.

| offset | meaning | evidence |
|---|---|---|
| `ent+0x8c` | `s.index`, the wire `index` (entity netfield offset 140): the `bg_itemlist` index | VERIFIED, `LaunchItem` 0x4dbec and `G_SpawnItem` 0x4e796 store the item index there |
| `ent+0x90` | `s.clientNum` (netfield offset 144): the owner of a drop | VERIFIED, `LaunchItem` 0x4dcae stores its fourth argument, `G_SpawnItem` 0x4e7a5 and `DroppedItemClearOwner` 0x4efba store 0x3fe |
| `ent+0x250` | `count`: the item's reserve ammo, and the entity field `count` (592) | VERIFIED, entity field table offset 592 (`cod11-gsc-object-model.md`) |
| `ent+0x2cc` | the item's clip ammo | VERIFIED, `Drop_Weapon` 0x4e07b stores the player's clip there; the name is INFERRED |
| `ent+0x268` / `+0x26c` | `wait` / `random` | VERIFIED, `G_SpawnItem` 0x4e656 and 0x4e66f `G_SpawnFloat("random"/"wait", "0")` into them |
| `ent+0x16e` | pickup sound alias index | VERIFIED, `G_SpawnItem` 0x4e6ce stores `G_SoundAliasIndex(G_SpawnString("noise"))` |
| `ent+0x172` | "touch armed" byte on an item | VERIFIED, `Touch_Item_Auto` 0x4eeb3 writes 1, `Touch_Item` 0x4d5e5 tests it and 0x4d5f2 clears it |
| `ent+0x178` | `spawnflags` | INFERRED, from CoDExtended's `gentity_t` layout |
| `ent+0x17c` | `flags`; bit 0x10 is the dropped-item flag | VERIFIED, `LaunchItem` 0x4dd24 stores 0x10 and `Touch_Item` tests it at 0x4d9ad and 0x4da0e; the name is INFERRED |
| `ent+0x298` | `gitem_t *item` | VERIFIED, `G_SpawnItem` 0x4e692 and `LaunchItem` 0x4dc04 |
| `bg_itemlist` row | `+0x1c` quantity, `+0x20` giType, `+0x24` giTag (the weapon index) | VERIFIED, `.data` 0x7b9d8, stride 0x30: rows 67..69 read quantity 10/25/50 with giType 3, rows 65/66 giType 2 with giTag -1 |
| weapon def | `+0x8` displayName, `+0x78` weaponSlot, `+0x7c` slotStackable, `+0x198` startAmmo, `+0x1ac` maxAmmo, `+0x1b0` clipSize, `+0x1b4` sharedAmmoCapName, `+0x1bc` sharedAmmoCap, `+0x2d4` clipOnly, `+0x300` dropAmmoMin, `+0x304` dropAmmoMax | VERIFIED, the weapon field table's `{name, offset, type}` records in `.data` (`dropAmmoMin` 0x7d114 = {0x71585, 0x300, 4}) |
| `cl+0x30c` | `ps.weapons`, the held-weapon bit array | VERIFIED, the `Com_BitCheck` base in `BG_CanItemBeGrabbed` 0x2c56b and `Pickup_Weapon` 0x4cf31 |
| `cl+0x314..0x319` | `ps.weaponslots`, indexed by `weaponSlot` 1..5 | VERIFIED, `BG_TakePlayerWeapon` 0x36c51 and `Pickup_Weapon` 0x4d09b |
| `cl+0x10c` / `cl+0x20c` | `ps.ammo[]` / `ps.ammoclip[]` | VERIFIED, `Add_Ammo` 0x4ca56 and 0x4ca65 |
| `cl+0x384` / `+0x388` / `+0x38c` | `serverCursorHint` / `serverCursorHintVal` / `serverCursorHintString` | VERIFIED, player netfield offsets 900, 904 and 908 in `crates/common/src/net/cod1/fields_v1.rs` |
| `cl+0x3b8` | the entity number the use key would act on, 0x3ff for none | VERIFIED, `G_CheckForCursorHints` 0x4f5ce and 0x4f652 store it and `Cmd_Activate_f` 0x484d3 reads it |

## 1. Touch

VERIFIED: `ClientThink_real` calls `G_TouchTriggers` at 0x405b3,
`ClientImpacts` at 0x40614 and `Cmd_Activate_f` at 0x4064e. VERIFIED: a
`test [cl+0x21f0], 0x40` sits at 0x4063e, and 0x4011d writes `cl+0x21f0`
from `cmd.buttons & ~oldButtons` (0x40106..0x4011d). INFERRED: the touch pass
runs once per usercmd, and the use key acts after the same cmd's touch pass,
on its rising edge only (section 2). INFERRED: the touch pass is skipped when
`cl+0x21d8` is non-zero (0x405a6).

VERIFIED, `G_TouchTriggers` (0x3f88c): it compares `ps.pm_type` against 1 at
0x3f8a9, queries `trap_EntitiesInBox` over `ps.origin ± (40, 40, 52)` (range
vector `.data` 0x7dcdc) with contents mask 0x405c0008 (0x3f918), and calls
`BG_PlayerTouchesItem(ps, ent, level.time)` at 0x3fa03. INFERRED: the pass
returns for `pm_type > 1`, so only a live player (`PM_NORMAL` or
`PM_NORMAL_LINKED`) touches anything. INFERRED: `BG_PlayerTouchesItem`
replaces `trap_EntityContact` for an `eType` 3 entity, so an item is touched
by a proximity box, not by its bounds.

VERIFIED, `BG_PlayerTouchesItem` (0x2e3bc): it evaluates the item's `pos`
trajectory at `level.time` and compares `ps.origin - itemOrigin` against 36
and -36 on x and y (`.rodata` 0x701b8, 0x701bc) and against 18 and -88 on z
(0x701c0, 0x701c4). INFERRED: a touch is `|dx| <= 36`, `|dy| <= 36` and
`-88 <= ps.z - item.z <= 18`: an item up to 18 below the player's origin
or up to 88 above it. INFERRED: the box query reaches only 52 in z and an
item's bounds are about ±1, so the query, not the -88, caps how far above
the origin an item can sit, at about 52.

VERIFIED: the pass holds a notify of the item `"touch"` with the player
(0x3fa42) and of the player `"touch"` with the item (0x3fa61), through
`scr_const+0x90`, which `GScr_LoadConsts` fills with `"touch"` at 0x58c28.
VERIFIED: it calls `ent->touch(ent, player, 1)` at 0x3fa84..0x3fa8b.
INFERRED: both notifies run on a touch, gated on `Scr_IsSystemActive`, before
the touch function, so they fire for an item the grab test then refuses.

VERIFIED: every item's touch function is `Touch_Item_Auto`; the only two
relocations to it are in `G_SpawnItem` (0x4e788) and `LaunchItem` (0x4dcd0).
VERIFIED: `Touch_Item_Auto` writes 1 to `ent+0x172` and calls
`Touch_Item(ent, other, bTouched)` (0x4eeb3..0x4eec0).

Two items in reach on one cmd are touched in the area tree's order, among
the triggers of the same walk, not in entity order: `probe_touchorder`'s
ammo run takes the second of three rifles spawned on one spot
(`docs/research/cod11-combat.md` 14.7, "The touch pass").

## 2. Use and the cursor hint

VERIFIED, `Cmd_Activate_f` (0x48468): it calls `G_CheckForCursorHints(player)`
at 0x484c5 and reads `cl+0x3b8` at 0x484d3 against 0x3ff. VERIFIED: past an
`eType` compare against 3 (0x48557) it holds a notify of the item `"touch"`
with the player (0x4857b), a store of 1 into the item's `+0x172` (0x4859a) and
a call of `ent->touch(ent, player, 0)` (0x485a4..0x4869f). INFERRED: for an
item the use key runs the same `Touch_Item` with `bTouched = 0`, and no
`"touch"` goes to the player on a use.

VERIFIED: `Cmd_Activate_f` tests `Scr_IsSystemActive` (0x4847e) and the
player's own `+0x172` byte (0x4848e) before the hint call. INFERRED: a set
player byte turns the use key into something else (it rewrites the byte and
returns at 0x484a6..0x484bc); section 11 lists it.

### 2.1 `G_GetActivateEnt`: the candidates and their score

VERIFIED, `G_GetActivateEnt` (0x4f14c):

- forward is `AngleVectors(ps.viewangles)` (`cl+0xc0`, 0x4f18f);
- the muzzle is `CalcMuzzlePoint(player)` (0x4f19f);
- the query is `trap_EntitiesInBox` over `muzzle ± (192, 192, 96)` (`.rodata`
  0x7544c = 192.0, 0x75450 = 192.0, 0x75454 = 96.0), at most 0x400
  results, contents mask 0x200000 (0x4f224..0x4f237);
- per entity: `eType` against 3 (0x4f287), the contents byte `ent+0x11a`
  against 0x20 (0x4f290), and the player's own pointer against the entity
  (0x4f27f);
- the centre is `(absmin + absmax) * 0.5` (`ent+0x11c`, `ent+0x128`,
  0x75464 = 0.5);
- the distance is `VectorNormalize(centre - muzzle)`'s return (0x4f327),
  compared against 128.0 (0x75468) at 0x4f32f;
- the cosine is the normalized direction dotted with forward, compared
  against 0 (0x4f363) and against 0.76 (0x75460, reads 0.7599999905) at
  0x4f372;
- the score is `(1 - (dot - 0.76) / 0.24) * 256` (0x75470 = 0.24, 0x7546c =
  256.0, 0x4f381..0x4f393), plus the distance at 0x4f3df;
- `BG_CanItemBeGrabbed(ent, ps, 0)` (0x4f3b8) behind a second `eType` compare
  against 3 (0x4f39c), and an add of 10000.0 (0x75474) to the score beside an
  increment of a count (0x4f3ca..0x4f3d6).

INFERRED from those branches: a candidate is an item, or anything with
contents 0x200000, other than the player; it is kept at distance at most 128
and cosine at least 0.76 (about 40.5 degrees off the crosshair); its score is
`(1 - (dot - 0.76) / 0.24) * 256 + dist`, plus 10000 and counted when
`BG_CanItemBeGrabbed` returns 0.

VERIFIED: `qsort` with the comparator at 0x50f88 sorts the list (0x4f421),
and the ungrabbable count comes off the list length (0x4f42c). VERIFIED: the
comparator returns the difference of the two scores truncated to an int under
a control word `| 0xc00` (0x50f94..0x50fb0). INFERRED: the sort is ascending,
and two scores less than 1.0 apart compare equal, so their order is whatever
`qsort` leaves. INFERRED: glibc's `qsort` on a list this short is its
top-down merge sort, which takes from the left run on equal, so tied
candidates keep the area walk's order (cod11-combat.md 14.7). vcod:
`item::activate_ent` walks the area tree and sorts with the same merge and
truncating compare (`item::msort`), scoring an item at its link's centre. A
scan by entity number, a score at the origin or a sort on the exact score
each reorders candidates.

VERIFIED, the second pass (0x4f450..0x4f565): a loop over the list traces
from the muzzle to a candidate's centre with `trap_Trace`, contents mask 0x11
and `ps.clientNum` (`cl+0xac`) as the pass entity (0x4f503..0x4f52e),
compares the result's entity word against 0x3fe (0x4f536), and holds an add
of 100000.0 (0x75478) to the score beside an increment of a second count
(0x4f53e..0x4f552). VERIFIED: a second `qsort` (0x4f57d) and a subtract of
the second count (0x4f582) close the function. INFERRED: the pass walks the
list in score order and stops at the first trace that ends on the world
(0x3fe); every blocked candidate ahead of it is pushed past the end and
counted out, and a candidate behind the first clear one is never traced.

INFERRED, the net rule: the use key reaches the first unblocked candidate in
score order, never an ungrabbable item: the 10000 puts it behind every
grabbable one and the returned length excludes it.

### 2.2 `CalcMuzzlePoint` truncates

VERIFIED, `CalcMuzzlePoint` (0x69218): it copies `r.currentOrigin`
(`ent+0x134..0x13c`), adds `ps.viewHeightCurrent` (`cl+0xd0`) to z
(0x69245), and calls `G_AddLean` (0x69253). VERIFIED: it rewrites each of the
three components through `fistp`/`fild` under a control word `| 0xc00`
(0x6926d, 0x69294, 0x692bc), rounding control 11, truncation toward zero.
INFERRED, off the three rewrites after the call: the muzzle is the leaned eye
truncated on every axis, the shape `cod11-gsc-object-model.md` 23.1 records
for `CalcMuzzlePoints`.

### 2.3 `G_CheckForCursorHints`: what the hint fields read

VERIFIED: `G_CheckForCursorHints` (0x4f59c) is called from `ClientEndFrame`
(relocation at 0x4111a) and from `Cmd_Activate_f` (0x484c5).

VERIFIED, the stores: `cl+0x384 = 0`, `cl+0x388 = 0` and `cl+0x3b8 = 0x3ff`
at 0x4f5ba..0x4f5ce; the player's `health` (`ent+0x230`) against 0 at
0x4f5d7 and the player's `+0x172` byte against 0 at 0x4f5e4;
`cl+0x38c = -1` at 0x4f603; the call to `G_GetActivateEnt` at 0x4f622.
INFERRED: the writes past the two gates happen only for a live player whose
`+0x172` byte is clear; a dead player keeps whatever `serverCursorHintString`
last read.

VERIFIED: the function stores the first list entry's number into `cl+0x3b8`
(0x4f652). VERIFIED, the item arm: giType compares against 1, 2 and 3
(0x4f76e..0x4f77e); `mov edi, 7` (0x4f787); `Com_BitCheck(ps.weapons,
giTag)` (0x4f7aa); `giTag` loaded with `add edi, 9` (0x4f7b9) and, at a second
site, with `add edi, 0x49` (0x4f7c6). INFERRED: giType 3 takes the 7, giType 1
takes the bit check and one of the two adds, and giType 2 jumps straight to
the `0x49` add (0x4f77c). INFERRED: an unowned weapon hints `9 + giTag`, an
owned weapon or an ammo item `73 + giTag`, health 7 (`HINT_HEALTH`, slot 7 of
the `hintStrings` table in `cod11-gsc-object-model.md`), any other giType 0.

VERIFIED: past the arms, `ent+0xdc` is read (0x4f828) and moved into the hint
register at 0x4f836; the hint goes to `cl+0x384` (0x4f83e), 0 to `cl+0x388`
(0x4f844), the string index to `cl+0x38c` (0x4f854), and 0x3ff into
`cl+0x3b8` at 0x4f85e. INFERRED: `ent+0xdc` above 0 replaces a non-zero
computed hint, so a `setCursorHint` on the item overrides it; a zero hint
clears the chosen entity; an item's `serverCursorHintString` is -1; only the
first candidate is looked at (the loop advances only past an unusable turret,
0x4f870).

## 3. The grab test and the most a player can take

VERIFIED, `BG_CanItemBeGrabbed(es, ps, bTouched)` (0x2c4f0): an index range
check with `Com_Error(1, "BG_CanItemBeGrabbed: index out of range")` (0x70000,
0x2c50f); `es.clientNum` (`+0x90`) against `ps.clientNum` (`+0xac`) at
0x2c535; giType 0 to `Com_Error(1, "BG_CanItemBeGrabbed: IT_BAD")` (0x70029);
the weapon arm's `Com_BitCheck(ps.weapons, giTag)` at 0x2c572 and `bTouched`
compare at 0x2c57e; the health arm's `stats[0]` (`+0xf4`) against `stats[2]`
(`+0xfc`) at 0x2c586.

INFERRED, the rule:

1. an item whose `clientNum` equals the player's is refused, which locks a
   drop against its dropper until `DroppedItemClearOwner` writes 0x3fe
   (section 8);
2. giType above 3 is refused;
3. weapon (giType 1): held, `BG_GetMaxPickupableAmmo > 0`; not held,
   `bTouched == 0`;
4. ammo (giType 2): held, `BG_GetMaxPickupableAmmo > 0`; not held, only a
   `clipOnly` weapon with `BG_GetMaxPickupableAmmo > 0` (0x2c596..0x2c5db);
5. health (giType 3): `stats[0] < stats[2]`, health below max health.

INFERRED, in play: walking over a carried weapon tops up its ammo; walking
over one not carried does nothing, and only the use key takes it; a carried
weapon at full ammo is refused on touch and never offered to the use key.

`BG_GetMaxPickupableAmmo(ps, weapon)` (0x36d98). VERIFIED: its three arms read
the shared-cap index `def+0x1b8` against 0, the `sharedAmmoCap` table at
0xa9a00, the `clipSize` table at 0xa9c20 with `ps.ammoclip`, and the
`maxAmmo` table at 0xa97e0 with `ps.ammo`. INFERRED, the arithmetic:

- shared cap: `sharedAmmoCap[idx]` minus, over every held weapon on the same
  cap, its clip (`clipOnly`, each clip index once) or its reserve
  (otherwise, each ammo index once);
- else `clipOnly`: `clipSize[clip] - ps.ammoclip[clip]`;
- else `maxAmmo[ammo] - ps.ammo[ammo]`. The loaded clip is not counted.

VERIFIED, weapon files: every stock frag (`fraggrenade_mp`,
`stielhandgranate_mp` and the rest) is `clipOnly 1`, `clipSize 3`,
`maxAmmo 3`, `sharedAmmoCap 3`, `sharedAmmoCapName grenades`. INFERRED: the
grenade cap is 3 across all grenade types together.

## 4. Ammo arithmetic

### 4.1 What the item hands out

`Pickup_Weapon` (0x4ccd8) derives the item's reserve and clip before it looks
at the player.

The reserve, `count` (`ent+0x250`). INFERRED: a negative `count` reads as 0
(0x4cd16). VERIFIED: `dropAmmoMax` (`+0x304`) is loaded at 0x4cd2d and
`dropAmmoMin` (`+0x300`) at 0x4cd33. INFERRED: a zero `count` loads them and
orders them larger first (0x4cd3b..0x4cd41). INFERRED, from the x87 sequence
at 0x4cd4b..0x4cdad: when both are 0, `count = 1 + trunc(0.5 *
(clipSize - 1) * (1 - rand() / 2^31) + 0.5)`. VERIFIED, the constants:
0x74bcc reads -2^-31, 0x74bd0 reads 0.5, and the truncation runs under a
control word `| 0xc00`. INFERRED: a placed panzerfaust (`clipSize` 1, both
drop fields 0) always yields `count` 1. INFERRED, off 0x4cdc4..0x4cdd3: when
the two differ, `count = rand() % (max - min) + min`; when equal, `count =
min` (0x4cde3); a result at or below 0 becomes 0 (0x4cdf5). VERIFIED: the
reserve is compared against `BG_GetAmmoTypeMax` (0x4ce1a) and the max stored
into `+0x250` at 0x4ce3a. INFERRED: the reserve is capped at the ammo max
after the draw.

The clip (`ent+0x2cc`). INFERRED: a negative clip reads as 0 (0x4ce5c).
INFERRED, off 0x4ce68..0x4ced1: a zero clip becomes `min(clipSize, count)`
and that amount leaves `count`; a zero clip on an item whose `count` field is
negative stays 0. INFERRED: the clip is then capped at `clipSize`
(0x4ceef..0x4cf0f).

INFERRED, stock numbers: a placed `mpweapon_fg42` (`count 90`, no clip,
`clipSize` 20, `maxAmmo` 320) hands out clip 20 and reserve 70. VERIFIED, the
placements and files: `mpweapon_fg42` and `mpweapon_mp44` carry `count 90` in
every stock BSP that places them, `mpweapon_panzerfaust` carries no `count`;
`fg42_mp` is clip 20 / max 320 / drop 100..200, `mp44_mp` 30 / 240 /
150..210, `panzerfaust_mp` 1 / 1 / 0..0. VERIFIED, `default_mp.cfg` and a
retail run (section 12.1): a stock server sets `scr_allow_fg42 0` and has no
placed fg42 left after the map load.

VERIFIED, 1.5b's `Pickup_Weapon` count read (game15 0x5a86b, the zero-count
draw 0x5a912..0x5a962): `fild rand()`, `fdivp` by 0x89e4c (2^31), `faddp`
0x89e50 (1.0), `fmulp` 0x89e54 (0.5), `fstps` into a local, then
`(clipSize - 1)` `fild`ed, `fmuls` by that local, `fstps` as the argument of
the helper at 0x5d844, which adds 0x8a0fc (0.5) and `fistp`s under a control
word `| 0xc00`, and `inc` the result. United Offensive's (game.mp.uo
0x638e7, 0x63991..0x639e1) is the same over 0xb02cc, 0xb02d0 and 0xb02d4
(2^31, 1.0, 0.5) and the helper at 0x66a7d (0.5 at 0xb057c). INFERRED: on
both, `count = 1 + trunc(f32((clipSize - 1) * f32(0.5 * (1 + rand() /
2^31))) + 0.5)`, the factor in [0.5, 1) where 1.1d's `0.5 * (1 - rand() /
2^31)` is in (0, 0.5]; a factor just under 0.75 rounds up to it in the store.
The min/max ordering, the `rand() % (max - min) + min` arm and the clip read
are 1.1d's (0x5a8a1..0x5ab2e). VERIFIED,
`fixtures/items/mp_carentan-dm-fragcount-11.txt`, `-15.txt` and `-uo.txt`,
`client-probes/probe_fragcount` on each retail server: a frag
(`fraggrenade_mp`, clip 3, drop range 0..0 in all three patches' files)
spawned with no `count` and walked onto with an empty clip left 1 or 2
grenades twenty times out of twenty on 1.1d, 2 or 3 on 1.5b and on UO.
INFERRED: the stock weapons this draw reaches are the grenades (UO's smoke
and flash too) and UO's binoculars (clip 10), only when placed or spawned
without a `count`; a drop always writes one. vcod: `pickup::resolve_counts`
takes the patch, gated by `a_countless_frag_draws_each_patchs_range`.

### 4.2 `Add_Ammo(ent, weapon, count, fillClip)` (0x4ca10)

VERIFIED, the stores and calls in address order: `ps.ammo[a] += count`
(0x4ca76); `BG_GivePlayerWeapon` (0x4ca97); a subtract from the reserve and an
add to the clip (0x4cb31, 0x4cb36); 0 into the reserve (0x4cb55);
`BG_GetAmmoTypeMax` into the reserve (0x4cbaa); `BG_GetAmmoClipSize` into the
clip (0x4cbf5); `BG_GetMaxPickupableAmmo` (0x4cc25); an add into the clip
(0x4cc54), 0 into it and `BG_TakePlayerWeapon` (0x4cc6b, 0x4cc7d); an add
into the reserve and 0 into it (0x4cc94, 0x4cca8).

INFERRED, the order and conditions: the reserve gets the count first; a
`clipOnly` weapon is given the weapon; with `fillClip` or `clipOnly`,
`min(clipSize - clip, reserve)` moves from reserve to clip
(0x4cae3..0x4cb36); a `clipOnly` reserve is then zeroed and any other capped
at the ammo max; the clip is capped at `clipSize`; a shared cap over its
limit comes off the clip for `clipOnly` (taking the weapon away at 0), else
off the reserve. The fill also checks the weapon index is within
`1..BG_GetNumWeapons()` (0x4cae3..0x4caf1).

VERIFIED, the tail (0x4ccaf..0x4ccd5): it reads `ps.ammo[a]` and
`ps.ammoclip[c]`, subtracts the two values saved on entry (0x4ca5f, 0x4ca70),
and returns the sum. INFERRED: `Add_Ammo` returns `(ammo + clip) after -
(ammo + clip) before`, except the `clipOnly` shared-cap arm that takes the
weapon, which returns 0 (0x4cc82).

### 4.3 How `Pickup_Weapon` spends it

VERIFIED: `Pickup_Weapon` calls `Com_BitCheck(ps.weapons, W)` at 0x4cf37 and
branches on it at 0x4cf44 to 0x4d215.

The owned arm, 0x4d215. VERIFIED: a store of 0x94 (`EV_AMMO_PICKUP`, 148)
through the event pointer (0x4d218), `Add_Ammo(player, W, reserve + clip, 0)`
(0x4d22f), and `trap_SendServerCommand` of `f "GAME_PICKUP_AMMO\x14%s"`
(0x74b21) or `f "GAME_PICKUP_CLIPONLY_AMMO\x14%s"` (0x74b00) with the weapon's
displayName (0x4d23d..0x4d28f). INFERRED: the string goes only on a non-zero
gain. INFERRED, off 0x4d297..0x4d2ff: a gain of the whole amount goes straight
to the notify at 0x4d3a1; a partial take subtracts the gain from `count`, then
the overflow from the clip, writing -1 for an emptied `count` or clip
(0x4d2a0..0x4d2cf); with
ammo left over it reaches the notify when `g_weaponAmmoPools` is 0 (item
consumed, remainder lost), and returns 0 at 0x4d2ff when it is 1 (item stays
with the reduced counts, no event, no notify). VERIFIED: the
`g_weaponAmmoPools` default is "0". INFERRED: on a stock server the owned arm
reaches the `"trigger"` notify on every taken pickup.

VERIFIED, the unowned arm: `BG_GivePlayerWeapon` (0x4d1cd) and
`trap_SendServerCommand(client, 1, "a %i", W)` (`.rodata` 0x74bc7,
0x4d1e5..0x4d203) beside a compare of `bTouched` (0x4d1d5). INFERRED: the arm
runs the slot logic (section 5), gives the weapon, and sends `a` only on a use
(`bTouched == 0`). VERIFIED: the clip is compared against `clipSize`
(0x4d322), the excess added into the reserve (0x4d33c..0x4d345), the result
stored into `ps.ammoclip[c]` (0x4d37f), and `Add_Ammo(player, W, reserve,
clip == -1)` called at 0x4d399. INFERRED: the item's clip overwrites the
player's clip for that index rather than adding to it. INFERRED: the
`clip == -1` argument is always 0, since the clip was floored at 0 at
0x4ce5c, so `fillClip` never fires from here. INFERRED, from
`cgame_mp_x86.dll` 1.1 `FUN_3002e0d0` case `'a'` calling `FUN_30037f20`,
which writes `cg_weaponSelect`: the client switches to the weapon it picked
up.

## 5. Slots and swaps

VERIFIED: `ps.weaponslots` is `cl+0x314..0x319`, indexed by the weapon file's
`weaponSlot` 1..5 (`primary`, `primaryb`, `pistol`, `grenade`,
`smokegrenade`, table `.data` 0x7c940, also in `cod11-gsc-object-model.md`).
INFERRED, from `BG_GetEmptySlotForWeapon` (0x3aaac) and `BG_GivePlayerWeapon`
(0x36a38): a `primary`-class weapon (slot 1 or 2 in its file) takes slot 1,
else slot 2, and classes 3..5 take their own slot, so a player holds at most
two primaries, a pistol, a grenade and a smoke grenade. VERIFIED: no stock
`weapons/mp/*` sets `slotStackable` to 1 (four grenades set 0, the rest omit
it). INFERRED, from its first test of `def+0x7c`: `BG_GetStackSlotForWeapon`
(0x36cc8) never offers a slot on stock content. VERIFIED: `panzerfaust_mp` is
`weaponSlot primary`, `clipOnly 1`.

VERIFIED, `BG_GivePlayerWeapon` (0x36a38): a `Com_BitCheck` of the weapon
(0x36a52) with a `jne` to 0x36a73, which is `xor eax, eax` and a jump to the
epilogue; `def+0x74` against 6 (0x36a69, `je` to 0x36a73) and 7 (0x36a6e); a
`Com_BitSet` of the weapon (0x36a90); byte compares against 0 and stores of
the weapon at `cl+0x315` (0x36ac8, 0x36ad3), `cl+0x316` (0x36ae3, 0x36aee)
and `cl+0x314 + weaponSlot` (0x36aff, 0x36b07); `def+0x2fc` read at 0x36b0a
and 0x36b42 beside a `Com_BitCheck` (0x36b5a) and a `Com_BitSet` (0x36b22) of
the index it holds. INFERRED: a held weapon is not given again; a new one
takes the first empty slot its class allows, or none; every weapon on its
alt-fire chain not yet held is held beside it with no slot (the
`fg42_semi_mp` bit the capture reads beside the fg42's, section 12.4).
VERIFIED, the weapon field table: `weaponClass` at 0x7cad8 names
`def+0x74`, and its enum's name table at `.data` 0x7c964 reads `rifle`, `mg`,
`smg`, `pistol`, `grenade`, `rocketlauncher`, `turret`, `non-player`, so 6 is
`turret` and 7 `non-player`. VERIFIED, 1.5b's `BG_GivePlayerWeapon`
compares `def+0x74` with 6 and 7 (0x2c250, 0x2c265; its table at 0x81760
reads the same names), and UO's compares `def+0x80` with 7 and 9 (0x31d7a,
0x31d92), its table at 0xab4e0 reading `rifle`, `mg`, `smg`, `lmg`,
`pistol`, `grenade`, `rocketlauncher`, `turret`, `spotter`, `non-player`.
INFERRED, off the branch to the `xor eax, eax` return ahead of the
`RegisterItem` at 0x36a86: a turret or non-player class weapon is never
given and never registered. `giveWeapon` (0x430e2) ignores the return and
still runs its `Add_Ammo`. vcod: `never_given` in `builtins/client.rs`
(`a_turret_class_weapon_is_never_given`).

VERIFIED, `BG_IsPlayerWeaponInSlot(ps, weapon, followAlt)` (0x3a9f4): byte
loads of `cl+0x315` and `cl+0x316` (0x3aa53, 0x3aa5e) and of
`cl+0x314 + weaponSlot` (0x3aa7b), each compared against the weapon index; a
test of the third argument (0x3aa87) beside a read of `def+0x2fc` (0x3aa8d);
a compare against the starting index with a `jne` back to the slot compares
(0x3aa99, 0x3aa9c). INFERRED: with `followAlt` set, a weapon counts as in a
slot when it or any weapon on its alt-fire chain sits in one, so an alt mode
in hand is in its base weapon's slot. VERIFIED: `Pickup_Weapon` pushes 1 as
that argument (0x4cf77).

INFERRED, the slot conflict in `Pickup_Weapon`, off the branches at
0x4cf44..0x4d160, for a new weapon W and the held weapon H (`ps.weapon`,
`cl+0xb0`):

1. W has an empty slot: give it, drop nothing (0x4cff7..0x4d00f).
2. Otherwise W's `weaponSlot` equals H's: drop H (0x4d06a..0x4d0a6).
3. Else W's slot is 3..5: drop what sits in `weaponslots[W.slot]`
   (0x4d082..0x4d0a6).
4. Else W is a primary, H is not, and both primary slots are full: the loop
   over slots 1..2 drops that slot's weapon when `ammo[ammoIndex(W)] == 0 &&
   clip[clipIndex(W)] == 0` (0x4d0d0..0x4d128). The test reads W's indices,
   not the slot weapon's, so it does not vary with the loop: either slot 1 is
   dropped or the loop runs out, the player gets
   `f "GAME_CANT_GET_PRIMARY_WEAP_MESSAGE"` (0x74ba0, sent at 0x4d152), and
   nothing is picked up.
5. H is held but in no slot and W has no empty or stack slot: `Com_Printf`
   of the "cannot swap out a debug weapon" line (0x74b40), and the pickup
   fails (0x4cf74..0x4cfeb).

VERIFIED, before case 1: a `test` of `ps.weapon` (`cl+0xb0`, 0x4cf56) with a
`je` to 0x4cff7; a `Com_BitCheck` of it (0x4cf68) with a `je` at 0x4cf72 to
0x4cff0, which is `xor eax, eax` and a jump to the epilogue. INFERRED: while
`ps.weapon` names a weapon the player no longer holds, every pickup of an
unowned weapon fails with no message.

VERIFIED: `Drop_Weapon`'s return is stored into `ebp-0x2c` (0x4d0ab,
0x4d0c5); `ebp-0x2c` is compared against 0 at 0x4d160 with a `je` to 0x4cff0
(0x4d164); `BG_GivePlayerWeapon` is called at 0x4d1cd. INFERRED: a swap whose
drop yields no entity returns 0 before the give, the old weapon already
taken. An empty `clipOnly` weapon, which `Drop_Weapon` takes without dropping
(section 8), is the stock way there, and the next use finds the slot empty
and takes the item.

VERIFIED: the drop is `Drop_Weapon(player, weapon, NULL)` (0x4d0a6, 0x4d0c0),
and `G_SetOrigin` with the picked-up item's `currentOrigin` (`+0x134`),
`G_SetAngle` with its `currentAngles` (`+0x140`) and `trap_LinkEntity` run on
the dropped entity at 0x4d16a..0x4d1b7. INFERRED: a swap puts the old weapon
exactly where the new one lay, at rest, since `G_SetOrigin` replaces the
launch trajectory.

## 6. Health

`Pickup_Health` (0x4d400). VERIFIED: it compares the item's quantity against
5 and 100 (0x4d418, 0x4d41d) and holds an `add edx, edx` on `stats[2]`
(0x4d43c); it reads `count` and the quantity (0x4d441, 0x4d459); it
multiplies the amount by `stats[2]` and by 0.01 read as a float at 0x74bf0
(0.0099999998) and converts the product under a control word `| 0xc00`
(0x4d492); it compares the new health against the cap at 0x4d4a1.

INFERRED, the arithmetic:

- cap = `2 * maxHealth` for a quantity of 5 or 100, else `maxHealth`;
- `health += trunc(amount * maxHealth * 0.01f)`, a truncation; with the
  float constant below 0.01, `25 * 100 * 0.01f` truncates to 24;
- over the cap, health becomes the cap;
- otherwise `newPct = trunc(health * 100 / maxHealth)` clamped to 1..100 and
  `oldPct = max(1, trunc(oldHealth * 100 / maxHealth))`; when
  `newPct != min(oldPct + amount, 100)`, health becomes
  `min(oldPct + amount, 100) * maxHealth / 100` in integer division
  (0x4d4a9..0x4d557).

INFERRED, at `maxHealth` 100: the re-rounding restores the truncation's lost
unit, so the result is exactly `min(health + amount, cap)`. At any other
`maxHealth` it can end a point off `health + maxHealth * amount / 100` (150 and
25 from 50: 87). CoD2's is the same function, and measured at 150 and 40
(cod2-combat.md 6.3.3). VERIFIED live there.

VERIFIED: it writes `ps.stats[0]` (0x4d569), sends
`f "GAME_PICKUP_HEALTH\x15%i"` (0x74bd4) with the amount, not the gain
(0x4d575), notifies the item `"trigger"` with one argument, the player
(0x4d5a0..0x4d5b6), and returns -1 (0x4d5bb).

VERIFIED, stock scripts: `dm.gsc` 534 and `tdm.gsc` 629 call
`self dropHealth()` in `Callback_PlayerKilled`, and `dropHealth()` (dm 1067,
tdm 1196) spawns `item_health` at `self.origin + (0, 0, 1)` with a random yaw
into a 16-entry `level.healthqueue` that `delete()`s the entry it overwrites;
both `precacheItem("item_health")` (dm 169, tdm 178); `sd`, `re` and `bel`
drop no health. INFERRED: health drops are script, not engine, and stock play
uses only item 68 (`item_health`, "Med Health", quantity 25).

## 7. What a pickup writes

`Touch_Item` (0x4d5cc). VERIFIED: the item's `+0x172` is tested and cleared,
`other->client` is tested, and `other->health` (`+0x230`) is compared against
0 (0x4d5e5..0x4d60e). INFERRED: a pickup needs the byte armed and a live
client.

VERIFIED: `Touch_Item` references `f "GAME_PICKUP_CANTCARRYMOREAMMO\x14%s"`
(0x74c20) and a per-slot `f
"GAME_CANT_GET_{PRIMARY,PISTOL,GRENADE,SMOKER}_WEAP_MESSAGE"` through the jump
table at `.rodata` 0x74d2c (slots 1 and 2 to 0x74ba0, 3 to 0x74c60, 4 to
0x74ca0, 5 to 0x74ce0). INFERRED: they go out on a refused grab with
`bTouched == 0` on a weapon item that is not the player's own drop, the first
when the weapon is held. INFERRED: both are unreachable in stock play: the
use key never selects an ungrabbable item, and a use on an unowned weapon
always passes the grab test.

VERIFIED: `Touch_Item` calls `G_LogPrintf("Weapon: %i %s\n", playerEntNum,
def+4)` (0x74d06) or `"Item: %i %s\n"` (0x74d15) with the classname.
INFERRED: an accepted grab logs the first for a weapon and the second
otherwise, to `games_mp.log` before the pickup function runs, so a refused
swap still logs. VERIFIED, the retail capture (section 12.4): `def+4` is the
weapon's own name, not the item classname: `Weapon: 0 fg42_mp`, not
`mpweapon_fg42`.

VERIFIED: `Touch_Item` calls `Pickup_Weapon` at 0x4d798, `Add_Ammo` at
0x4d7b7 and `Pickup_Health`, and loads 40 (`mov edi, 0x28` at 0x4d861).
INFERRED, the dispatch on giType: 1 goes to `Pickup_Weapon`; 2 calls
`Add_Ammo(player, giTag, count ? count : quantity, 0)`, sends the same two
ammo strings, notifies the item `"trigger"` with the player, and takes a
respawn value of 40; 3 goes to `Pickup_Health`.

The event. VERIFIED: 0x92, `EV_ITEM_PICKUP` 146, is stored at 0x4d5de;
`Pickup_Weapon` stores 0x94, `EV_AMMO_PICKUP` 148, through the event pointer
at 0x4d218; 0x93, `EV_ITEM_PICKUP_QUIET` 147, and a `G_PlaySoundAlias(player,
noise)` sit at 0x4d890..0x4d8a3 beside a read of `ent+0x16e`. INFERRED: the
owned arm writes 148, and an item with a `noise` key takes 147 and plays the
alias. VERIFIED: `G_AddPredictableEvent` and `G_AddEvent` are both called on
the player with the item's `s.index` (`ent+0x8c`) as parm
(0x4d8ab..0x4d8df), beside a read of `cl+0x2124`, the `cg_predictItems`
userinfo value (`ClientUserinfoChanged` 0x421bc, 0x421ce; string 0x730b1).
VERIFIED: both write `ps.events[seq & 3]` and `ps.eventParms[seq & 3]` and
bump `ps.eventSequence` (`G_AddEvent` 0x67ca4; `G_AddPredictableEvent`
0x67c7c through `BG_AddPredictableEventToPlayerstate` 0x2e314). INFERRED: the
event fires only when the pickup function returned non-zero, the prediction
flag picks which of the two runs, and no event lands on the item entity.

Removal (0x4d8e7..0x4da33). INFERRED, off the branches:

- `wait == -1`: `flags |= 0x1000`, `s.eFlags |= 0x100`, `r.contents = 0`,
  `unlinkAfterEvent` (`+0x188`) = 1, and nothing else;
- otherwise the respawn value is the pickup function's return; a non-zero
  `wait` replaces it with `(int)wait`; a non-zero `random` adds
  `crandom() * random` with a floor of 1; a dropped item (`flags & 0x10`) gets
  `freeAfterEvent` (`+0x184`) = 1; then `r.svFlags |= 1`, `flags |= 0x1000`,
  `contents = 0`; a respawn above 0 arms `RespawnItem` at `level.time +
  respawn * 1000`, else the think is cleared; a dropped item's think is
  overwritten with `G_FreeEntity` at `level.time + 100`; `trap_LinkEntity`.

VERIFIED: the dropped-item think store is `G_FreeEntity` into `+0x200` and
`level.time + 0x64` into `+0x1fc` (0x4da17..0x4da29). VERIFIED: `r.svFlags`
bit 1 is the bit the snapshot builder skips on (`docs/protocol-1.1.md`,
entity selection), and `flags |= 0x1000` is the bit `ScrCmd_Hide` sets
(`cod11-combat.md`, 0x5dcdf). INFERRED: a taken item leaves every snapshot on
the frame it is taken; a dropped one is freed 100 ms later; a placed or
script-spawned one stays allocated and hidden.

Respawn values. VERIFIED: `Pickup_Weapon` tests `spawnflags & 8`
(`ent+0x178`, 0x4d3df) and loads `g_weaponRespawn` or -1 (0x4d3e8, 0x4d3f0);
`Pickup_Health` returns -1 (0x4d5bb); the ammo arm loads 40. VERIFIED, cvar
defaults: `g_weaponrespawn` "5", `g_weaponAmmoPools` "0". VERIFIED, stock
BSPs: no `mpweapon_*` has spawnflags 8 (only the eight `mpweapon_panzerfaust`
on `mp_railyard`, `mp_rocket` and `mp_ship` carry spawnflags 1) and none has
`wait` or `random`. INFERRED: no stock placed weapon respawns; a taken placed
weapon stays hidden for the rest of the level.

VERIFIED, `RespawnItem` (0x4ec7c): `r.contents = 0x407c0008` (0x4ece9, where
spawn writes 0x407c0108), `flags &= ~0x1000`, `svFlags &= ~1`, a link,
`G_AddEvent(ent, EV_ITEM_RESPAWN 197, 0)` (0x4ed0f) and `nextthink = 0`.
VERIFIED: `Use_Item` (0x4efc8) has the same body. VERIFIED, the capture in
section 14.3: `EV_ITEM_RESPAWN` rides the item entity. INFERRED: stock never
reaches it.

The `"trigger"` notify on a weapon. VERIFIED, 0x4d3a1..0x4d3d7: a compare of
the dropped-entity local against 0, `Scr_AddEntity` of it, `Scr_AddUndefined`,
`Scr_AddEntity(player)` and `Scr_Notify(item, scr_const+0x92, 2)`;
`GScr_LoadConsts` fills `+0x92` with `"trigger"` at 0x58c40. INFERRED: the
first argument pushed is the swapped-out item when there is one, else
undefined, and the player second. INFERRED: both arms reach it (the owned arm
with undefined for the swapped-out item), so a taken weapon always notifies on
a stock server (section 4.3).

## 8. Drops and the ring

`Drop_Weapon(ent, weapon, tag)` (0x4dd40).

VERIFIED: it calls `Com_BitCheck(ps.weapons, weapon)` (0x4dd72), compares
`def+0x2d4` (`clipOnly`) and the player's clip against 0 (0x4ddc3..0x4dde5),
and holds a `BG_TakePlayerWeapon` call and a return of 0 (0x4ddef,
0x4ddf4). INFERRED: a weapon the player does not hold, or an empty `clipOnly`
one, is taken and nothing drops.

VERIFIED: the launch velocity is `forward(yaw) * 150` (0x74d4c) with
`z = 200 + crandom() * 50` (0x74d58, 0x74d54), where this module's
`crandom()` reads (-3, -1] (section 14.1); the origin is `currentOrigin`
with z raised by half the entity's height (0x74d5c = 0.5); the call is
`LaunchItem(item, origin, velocity, ent->s.number)` (0x4deb4). Whether that
`currentOrigin` is snapped on a death depends on where the death ran:
`cod11-combat.md` 5.5.

VERIFIED, the player's ammo (0x4dec1..0x4df18): `ps.ammo[a]` is read into the
item's reserve and stored 0 (0x4ded7, 0x4deda), `ps.ammoclip[c]` read into
the item's clip and stored 0 (0x4defb, 0x4defe), `BG_TakePlayerWeapon` called
at 0x4df10, the `jmp` at 0x4df18 targets the stores into `+0x250` and
`+0x2cc` (0x4e075, 0x4e07b), and -1 is stored into each at 0x4e085 and
0x4e098. VERIFIED: no instruction between the reads and the stores jumps
backwards. INFERRED: an empty count or clip is written as -1. INFERRED: the
item takes the player's whole reserve for the weapon's ammo index and the
whole clip; other held weapons sharing the ammo index lose that reserve with
the dropped one. INFERRED: 0x4df20..0x4e073 is the arm for an entity without
a client, which draws the counts from `dropAmmoMin`/`dropAmmoMax`; no stock
path reaches it.

VERIFIED, 1.5b's `Drop_Weapon` (game15 0x5c0f6) and UO's (game.mp.uo
0x652e6): the launch is `Drop_Item(ent, item, 0, 0)` (game15 0x5c202), and a
client's drop reads the whole reserve and clip and stores 0 into both before
`BG_TakePlayerWeapon` (0x5c283), as on 1.1d. The `0.5 * (1 + rand() / 2^31)`
and `0.25 + 0.5 * rand() / 2^31` draws (0x5c2eb..0x5c369, constants
0x89ff0..0x89ffc) sit in the arm taken when `ent->client` (`ent+0x15c`) is
NULL. INFERRED: as on 1.1d, a player's drop never draws its counts; the draw
a stock item can reach is `Pickup_Weapon`'s (4.1).

VERIFIED, `BG_TakePlayerWeapon` (0x36b78): it clears the slot byte in
`ps.weaponslots` (0x36c51, 0x36c63), clears the weapon's bit (0x36c73) and
follows `def+0x2fc` clearing each chained weapon's bit (0x36c7e..0x36cb4).
INFERRED: the chain is the alternate-mode weapon.

VERIFIED: the tag argument (`ebp+0x10`) is compared against 0 at 0x4e0a2, with
a `je` to 0x4e273. INFERRED: the block below runs only when a tag is passed,
which `dropItem` always does (default `"tag_weapon_right"`, `.rodata`
0x731d4, loaded at 0x43720 in `PlayerCmd_dropItem`) and the swap never does
(it passes NULL). VERIFIED, the tag block: `G_DObjGetWorldTag` (0x4e0bb), a
capsule trace with mask 0x411 from the entity's centre to the tag that moves
`pos.trBase` and `currentOrigin` and sets `trTime = level.time`
(0x4e14b..0x4e194); angles from the tag axis with roll +90 (0x74d64);
`apos.trType = 2`, `apos.trTime = level.time`, `apos.trDelta = crandom() *
(50, 40, 60)` (0x4e252..0x4e270, constants 0x74d54, 0x74d68, 0x74d6c).

VERIFIED, `LaunchItem(item, origin, velocity, owner)` (0x4db98), the stores:
`RegisterItem(index, 1)`; a slot from `GetFreeCueSpot` (0x4dbc7) stored with
the entity number into the ring at `level+0x1d5c` (0x4dbde); `eType` 3
(0x4dbe5); `s.index` (0x4dbec); classname; bounds from the constants -1
(0x74d44) and 2 (0x74d48); `svFlags |= 0x200`; `s.eFlags |= 0x10`
(`or byte [ent+0x8], 0x10` at 0x4dc93); `contents 0x407c0108`;
`clipmask 0x81`; `s.clientNum = owner` (0x4dcae); the world model; touch
`Touch_Item_Auto` (0x4dcd0); `pos.trType 5`, `trTime = level.time`,
`trDelta = velocity`; think `DroppedItemClearOwner` at `level.time + 1000`;
`flags = 0x10` (0x4dd24). INFERRED: a weapon item gets bounds
`(-1,-1,-1)..(1,1,1)` and any other `(-1,-1,0)..(1,1,2)`.

VERIFIED, `DroppedItemClearOwner` (0x4efb4): its whole body writes 0x3fe into
`s.clientNum` (0x4efba). INFERRED: the dropper can pick its own drop up again
1000 ms after the launch.

VERIFIED, `GetFreeCueSpot` (0x4da44..0x4db97): a slot loop bounded by 0x1f
(0x4db55); a test of the ring entry against 0 (0x4da6c); a test of the
entity's `inuse` byte (`+0x160`, 0x4da8c) beside a store of 0 into the ring
entry (0x4da97); a starting distance of 99999.0 (0x74d40), a
`VectorDistance` call, and compares of `cl+0x20ec` against 2 and
`ps.pm_type` against 5 (0x4dade, 0x4dae7); an `fcom` of each slot's distance
against the best so far (0x4db3a); a store of `G_FreeEntity` and
`level.time + 1` into the chosen slot's entity (0x4db75..0x4db85).
INFERRED: an empty ring entry returns its slot, as does an entry whose entity
is gone, after zeroing it; a live entry's distance is the smallest to any
client at `cl+0x20ec` 2 and `pm_type` 5, else 99999; the largest distance
wins on a strict greater-than. INFERRED: with all 32 held, only intermission
clients count toward the distance, so in play every slot scores 99999, slot 0
is the only one strictly above the starting 0, and slot 0 is evicted every
time. The new drop then takes slot 0, so once the ring is full each further
drop evicts the one before it.

VERIFIED, `LaunchItem` 0x4dbcc..0x4dbde: 1.1d's ring stores the entity
number (`(ent - g_entities) / 0x314`), and `GetFreeCueSpot` reads it back
through `g_entities[n]` and tests only `inuse` (0x4da80..0x4da8c), while
`G_FreeEntity` (0x66948) has no store into `level+0x1d5c`. INFERRED: a drop
freed by a pickup or a script `delete` keeps its slot once another entity
takes its number, and when that slot is 0 of a full ring the next drop
schedules the free on the new holder (0x4db75..0x4db85). VERIFIED, 1.5b and
UO: `G_FreeEntityRefs` zeroes a ring word equal to the freed entity
(cod11-turrets.md 8), so there a freed drop's slot is empty at once. vcod:
`DropRing::claim` reads the slot by number on 1.1 and by the entity's handle
on 1.5 and UO.

VERIFIED, 1.1d `G_RunThink` (0x50d08): it returns when `nextthink`
(`+0x1fc`) is 0 or below (0x50d1a) or past `level.time` (`level+0x1e8`,
0x50d1c), else zeroes `nextthink` (0x50d24) and calls `think` (`+0x200`), a
NULL one being a `G_Error` (0x50d3f). INFERRED: the eviction's
`G_FreeEntity` at `level.time + 1` overwrites whatever think the holder had
and runs on its next turn. vcod's `ObjectTable::schedule` and
`ObjectTable::run_think` do the same for an item, a script model or any
holder whose turn ends in `GameHost::run_entity_think`. VERIFIED: 1.1d's
`G_RunMissile` ends in `G_RunThink` (0x54050, 0x54398). INFERRED: a grenade
that took a held slot's number loses its fuse to the free and vanishes
unexploded a frame on. vcod hands that free to the missile pool
(`Missiles::schedule_free`, `cod11-combat.md` 13.8).

VERIFIED, `G_RunItem` (0x4eb18): a `trap_PointContents` with mask 0x80000000
(0x4ec47..0x4ec4f) and a `G_FreeEntity` (0x4ec5f). VERIFIED, on a patched
map (section 14.5): an item whose origin is in a brush carrying that bit when
its sweep meets something is freed. INFERRED, from the absence of any other
free: a drop lives until it is picked up, until it holds slot 0 when a drop
is made with all 32 slots held, or until it lands in `CONTENTS_NODROP`.
VERIFIED: the two `0x7530` immediates in `.text` sit in `Cmd_CallVote_f`
(0x47fac) and `fire_rocket` (0x54666), so no 30-second item timer exists.

VERIFIED: `ClientEvents` (0x3fd24) turns `EV_DROPWEAPON` (196) into
`Drop_Weapon(player, ps.weapon, "tag_weapon_right")` (jump table `.rodata`
0x72c84, 0x3fe50..0x3fe8c). INFERRED: nothing in the module raises that
event; an immediate search finds no raiser.

## 9. The item on the wire

VERIFIED, the stores: `eType` 3; `index` the `bg_itemlist` index (a weapon's
index 1..64 through configstring 7, 65..69 fixed); `eFlags |= 0x10` in
`G_SpawnItem` (0x4e774), `FinishSpawningItem` (0x4e32b) and `LaunchItem`
(0x4dc93); `clientNum` 0x3fe for a placed or spawned item (0x4e7a5), the
dropper's entity number on a drop (0x4dcae), and 0x3fe once
`DroppedItemClearOwner` runs (0x4efba). VERIFIED: the entity netfield
`clientNum` is 8 bits, so 0x3fe arrives as 254, the "constant 254 sentinel"
of `clientstate-wire-format.md`.

VERIFIED, against `crates/server/tests/fixtures/entities/mp_carentan-dm.txt`:
placed items read `eFlags 16`, `clientNum 254`, `groundEntityNum 1022`, `index
23` (the panzerfaust) and `apos.trBase[2]` 0x42b40000 (90.0). VERIFIED:
`FinishSpawningItem` traces a capsule 4096 units down with mask 0x411
(0x4e350, 0x74db4), calls `G_SetOrigin`, compares the item's giType against 1
at 0x4e4c6, and adds 90 (0x74dbc) to the roll at 0x4e4cf. INFERRED: the roll
add runs only for a weapon item (giType 1). INFERRED: a placed item is dropped
to the floor with `pos.trType` 0, as the fixture carries.

VERIFIED, `G_SpawnItem` (0x4e634): `level.spawning` (`level+0x1344`) compared
against 0 at 0x4e7c3; an arm that stores `FinishSpawningItem` as the think at
`level.time + 200` (0x4e7dc..0x4e7ec); a test of `spawnflags & 1` at 0x4e7f8
with a `jne` to 0x4e820; 0x3ff into `groundEntityNum` (`ent+0x7c`, 0x4e801);
a giType compare against 1 at 0x4e808; an add of 90 (0x74e40) to the roll
(`ent+0x148`, 0x4e814); then `G_SetAngle`, `G_SetOrigin` and
`trap_LinkEntity` (0x4e82b..0x4e847). VERIFIED: only
`G_SpawnEntitiesFromString` writes `level.spawning` (0x622e4, 0x62326).
VERIFIED, section 14.9's captures: during the map load an item waits 200
ms for `FinishSpawningItem`. INFERRED: outside it (a script `spawn`) the
item is linked in place and, unless
`spawnflags & 1`, gets `groundEntityNum` 0x3ff and, for a weapon, the +90
roll. INFERRED: a script spawn with `spawnflags & 1` skips both, since the
`jne` at 0x4e7ff passes over the 0x3ff store and the roll add. VERIFIED,
section 14.4: `G_RunItem` then switches an airborne item to `pos.trType` 5 at
`level.time` (0x4eb24..0x4eb3f), so it falls and settles.

VERIFIED: the bounds (±1), `contents 0x407c0108` and `svFlags 0x200` are
server-side only; none is an entity netfield. INFERRED: the touch never uses
the bounds, only `BG_PlayerTouchesItem`'s box (section 1).

INFERRED: a pickup takes the item out of snapshots through `svFlags & 1`
(section 7) and puts no event on the item. VERIFIED: `EV_ITEM_POP` (198) is
raised only in `Blocked_DoorRotate` (0x56952) and `Blocked_Door` (0x578be).
INFERRED: it is a door event, not a pickup one.

## 10. The script side

VERIFIED, from their relocations: `Touch_Item`, `Pickup_Weapon`,
`Pickup_Health` and `G_TouchTriggers` call only `Scr_AddEntity`,
`Scr_AddUndefined` and `Scr_Notify` into script. INFERRED: no
`CodeCallback_*` is involved in a pickup.

- `"touch"` (`scr_const+0x90`). VERIFIED: item with the player and player with
  the item on every touch-pass contact (0x3fa42, 0x3fa61); item with the
  player on a use (0x4857b). INFERRED: raised before the grab test, so it
  fires for an item that is then refused.
- `"trigger"` (`scr_const+0x92`) on the item. VERIFIED: two arguments on a
  weapon (the swapped-out item or undefined, then the player; section 7), one
  (the player) on an ammo item and on health. INFERRED, off the push order:
  script reads it as `waittill("trigger", player, droppedItem)`, after the
  grab.

VERIFIED, the builtins stock scripts use: `precacheItem`,
`spawn("item_health", ...)`, `dropItem(weapon [, tag])`, `delete` and
`getcurrentweapon`. VERIFIED: `PlayerCmd_dropItem` (0x43684) calls
`BG_GetWeaponIndexForName` (0x436f2) and tests its result against 0
(0x436fd, `je` to 0x43735), calls `Drop_Weapon` (0x4372b), `BG_FindItem`
(0x43739) and `Drop_Item` (0x4ed30, called at 0x4374b), and passes the
result to `GScr_AddEntity` (0x4375b). INFERRED: a weapon name goes to
`Drop_Weapon`, any other name through `BG_FindItem` to `Drop_Item`, and the
builtin returns the dropped entity (undefined when `BG_FindItem` finds
nothing). VERIFIED, stock scripts: every gametype calls
`self dropItem(self getcurrentweapon())` on death (dm 531, tdm 626, sd 832,
re 938, bel 656). INFERRED: the death weapon drop is script, like the health
drop.

## 11. Not modelled

What vcod leaves out, with the retail reading each skips:

- `RespawnItem`'s team pick landing on a slot freed since the load
  (section 14.8): retail runs the body on the freed slot, vcod on nothing.
- The `wait == -1` arm of `Touch_Item` (section 7): vcod hides the item for
  good and sets neither `eFlags` 0x100 nor `unlinkAfterEvent`. Script cannot
  write `wait` (a keyword), and no stock BSP item carries one.
- `cg_predictItems`: the choice between `G_AddPredictableEvent` and
  `G_AddEvent` (section 7); both write the same ring.
- The unreachable refusal lines: `GAME_PICKUP_CANTCARRYMOREAMMO` and the
  per-slot `CANT_GET` lines for pistol, grenade and smoke grenade (section 7).
- The ammo items 65 and 66 (giType 2).
- The intermission-client scoring in the drop ring (section 8): in play slot 0
  is always the one evicted.
- The `noise` key's quiet event 147 and its sound alias (section 7).
- The player byte `ent+0x172` that both `Cmd_Activate_f` (0x4848e) and
  `G_CheckForCursorHints` (0x4f5e4) test (section 2).
- The trace retail spends on an unusable turret in the use scan: vcod scores
  it the same way but never traces it (`item::activate_ent`, cod11-turrets.md
  13).

## 12. The retail capture

A run against the retail 1.1d dedicated server on mp_carentan, with
`client-probes/probe_pickup` as the gametype under
`+set probe_teleport 1 +set scr_allow_fg42 1`, wrote two fixtures in
`crates/server/tests/fixtures/items/`: `mp_carentan-dm-pickup.txt`, the
`--save-pickup` client ("the client fixture"), and
`mp_carentan-dm-pickup-script.txt`, the server's `games_mp.log` ("the script
fixture"). Times are server times: a `!trace`'s `serverTime` and a `PROBE`
line's `getTime()`. The client fixture records an item entity's `index`,
`clientNum`, `eFlags`, `groundEntityNum` and trajectories, and none of its
event fields. The probe is client 0.

The times in sections 12 and 13 are the 2026-09-24 run's. The fixtures now
hold the 2026-11-14 recapture (13.5), which runs 16600 ms earlier from the
first `trigger` on (252 at 12700, 258 at 14750, 255 at 18150, 170 at 19650)
with the same lines in the same order. VERIFIED, both script fixtures.

### 12.1 A stock server has no fg42 on mp_carentan

VERIFIED, `default_mp.cfg` in `localized_english_pak0.pk3`: it carries
`set scr_allow_fg42 0`, the only `scr_allow_*` line set to 0
(`crates/server/src/cvars.rs` mirrors it). `cod11-gsc-language.md` section 9
and `cod11-gsc-object-model.md` section 17 record that
`_teams::restrictPlacedWeapons` deletes every `mpweapon_fg42` on that value.
VERIFIED, a run of this recipe without the override (log not committed): the
census logged the eight panzerfausts and no fg42, and the teleport thread
logged `teleport unsupported mp_carentan`. INFERRED: a stock `dm` round on
mp_carentan has no fg42 to pick up, and the capture needs the override.

VERIFIED, the script fixture's census: the fg42s are entities 252 at
(468, -822, 32.53) and 258 at (838, 2222, -22.83), the panzerfausts
247..250 and 253..256. Numbering the lump's item blocks alone gives 251 and
257, one low. VERIFIED, the entity lump: an `ammo_panzerfaust_box3`
`script_model` sits just before each fg42, and
`crates/server/tests/fixtures/entities/mp_carentan-dm.txt` carries entity 257
as `eType 8`, `index 56`.

### 12.2 Standing on an unowned weapon

VERIFIED, client fixture, `[phase stand]` and `[phase aim]`: no `!server`
line, `eventSequence` 0 throughout, and entity 252 on the wire with `index 6`
and `clientNum 254`. VERIFIED, script fixture: `touch 252 <t> 0` and
`ptouch 0 <t> 252` every 50 ms from 24050 to 29300, and no `trigger` line
for 252 before 29300. INFERRED, as sections 1 and 3 predict: the touch pass
notifies for an unowned weapon and the grab test refuses it on a touch.

VERIFIED: the log carries one line of each per 50 ms server frame, while the
client sent a usercmd every 16 ms. INFERRED: the log cannot count notifies
inside one frame, so section 1's once-per-usercmd touch pass is neither
confirmed nor refuted here.

VERIFIED, script fixture: on every grab frame the `Weapon:` line comes first,
then `trigger`, then that frame's `touch` lines. INFERRED: script line order
inside a frame is not the order the engine raised the notifies in (sections 1
and 2 read `"touch"` as raised first), so a comparison against this file
treats one frame's lines as a set.

### 12.3 The cursor hint

VERIFIED, client fixture, the `hint=` column
(`serverCursorHint:Val:String`):

| hint | server time | situation |
|---|---|---|
| `0:0:255` | 26950..28000 | `stand` and the first `aim` snapshot, view level, fg42 under the feet |
| `15:0:255` | 28050..29250 | view pitched 87.9 down at fg42 #1: 9 + 6 |
| `0:0:255` | 29300..31250 | fg42 #1 taken, view still on its spot |
| `79:0:255` | 31300 only | first snapshot on fg42 #2 with an fg42 held: 73 + 6 |
| `0:0:255` | 31350..34400 | fg42 #2 taken, rest of `touch2` and all of `switch` |
| `32:0:255` | 34450..34700 | `use2`, aimed at a panzerfaust: 9 + 23 |
| `0:0:255` | 34750..35650 | dropped carbine owned by the probe, a panzerfaust held |
| `21:0:255` | 35700..36200 | 9 + 12, from the snapshot the carbine's `clientNum` first reads 254 |
| `32:0:255` | 36250..42200 (last trace) | carbine held again, aim still on where the panzerfaust dropped |

`serverCursorHintVal` reads 0 and `serverCursorHintString` 255 on every trace.

INFERRED: every value matches section 2.3's encoding (unowned weapon
`9 + giTag`, owned `73 + giTag`), and an item the grab test refuses hints
nothing. vcod sends the hint in this encoding.

### 12.4 The use key on an unowned weapon

VERIFIED, client fixture, `[phase use1]`: the tap's two cmds carry
`buttons=64` (st 29266 and 29283); the snapshot at 29300 carries
`!server a 6`; `events[0]` 146 with `eventParms[0]` 6 (`eventSequence` 0 to
1); `weapons[0]` 4368 to 4560, bits 6 and 7 added (`fg42_mp` and its alt
`fg42_semi_mp`); `weaponslots[0]` 0x04000C00 to 0x04060C00, slot 2
(`primaryb`) from 0 to 6 with slot 1 keeping the carbine's 12; clip `5:20` and
ammo `5:70` added; entity 252 gone from the `!item` lines. `weapon` stays 12
on that frame. VERIFIED: the putaway (156) at 29350 and the raise (155) at
30000 bring `weapon` to 6, and every cmd from st 29300 on carries weapon byte
6. INFERRED: those two events are the probe's answer to `a 6` (the client
switch in section 4.3), not part of the pickup. VERIFIED, script fixture:
`Weapon: 0 fg42_mp` and `PROBE trigger 252 29300 0 undefined`.

INFERRED, all as predicted: clip 20 and reserve 70 out of `count 90`
(section 4.1), the empty `primaryb` slot (section 5), `a` on a use and the
event on the player with the item index as its parm (sections 4.3 and 7), the
undefined for the swapped item (section 7). VERIFIED: the item left the wire
on the event's own frame, as section 7 predicts.

### 12.5 Walking onto an owned weapon

VERIFIED, client fixture, `[phase touch2]`: the probe stands at
(838, 2222, -21.8) from 31300, after the script fixture's
`PROBE teleport 0 2`; the snapshot at 31350 carries `events[3]` 148 with
parm 6 (`eventSequence` 3 to 4), `!server f
GAME_PICKUP_AMMO\x14WEAPON_FG42`, ammo `5:70` to `5:160` with clip `5:20`
unchanged, and entity 258 gone. VERIFIED, script fixture: `Weapon: 0 fg42_mp`,
`PROBE trigger 258 31350 0 undefined`, and one `touch 258` and one
`ptouch 0 ... 258`, both at 31350.

INFERRED, as section 4.3 predicts: the owned arm hands the item's whole 90
(clip 20 plus reserve 70) to `Add_Ammo` with `fillClip` 0, so all of it lands
in the reserve. VERIFIED, the `trigger` line above: a pickup through the owned
arm notifies `"trigger"` on the item, with undefined for the swapped item,
which section 7 reads off control flow. VERIFIED: the probe is on the spot at
31300 with hint 79 and no event, and the 148 arrives at 31350. INFERRED: the
teleport's `setOrigin` ran in the 31300 script frame, after that frame's
touch pass, so 31350 was the first touch pass at the new spot.

### 12.6 The swap

VERIFIED, client fixture, `[phase use2]`: the tap's cmds at st 34716 and
34733; the snapshot at 34750 carries `!server a 23`, events 146 (parm 23) and
155 (parm 0) in slots 2 and 3 (`eventSequence` 6 to 8), `weapon` 0 with
`weaponstate` 1, `weapons[0]` 8389072 (bit 12 cleared, bit 23 set),
`weaponslots[0]` 0x04061700 (slot 1 from 12 to 23), clip `18:1` added and
clip `10:15` and ammo `10:400` gone, entity 255 gone, and a new item 170 with
`index 12`, `clientNum 0`, `eFlags 16`, `groundEntityNum 0`, `pos` type 0 at
(826, 2274, -22.8) and `apos` (0, 270, 90), both entity 255's own. The
snapshot at 34800 reads `weapon` 23. VERIFIED, script fixture:
`Weapon: 0 panzerfaust_mp`, `PROBE trigger 255 34750 0 170:mpweapon_m1carbine`,
one `touch 255 34750 0` and no `ptouch`, then
`PROBE item 170 mpweapon_m1carbine 34750`. VERIFIED: the run has no
`PROBE other` line besides `other 0 noclass 23650`. INFERRED: that line is
entity 0, the probe's own slot seen before its first spawn, so the watch list
covered the drop.

INFERRED, as predicted: the same `weaponSlot` drops the held weapon (section
5, case 2), laid where the new one lay and at rest (section 5); the drop
takes the dropper's whole reserve and clip (section 8); a placed panzerfaust
yields clip 1 and no reserve (section 4.1); the `"trigger"` notify carries the
dropped item next to the player (section 10); a use sends `"touch"` to the
item alone (section 2). VERIFIED, two readings sections 5 to 9 lacked: the
swap frame reads `weapon` 0 with `EV_RAISE_WEAPON` (155) on the ring beside
the pickup event, and a swap's drop reads `groundEntityNum` 0 where a placed
item reads 1022.

VERIFIED: the capture reads the drops' 0 only between level times 34750 and
42200, while `crates/server/tests/fixtures/entities/mp_carentan-dm.txt`'s
header says items read 0 for the first minute after a map load; the placed
items here already read 1022 at 26950. INFERRED: the capture alone cannot
tell "a drop reads 0" from an early-level effect. VERIFIED, the listings:
`LaunchItem` has no store into `groundEntityNum` (`ent+0x7c`); the stores in
the item functions are `G_SpawnItem` (0x3ff at 0x4e801), `FinishSpawningItem`
(0x4e437) and `G_BounceItem` (0x4ea1f); `G_RunItem` compares it against 0x3ff
at 0x4eb24 and compares `pos.trType` against 0 and 8 before a `G_RunThink`
call (0x4eb42..0x4eb57). INFERRED: `G_RunItem` only thinks for a stationary
item, so after a swap's `G_SetOrigin` puts the drop at `trType` 0 nothing on
its path writes the ground entity, and the 0 is whatever the allocation left,
not a landing. Where `G_Spawn` gets that 0 is unread, so the early-level
reading is not ruled out.

VERIFIED, `G_BounceItem` (0x4e858): a 16-bit load of the trace's +0x28
(0x4ea1b) stored into `ent+0x7c`, `groundEntityNum` (0x4ea1f). INFERRED: a
drop that lands through `G_BounceItem` takes the entity it landed on as its
ground, the world's 1022 on a floor; a `dropItem` drop is launched at
`pos.trType` 5 (section 8) and lands that way. INFERRED: the swap's drop is
placed with `G_SetOrigin` at `trType` 0 and never reaches `G_BounceItem`, so
its 0 is consistent with the value `G_Spawn` left, though the early-level
reading stays open. No capture of a death drop measures its
`groundEntityNum`.

### 12.7 The dropper's lockout

VERIFIED, client fixture: item 170's `clientNum` reads 0 on every snapshot
from 34750 to 35650 and 254 from 35700. The first `!item` reading 254 is at
probe ms 8754 and the use2 tap's first `!cmd` at ms 7761, 993 ms apart,
inside the predicted 1000 ± 50. INFERRED: the grab ran at `level.time` 34700
(the tap's cmd time 34716 falls between the frames at 34700 and 34750), and
`DroppedItemClearOwner` ran at 35700, exactly section 8's 1000 ms.

VERIFIED, `[phase early]`: the tap's cmds at st 35217 and 35234 raise no
pickup event, no `!server` line and no `trigger` line, and the fixture carries
no `# early took` note. INFERRED: the carbine was still locked and every
placed panzerfaust in reach was owned and full, so nothing could be grabbed.

VERIFIED, `[phase late]`: the tap at st 36217; the snapshot at 36250 carries
`!server a 12`, events 146 (parm 12) and 155 in slots 0 and 1, `weapon` 0,
the carbine back in slot 1 (`weaponslots[0]` 0x04060C00, `weapons[0]` 4560)
with clip `10:15` and ammo `10:400`, clip `18:1` gone, item 170 gone, and a
new item 171 with `index 23`, `clientNum 0`, at item 170's origin and angles;
171's `clientNum` reads 254 from 37200. VERIFIED, script fixture:
`Weapon: 0 m1carbine_mp` and `PROBE trigger 170 36250 0 171:mpweapon_panzerfaust`.
INFERRED: the drop kept the 400 and 15 it was dropped with and handed them
back whole (sections 4.3 and 8).

### 12.8 Where the event rides

VERIFIED: all four pickup events in the run (146 at 29300, 34750 and 36250,
148 at 31350) arrive in the playerstate's `events` ring with the item's
`index` as the parm. VERIFIED: each taken item left the wire on the snapshot
that carries its event, and the client fixture records no item event field.
INFERRED: an event on the item's own state is not observable in this capture,
so section 7's "no event lands on the item entity" stays INFERRED.

### 12.9 The watcher threads

VERIFIED: the server ran its full 150 s with no `script runtime error` in its
console, and the watchers on item 170, spawned mid-run, logged its `touch`
and `trigger` lines. INFERRED: a watcher's `endon("death")` on an item that is
taken or freed ends or parks without an error.

## 13. The A/B runs: what retail measured, and vcod's port

| retail | vcod (`crates/server/src/game/`) |
|---|---|
| `Touch_Item` | `pickup::touch_item`, pure over an `Inventory` and the item's `ItemCounts`; `item::touch` builds both off the host's mirrors, runs it and writes the result back |
| `G_GetActivateEnt` | `item::activate_ent`, called from `ScriptRuntime::item_pass` (`script/touch.rs`) on the use key's rising edge, in the same pass as the walk-over touches |
| `G_CheckForCursorHints` | `ScriptRuntime::cursor_hint_pass`, beside `ClientEndFrame`'s aim trace |
| `Drop_Weapon` | `pickup::drop_weapon` and `item::launch_weapon` |
| `Drop_Item` | `item::drop_item` |
| `PlayerCmd_dropItem` | `builtins::client::drop_item`, which a death's script calls |
| the 32-slot ring (1.5b's and UO's `g_maxDroppedWeapons`, `coduo-diff.md` 12.1) | `item::DropRing` |
| `G_RunItem`, `G_BounceItem` | `item::run_items`, `run_flight` |
| script `spawn` of a `bg_itemlist` classname | `item::spawn_in_place`, which leaves it to fall as section 14 measures |
| `FinishSpawningItem` | `spawn::finish_spawning_item`, the item's think after the load (14.9; CoD2's, cod2-combat.md 6.3.2); CoD4's weapons: `cod4::item::finish_spawning` |

A swap's drop is launched as `Drop_Weapon` launches one and then placed
exactly where the replaced item lay (`DropAt::Swap`), never landing, so its
`groundEntityNum` reads 0 rather than the world's 1022 (section 9). UO
places it so only off a dropped item (`coduo-diff.md` 12.1).

The pickup arithmetic never touches a player entity's fields directly.
`item::inventory` copies the host's `HostClient::weapons`, `HostClient::ammo` and
`HostClient::vitals` mirrors into an `Inventory`, `touch_item` mutates a copy, and
`write_back` copies weapons and health onto the host at once and queues every
changed ammo or clip count as a `WeaponOp` and the event as a `SimOp`.
`GameHost::weapon_op` moves the host's ammo mirror as it queues, so a
`dropItem` later in the tick reads what an earlier pickup took, and the ops
reach the toucher's sim at the end of that cmd's passes (13.2). An empty-clip
drop is picked up empty, as its `-1` count or clip reads (section 4.1). The
use key's scan filters every ungrabbable candidate out with `can_grab` before
it scores or traces the rest, which matches `G_GetActivateEnt`'s list once
the entries scored 10000 behind are cut (section 2.1). Items, usable turrets
and `trigger_use`s share the scan (`cod11-gametypes-re-bel.md` 4).

Divergences from retail that fail no test: section 11's list. The
retail-capture gate has no `GAPS` entry; section 13.4 is a live run against
ours, not the gate.

`crates/server/tests/pickup_ab.rs` replays section 12's capture against vcod:
the probe as the gametype under `probe_teleport 1` and `scr_allow_fg42 1`, the
capture's cmds on retail's clock at their own stamps (13.5), the view each
retail snapshot reports. It diffs per snapshot the weapon, the cursor hint,
the item and weapon events and the origin; per phase the inventory, the
pickup events, the commands and the items; and the script log's `Weapon:`,
`trigger`, `touch` and `ptouch` lines per phase as a set. Its rulings follow.

### 13.1 An item notify's waiters run before the frame's waits

VERIFIED, `probe_pickup.gsc`: `watch_trigger` is the only writer of
`level.probe_taken`, and `try_teleport` runs in the `watch_teleports` loop,
started in `main` before any item watcher, and calls `wait 2` between reading
the flag and the second `setOrigin`. VERIFIED, the client fixture: the second
teleport is on the 31300 snapshot, 2000 ms after the 29300 trigger notify.
INFERRED: the loop, parked on `wait 0.05`, read the flag in the 29300 frame,
so the `"trigger"` waiter ran before that frame's `wait`s came due. VERIFIED,
the script fixture: the census loop's `PROBE item 170` line, from a thread
also started before the watchers, follows the 34750 `trigger` and `touch`
lines. INFERRED: the same order.

VERIFIED, `G_RunFrame` 0x50540..0x50653: the queue drain and its
`Scr_RunCurrentThreads` come before the entity loop and before `Scr_SetTime`
walks the clock (`cod11-gsc-language.md`, "Engine notifies and the trigger
queue"). Trap: run in thread age instead, the teleport comes at 31350 and the
ammo pickup at 31400.

### 13.2 A pickup reaches the playerstate inside its cmd

VERIFIED: `ClientThink_real` calls `G_TouchTriggers` at 0x405b3 and
`Cmd_Activate_f` at 0x4064e (section 1). VERIFIED: `Add_Ammo` stores the
summed reserve through `cl+0x10c` at 0x4ca76; `BG_GivePlayerWeapon` calls
`Com_BitSet` on `cl+0x30c` (`ps.weapons`) at 0x36a90; `BG_TakePlayerWeapon`
clears the held bit at 0x36c73 (section 8); `Pickup_Weapon` writes
`ps.weaponslots` at 0x4d09b; `G_AddEvent` and `G_AddPredictableEvent` write
`ps.events` and bump `ps.eventSequence` (section 7). INFERRED: a pickup's
ammo, held bits, slots and event are in the toucher's playerstate when the
touch pass or the use key returns, inside its cmd, so the client's next
`Pmove` and any damage callback before it read them.

vcod: `Server::replay_moves` applies everything queued for the mover at the
end of each cmd's touch pass, item pass and use key, with its weapons and
vitals mirrored (`apply_callback_ops`, the hit's own path), so a hit's
`ScriptRuntime::take_ops_of` finds only its own callback's ops. A non-lethal
`trigger_hurt`'s damage, the other thing the touch pass queues for the mover,
lands there too. The trap: ops applied after the script frame instead reach
the sim a tick late, or at a later hit on the toucher in the same tick, so
one pickup lands at different points from tick to tick. Pinned by
`a_walk_over_pickup_lands_before_the_next_cmd` (`crates/server/src/server/frame.rs`),
which reads the ammo and a 148 ahead of the next cmd's shot on the ring
straight after the move pass.

VERIFIED, sections 12.6 and 12.7: each swap snapshot (34750 and 36250) reads
`weapon` 0 with 155 beside the 146, and the next reads the new weapon.
VERIFIED, the gate with the ops applied after the script frame: the 146 on
that snapshot with `weapon` still the old one, and the 155 on the next beside
the new weapon. INFERRED: the cleared held bits reached the sim a tick late,
so the disarm retail's next cmd runs on the unheld `ps.weapon` (section 5)
ran a tick late. VERIFIED, the gate now: both swap snapshots read retail's
shape, with no row excused.

VERIFIED, the client fixture: the cmd stamped 29300 carries `weapon` 6, the
cmd before it 12, and both it and the `a 6` line are logged at ms 2357, the
29300 trace's; retail's putaway 156 is on the 29350 snapshot. INFERRED: the
probe built that cmd after reading the `a 6` the 29300 snapshot's packet
carried, so retail ran it in the next frame. The replay runs a cmd stamped on
a snapshot's time in the frame after it (13.5), which puts this one in the
29350 frame; a `(t, t + 50]` grid puts it in the 29300 frame and starts the
switch a frame early.

### 13.3 The cursor hint on the locked drop

VERIFIED, the gate on vcod: the hint reads 32 from 36250 to 37150, while
item 171 is locked to its dropper, and the values match section 12.3
snapshot for snapshot. VERIFIED, temporary instrumentation of
`cursor_hint_pass` during a gate run: the 32 on that stretch comes from the
placed panzerfaust 256 at (821, 2274), 5 units from 171, and from 37200 the
hint comes from 171. INFERRED: retail's 32 on that stretch is a placed
panzerfaust too; the capture does not record which entity a hint came from.

### 13.4 Measured against ours

A run of section 12's recipe with vcod as the server:
`vcod-server mp_carentan --gametype-script
crates/gsc/tests/fixtures/semantics/client-probes/probe_pickup.gsc --set
probe_teleport=1 --set scr_allow_fg42=1` and `--net-probe 127.0.0.1:28960
--save-pickup --probe-secs 120` against it. It ran on the probe's own timing
and the gsc probe's own teleports, where the gate places the view off
retail's snapshots. Its two files (client fixture and server log) are not
committed. Times are relative to a phase's first snapshot, since ours ran on
its own clock.

VERIFIED, both client files: the same ten phases in the same order; every
phase's `!server` lines identical; every phase's `!item` lines identical as a
set, trajectories included; the inventory at each phase's end identical
(`weapons`, `slots`, `clip`, `ammo`); the cursor hint reading 15, 79, 32, 21
and 32 in the same phases; each drop's `clientNum` reading 0 from its swap
snapshot through +900 ms and 254 from +950, for items 170 and 171.
VERIFIED, both script logs: the same `Weapon:`, `trigger` and `teleport`
lines in the same order with the same arguments, and the touch on the second
fg42 2050 ms after the first `trigger` on both.

VERIFIED, the ring, each difference with its ruling:

- Both swaps (`use2`, `late`): retail's snapshot reads the 146 and the 155
  with `weapon` 0; ours read the 146 with the old weapon and the 155 with the
  new one on the next snapshot. Ruling: closed by 13.2.
- `use1` and `switch`: the putaway 156 carries parm 9 on ours and 0 on
  retail. Ruling: open, outside item pickup (pmove). `pickup_ab` does not
  compare other weapon events' parms.
- `touch2`, 50 ms after the 148: ours adds a 98 on the 2-unit drop after the
  second teleport. Ruling: open, outside item pickup (pmove); `pickup_ab`
  does not compare movement events.
- `wait`: ours reads `eventSequence` 1 with a 99 on its first snapshot,
  retail 0. INFERRED: the landing event of the drop after the first
  teleport, the same divergence as the 98 on another surface. Ruling: open,
  outside item pickup (pmove).
- `use1`: the raise comes 700 ms after the putaway on ours and 650 on retail.
  VERIFIED, `weapons/mp/m1carbine_mp`: `dropTime` 0.67. INFERRED: both are
  670 ms seen through 50 ms snapshots, not a difference.

VERIFIED, found by this run and not by the gate, none of it item pickup:

- Where the player rests after each teleport. Retail reads z 31.7 on the
  first fg42 and -23.7 on the second; ours 31.5 and -23.9. VERIFIED, vcod's
  traces of mp_carentan at those two points: both are terrain (triangles 501
  and 2526), and a player box traced down stops at 31.494 and -23.875.
  INFERRED: ours rests where its trace stops and retail about 0.2 units
  higher. Retail's first-spot `y` also reads -821.9 where ours stays at
  -822.0. Ruling: the second spot is closed by 13.5 (a replay artefact, not
  pmove); the first is closed by 13.5 as well, by the 2026-11-14 recapture
  that logs its fall.
- The `aim` phase's view: retail aims at (87.9, -90) and ours at (90, 69.1).
  INFERRED: ours stands exactly on the item's `x` and `y`, so the aim at it
  is straight down with a yaw read off rounding noise; a consequence of the
  rest point above, and the hint and the grab that follow match. The same
  divergence carries into the `use1`, `touch2` and `use2` traces, each aimed
  at the item the phase before teleported onto.
- The census: retail's `PROBE item` lines carry `getTime()` 1050, ours read
  1000. VERIFIED, `crates/server/tests/fixtures/movers/mp_pavlov-dm-movers.txt`:
  retail's `PROBE time0` after the same `wait 1` from `main` also reads 1050.
  Ruling: closed. VERIFIED, the gate: ours logs every census line as retail
  does, `getTime()` 1050 and origin included (the script clock's `wait` from
  `Callback_StartGameType`, `docs/dev/traps.md`, "Script"), and the gate compares the whole line.
- Retail's log carries `PROBE other 0 noclass 23650`, the probe's own slot
  seen before its first spawn (12.6); ours had none. Ruling: closed. VERIFIED,
  `crates/server/src/game/entity.rs`: ours gives a client `classname` "player" from
  the moment the slot exists (cod11-gametypes-re-bel.md 8.3). VERIFIED, the
  gate: with the client joining after `common::PROBE_JOIN_MS`, ours logs
  `other 0 noclass` as retail does, and the gate compares the `PROBE other`
  lines by number and classname. A client joined before the watcher's census
  is never logged as an `other`.

### 13.5 Which frame runs a cmd

The times through the gate's paragraph below are the 2026-09-24 capture's;
the recapture's second teleport lands at 14700 and reads -22.9 and then
-23.7, the same steps. VERIFIED, the client fixture.

VERIFIED, the 2026-09-24 client fixture: the probe client sends three cmds a frame,
stamped on a snapshot's `serverTime` and 16 and 32 ms past it (31300,
31316, 31332, 31350 ...), and logs each `!cmd` before the `!trace` read in
the same pass. VERIFIED, the second teleport (`setOrigin` to the fg42 at z
-22.83, the 31300 snapshot at -21.8): the 31350 snapshot reads z -22.8 and
every snapshot from 31400 on -23.7, where `mp_carentan` terrain triangle
2526 is flat at z -24 and a player capsule traced onto it stops at -23.875
(vcod's trace).

INFERRED, from those numbers and the 1.1 pmove's integer velocity snap: the
31350 frame ran the cmds stamped 31300, 31316 and 31332 (18, 16 and 16 ms: a
fall of 0.13, 0.33 and 0.53 to -22.82), and the 31400 frame's first cmd,
stamped 31350, fell 0.85 to -23.67, inside the quarter unit the closing
ground trace reaches above the face, so the player stood there with no
further fall. A frame that runs the cmds stamped in `(t - 50, t]` falls 16, 16
and 18 ms instead, ends the next frame's second cmd past the face, and rests
at -23.875, as a grid of two 25 ms cmds a frame does too.

`crates/server/tests/pickup_ab.rs` therefore runs, for the frame paired with
retail's snapshot at `t`, every capture cmd stamped in `[t - 50, t)` at its
own offset past the last frame's time. VERIFIED, the gate on vcod: the 31350
snapshot reads -22.824 and every one from 31400 on -23.674, each within 0.03
of retail's printed tenth, and the weapon byte stamped 29300 (13.2) lands in
the 29350 frame by the same rule. The gate holds the origin to 0.1
(`ORIGIN_EPS`) from the second teleport on, which a two-cmd grid fails at
31350 and from 31400 on.

The first spot was held to 0.5 (`SPAWN_REST_EPS`) while the capture held no
cmd of the spawn's fall: the 2026-09-24 capture opens at 26950 with the
player already resting at (468.0, -821.9, 31.7) on terrain triangle 501
(normal z 0.99985, tilted toward -y). VERIFIED, that fixture's first
`!trace`, now in git history.

VERIFIED, the 2026-11-14 recapture (the fixture since): its `[phase wait]`
logs a `!spawn` line per snapshot from the first spawned one (`t`, `ct`,
origin) and every cmd past that snapshot's `commandTime`. The spawn and the
first teleport land in one frame: the first spawned snapshot, 7400 with `ct`
7400, already stands at (468.0, -822.0, 33.5), `setOrigin`'s z plus one.
The fall reads 33.1 at 7450 (`ct` 7433) and 31.5 from 7500 (`ct` 7483) on,
and the `stand` phase opens at (468.0, -822.0, 31.5). So this run rests where
vcod's trace stops (31.494), and the older 31.7 and -821.9 rode that run's
cmds. INFERRED. `pickup_ab` joins until its own first snapshot on the fg42,
pairs it with retail's teleport snapshot, and replays every capture cmd from
there: in the wait, a frame runs the cmds up to the `commandTime` retail's
snapshot of it logged; from `stand` on, the rule above. VERIFIED, the gate:
the fall's snapshots and the rest sit within `ORIGIN_EPS` of retail's, and
the 0.5 is gone. With the wait's cmds run one frame later (every `ct` less
17) ours reads 33.43 at 7450 and 31.76 at 7500, both outside 0.1. VERIFIED.

## 14. Flight, landing, nodrop and respawn

A run against the retail 1.1d dedicated server on mp_carentan, with
`client-probes/probe_itemdrop` as the gametype and a
`--net-probe --probe-team allies --probe-items` client, wrote
`crates/server/tests/fixtures/items/mp_carentan-dm-itemdrop.txt` ("the drop
fixture"): the probe's `PROBE` lines and the client's `ITEM` and `ITEM_GONE`
lines. A second probe, `client-probes/probe_nodrop`, ran on a patched map
(14.5). Times are server times. The probe client holds its view at world
yaw 0, so the probe's `setplayerangles` calls do not stick. VERIFIED, the drop
fixture: every `PROBE drop` line logs the player's `angles` as (0, 0, 0).

The figures 14.1 to 14.4 cite as "the drop fixture" are the 2026-10-06
capture's, in git history since the 2026-11-26 recapture (the client's
`SPAWNED` and `CMDS` lines appended, the trajectories as round-trip floats)
replaced it. VERIFIED, the recapture repeats each claim with that run's
draws: climbs 120.157, 87.420, 101.651 and 142.854, spins inside their (-3k,
-k], weapon starts against the dropper of (+6.24, -4.84, +48.13), (+4.14,
-7.88, +46.28) and (+4.08, -4.63, +47.33), the health pack 35.00 up, the
wall drop moved to `trBase` x 893.875 on its contact frame, rolls 87.612 and
98.861, the `random` pack back 1000 ms after its take and the colt 5000 ms,
the second return carrying `events` 197, 197, and the `air` carbine's
`trTime` its spawn frame.

### 14.1 The launch

VERIFIED, `Drop_Weapon` (0x4de00..0x4deb4): a yaw of `0 + ent+0x144`, the
dropper's `r.currentAngles[1]` (the `angles` field, which
`cod11-gsc-object-model.md` 23.6 has `ClientThink_real` writing from the view
yaw), through `AngleVectors`, times 150 (0x74d4c); `fild rand()`, `fmul`
by 0x74d50, which holds 0xb0000000 (-2^-31), a doubling, `fsubrp` against 1,
`fmul` 50 and `fadd` 200 (0x4de4d..0x4de6c); the origin is `currentOrigin`
with `(maxs.z - mins.z) * 0.5` (0x74d5c) added to z. INFERRED: `crandom()`
compiles to `2 * (rand() * -2^-31) - 1`, which reads (-3, -1] where Q3's
reads (-1, 1), so the climb is 50 to 150 units a second, never the 200 the
constant suggests. VERIFIED, the drop fixture: the four drops climb at
87.101, 62.477, 147.160 and 122.900, and all four leave at (150, 0) in x and
y.

VERIFIED, `LaunchItem` (0x4db98): `G_SetOrigin` (0x4dcdf), then `pos.trType`
5, `trTime = level.time` and `trDelta = velocity` (0x4dce4..0x4dd07), and
`clipmask` 0x81 (0x4dca1); no instruction in it stores to `ent+0x18c`
(`physicsBounce`) or to `s.apos`. VERIFIED, the drop fixture: each drop's
first line is its launch frame with `pos` type 5 and `trTime` that frame, and
`groundEntityNum` 0 until it lands.

VERIFIED, the tag block of `Drop_Weapon`: `G_DObjGetWorldTagMatrix(ent,
tag, matrix)` (0x4e0bb) and, when it succeeds, a capsule trace with mask
0x411 and the item's bounds from `currentOrigin + (mins + maxs) * 0.5` to
the matrix's origin, passing the dropper (0x4e0cb..0x4e14b); `trBase` and
`currentOrigin` take its end and `trTime` the level time (0x4e150..0x4e194);
`Axis4ToAngles` of the matrix into a local (0x4e1a2), 90 (0x74d64) added to
that local's roll (0x4e1d4), then `G_SetAngle(item, ent+0x140)`
(0x4e1dd..0x4e1e7): the dropper's own `r.currentAngles`. INFERRED: the tag's
angles are computed and discarded, and a thrown weapon flies at its dropper's
angles. VERIFIED: `apos.trType` 2, `apos.trTime` the level time and
`apos.trDelta = (50, 40, 60) * crandom()` (0x4e1ec..0x4e270), on both arms
of the tag test. VERIFIED, the drop fixture: the three weapon drops carry
`apos` type 2 with `trBase` (0, 0, 0), the dropper's angles, and rates of
(-98.958, -98.357, -117.196), (-89.107, -99.938, -162.675) and (-84.077,
-87.543, -74.542), each inside its (-3k, -k] range.

VERIFIED, the drop fixture, each weapon drop's start against the dropper's
origin: (+6.24, -4.84, +48.12) holding the carbine, (+4.14, -7.88, +46.28)
and (+4.08, -4.64, +47.33) for the colt and the frag after it. VERIFIED,
two live runs of the probe against ours: (+6.22, -4.94, +48.11), (+4.09,
-7.91, +46.31), (+4.09, -4.78, +47.31) on one, and (+4.07, -4.44, +47.34)
for the colt on the other, with the same anims and a different legs-anim
start time. INFERRED: the start is `tag_weapon_right` on the dropper's model
at its yaw, and it sways with the idle anim, which runs from the spawn.
VERIFIED, `itemdrop_ab` on the 2026-10-06 capture: with ours' client joined
on the server's first frame, before the probe's watcher wakes, the three
weapon drops started 0.58, 0.31 and 0.68 units off retail's; with the client
held back (`common::PROBE_JOIN_MS`, movers doc 15) 0.10, 0.09 and 0.13 off.

VERIFIED, the 2026-11-14 1.5b recapture (`mp_carentan-dm-itemdrop-15.txt`
since, the `--probe-items` client's `SPAWNED` and `CMDS` lines appended):
the player spawns at 6850, and the rests after each `setOrigin` ride that
run's cmds (the `flat` spot reads -23.85 a second after the first stand,
-23.87 after the second, -23.83 at the drop; the 2026-10-20 run read -23.70
at the first). `itemdrop_ab` runs ours alone until its spawn lands on 6850
and sends every cmd on the logged times (`ProbeHold::framed`): every `PROBE`
position, the three weapon drops' start against the dropper included,
matches retail's print, and the launch points sit at most 0.00026 off
retail's floats. VERIFIED, the 2026-11-26 1.1d and UO recaptures, taken
the same way, replay as that one does: every printed position retail's,
the launch points within 0.0002 of retail's floats. The gate holds all
three to 0.0005 (`TOL`), where the older captures took 0.2 at the tag and
0.5 at the player. INFERRED: the 0.13 and the fifth of a unit were the
spawn's frame and the cmd split. VERIFIED, the gate: ours' own join takes
a different time from connect to spawn per protocol (the 1.1d capture's
spawn lands 200 ms early, UO's 150 late off one guess), so the gate runs
ours once to measure it and again on retail's `SPAWNED` frame.

VERIFIED, `Drop_Item` (0x4ed30): the yaw is `ent+0x144` plus its third
argument; a non-zero fourth argument zeroes the velocity, else the same 150
(0x74e5c) and `200 + 50 * crandom()` (0x74e60..0x74e68); z is raised by half
the box (0x74e6c); then `LaunchItem` with no tag and no `G_SetAngle`.
VERIFIED, `PlayerCmd_dropItem` (0x43684): weapon index 0 (`"none"` or any
name that is not a weapon) goes to `BG_FindItem`, whose NULL skips
`Drop_Item` and hands `GScr_AddEntity` a NULL (0x43741..0x4375b), and a
found row goes to `Drop_Item(ent, item, 0, 0)` (0x43745..0x4374b).
VERIFIED, the drop fixture: `dropItem("item_health")` returns entity 175,
classname `item_health`, started 35.00 above the player's origin, `apos`
type 0 at (0, 0, 0). INFERRED: a non-weapon drop starts at the box's
mid-height (35 of a standing player's 70) and does not spin.

#### 14.1.1 The tag on a blending body

VERIFIED (the instructions), `G_DObjGetWorldTagMatrix` (0x6746c): the bone
index (`trap_DObjGetBoneIndex`), `trap_DObjCreateSkelForBone` and, when the
bone is not ready, the hierarchy bits, `trap_DObjCalcAnim`, the controller
hook at `ent+0x220` and `trap_DObjCalcSkel` (0x6747b..0x674d3), as
`G_DObjCalcBone` (cod11-movers.md 15.9); then `AnglesToAxis(ent+0x140)`
(0x674fb..0x67502) with `ent+0x134..0x13c` copied beside it as the origin
(0x67507..0x6751f), and `DObjSkel2MatrixMultiply` of the bone's matrix by
them (0x6752b). INFERRED: the drop's start is the tag as 1.1d's sampler
sums it (cod11-movers.md 15.8.1), placed at the entity's `r.currentOrigin`
and `r.currentAngles`, whatever pose its last end frame left.

VERIFIED, live (retail 1.1d, 2026-11-29, `client-probes/probe_both` with
`+set probe_drop 1` beside a `--save-legs --capture-tag both-drop` client,
`movers/mp_carentan-dm-both-drop.txt` beside
`-legs-client-both-drop.txt`, recipe in each header): the both walk, and
after the tags each frame the garand given, dropped and deleted, its start
printed against the player's origin as whole floats. The first drop comes
in the thread that `setOrigin`s the player to the spot: it starts at the
tag over the new origin. VERIFIED, vcod measurement,
`legs_ab::a_weapon_dropped_off_a_blending_body_starts_where_retails_does`,
all 439 drops:

| Tag rule | First drop (after `setOrigin`) | Throws' blends | Other frames |
|---|---|---|---|
| the body's last posed origin, the slerped clips | 1872 units off | 0.0012 to 0.0037 off | up to 0.0007, 138 past 0.0001 |
| the entity's origin, the slerped clips | within 0.0001 | 0.0012 to 0.0037 off | up to 0.0007, 138 past 0.0001 |
| the entity's origin, 1.1d's sum (`PoseBuffer::kept_worlds`) | within 0.0001 | within 0.0001 | within 0.0001 |

The throws' blends are seven frames at 30100, 37400, 38150 and 38500 to
38650, where two clips blend; retail prints the start to a ten-thousandth
there. The torso clip the switch to the frag
sets (`torsoAnim` 208 on the 26550 snapshot) blending in, 26650 to 26750,
read up to 0.0055 off on every rule, and the fourteen tags 0.01 there too,
while the `torso` node ramped over the whole blend; with 14.1.3's ramp those
three frames are within 0.0001 and the tags 0.00. vcod: `item::tag_start`
takes `link::world_tag_origin` on 1.1. 1.5b and UO: 14.1.2.

#### 14.1.2 The tag on 1.5b and UO

VERIFIED (the instructions), 1.5b `G_DObjGetWorldTagMatrix` (0x6c973): it
calls `G_DObjGetLocalTagMatrix` (0x6c908: `trap_DObjGetBoneIndex`,
`G_DObjCalcBone` 0x6c877, `trap_DObjGetMatrixArray` and the bone's 64-byte
row, 0x6c927..0x6c967) and on a match `AnglesToAxis(ent+0x144)`
(0x6c9b3..0x6c9bb) with `ent+0x138..0x140` copied beside it as the origin
(0x6c9c0..0x6c9e1), then `DObjSkel2MatrixMultiply43` (0x6c9f8). UO the same
at 0x791a0: `G_DObjGetLocalTagMatrix` (0x79135) at 0x791bf,
`AnglesToAxis(ent+0x148)` (0x791e0..0x791e8), the origin from
`ent+0x13c..0x144` (0x791ed..0x7920e), the multiply at 0x79225.
`G_DObjCalcBone` is 1.1d's (cod11-movers.md 15.9): create the skeleton for
the bone, and when it was not ready the hierarchy bits,
`trap_DObjCalcAnim`, the controller hook (`ent+0x228` on 1.5b, `+0x230` on
UO) and `trap_DObjCalcSkel`. VERIFIED, `dump_script_fields.py`: `origin` at
312 (0x138) and `angles` at 324 (0x144) on 1.5b, 316 (0x13c) and 328
(0x148) on UO, 308 and 320 on 1.1d. VERIFIED (the instructions),
`Drop_Weapon` (1.5b 0x4c0f6, UO 0x552e6) calls it (1.5b 0x4c4d6, UO
0x556e9), starts the trace at those origin fields plus the box's centre
(1.5b 0x4c570..0x4c59a, UO 0x55783..0x557ad), and `G_SetAngle`s the item
off the angles fields (1.5b 0x4c674..0x4c6c4, UO 0x55887..0x558d7), as 1.1d
does (14.1). VERIFIED (the instructions), `DObjSkel2MatrixMultiply43`
(1.5b 0x34f34, UO 0x3c184): each of the twelve elements is three `fmul`s
summed on the x87 stack and one `fstp`, the origin's with the translation
`fadd`ed before the store (1.5b 0x35125..0x351ca). INFERRED: the drop's
start is the tag as the engine's skeleton build leaves it, placed at the
entity's `r.currentOrigin` and `r.currentAngles`, each element's sum
rounded once, on both builds as on 1.1d.

VERIFIED, live (retail 1.5b and UO 1.51b, 2026-11-29, 14.1.1's recipe with
tags `both-drop-1.5` and `both-drop-uo`,
`movers/mp_carentan-dm-both-drop-1.5.txt` beside
`-legs-client-both-drop-1.5.txt` and `-both-drop-uo.txt` beside
`-legs-client-both-drop-uo.txt`, recipe in each header): 439 frames each,
every drop defined; the server prints six significant digits. The first
drop again comes in the thread that `setOrigin`s the player. VERIFIED, vcod
measurement,
`legs_ab::a_weapon_dropped_off_a_blending_body_starts_where_retails_does_on_15`
and `_on_uo`, ours spawned on retail's spawn point, the 435 frames outside
26650 to 26750 after the first:

| Tag rule | First drop, 1.5b / UO | Others past 0.0001, 1.5b / UO | Worst, 1.5b / UO |
|---|---|---|---|
| the body's last posed origin, the slerped clips | 2112 / 1636 units off | 146 / 128 | 0.52 / 0.0016 |
| the entity's origin, the slerped clips | 0.0002 / 0.0001 | 146 / 128 | 0.52 / 0.0016 |
| the entity's origin, the engine's stored records (`PoseBuffer::stored_worlds`) | within 0.0001 | 0 / 0 | 0.0000 / 0.0000 |

1.5b's 0.52 is the crouched throw's blend at 33150 (0.055 at 33250); the
rest past 0.0005 (20 on 1.5b, 17 on UO) fall in the throws, the stand
after the crouch, and the run off the third throw and its stop, up to
0.0077. 26650 to 26750, the frag's torso clip blending in, read up to
0.0054 on 1.5b on every rule and 0.0064 on UO (0.0061 off the stored
records), and the fourteen tags 0.01 there too, as on 1.1d (14.1.1); with
14.1.3's ramp the stored records read within 0.0001 there on both. vcod:
`item::tag_start` takes `link::world_tag_origin` on all three builds, 1.5b's
and UO's tag off `PoseBuffer::stored_worlds` placed with
`Frame::within_stored`.

#### 14.1.3 The `torso` node's first raise

VERIFIED (the instructions), 1.1d's anim setter (`game.mp.i386.so`
0x2a600), its torso arm on a new anim: `trap_XAnimSetCompleteGoalWeight` on
the `pt_*` leaf at goal 1 over the blend (0x2aa3e), then on the `torso` node
(`bgs` 0x9b6c4) at 1 (0x2aaa5) and the `legs` node (`bgs` 0x9b6c8) at 0.01
(0x2ab5b), every call with the blend `lf+0x18 * 0.001` (cod11-movers.md
15.7.5). VERIFIED (the instructions), `cod_lnxded` 1.1d 0x080bdf64: the goal
setter 0x080bd674 on the node it is given (0x080bdfbb), then the loop
0x080bdfd0..0x080be03a up the parents: a parent with no node slot, or whose
goal weight reads 0 (`fucompp` at 0x080be008), gets the setter at goal 1 and
the node's time (0x080be030), and the first parent with a goal ends it.
VERIFIED (the instructions), the same three calls in the same order on 1.5b
(0x1921f the leaf, 0x19298 `torso` at `bgs` +0x9b6c4, 0x192e8 `legs` at
+0x9b6c8) and UO (0x1d391, 0x1d40a at +0xa7acc, 0x1d45a at +0xa7ad0).

INFERRED: a torso anim set while the `torso` node stands at 0 runs the
setter on that node twice. The leaf's walk raises it to 0.001 with the whole
blend as its goal time; the node's own call finds 0.001 and gives it 0.999 of
the blend. Its weight then runs `0.001 + t / blend`, where one call from 0
reads `0.001 + 0.999 t / blend`: 0.0005 more at mid-blend. A node still
fading to 0 carries goal 0 as well, but its weight is not 0, so both calls
give it the same `(1 - w) * blend`. The `legs` node is no leaf's parent here
and keeps the one call. INFERRED: 1.5b's and UO's 0x080bdf64 walk the parents
the same way; the measurement below rests on it.

VERIFIED, vcod measurement, the both-drop takes (14.1.1, 14.1.2), whose frag
raise at 26550 is the take's only torso anim set from no torso anim: with the
second call ours reads every drop within 0.0001 of retail's on all three
builds, 26650 to 26750 included (0.0045, 0.0055 and 0.0018 off on 1.1d with
the one call), and the fourteen tags within 0.005 there (0.01 before). vcod:
`ChannelClock::set` runs `goal` on the `torso` node twice when its goal is
0, on CoD1's flavours only; CoD2's setter times its ramp off the raised
weight already (`Ramp::cod2`), and CoD4's was not read.

### 14.2 The flight and the landing

VERIFIED, `G_RunEntity` (0x502bc, no dynamic symbol; the name is Q3's for
what the bytes do): `eType` 3 runs `G_RunItem` unless `ent+0x2e4` (a link
parent) is set (0x50380..0x503f5), and any other `eType` with the byte at
`ent+0x161` set does too (0x503e8). VERIFIED, the drop fixture: the probe's
`PROBE at flat 32400` reads (851.74, 2217.16, 27.65), the arc at 32350, and
the `air` carbine spawned by a thread at 48300 reads `trTime` 48300 on the
48300 snapshot. INFERRED: a frame's script threads run before its entity
pass, so a thread reads a flying item's last-frame origin and an item a
thread spawns falls from that same frame.

VERIFIED, `G_RunItem` (0x4eb18): `groundEntityNum` 0x3ff with a `trType`
other than 5 sets `trType` 5 and `trTime` (0x4eb24..0x4eb3f); `trType` 0 or
8 runs the think alone; otherwise `BG_EvaluateTrajectory` at the level time,
a trace with `clipmask`, or 0x491 when that is 0 (0x4eb76..0x4eb88), a
capsule when `eFlags & 0x10` (0x4eb8a), from `currentOrigin` with the item's
bounds; `currentOrigin` takes the end, a start-solid trace has its fraction
zeroed (0x4ec08), then the link and the think, a return when the entity is
gone or the fraction is 1, the nodrop test (14.5), and `G_BounceItem`.

VERIFIED, `G_BounceItem` (0x4e858): the velocity at the contact time
reflected (-2, 0x74e44) and scaled by `ent+0x18c`; on a start-solid trace the
velocity is zeroed and a trace with mask 0x411 runs from `currentOrigin` 128
(0x74e48) down into the same trace struct; when the normal's z is above 0
and the scaled z velocity below 40 (0x74e4c): the end's z raised by `0.5 +
0.5 * rand() * -2^-31` (0x74e50, 0x74e54), `G_SetOrigin`, `groundEntityNum`
from the trace (0x4ea1b), the axis built from the normal and `AngleVectors`
of `r.currentAngles` with two cross products, `AxisToAngles`, 90 (0x74e58)
on the roll for `giType` 1, `G_SetAngle`; otherwise `currentOrigin` plus the
normal into `trBase` with `trTime` the level time. VERIFIED: `G_SpawnItem`
stores 0 into `ent+0x18c` (0x4e6d7). INFERRED: no item keeps velocity past a
contact, so a floor (any normal with z above 0) stops it with up to half a
unit of lift and anything else drops it straight down from a unit off the
surface. INFERRED: the lift is a fresh `rand()` draw per landing, which no
gate can replay; `worldcopy_ab.rs` hands ours retail's lift through
`Server::test_item_lifts` and holds each to the (0, 0.5] range, which every
landing of its two captures meets over a floor ours finds to the hundredth
(`cod11-movers.md` 20).

VERIFIED, 1.5b `G_BounceItem` (game15 0x5d211) and UO 1.51b's (game.mp.uo
0x6644a): the lift is `0.5 + 0.5 * (rand() / 2^31)`, a divide by the float at
0x8a0ec (1.5b) and 0xb056c (UO), both 0x4f000000 (2^31), with 0.5 at 0x8a0f0
and 0xb0570. INFERRED: where 1.1d's multiply by -2^-31 lifts (0, 0.5], 1.5b's
and UO's lift [0.5, 1). VERIFIED, the same divide in both modules'
`Touch_Item` respawn draw (game15 0x89fb4, game.mp.uo 0xb0434), `Drop_Item`'s
climb (0x89fdc, 0xb045c) and `Drop_Weapon`'s spin (0x89ff0, 0xb0470).
INFERRED: their `crandom()` reads [-1, 1), so a 1.5b or UO drop climbs at 150
to 250 units a second and spins either way, as the captures of 14.7 show,
and a respawn's `random` reaches both ways (14.10).
VERIFIED, `crates/server/tests/fixtures/touchorder/`, three `item_health`
spawned 16 over mp_pavlov's floor at (-10928.5, 12051), (-10936.5, 12059)
and (-10944.5, 12051): ours' sweeps end at z -29.635, -30.173 and -29.880 on
all three patches, and retail rests them above that by:

| patch | lifts |
|---|---|
| 1.1d | 0.045, 0.113, 0.130 |
| 1.5b | 0.555, 0.513, 0.840 |
| UO | 0.555, 0.663, 0.740 |

each inside its patch's range. vcod: `item::unit_draw` picks the sign by
protocol, and `touchorder_ab` hands ours retail's lift, holds it to the range
and compares every item line.

VERIFIED, `G_SpawnItem` (0x4e6e1..0x4e756): a `giType` 1 row gets bounds
(-1, -1, -1) to (1, 1, 1), any other (-1, -1, 0) to (1, 1, 0x74e3c).

VERIFIED, the drop fixture: the flat drop lands on the 32800 snapshot at
(918.585, 2217.158, -30.440) with `apos` (0, 0, 90) and `groundEntityNum`
1022; the arc's sweep from 32750 meets the floor at fraction 0.9125, z
-30.877, so the lift was 0.437. The wall drop's `pos` changes on the 36700
snapshot to type 5, `trTime` 36700, `trBase` (893.875, -653.856, 20.998) and
no delta: the wall's contact at x 894.875 moved one unit along (-1, 0, 0);
it lands at 36950. Over the floor the player stood on at -23.875, the
respawn colt, a weapon, rests at -22.399 and the health pack at -23.686:
the box's floor plus 0.47 and 0.19 of lift.

VERIFIED, `crates/server/tests/itemdrop_ab.rs` replaying every retail flight
from its own wire trajectory through ours: the wall drop lands at roll
87.612 and the slope drop at 98.861 on retail, with pitch and yaw equal to
the thousandth. INFERRED: `crate::game::spawn::axis_to_angles` must turn the
right axis about +y by -pitch, as the forward axis is levelled; turned by
+pitch, the two land at 87.680 and 98.599. Ours lands both within 0.05
degrees (`ANGLE_TOL`). `FinishSpawningItem`'s placed items go through the
same function, and the entity gates hold on it.

The float path, VERIFIED from the module. `AngleVectors` (0x3b228) scales
each angle by the double pi/180 at 0x72930 and rounds the radians to a float
before `fsincos`, and rounds the sine and cosine to floats too
(0x3b234..0x3b271). `CrossProduct` (0x3d86c) keeps both products and their
difference on the x87 stack and rounds each component once. `AxisToAngles`
(0x3c808) takes `fpatan` on the stack, stores the result as a double, then
multiplies it by 180 or -180 (doubles at 0x72948, 0x72960) and divides it by
pi (0x72950) before it rounds to a float (0x3c869..0x3c8c9). A yaw or pitch
below 0 gains 360 (0x72958). A forward axis with no horizontal part takes
yaw 0 and pitch 90 (0x72940), or 270 (0x7293c) when its z is above 90
itself. The roll changes sign when the turned-back right axis has a y of 0
or more, else it gains 180 (0x7296c) when negative and -180 (0x72970) when
not (0x3ca11..0x3ca3c), and is never wrapped. It also rounds the pitch's
horizontal length to a float before its `fpatan` (0x3c8a9). Against the
retail gamestate (`crates/common/tests/fixtures/net/gamestate.bin`,
`mp_carentan` dm), entities 248 and 249 read `apos.trBase[0]` 1063880428
(0.91221499); an all-float path writes 1063880430. With the three roundings
modelled, `crate::game::spawn` writes 1063880428, and every baseline field
matches retail. VERIFIED (test `the_first_maps_baselines_match_retail`).

### 14.3 Respawn

VERIFIED: `Pickup_Weapon` returns `g_weaponRespawn` for `spawnflags & 8`
(0x4d3df..0x4d3ed) and -1 otherwise (0x4d3f0); `dump_cvars.py` reads
`g_weaponrespawn` "5", flags 0. VERIFIED, `Touch_Item` (0x4d8e7..0x4da0e):
`wait` equal to -1 (0x74d24) takes the hide arm; a non-zero `wait` replaces
the value with its truncation; a non-zero `random` adds the truncation of
`crandom() * random` and only then floors the sum at 1 (0x4d9a2..0x4d9a8); a
dropped item's free at +100 overwrites the think; a value above 0 arms
`RespawnItem` at `level.time + value * 1000`. VERIFIED, `G_RunEntity`
(0x502dd..0x502f5): an entity with no client takes `eFlags` 0x100 when
`flags & 0x1000` is set and loses it otherwise, at the top of each frame.
INFERRED, off that and `ScrCmd_Hide` writing the same bit (`cod11-combat.md`,
0x5dcdf): a script `hide()` on an item sends it with `eFlags` 0x100 while it
stays touchable and in the snapshot. VERIFIED (the instructions): the
cgame's item draw (`0x3001adb0`, the `eType` 3 arm of the switch at
`0x3001d602`) returns on `eFlags & 0x100` (`0x3001ade6`..`0x3001adec`); 1.5's
does at `0x3001bf89` and UO's on its 0x80 at `0x3001e6b8`, each right after
the `"Bad item index %i on entity"` check. VERIFIED (live capture,
retail-client 2026-11-24 steps `3-hint` and `4-hint-uo`, the `rc_*.tga`
shots): both retail clients drew the item `probe_rc_hint.gsc` had hidden,
which vcod-server then sent without the bit (its item arm mirrored only the
pickup's hide). vcod-server now mirrors a script hide into an item's
`eFlags` (`item::run_item`), and vcod's client skips an item with it
(`entities::resolve_visual`).

VERIFIED, the console of a run of the probe: `h.wait = 3;` is a
`script compile error`, `bad syntax`, at the `wait`. INFERRED: `wait` is a
keyword, so of the two fields script can write only `random` (entity field
0x0b, offset 620).

VERIFIED, the drop fixture, the health pack with `random` 0.5, spawned at the
player's feet at 18300: gone from the 18350 snapshot, `PROBE trigger
randomhealth 18350 0`, back on the 19300 snapshot with `eFlags` 272,
`eventSequence` 1 and `events[0]` 197 (parm 0), and `eFlags` 16 from 19350.
INFERRED: taken at level time 18300 and back 1000 ms later, the -1 the pack
returns plus a truncated draw of 0 floored to 1. VERIFIED: the colt spawned
with spawnflags 8 and taken as ammo at 23300 is back on the 28300 snapshot,
taken again when the player returns at 31300, and back at 36300 with
`events` 197, 197 and `eventSequence` 2. INFERRED: 5000 ms each time,
`g_weaponrespawn`, and the event ring is the entity's own and survives the
hide.

VERIFIED, the drop fixture: the health pack was taken while it fell, the
probe's thread logged its origin moving on at 18400 and 18450, hidden from
the wire, and the 19300 respawn carries the rest it reached, -23.686.
INFERRED: `G_RunItem` keeps running a taken item. VERIFIED: the probe's
watcher threads on 170 and 171 logged every later pickup with no error, and
no notify accompanies a return. INFERRED: script sees a respawn only as the
same entity becoming touchable again.

### 14.4 Script spawns

VERIFIED, `spawn` (0x5d268): a third argument, read with `Scr_GetInt` when
there are more than two, is stored into `spawnflags` (`ent+0x178`, 0x5d2e7)
before `G_CallSpawnEntity`. VERIFIED, the drop fixture:

| item | spawned | wire |
|---|---|---|
| `air` carbine | (838, 2282, 49), `angles` (0, 45, 0) | on the 48300 snapshot `pos` type 5, `trTime` 48300, `groundEntityNum` 1023, `apos` (0, 45, 0); falls 1, 3, 5 ... units a frame; lands on the 48750 snapshot at z -22.491 with (0, 45, 90) |
| `feet` health pack | one unit over the slope | lands on its second frame at (468, -822, 31.916) with (359.425, 123.008, -0.789) |
| `hang` colt | spawnflags 1 | `pos` type 0, `groundEntityNum` 0 and (0, 0, 0) for its whole life |
| respawn colt | spawnflags 8, no script angles | `apos` (0, 0, 90) |

INFERRED, as section 9 read: the roll and `ENTITYNUM_NONE` come with every
spawn but `spawnflags & 1`.

### 14.5 `CONTENTS_NODROP`

VERIFIED, lump 0 of every BSP in `pak0`..`pak6` (45 maps, the 12 MP ones
among them): no material's contents carry 0x80000000. The measurement ran on
`mp_itemtest`, a copy of mp_carentan's BSP whose material 0
(`textures/common/clipmonster`, 0x28020000) has the bit added, packed with a
copy of `mp_carentan.gsc` into a pak in the retail homepath; none of it is
committed. Brush 895 of that material is the box (493..547, 1859..1887,
-144..-93), and two `clip_nosight` brushes (0x28031640, 0x400 in the item
mask) fill it.

VERIFIED, `client-probes/probe_nodrop` on `mp_itemtest`, four carbines
spawned at 2050: `inside`, at (520, 1873, -110) within the box, is undefined
by the 2100 read; `above`, from z 20, rests at 9.39 on a shack wall top over
the box; `beside`, at y 1840 outside it, rests at -111.50; `hang`,
spawnflags 1, stays at -120 inside it for the 4 s. VERIFIED, the same probe
on stock mp_carentan: `inside` rests at -114.46 from the 2100 read on, the
other three as on the patched map. INFERRED: the test runs on the item's
origin only after a sweep that meets something, and a start-solid sweep
counts; an item never swept, or resting outside the volume, is kept.

VERIFIED, the same probe against ours on the same patched map, run live: the
same four outcomes, `inside` gone by the first read.

### 14.6 As implemented

`crate::game::item::run_items` is `G_RunEntity`'s item pass: the hide
mirrored into `eFlags` 0x100, `run_flight` (`G_RunItem` and `G_BounceItem`,
pure over a `CollisionWorld`), and the `RespawnItem` think. It runs at the end
of `ScriptRuntime::run_frame`, after the thread pass (14.2), and the generic
think pass leaves `ThinkFn::RespawnItem` to it. `ItemState` carries `pos` and
`apos` while they are not stationary, which `crate::game::wire` sends in place
of the `origin` and `angles` fields. `CollisionWorld::item_trace` is the
capsule sweep past the static models (14.11), and the loader keeps world brushes
carrying 0x80000000 as volumes for `point_contents`.

`dropItem`'s weapon arm poses the dropper's rig off the `HostClient::dobj`
mirror, which `Server` refreshes beside `HostClient::body` and before every
damage callback, and which, unlike `HostClient::body`, keeps a dead player's
pose, so a death drop leaves from the hand. Without the rig, the animtree or
the paks, the drop leaves from mid-height, `Drop_Weapon`'s own fallback.

`crates/server/tests/itemdrop_ab.rs` holds both halves: every retail flight
replayed through `run_flight` from its own wire trajectory (each nudge on the
same frame to the hundredth, each landing on the same frame and spot, up to
the half unit of lift, and to 0.05 degrees), and the probe on our server
with a client that holds the carbine and a zero view, held to retail's lines
per item: what is sent and when, from `PROBE start`, with retail's draws
pinned so each climb and spin is retail's (14.7), and the tag start held
against the dropper. It runs each patch's capture at its install.

### 14.7 The launch on 1.5b and UO

Runs of `client-probes/probe_itemdrop` with the same `--probe-items` client
against the retail 1.5b and United Offensive 1.51b servers on mp_carentan
wrote `fixtures/items/mp_carentan-dm-itemdrop-15.txt` and `-uo.txt`. The
client printed every trajectory as a round-trip float, so the files carry the
wire's bits; 1.1d's fixture has the thousandth.

VERIFIED, the two fixtures: the four drops climb at 163.80312, 242.07518,
221.2234 and 224.06235 on 1.5b and 211.41328, 206.41843, 207.65346 and
204.42061 on UO, all inside [150, 250); the three weapon drops spin at
rates of both signs inside (50, 40, 60) each way, for example (36.441257,
-18.519897, -19.410183) for 1.5b's carbine. Every drop leaves at 150 in x,
0 in y, as on 1.1d. The 1.5b and UO wall drops land on the wall's top
(z 71.3 and 66.3), where 1.1d's slower climb met its face.

VERIFIED, 1.5b's `Drop_Item` climb (game15 0x5c04f..0x5c085): `fild rand()`,
`fdivp` 2^31, a doubling, `fsubp` 1.0, `fmulp` 50, `faddp` 200 and the
forward z times 150, one `fstps`. VERIFIED, its `Drop_Weapon` spin
(0x5c6c9..0x5c74a): the same chain per component times 50, 40 and 60, one
`fstps` each. VERIFIED, 1.1d's climb (0x4de55..0x4de78): `fild`, `fmuls`
-2^-31, doubling, `fsubrp` 1, `fmuls` 50, `fadds` 200 and the forward z, one
`fstps`. INFERRED: each value rounds to a float once, from a chain exact in a
double. VERIFIED, `itemdrop_ab`: with the draws read back from retail's values
and every step rounded to a float, the spins come out a float step off
retail's (36.441254 against 36.441257); computed in doubles and rounded once,
every climb and spin of both captures is retail's to the bit, and 1.1d's to
its printed thousandth.

VERIFIED, `itemdrop_ab` with retail's draws pinned (`Server::pin_item_draws`)
and each landing's lift taken off retail's rest: every drop on all three
patches lands on retail's frame. On the captures without `CMDS` lines each
rested 0.0001 to 0.09 off retail's, the start off by where the player rests
and the hand sways (13.4, 14.1); on the recaptures each rests within 0.0002
of retail's, as its start does.

### 14.8 The team pick

The capture is `client-probes/probe_teams` on mp_carentan with
`crates/server/tests/fixtures/teams/mp_carentan-teams.ent` appended to its
entity lump, under `tools/re/gdb_teams.py`, on retail 1.1d, 1.5b and UO
1.51b (`crates/server/tests/fixtures/teams/mp_carentan-dm-teams*.txt`,
recipes in their headers). Three teams of items, `teamname` `w1` (items
309, 310, 311), `w2` (a `script_origin` 312, items 313, 314) and `w3` (a
`func_tramcar` 315 with spawnflags 8, item 316), and one item, 317, with
none. `w1`'s third item, 311, starts solid and `FinishSpawningItem` frees
it (section 14.9). The script `useBy`s 310, 313 and 316 six times each, 317
once, then 309.

- VERIFIED, `RespawnItem` (1.1d 0x4ec7c, 1.5b 0x4b3fb, UO 0x545db): an
  item with a `teamname` (`+0x1d8`; 1.5b `+0x1e0`, UO `+0x1e8`) and a null
  `teammaster` (`+0x264`; 1.5b `+0x26c`, UO `+0x274`) calls `G_Error` with
  `RespawnItem: bad teammaster` (string 0x74bf4); otherwise it counts the
  links from `teammaster` down `teamchain` (`+0x260`), takes one `rand()`,
  and walks `rand() % count` links from `teammaster` (0x4ecb3..0x4ece7)
  before the body (section 7) runs on what it reached. 1.1d's `Use_Item`
  (0x4efc8) is the same code (0x4efd4..0x4f06d); 1.5b's (0x4c79c) and UO's
  (0x559af) call `RespawnItem`. `G_SpawnItem` installs `Use_Item` as every
  item's `use` (1.1d 0x4e7af), the only relocation to `Use_Item` in 1.1d,
  so a dropped item has none.
- VERIFIED, the gdb lines on all three: each `useBy` of a teamed item made
  one draw, and the pick was link `draw % count` of the chain master, last,
  ..., first (`G_FindTeams`, cod11-server-handshake.md, "Console commands
  over rcon"): 312, 314, 313 for `w2`; 315, 316 for `w3`. `w1`'s chain
  from 309 counted 2, 309 and 311's freed slot, and a pick of link 1
  reached the freed slot (its `s.number` read 0): 310 was never picked.
  The unteamed item made no draw and picked itself. The use of 309, `w1`'s
  master, ended the level with `ERROR: RespawnItem: bad teammaster` and its
  next script line never ran.
- INFERRED: a freed member cuts the chain at itself, `G_FreeEntity`'s clear
  having zeroed its `teamchain`, and the body links a freed slot.
- INFERRED: a stock map gives no item a `teamname`, so stock play never
  reaches the branch.

### 14.9 `FinishSpawningItem`

VERIFIED, `FinishSpawningItem` (1.1d 0x4e284), the think `G_SpawnItem`
arms at `level.time + 200` for a map item (section 9), which it neither
places nor links:

- `spawnflags & 1` (0x4e293): `G_SetOrigin` where it stands and the link;
  `groundEntityNum` stays the 0 `G_Spawn` left.
- Otherwise its box, (-1 -1 -1)..(1 1 1) for a weapon (`giType` 1,
  0x4e2bc) and (-1 -1 0)..(1 1 2) for any other (rodata 0x74dac -1.0,
  0x74db0 2.0), with `eFlags` 0x10 (a capsule) and `svFlags` 0x200 set
  (0x4e324, 0x4e32b), traced from the origin 4096 down (0x74db4) under
  mask 0x411 (0x4e350).
- When that starts solid (`trace+0x2f`, 0x4e379), the same trace from 15
  lower (0x74db8) to the same end (0x4e3c3..0x4e3d9).
- When that starts solid too, `G_Printf("FinishSpawningItem: %s startsolid
  at %s\n")` (0x74d80) with the classname and `vtos(origin)`, then
  `G_FreeEntity` (0x4e425).
- Otherwise `groundEntityNum` is the trace's entity (0x4e437), the origin
  its end (0x4e442); a trace that hit something (fraction under 1,
  0x4e44c) sets the angles off its normal, a weapon's roll plus 90
  (0x4e4cf); then the link (0x4e4f2).

The census, vcod's clip world with retail's two traces, of every item
without `spawnflags & 1` on the stock MP maps (VERIFIED, a sweep over the
1.1, 1.5 and UO paks): none starts solid on 1.1 or 1.5. On UO,
mp_kursk's `mpweapon_panzerschreck` at (-1144 -860 377) starts solid on
both traces, and mp_rhinevalley's two `mpweapon_satchelcharge`s at
(-3976 -10192 1664) and (-3976 -10224 1664) on the first only. 1.1's
mp_railyard, mp_rocket and mp_ship carry the eight `spawnflags 1`
panzerfausts (section 7).

The captures are `client-probes/probe_startsolid` on retail 1.1d, 1.5b and
UO 1.51b (`crates/server/tests/fixtures/items/*-finish*.txt`, recipes in
their headers), each logging one classname's items a frame at a time from
the gametype's first frame:

- VERIFIED, all: every placed item that drops reads Radiant's origin
  through the frames at 200 and drops on the next. The teams lump's `item_health`s
  rest at z -9.42 (992 -744), -8.62 (1008 -744), -8.67 (976 -728) and
  -6.22 (960 -736); 311, at (1024 -744 16), reads undefined from that
  frame, and the console printed `FinishSpawningItem: item_health
  startsolid at (1024 -744 16)`.
- VERIFIED, 1.1d mp_railyard: the eight panzerfausts keep Radiant's origin.
- VERIFIED, UO mp_kursk: the panzerschreck (entity 102) is freed on that
  frame; mp_rhinevalley's satchels drop off the second trace to z 1513.12.

An item freed on two solid starts was counted by `G_FindTeams`, which ran at
the load, so its chain loses the member (14.8).

### 14.10 The respawn draw's sign

The captures 14.3 and 14.7 read have `random` 0.5 on a pack whose base is
-1, so every respawn floors to 1 s whatever the draw's sign.
`client-probes/probe_respawnsign` spawns a colt with spawnflags 8 and
`random` 4 under `+set g_weaponrespawn 20` and takes it six times, 25 s
apart; a return is `20 + (int)(4 * crandom())` seconds after the take,
which reads 9 to 16 under 1.1d's (-3, -1] and 16 to 23 under [-1, 1). Runs
on all three servers (`crates/server/tests/fixtures/items/mp_carentan-dm-respawnsign*.txt`,
2026-11-26, recipes in the headers).

VERIFIED, the three captures, each return's snapshot against the frame
before the one its take left the snapshot on:

| patch | seconds |
|---|---|
| 1.1d | 13, 15, 10, 13, 11, 16 |
| 1.5b | 23, 23, 20, 21, 23, 19 |
| UO | 17, 18, 17, 20, 22, 17 |

INFERRED: 1.1d's draws all fall in (-3, -1], and 1.5b's and UO's
`Touch_Item` draw (game15 0x89fb4, game.mp.uo 0xb0434, 14.2) reads [-1, 1),
four of the twelve at 0.5 or above. vcod's `crandom` takes the sign by protocol
(`item::unit_draw`). VERIFIED, `itemdrop_ab::a_respawn_draws_like_retail`
and its `_15` and `_uo`: with each return's draw read back to the middle of
the range its delay truncates from, ours returns the colt on retail's frame
all six times on each patch, every item line retail's.

### 14.11 Static models never stop an item

- VERIFIED, the relocations of 1.1d's `game.mp.i386.so`: `FinishSpawningItem`
  (0x4e372, 0x4e3da) and `G_BounceItem`'s start-solid sweep (0x4e988, 0x4e9b4) and
  `G_RunItem` (0x4ebb6, 0x4ebe6) call `trap_TraceCapsule` or `trap_Trace`.
- VERIFIED (the instructions): only the locational trace asks `SV_Trace` for the
  static models (1.1d: cod11-mantle.md, "Static models are clipped as a segment";
  1.5b's three calls at 0x808e6d2, 0x808e756 and 0x808eac2 and UO's at 0x808f4d8,
  0x808f55c and 0x808f8c8 pass 1 from the third alone).
- VERIFIED, retail UO 1.51b's gamestate on mp_cassino (`fixtures/net/gamestate-uo.bin`):
  the ten panzerfausts placed inside an `ammo_panzerfaust_box3` rest at the floor
  plus 1.125, through the 0.117 of the box's own bottom. No other stock UO map
  places an item in such a box.

So a drop falls through a prop that only has its mesh, and rests on one a mapper
wrapped in clip brushes. VERIFIED, vcod's clip world over the stock maps of 1.1:
within 1200 units of a spawn, only tree branches lack the clip. UO's mp_italy and
mp_cassino leave potted plants without one, mp_berlin its rubble heaps. vcod: `uo_cassinos_baselines_match_retail`
holds every baseline of that gamestate.


## 15. The weapon list

### 15.1 Which files a level's weapons are

`BG_SetupWeaponInfo` (1.1 0x36674, 1.5b 0x3bb88, UO 0x41693) numbers the
weapons at the level's load. All of it VERIFIED (the instructions, and live on
the three Linux servers with test files; the strings are theirs):

- The files are `FS_GetFileList("weapons/mp", "")`: every file directly under
  the folder, of any pak on the search path and of its directories, stock names
  and others alike. A name found twice, in any case, counts once, the first in
  search order.
- The list is sorted with `Q_stricmp` (`compare_weaponfile_names`), which folds
  to upper case: `m1xmp` comes before `m1_x_mp`. It goes into configstring 7,
  joined by spaces. A weapon's number is its place, from 1.
- `FS_LoadZipFile` stores a pak's names in lower case (1.1d 0x805f168, UO
  0x80632b9, CoDMP.exe 0x42ac20, CoDUOMP.exe 0x42e970); a loose file keeps its
  own. A pak's `Zed_MP` is `zed_mp`, a loose `Loose_mp` stays `Loose_mp`, and
  `BG_FindItem`'s `strcmp` knows each by that spelling only.
- `sv_pure` does not matter on a server. `fs_restrict` 1 takes the loose files
  out of the list.
- 63 files are the most on 1.1 and 1.5, 127 on UO. One more is an `ERR_DROP`
  and no level: `Max number of weapons allowed is 63, found 64.` With none it is
  `No weapon files found in weapons/mp.`
- So is a file that is no weapon (`"weapons/mp/readme.txt" does not appear to
  be a weapon file`), one of 8192 bytes or more behind `WEAPONFILE`, and an
  `altWeapon` that no file has (`could not find altWeapon 'nothere_mp' for
  weapon 'bad_mp'`). vcod warns and leaves the weapon out, or its other mode.
- Each file's `useHintString` then takes a hint string slot, in list order
  (`G_GetHintStringIndex`): a mod's hint in front of the MG42's file moves
  `CGAME_USEMG42` from 1212 to 1213.
- `BG_FillInWeaponItems` (0x35e74, UO 0x40b85) copies `radiantName` into the
  item row as its classname, `displayName` as its pickup name, and the world
  model, icon, `startAmmo` and the two indices beside them.

A mod's list can still fail on UO's Linux server further on. With World at
Weaps' 127 files `springfield_mp` is weapon 101, and the load ends at
`BG_IndexForString: unknown token 'kar98k_sniper_mp': (mp/playeranim.script,
line 166)`, though that name is weapon 47 in `weaponStrings` (VERIFIED, live and
in gdb). INFERRED: the `weapons` condition's bits hold 64 weapons, and the token
before it wrote past them. 64 files that sort after the stock ones load.

UO's playerstate has 128 rows each for ammo and clips, but the wire carries the
first 64 (coduo-diff.md 5). VERIFIED (the instructions). INFERRED: a weapon past
that is whole on the server and shows no rounds on a client.

### 15.2 A client without a mod's pak

The cgame splits configstring 7 at its spaces (1.1 0x3000ef10) and reads each
file. One it cannot open is an `ERR_DROP`, `Could not load weapon file
'weapons/mp/<name>'` (0x3000e010): the client is back in its menu. VERIFIED
(the instructions). vcod's client warns and plays on without that weapon.
