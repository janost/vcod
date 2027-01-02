# CoD2 1.3 combat: the weapon state machine, shots, damage, deaths, missiles

Sources: the Linux dedicated server `cod2_lnxded` (md5 in
`tools/re/dump_cod2_gsc.py`) and the Mac 1.3 client `cod2mp_mac13_i386`,
whose game module keeps its symbols. Addresses are lnxded's where its
symbol table names the function, else the Mac i386 slice (`Mac 0x...`).
Mac rodata was read out of the i386 slice's `__DATA` segment. CoD1's
version of each path is in `cod11-combat.md`.

vcod code:

| Part | Where |
|---|---|
| `PM_Weapon` (section 1) | `vcod_cod2::pmove::weapon` |
| Shots, damage, deaths (2 to 7) | server `game::cod2_combat`, `game::cod2` |
| `finishPlayerDamage`, `cloneplayer`, `obituary`, `dropItem`, `radiusDamage` | `game::builtins::cod2` |
| Blasts, corpses, items | `game::cod2_blast`, `game::cod2_corpse`, `game::cod2_items` |

Contents: 1 `PM_Weapon` · 2 firing · 3 `G_Damage` · 4 `finishPlayerDamage`
· 5 `player_die` · 6 clone, obituary, corpse, dropped weapon · 7 missiles
and blasts · 8 vcod status · 9 the retail A/B gates.

## 1. `PM_Weapon`

`PM_Weapon` (Mac 0x7cbb2; lnxded splits it across helpers around
0x80ef1ac) runs once per `PmoveSingle` step. It reads the cmd's buttons,
weapon byte and offhand byte. VERIFIED, the loads and stores, with the
STABS layout in `cod2-movement.md` 3.

Its playerstate fields:

| Field | Offset |
|---|---|
| `weapon` | ps+0xd4 |
| `offHandIndex` | +0xd0 |
| `weaponstate` | +0xd8 |
| `weaponTime` | +0x34 |
| `weaponDelay` | +0x38 |
| `grenadeTimeLeft` | +0x3c |
| `weaponRestrictKickTime` | +0x40 |
| `fWeaponPosFrac` | +0xdc |
| `adsDelayTime` | +0xe0 |
| `weapons` bits | +0x544 |
| `weaponrechamber` bits | +0x55c |
| `weapAnim` | +0x5d0 |

### 1.1 The states and the keys

The `weaponstate` values are the ones the arms store. VERIFIED. The names
are vcod's, read off what each arm does. INFERRED.

| Value | State | Value | State |
|---|---|---|---|
| 0 | ready | 9 | reload end |
| 1 | raising | 10 | melee init |
| 2 | dropping | 11 | melee relax |
| 3 | firing | 12 | offhand quick drop |
| 4 | rechambering | 13 | offhand prepare |
| 5 | reloading | 14 | offhand hold |
| 6 | reloading interrupted | 15 | offhand throw |
| 7 | reload start | 16 | offhand done |
| 8 | reload start interrupted | 17..22 | binoculars (1.8) |

The `buttons` masks it tests are VERIFIED; the key names INFERRED:

| Mask | Key |
|---|---|
| 0x1 | attack |
| 0x4 | melee |
| 0x10 | reload |
| 0x1000 | sight |
| 0x4000 | binoculars |
| 0x10000 | frag (`offhandClass` 1) |
| 0x20000 | smoke (`offhandClass` 2) |
| 0x30015 | any weapon key |

The `pm_flags` it owns (masks VERIFIED): 0x10 an offhand in hand, 0x8 a
reload the script asked for, 0x2000 the melee key's latch, 0x4000000
weapons disabled.

### 1.2 The order of one step

The code's order (Mac 0x7cbb2), each step labelled.

1. `pm_flags` 0x1000 returns at once. `pm_type` above 5 zeroes `weapon`
   and returns. A gunner (`eFlags & 0x300`) returns. INFERRED.
2. `PM_UpdateAimDownSightLerp` (Mac 0x7c762), then the breath hold. INFERRED.
3. A cooked offhand grenade with `cookOffHold` counts `grenadeTimeLeft`
   down. At 0 its clip loses one and `EV_GRENADE_SUICIDE` (197) goes out. INFERRED.
4. `weaponRestrictKickTime` and `weaponTime` count down by the step's ms.
   A `weaponTime` that runs out holds at 1 for a `semiAuto` weapon while
   attack stays down on the same weapon with rounds in the clip; that is
   why a semi-automatic needs a release. States 3, 4, 10 and 11 go ready
   there. `weaponDelay` running out marks the step "delay fired". INFERRED.
5. The offhand keys. The cmd's offhand byte is taken when held. A frag or
   smoke key picks the first held weapon of that `offhandClass` with
   rounds and raises `EV_SWITCH_OFFHAND` (167) with its index. From a
   weapon in hand it starts the quick drop (state 12, `quickDropTime`,
   `EV_RESET_ADS` 149); from empty hands the prepare (state 13,
   `holdFireTime`, `EV_PREP_OFFHAND` 165). None found raises
   `EV_EMPTY_OFFHAND` (148). VERIFIED, the stores and events.
6. The switch to the cmd's weapon byte, when the weapon is idle enough
   (`weaponTime` 0, or a reload or rechamber, or no delay outside 3, 4,
   10, 11) and `pm_flags` 0x8000 is clear. `PM_BeginWeaponChange` (Mac
   0x7c110) drops with `EV_PUTAWAY_WEAPON` (155), or `EV_WEAPON_ALT` (156)
   onto the alt weapon, for `dropTime` or `altDropTime`. A weapon no
   longer held drops to 0. VERIFIED, the stores. On a ladder the change
   is to 0 whatever the byte says (1.7). VERIFIED, the decompiles.
7. The reload. `PM_BeginWeaponReload` (Mac 0x7c5a2) runs on the reload key
   with `PM_Weapon_AllowReload` (Mac 0x7ac60), or on an empty clip with
   reserve outside the firing state and not prone and moving. Attack
   pressed during a segmented reload marks it interrupted (5 to 6, 7 to
   8). INFERRED.
8. The melee key (`meleeDamage` non-zero) raises `EV_MELEE_SWIPE` (163),
   and `EV_FIRE_MELEE` (164) at once when `meleeDelay` is 0, else after
   it. INFERRED.
9. A bolt-action weapon owing a rechamber goes from ready to state 4 for
   `rechamberTime` with `EV_RECHAMBER_WEAPON` (161). At
   `rechamberBoltTime` `EV_EJECT_BRASS` (162) goes out. INFERRED.
10. Prone and moving, or meleeing, sets `aimSpreadScale` to 255. INFERRED.
11. With either timer running and no delay fired, return. Else the closing
    switch on the state. INFERRED.

### 1.3 The shot

The ready arm is lnxded 0x80ef58a with 0x80ef1ac, 0x80ef380, 0x80ef496,
0x80ef50a and 0x80ee95e. VERIFIED, the stores and calls.

- Attack up and no delay fired leaves the state ready.
- A bullet or projectile weapon sets `weaponDelay` to `fireDelay` and
  `weaponTime` to `fireTime`. An `adsFire` weapon's delay is `(1 -
  fWeaponPosFrac) / adsTransInRate`. A bolt action is marked for
  rechamber.
- The first shot of a burst sets `weaponRestrictKickTime` to `fireDelay
  + fireTime * reducedKickBullets`, the ADS or hip count picked by
  `fWeaponPosFrac >= 1`.
- A grenade weapon pulls the pin instead: `grenadeTimeLeft` `fuseTime`,
  `EV_PULLBACK_WEAPON` (157), delay `holdFireTime`. State 3.
- An empty clip clicks (`EV_NOAMMO` 146, `weaponTime` + 500) or reloads.
- With rounds and no delay: the clip loses one (not on a turret),
  `weapAnim` plays the hip or sighted fire anim (2/3 or 5/6, last shot),
  and `EV_FIRE_WEAPON` (158) or `EV_FIRE_WEAPON_LASTSHOT` (160) goes out.
  Off the sight `aimSpreadScale` grows by `255 * hipSpreadFireAdd`. A
  `clipOnly` weapon left with nothing is taken (`EV_NOAMMO`).

The ready arm sets `weaponDelay` from `fireDelay` on every pass, so a
weapon with a non-zero `fireDelay` would never get past it. No stock MP
weapon sets one. INFERRED, the stock files.

### 1.4 Reloads

`PM_SetReloadingState` (Mac 0x7c3d6). VERIFIED, the stores.

- An empty bullet weapon plays `reloadEmptyTime` with
  `EV_RELOAD_FROM_EMPTY` (151), else `reloadTime` with `EV_RELOAD` (150).
  State 5, or 6 after an interrupted start.
- `weaponDelay` is the add time (`reloadAddTime` when shorter), or a bolt
  action's `rechamberBoltTime` first when it owes one.
- When the delay fires, `PM_Weapon_ReloadDelayedAction` (Mac 0x7b114)
  ejects the owed brass or runs `PM_ReloadClip` (Mac 0x7aba4): `min(clipSize
  - clip, reserve)` rounds, `reloadAmmoAdd` a segment, `reloadStartAdd` at
  a segmented start.
- A segmented reload loops a segment while `PM_Weapon_AllowReload` holds
  and ends with `reloadEndTime` in state 9 and `EV_RELOAD_END` (153).

`PM_Weapon_AllowReload` (Mac 0x7ac60) refuses the reload key with no
reserve or a full clip. For a `noPartialReload` weapon it also refuses
while fewer rounds are missing than one `reloadAmmoAdd` segment, or, when
that segment is 0 or a whole clip, until the clip is empty. VERIFIED, the
compares.

Stock consequences, VERIFIED off the stock files: the Enfield
(`noPartialReload 1`, `reloadAmmoAdd 5`, `clipSize 10`) takes the key
only with 5 or more rounds spent. The M1 Garand (`noPartialReload 1`,
`reloadAmmoAdd 0`) never takes it; it reloads only on the empty clip,
which reloads by itself.

Retail capture on mp_toujane under `sv_pure 1`, VERIFIED: an Enfield at 8
of 10 holding `+reload` (0x10) for 100 ms in state 0 stays in state 0
with its clip. A Thompson (`noPartialReload 0`) at 12 of 20 goes to state
5 (`weapAnim` 0xb, toggled) on the first cmd with the bit and lands 8
rounds about 1.35 s later. vcod-server matches both runs. The net probe's
`VCOD_COD2_TRACE_WEAPON=1` prints weapon state, clip and reserve per
snapshot. A key held in state 4 (rechambering) reloads on neither.

### 1.5 The offhand throw

VERIFIED, the stores:

| State | Ends in | What happens |
|---|---|---|
| 12 | 13 | `holdFireTime`, `pm_flags` 0x10, `EV_PREP_OFFHAND` with the offhand |
| 13 | 14 | `grenadeTimeLeft` `fuseTime` |
| 14 | 15 | holds while either offhand key stayed down this cmd and the last (`weaponDelay` 1, asked again next step); on release the offhand's `fireTime` with `EV_USE_OFFHAND` (166), which `ClientEvents` turns into the throw |
| 15 | 16 | raises the weapon again (`quickRaiseTime`) |
| 16 | 0 | `pm_flags` 0x810 cleared |

### 1.6 The sight and the spread

- `PM_UpdateAimDownSightFlag` (Mac 0x7bc60): `pm_flags` 0x40 follows the
  sight key while alive (`pm_type` 0 or 1) on an `aimDownSight` weapon
  that is not raising, dropping, meleeing or on an offhand. Prone it is
  0x840, set only on the key's press or a still body. VERIFIED, the
  tests.
- The raised binoculars need no key: lnxded 0x80ecb42 also takes the sight as
  wanted in `weaponstate` 19 and 20 (0x80ecb0e), and `PM_IsAdsAllowed`
  (0x80ec9ea) refuses it in the other binocular states, 17, 18, 21 and 22
  (0x80ecacc..0x80ecaf9, through 0x80ec9c2). The prone arm reads the last
  cmd's key alone (0x80ecbbc). VERIFIED (the instructions). The client also
  sends the key by itself in 19 and 20 (cod2-protocol.md 4.2); vcod's does
  not.
- `PM_UpdateAimDownSightLerp` under `player_scopeExitOnDamage` (0, 0x80ecc9c):
  while `damageCount` (ps+0x128) is not 0 and the view weapon has an
  `adsOverlayReticle`, it raises event 149, clears the sight flag and stores
  0 in `fWeaponPosFrac` and `adsDelayTime`. VERIFIED (0x80ecc9c). The count
  lasts one server frame (9.2), so a held sight key raises the scope again
  right after it.
- `PM_UpdateAimDownSightLerp` (Mac 0x7c762): `fWeaponPosFrac` moves by
  `msec * adsTransInRate` toward 1 while sighted, back by
  `adsTransOutRate`. A reload whose `weaponTime` is past
  `adsReloadTransTime` (+0x524) and an unsighted rechamber hold it at the
  hip; a `segmentedReload` (+0x35c) holds it so through states 5 to 8 and
  tests the time in 9 only. An `adsFire` delay pulls it in.
  `player_adsExitDelay` (0) can hold it at 1. VERIFIED, the tests and
  stores.
- `PM_AdjustAimSpreadScale` (lnxded 0x80ee9ee): `aimSpreadScale` += 255 *
  (inc - dec), clamped to 0..255. VERIFIED, rodata 0x8155764..0x8155774
  and the dvar's registration (0x41300000).
  - dec is `hipSpreadDecayRate` times the frame, halved airborne, times
    `hipSpreadDuckedDecay` crouched or `hipSpreadProneDecay` prone.
  - inc, off the sight, times the frame: 0.01 * |turn| *
    `hipSpreadTurnAdd` / frametime per axis, plus `hipSpreadMoveAdd` when
    faster than `bg_aimSpreadMoveSpeedThreshold` (11), plus 2 * 1.28
    airborne.
- `BG_GetSpreadForWeapon` (lnxded 0x80ec8cc): the hip min and max lerp
  stand to crouch by `(viewHeight - 40) / 20` above 40, crouch to prone by
  `(viewHeight - 11) / 29` below. VERIFIED, rodata 0x8155714..0x8155720.

### 1.7 The ladder

- `PM_Weapon_CheckForChangeWeapon` (lnxded 0x80eef06, inline in Mac
  `PM_Weapon` 0x7cbb2) asks for weapon 0 through `PM_BeginWeaponChange`
  while `Mantle_IsWeaponInactive` (lnxded 0x80de5d4, Mac 0x9e814) holds or
  `pm_flags` 0x20 (ladder) or 0x4000000 (weapons disabled) is set, before
  it reads the cmd's weapon byte. VERIFIED, the tests and calls in both
  decompiles.
- `PM_FinishWeaponChange` (lnxded 0x80ede6c, Mac `PM_Weapon`'s state 2
  arm) brings up weapon 0 under the same three tests. VERIFIED, same.
- Taking a ladder drops the gun (`EV_PUTAWAY_WEAPON` 155, `weapAnim` 9,
  state 2, `dropTime`). The drop's end raises empty hands: `weapon` 0,
  state 1, `EV_RAISE_WEAPON` (154), since the raise event goes out
  whenever the old weapon was not 0 and the new one is not its
  `altWeapon`. Nothing fires, since the ready arm needs a weapon. Off the
  rungs the cmd's weapon byte (the client's selection, never cleared)
  asks for the gun again. From weapon 0 `PM_BeginWeaponChange` only sets
  state 2 with no time, and the finish raises it with no event
  (`weapAnim` 10, state 1, `raiseTime`, `aimSpreadScale` 255). VERIFIED,
  the `ladder` capture (`cod2-movement.md` 17.1): 0x9b and state 2 as
  0x20 comes on, 0x9a with `weapon=0` 211 ms later (kar98k `dropTime`),
  then `weapon=3`, state 1 and `weapAnim` 0x20a with no event as 0x20
  goes.
- A semi-automatic's held trigger keeps any running `weaponTime` at 1
  (step 4 of 1.2 tests only the offhand states), so an attack held on the
  rungs stops the drop one ms short and the hands never empty. Still
  nothing fires. INFERRED from the countdown's tests (Mac 0x7cbb2); not
  captured.
- vcod: `pm_weapon`'s switch check and its state 2 arm test
  `mantle::weapon_inactive` and `pmf::LADDER` beside the disabled flag.
  `moves_ab` runs the weapon half inside the step. It matches the
  `ladder` capture's weapon fields and events in every row
  (`cod2-movement.md` 17.2), and the mantle captures' (9): the putaway and
  the empty-handed raise on `mantle` and `mantle_crouch`, the gun kept up
  on `mantle_turn`'s low row. VERIFIED, the gate. `game::cod2_ladder`'s
  tests replay the climb on vcod-server: the putaway and empty-handed
  raise twice, the rifle back at the end, no shot with attack held on the
  rungs. VERIFIED, the tests.
- The client predicts the weapon half (`cod2-movement.md` 18). The view
  weapon plays `weapAnim` (9 the drop, 10 the raise) on its `weapon` and
  draws nothing for weapon 0. INFERRED (`cod2_viewmodel.rs`,
  `play/cod2_events.rs`).

### 1.8 The binoculars

`PM_Weapon` (Mac 0x7cbb2) runs a binocular block after the two timers'
countdown and before the offhand keys. The bullets read the stores and tests
in the Mac decompile. Branch conditions and ordering with no address carry
INFERRED, constants and assets carry their own label.

- The binocular weapon is the first `bg_weaponDefs` row with
  `weaponType` 3 (`binoculars`). The block does not test that the player
  holds it. INFERRED, the loop. Stock `binoculars_mp`: `weaponClass`
  `item`, `weaponSlot` `none`, `aimDownSight` 1, no ammo. VERIFIED, the
  asset.
- The block runs in states 17..22, or in state 0 when the weapon is not
  down a scoped sight (`fWeaponPosFrac` above 0 with an
  `adsOverlayReticle`) and no key of 0x30015 (fire, melee, reload, frag,
  smoke) is held. INFERRED.
- Inside, any of these drops the binoculars at once: a weapon or offhand
  byte that differs from the last cmd's, a key of 0x30015, a non-zero
  `ps+0x128`. The drop: `pm_flags` 0x810 off, `fWeaponPosFrac` 0,
  `EV_RESET_ADS` (149), `pm_flags` 0x20040 off, `EV_BINOCULAR_EXIT` (169),
  both timers 0, state 0, `weapAnim` 0; a held fire key leaves
  `weaponTime` 1. INFERRED. What `ps+0x128` holds was not read.
- Else, without the fire key, in state 20 the use keys (0x28) raise
  `EV_BINOCULAR_FIRE` (170) on their press and `EV_BINOCULAR_RELEASE`
  (171) on their release, against the last cmd. INFERRED.
- `player_toggleBinoculars` (default 1, `Dvar_RegisterBool`, Mac decompile
  line 72207) makes `+binoculars` (0x4000) a toggle: its press goes in
  from outside 17..22 and out from 18..20. With 0 the held key goes in
  and its release goes out. INFERRED, the tests. The default 1 and the
  `Dvar_RegisterBool` call are VERIFIED (Mac decompile line 72207).
- In, with a cmd weapon byte of 0: state 19 at once, `weaponTime` the
  binoculars' `adsTransInTime` (+0x2c0), `pm_flags` 0x20000,
  `EV_BINOCULAR_ENTER` (168). With the sight key held: `EV_RESET_ADS`,
  `pm_flags` 0x40 off, `weaponDelay` the weapon's `adsTransOutTime`
  (+0x2c4) plus `player_adsExitDelay`, state 17. Otherwise state 18,
  `weaponTime` the weapon's `quickDropTime` (+0x240), `weapAnim` 0x11.
  INFERRED; the offsets are VERIFIED.
- Out, from 18 (the weapon still going down): state 22, `pm_flags`
  0x20000 off, `EV_BINOCULAR_EXIT`, `weaponTime` the weapon's
  `quickRaiseTime` (+0x244) and `weapAnim` 0x12, or `weaponDelay` 1 with
  a cmd weapon byte of 0. From 19 or 20: state 21, `weaponTime` the
  binoculars' `adsTransOutTime` plus `player_adsExitDelay`,
  `EV_BINOCULAR_DROP` (172). INFERRED.
- The closing switch once the timers run out: 17 to 18 as above; 18 to 19
  with `pm_flags` 0x20000 and `EV_BINOCULAR_ENTER`; 19 to 20; 20 stays; 21
  to 22 with `EV_BINOCULAR_EXIT` and the weapon's raise; 22 runs 16's
  tail, so the way out raises `EV_BINOCULAR_EXIT` twice. INFERRED, the
  switch's arms 0x10..0x16.
- The other arms (offhand keys, weapon switch, reload, melee, rechamber)
  skip states 17..22 (`5 < weaponstate - 0x11`). INFERRED.
- `BG_GetViewmodelWeaponIndex` (Mac 0x7b226) draws the binoculars while
  `pm_flags` 0x20000 is set. `PM_IsBinocularsADS` (Mac 0x7a04a) is states
  19 and 20, where the client sends the sight bit by itself
  (`cod2-protocol.md`, the button bits). INFERRED.

vcod: `pmove::weapon::binoculars` and `binocular_state`; the sight, the
lerp and the breath hold read the binoculars' def while 0x20000 is set
(`view_weapon`), as do the client's zoom and overlay
(`cod2_viewmodel::view_weapon_index`): stock `binoculars_mp` zooms to 10 under
`binocular_overlay`. `ClientEvents` turns 168..172 into the `binocular_*`
notifies (`game::cod2::binocular_notify`). Open: the hold mode
(`player_toggleBinoculars` 0) and the `ps+0x128` test. Tests:
`the_binoculars_come_up_look_and_go_down`,
`the_fire_key_drops_the_binoculars` (`pmove::weapon`),
`the_binoculars_come_up_on_the_server` (`game::cod2_gaps`, `COD2_DIR`).

## 2. Firing

### 2.1 `ClientEvents`

`ClientEvents` (Mac 0x1a30ec) walks the cmd's new playerstate events.
VERIFIED, its switch:

| Event | Action |
|---|---|
| 158, 159, 160, 175 | `FireWeaponAntiLag` at the client's lag time (`gclient+0x289c`) under `g_antilag`, else `level.time` |
| 164 | `FireWeaponMelee` |
| 166 | `G_UseOffHand` |
| 168..172 | the binocular notifies |
| 197 | `player_die` with `MOD_SUICIDE` and 100000 |
| 116..138 (landings) | `G_Damage` with `MOD_FALLING` (0xb) and `maxHealth * parm / 100`, all of it from a parm of 100 up |

The walk starts at `eventSequence - 4` when the old sequence
`ClientThink_real` hands it is further back, so a cmd raising five or more
events walks only the ring's four (lnxded 0x80f52da: `sub $0x4` from
`ps+0xa4`, `cmp`, `jge`). VERIFIED, the clamp. The body's copy in
`ClientEndFrame` (0x80f56f8, `cod2-protocol.md` 16.3) has no such clamp.
VERIFIED, the loop. vcod's walk is `game::cod2::cmd_events`.

### 2.2 The muzzle and the aim

`G_CalcMuzzlePoints` (lnxded 0x81207ec) takes `AngleVectors` of
(`gclient+0x27d8`, `gclient+0x27dc`, `ps.viewangles[2]`) and
`G_GetPlayerViewOrigin`. VERIFIED. `ClientThink_real` (Mac 0x1a3d00)
stores the two angles from `ps.viewangles` plus the view bob's angle
offsets. VERIFIED, the stores. It does so before `Pmove`, so a shot
leaves along the view before the cmd's own turn. INFERRED, the call
order. 9.6 has the whole block; vcod runs it (`vcod_cod2::pmove::aim`).

`G_GetPlayerViewOrigin` (Mac 0x193462, lnxded 0x80f8916): the origin,
raised `viewHeightCurrent`, plus the vertical bob and the horizontal bob
along the view's right, both capped at `bg_bobMax`, leaned
(`AddLeanToPosition` with 16 and 20), held at least 8 (rodata 0x8157e60)
over the origin. VERIFIED, the calls and the float. vcod:
`Cod2Level::player_view_origin`, for the shot, the offhand throw and the
look-at trace.

`FireWeaponAntiLag` (lnxded 0x8120870). VERIFIED:

- A gunner on a turret does not fire through it.
- The spread is the hip's min, or `adsSpread` at `fWeaponPosFrac` 1,
  lerped toward the hip's max by `gclient+0x2810`, which `ClientEndFrame`
  (Mac 0x1a47a8) sets to `aimSpreadScale / 255`.
- `weaponType` 0 goes to `Bullet_Fire`, 1 to
  `weapon_grenadelauncher_fire`, 2 to `Weapon_RocketLauncher_Fire`.

### 2.3 `Bullet_Fire`

lnxded 0x8120484. VERIFIED:

- `G_AntiLagRewindClientPos` (0x811fc76) moves every connected, playing
  client to `SV_GetClientPositionAtTime` at the lag time, when `g_antilag`
  is on and the lag is more than one frame (`1000 / sv_fps`).
  `G_AntiLag_RestoreClientPos` (0x811fdec) puts them back after the last
  round (2.3.2).
- A spread weapon (`weaponClass` 3) fires `shotCount` pellets out to
  `minDamageRange`; anything else one round out to 8192.

`Bullet_Endpos` (0x811fac8): `range` along forward, plus right and up
offsets of `tan(spread) * range * r` at a random angle. 0x811fa70 stores
the angle `360 * G_random()`, then the fraction `r = G_random()`; the
right offset is `r * cos`, the up `r * sin`, each product stored, each
`VectorMA` component stored. VERIFIED, the disassembly.

### 2.3.1 The rewind needs the archive

`G_AntiLagRewindClientPos` (lnxded 0x811fc76) does nothing unless
`g_antilag` reads true (`DAT_087a24cc+8`). VERIFIED. `g_antilag` is a bool
defaulting to 1 with flags 0x1005 (lnxded 0x8111842). VERIFIED. It walks
every slot with `pers.connected` 2 (gclient+0x26c4) and `sessionState` 0
(gclient+0x26a8), the shooter included. VERIFIED. For each one the lookup
at 0x8099dac (`SV_GetClientPositionAtTime`) answers, it saves
`r.currentOrigin` (gentity+0x138), unlinks, writes the answer and
relinks. VERIFIED.

The lookup, read off 0x8099dac and the ints at 0x817db80 (2) and
0x817db84 (1). VERIFIED:

- `frame` is `1000 / sv_fps`, `now` is `svs.time` cut down to a multiple
  of `frame`, `back` is `(now - time) / frame`.
- The older bracket asks `SV_GetArchivedClientInfo` (0x809a0b6) at an age
  of `(back + 2) * frame`, adding a frame after each failure, ten tries.
- The newer bracket asks at `(back + 1) * frame`, taking a frame off after
  each failure, ten tries.
- Each ask passes the age by pointer, so the archive's clamps
  (`SV_GetCachedSnapshot`, 0x8099c04) rewrite it before the next step and
  before the lerp reads it.
- With both found the answer is `newer * f + (1 - f) * older` (0x809bf50,
  on the x87), `f = (time % frame) / (older_age - newer_age)`. On a time
  that is a whole frame `f` is 0, so it answers with the frame before that
  time's own.
- With one found the other is cleared (0x809bf66) and `f` is 1 or 0, so
  the one found answers as it is.
- With neither found it answers nothing and that client stays put.

The archive flag, each VERIFIED:

- `SV_GetCachedSnapshot` finds a frame only while `DAT_084230a8` is set.
- `SV_EnableArchivedSnapshot` (0x8093312) is the only function that sets
  it, reached only from `GScr_SetArchive` (0x81178ea), its one call in the
  lnxded decompile.
- `SV_InitArchivedSnapshot` (0x809338e) clears it. `SV_SpawnServer`
  (0x8093520) and `SV_MapRestart` (0x808be3e) call it.
- The archive write (lnxded 0x809b016, `SV_ArchiveSnapshot`, Mac 0x194da8)
  tests `DAT_084230a8` first and keeps no frame while it is clear.

Without the flag `SV_GetArchivedClientInfo` answers only an age of 0 or
less, from the live client: `CS_ACTIVE` and `pm_flags` 0x800000
(`GetFollowPlayerState`, lnxded 0x80f6dea). VERIFIED. Only the newer
bracket's walk reaches an age of 0, and only when `back` is 8 or less.
INFERRED from the arithmetic above. So with the archive off the rewind
puts a client back where his playerstate already is, and from nine frames
back it moves no one. INFERRED.

The stock gametypes turn the archive on only through `_killcam.gsc`.
`init()` calls `setarchive(true)` when `scr_killcam` is above 0;
`updateKillcamSettings()` calls `setarchive(true)` or `setarchive(false)`
on a change of `scr_killcam`, keyed on `scr_killcam > 0 || g_antilag > 0`.
VERIFIED, `maps/mp/gametypes/_killcam.gsc` in the stock iwds. `dm`, `tdm`,
`sd`, `ctf` and `hq` call `_killcam::init`. VERIFIED. So a stock server
started with `scr_killcam 0` has no rewind until that cvar changes.
INFERRED. No `probe_*.gsc` under `crates/cod2/tests/fixtures/` but
`probe_antilag.gsc` (2.3.2) calls `setarchive`. VERIFIED.

vcod: `Cod2Level::rewound_origin` runs `cod2_archive::position_at_time`
over the archive's `client_origin`, `client_info`'s origin read off the
record in place, since the time shift moves no origin word
(`the_rewind_reads_the_archive_and_without_it_the_live_origin`), and
`bullet_fire` moves the bodies there for the shot (2.3.2).

### 2.3.2 What the rewind moves, and for how long

- The move writes `r.currentOrigin` (gentity+0x138) alone, between
  `SV_UnlinkEntity` (0x809c596) and `SV_LinkEntity` (0x809c63a), so the
  link box follows it. VERIFIED, 0x811fc76.
- Neither `ps.origin` nor `s.pos` is written there. VERIFIED, the same
  function's stores.
- The saved origins sit in a 0x340-byte buffer on `Bullet_Fire`'s stack:
  twelve bytes a slot from 0, a flag byte a slot from 0x300. VERIFIED.
- `Bullet_Fire` (0x8120484) rewinds before its pellets or its one round
  and restores after the last, so every `G_Damage` of the shot, with the
  damage and killed callbacks it runs, sees the rewound origins.
  INFERRED, the call order.
- `G_AntiLag_RestoreClientPos` (0x811fdec) writes each flagged slot's
  saved origin back between an unlink and a link, over whatever the
  shot's callbacks left there. VERIFIED.
- The restore tests `g_antilag` again first. VERIFIED. A callback that
  clears it leaves the clients rewound. INFERRED.
- `weapon_grenadelauncher_fire` (0x8120552) and
  `Weapon_RocketLauncher_Fire` (0x812061a) never call the rewind.
  VERIFIED, their callees.
- The script's `origin` is `r.currentOrigin`: the entity field row at
  lnxded 0x815e830 names `origin` at offset 0x138, type 4, setter
  0x8117e62 (`Scr_SetOrigin`). VERIFIED.
- `Drop_Item` (Mac 0x1b1128) launches from `r.currentOrigin`. VERIFIED. A
  weapon a callback drops inside the shot leaves from the rewound spot.
  INFERRED.
- `CanDamage`'s client arm (Mac 0x1c3f18) takes the eye from
  `G_GetPlayerViewOrigin` (the playerstate) and the feet from
  `r.currentOrigin`. VERIFIED. A `radiusDamage` inside the shot measures
  the rewound feet under the live eye. INFERRED.
- `PlayerCmd_ClonePlayer` (Mac 0x1c3574) sets the clone at `ps.origin`
  (gclient+0x14). VERIFIED. A corpse cloned inside the shot falls from the
  live spot. INFERRED.

The retail capture (`crates/cod2/tests/fixtures/antilag/antilag-gdb.txt`,
recipe in its header) runs `probe_antilag.gsc` with the archive on: a
shooter whose cmd clock runs 100 ms behind holds a ppsh's trigger on a
strafing target. Of its 42 rounds, 32 have the damage callback's
`self.origin` more than a unit off the target's own snapshot origin of
that frame, up to 20 units. VERIFIED, the capture. With the target
standing still the two agree. VERIFIED, the capture.

vcod: `Cod2Level::antilag_move` writes the answer into the blast body's
origin and the script's `origin` and keeps `BlastBody::ps_origin`, which
`cloneplayer` reads. `antilag_restore` writes the saved pair back under
`g_antilag`. `cod2_antilag_ab` replays the capture: all 42 rewound origins
within 0.011 of retail's and all 42 hit locations alike (9.5).
`a_shot_moves_its_victim_back_until_the_rounds_are_done`
(`game::cod2_gaps`) pins the move and the restore.

### 2.3.3 A rewind past the archive's start

- The lerp's weight is `(float)(time % frame) / (float)(older_age -
  newer_age)`: two `fildl` and an `fdivrp` at lnxded
  0x8099ffc..0x809a013, with no test of the divisor on the path that finds
  both brackets. VERIFIED.
- 0x809bf50 then returns `(1 - f) * older + f * newer`. VERIFIED, its
  `fld1`, `fsubs`, `fmuls`, `flds`, `fmuls`, `faddp`.
- `SV_GetCachedSnapshot` (0x8099c04) clamps an age past the archive's
  first frame to that frame's age, and with no frame kept from there on
  sets the age to 0. VERIFIED.
- `SV_GetArchivedClientInfo` (0x809a0b6) answers an age of 0 from the
  live client. VERIFIED.
- So both brackets land on one age when the archive holds `back + 1`
  frames or fewer (`back` as in 2.3.1): both clamp to the first frame, or
  both fall to the live client at 0. INFERRED, the arithmetic.
- The archive's frame count (`DAT_084230ac`) counts only frames written
  while `setarchive` is on. VERIFIED, the write's test at 0x809b016.
- `SV_InitArchivedSnapshot` zeroes the count and the flag. VERIFIED.
- The window opens after a map load or a `map_restart` (the stock
  `_killcam::init` turns the archive back on in the new level), and after
  a late `setarchive(true)` in a level that ran without it. INFERRED.
- A shot in it whose lag reaches that far back divides by 0: 0 / 0 when
  `time` is on a frame, x / 0 otherwise, and the lerp of `inf` turns that
  into NaN too. INFERRED, x87 arithmetic with the invalid and divide
  exceptions masked (an unmasked one would stop the server with SIGFPE;
  no control word the engine loads was read).
- The ages hang on the archive's count and `back`, not on the client, so
  every rewound client of that shot is written NaN together, the shooter
  included. INFERRED.
- A body linked at NaN fails every bounds comparison and meets no round:
  the shot strikes the world only, no damage callback runs, and the
  restore puts every origin back. INFERRED, not read past
  `SV_LinkEntity`.

vcod: `cod2_archive::position_at_time` answers `Rewind::Nowhere` for two
brackets at one age. `bullet_fire` leaves such a client where he stands
and its trace passes him (`Cod2Level::locational_trace`), so no NaN
reaches a link, a trace or the wire. INFERRED as the closest match. Tests:
`a_rewind_past_the_archive_start_places_no_one` (`game::cod2_archive`),
`a_shot_past_the_archive_start_strikes_no_rewound_body`
(`game::cod2_gaps`).

### 2.4 `Bullet_Fire_Extended`

lnxded 0x811fe90 (unnamed there; Mac 0x1c867e). VERIFIED:

- At most 13 recursions, then "Too many resursions" and the round stops.
- `rifleBullet` gives `MOD_RIFLE_BULLET` (2), `dflags` 0x20 and
  `riflePriorityMap` (0x8187c1f); else `MOD_PISTOL_BULLET` (1) and
  `bulletPriorityMap` (0x8187c0c). `armorPiercing` adds `dflags` 2.
- `G_LocationalTrace` with mask 0x2802831 from start to end, passing the
  shooter (on a pass-through, the body just struck).
- `G_CheckHitTriggerDamage` over the leg (2.4.1).
- A non-client contact short of the end, not `SURF_NOIMPACT`, raises temp
  entity 182 (183 for `rifleBullet`) at the contact: `eventParm`
  `DirToByte(normal)`, `scale` the reflected shot's `DirToByte`,
  `surfType` `(surfaceFlags & 0x1f00000) >> 20` (7 on a corpse),
  `otherEntityNum` the shooter. The 181 the code computes for a spread
  weapon is never written. cod2-efx.md 6.2 has what the client draws.
- Contents 0x10 (glass): the round goes on from a quarter unit past the
  contact (`0.25 / -dot`, 0 when the dot is under 0.125).
- A contact with `takedamage`, not the shooter: `G_Damage` with
  `Bullet_CalcDamageRange` (0x811fb7c: `damage` inside `maxDamageRange`,
  `minDamage` past `minDamageRange`, between them the fraction `t` stored
  as a float into `(1 - t) * damage + t * minDamage` (0x8120e7e) on the
  stack, truncated under the 0xc00 control word) times the leg's scale,
  truncated again (0x81202ba), the forward as direction, the contact as
  point, `timeOffset` `level.time` less the lag time. The range is the
  contact's distance from the leg's start, its square stored as a float
  before `sqrt` (0x8120ff6). VERIFIED, the disassembly; `hit-smg-far`'s
  round at 10400 takes 15 where rounding gives 16 (9.6).
- A client struck by a `dflags` 0x20 round, under `scr_friendlyfire` or
  not on the shooter's team, passes the round on through at half the
  scale (double 0.5 at 0x815edb8).
- The shooter's own body ends the round and takes nothing: the hit entity
  equal to `attacker` jumps to the epilogue (0x812027d..0x8120280). A round
  comes back to him past a player it went through, whom alone the next leg
  passes. CoD1 has no such test and wounds him (`cod11-combat.md` 2.4, "A
  round and its own shooter").

### 2.4.1 Entities and damage triggers on a leg

- Each leg calls `G_CheckHitTriggerDamage(attacker, start, hit, damage,
  mod)` (Mac 0x1b811c) right after its trace, with the weapon's `damage`
  (+0x1ec) and means of death 1 (pistol) or 2 (rifle). The entities in the
  leg's box under contents 0x400000 whose classname is `trigger_damage`
  and whose clip the segment meets (`SV_SightTraceToEntity`) are notified
  `damage` (damage, attacker) and fired through `Activate_trigger_damage`.
  One with no think gets health 32000. VERIFIED, the calls.
- A contact on an entity with no client leaves the impact as a world
  contact does (`surfType` 7 on a corpse, `eType` 2) and stops the round.
  `G_Damage` (Mac 0x1c4272) on it needs `takedamage` (+0x161): the
  damage, at least 1, comes off `health`, `damage` is notified (damage,
  attacker), and at 0 or below (clamped at -999) `death` (attacker) and
  the die handler run, else the pain handler. VERIFIED.
- Only `ClientEndFrame`, `player_die` and `SP_trigger_damage` store 1 in
  `takedamage` (+0x161) in the Mac game module. `G_SpawnTurret` stores 0,
  and no script builtin sets it (CoD2 has no `setTakeDamage`). VERIFIED,
  every store to +0x161. So a script or brush model stops a round and
  takes nothing.
- On mp_toujane the four linked `script_brushmodel`s carry contents 0x40
  and 0x8000000 and no bit of `MASK_SHOT` (0x2802831), so rounds pass
  them. VERIFIED, the traces in `a_script_model_stops_a_round`'s search.

vcod: `Cod2Level::entity_contact` traces the linked brush models under
CoD2's `MASK_SHOT` and the script models' xmodel collision
(`builtins::combat::bullet_hit`). The leg's sweep is the shared
`damage_trigger::sweep`, through `trigger_sweep`. A rocket's impact on an
entity takes the same gate (`Cod2Level::impact_entity`). Tests
`a_round_fires_a_damage_trigger`, `a_script_model_stops_a_round`
(`game::cod2_gaps`).

### 2.4.2 A script model's surfaces

**The walk.** VERIFIED, the Mac decompile: a locational trace reaches an
entity through `SV_PointTraceToEntity` (Mac 0x1bf0e8), which for an entity
with a server DObj and `svFlags & 4` tests `DObjHasContents` against the
mask, culls on the DObj's bounds about `r.currentOrigin` (`CM_TraceBox`),
turns both ends into the entity's frame (`AnglesToAxis`, then
`MatrixTransposeTransformVector43`) and calls `DObjGeomTraceline` (Mac
0x74306; Linux 0x80bbb32). That calls `XModelTraceLine` (Mac 0x45bc4) per
model of the DObj, which walks the model's collision surfaces (0x2c-byte
records: triangles, count, `mins` at +8, `maxs` at +0x14, bone at +0x20,
contents at +0x24, surface flags at +0x28). It skips a surface whose
contents miss the mask, moves the segment into its bone's frame (the
bone's quaternion and translation), and tries the surface's triangles only
when `CM_TraceBox` finds the segment entering the stored bounds short of
the best fraction so far. A triangle takes a segment that starts in front
of its plane and ends behind it, at `(d1 - 0.125) / (d1 - d2)` clamped at
0, below the trace's fraction, with the crossing's barycentric
coordinates in [-0.001, 1.001]. VERIFIED (the instructions), Linux
`cod2_lnxded`: `DObjGeomTraceline` calls 0x80c59da (0x80bbbe6), which
calls `CM_TraceBox` 0x805d8e0 at 0x80c5b0f and loads 0.125, -0.001 and
1.001 from 0x81505c4, 0x81505c8 and 0x81505cc. INFERRED: 0x80c59da is
`XModelTraceLine`. So CoD2 clips a script model a surface at a time under
its stored bounds, as CoD1 does (cod11-combat.md 2.7.1): a triangle on a
surface walked later loses to an earlier surface's hit when the segment
enters the later surface's bounds past it.

**Measured.** VERIFIED, live (retail `cod2_lnxded` 1.3, 2026-12-01,
`crates/cod2/tests/fixtures/scriptmodel/probe_scriptmodel.gsc` on
mp_toujane, fixture `scriptmodel/sherman.txt`, recipe in its header): a
`vehicle_american_sherman` (24 collision surfaces) spawned as a
`script_model` 300 units over a tdm spawn, at yaw 0 and then 90, and 10
`bulletTrace`s in the model's frame. On all 8 segments picked to cross a
later surface's bounds past an earlier hit, retail stops where vcod's
surface-by-surface clip stops (yaw 0, segment 6: 0.0342324, normal
(-0.556, 0, 0.831); a clip of every triangle at once: 0.0243744, normal
(0, 1, 0)), to the last bits of the fraction. The two controls straight
through the hull, and every segment with the model deleted (the world
alone, fraction 1), agree.

vcod: `props::bind_collision_surfs` binds a CoD2 xmodel's surfaces as it
does a CoD1 one's (the v20 loader keeps the stored bounds grown 0.001,
`crates/cod2/src/model.rs`), and `PlacedModel::clip` runs
`collision::clip_model_surfs` for `bulletTrace` and rounds
(`builtins::combat::bullet_hit`). `cod2_scriptmodel_ab::a_script_model_clips_surface_by_surface_like_retail`
replays the probe on ours: fractions within 2e-6, normals within 1e-4,
positions within 0.002. VERIFIED, vcod measurement: the same replay with
every triangle clipped at once fails it, from yaw 0's segment 2 on.

### 2.5 Hit locations

`G_LocationalTrace` scores a client on its DObj's per-bone boxes
(`cod2-xmodel-v20-format.md`), ranked by the priority map, as 1.1's does
(`cod11-combat.md` 3.1). INFERRED, the CoD1 structure; CoD2's
`SV_LocationalTrace` was not read. vcod poses the struck body as the
server's own `clientInfo_t` would (9.5: `ServerBody`, the legs and torso
lerp frames, the controls eased once per skeleton stamp) and traces
vcod-common's `bonetrace::bone_trace` on the rig the client's model and
attachments assemble.

### 2.6 Grenades and rockets fired

- `weapon_grenadelauncher_fire` (lnxded 0x8120552): forward times
  `projectileSpeed`, plus `projectileSpeedUp` up, `fire_grenade` with the
  weapon's `fuseTime`, then the thrower's velocity along the throw added.
  VERIFIED. `G_UseOffHand` (Mac 0x1c8192) fires the offhand the same way.
- `fire_grenade` (Mac 0x1c9796): a cooked grenade keeps its
  `grenadeTimeLeft` as the fuse; `eType` 4, `eFlags` 0x1000000 (bounce),
  `pos` `TR_GRAVITY` with the velocity truncated to whole units, `apos`
  `TR_LINEAR` spinning 720 +- 45 and 360 +- 45 a second, the launch pitch
  less 120. VERIFIED, rodata 0x3265c0, 0x3261f0, 0x326340. On lnxded
  (0x810e68e) the two spins are `flrand(-45, 45)` off `holdrand` (2.6.1),
  added to 720 and 360 on the stack, and the clip mask is 0x2802891.
  VERIFIED, the decompile and rodata 0x815ae68, 0x815ae6c.
- `Weapon_RocketLauncher_Fire` (lnxded 0x812061a): the forward pushed off
  by the spread at 16 units (two `G_random` draws, glibc's `rand()`, the
  spread's own pair at 0x811fa70), `fire_rocket` along it, the shooter
  pushed back 64. VERIFIED, the decompile.
- `fire_rocket` (lnxded 0x810e938) VERIFIED, the decompile:
  - the direction normalized again (`Vec3Normalize` 0x80a4424: the
    squared length, the length and its reciprocal each stored as floats);
  - `eType` 4, `eFlags` 0x400, clip mask 0x2802891, handler 8, `s.time`
    `level.time + 50`, `nextthink` `level.time + 30000`;
  - `pos` `TR_LINEAR` from the muzzle, `trTime` `level.time - 50`,
    `trDelta` the direction times `projectileSpeed`, each truncated to
    whole units;
  - `G_SetAngle` (0x811f426) at `vectoangles` of the direction: `apos`
    `TR_STATIONARY`, `trTime` 0, `trDelta` 0;
  - the first wobble's time (`ent+0x1a8`, a float of ms):
    `destabilizeDistance / projectileSpeed` times 1000 (rodata 0x815ae70);
  - the owner's `flags` 0x20000 copied (0x810eb54).
- `Scr_SetStableMissile` (lnxded 0x811225a) sets the receiver's `flags`
  (+0x174) bit 0x20000 when `Scr_GetInt(0)` is non-zero and clears it
  otherwise; a receiver whose `s.eType` is not 1 (a player) is the error
  `Type should be a player` (rodata 0x815b893). `ClientSpawn` (0x80f910e)
  stores 0x1000 in `flags` (0x80f9202), so each spawn clears the bit.
  VERIFIED, the disassembly. `fire_rocket` reads it once, so a rocket in
  flight keeps the bit its shooter had at the fire. INFERRED, the one
  read.
- `G_RunMissile` (lnxded 0x810e0ce): a trace that runs clear with a
  non-zero `trDelta` sets `groundEntityNum` 1023, then a missile whose
  weapon is `weapType` 2 (projectile) and whose `flags` lack 0x20000
  wobbles (0x810de4e). VERIFIED, the decompile. The wobble, VERIFIED, the
  disassembly:
  - nothing until `(int)wobble_ms + trTime < level.time`, the float
    truncated under the 0xc00 control word;
  - the direction is `trDelta` normalized; three `flrand(-1, 1)` in x, y,
    z order, each times `tan(destabilizationAngleMax)` (the angle times
    the double `M_PI / 180` at 0x815ae48, stored as a float, through
    `tan`, stored as a float), are added to it, and it is normalized;
  - `trDelta` that direction times `projectileSpeed`, not truncated;
    `trBase` the rocket's current origin (where this frame's move put
    it); `G_SetAngle` at its angles; `trTime` `level.time`;
  - the next wobble's time is `destabilizationBaseTime` times 1000
    (0x815ae50) after the first, else the last times
    `destabilizationTimeReductionRatio`; `flags` 0x10000 marks the first
    done.

  With panzerschreck_mp's keys (speed 2000, distance 1000, base 0.1,
  ratio 0.8, angle 10) the first wobble falls 550 ms after `trTime`, the
  next 150, 100, 100, 100 and 50 ms apart, then every frame. INFERRED, the
  arithmetic; VERIFIED by `hit-rocket-rand`'s fourteen (9.7).
- The rocket's contact (lnxded 0x810d512), VERIFIED, the decompile:
  - a struck entity with `takedamage` takes `damage` (`ent+0x19c`) along
    `trDelta`, the rocket the inflictor;
  - with `damage` non-zero the hit triggers between the current origin
    and the contact take it (`G_CheckHitTriggerDamage`, both the
    contact);
  - the ring takes `EV_ROCKET_EXPLODE_NOMARKS` (190) when the struck
    entity was a client `LogAccuracyHit` counts or the trace named a
    part, else `EV_ROCKET_EXPLODE` (189), the parm the normal's byte;
  - `eType` 0, `eFlags` toggled 2 then or-ed 0x20 (0x422 from 0x400);
  - the contact snapped toward `trBase` (`SnapVectorTowards` 0x811f9ca:
    floor where `trBase` is at or below, else ceil), `G_SetOrigin`
    there (`trTime` 0), and `G_RadiusDamage` from it with the struck
    entity as its seventh argument, `&g_entities[trace.entityNum]`, the
    pointer the impact damage went to.
- `G_RadiusDamage` (0x81022a0) skips the entity its seventh argument
  names before any other test, so a body or entity a rocket strikes takes
  the impact's damage and none of the blast. `G_ExplodeMissile` passes
  the missile itself. VERIFIED, the decompile; `hit-rocket-body` (9.7).

#### 2.6.1 `holdrand`

- CoD2 1.3's game draws from two generators. glibc's `rand()` (9.6), and
  q_shared's `holdrand` (`DAT_0817e338`, 0x89abcdef in `.data` before any
  seed): `Rand_Init` (0x80aaa76) stores the seed; `flrand(min, max)` (0x80aaa84) steps `holdrand * 0x343fd +
  0x269ec3` and returns `(max - min) * (holdrand >> 17) / 32768 + min`
  (rodata 0x814d268 32768); `irand` (0x80aaada) steps alike. VERIFIED,
  the disassembly.
- `G_InitGame` (0x8109096) calls `srand(seed)` and `Rand_Init(seed)` with
  the one seed, `Sys_MillisecondsRaw` (9.6). VERIFIED, the Mac decompile
  (0x1addca) and lnxded's call at 0x8109129.
- `flrand` and `irand` draws in the game: the rocket's wobble, the
  grenade's tumble, the script's four builtins, and the server's effects
  code (0x8123854..0x8136d84), which also calls `Rand_Init` at 0x812af2d
  and 0x8136f6a. VERIFIED, the call sites. What runs that effects code
  on a dedicated server was not traced. In `hit-rocket` the rocket's
  thirty draws are the first since `G_InitGame`. VERIFIED (9.7).
- The script's builtins (0x8113ca4..0x8113e14), VERIFIED, the
  disassembly:
  - `randomInt(n)`: `irand(0, n)`; `n` under 1 prints `RandomInt parm:
    %d` and is the error `RandomInt parm must be positive integer.`;
  - `randomFloat(f)`: `flrand(0, f)`, no test;
  - `randomIntRange(lo, hi)`: `irand(lo, hi)`; `hi` not above `lo` is
    the error `RandomIntRange range must be positive integer.`;
  - `randomFloatRange(lo, hi)`: `flrand(lo, hi)`; `lo` at or above `hi`
    is the error `Scr_RandomFloatRange range must be positive float.`
  So a script's draws and a rocket's wobble take turns on the one
  `holdrand`: 9.6's "scripts' own generator" at 0x817e338 is this one.
- So the bullet spread, the gun spring and the melee's damage roll draw
  from `rand()`; a rocket's wobble does not. VERIFIED, the call sites.
- A thrower who leaves: `fire_grenade` stores the thrower into
  `r.ownerNum` (`+0x150`) and `+0x18c` (lnxded 0x810e745, 0x810e751).
  `ClientDisconnect` (0x80f94ce) frees the client's entity through
  `G_FreeEntity` (call at 0x80f95f0), whose sweep (0x811eb3e, called at
  0x811eebf) walks every entity in use and stores 0 into `+0x18c` where
  it holds the freed entity (0x811eb86..0x811eb97) and 0x3ff into
  `+0x150` where it holds its number (0x811eba1..0x811ebb2). VERIFIED
  (the instructions). INFERRED: `+0x18c` is Q3's `parent`, as 1.1d's
  `+0x198` (cod11-combat.md 13.7), so the next client into the slot is
  never the grenade's attacker. vcod clears `Missile::owner` in
  `Cod2Level::disconnect`. Whether `G_ExplodeMissile` then walks the
  splash with no attacker is not read here; vcod walks none.

### 2.7 The melee

- `FireWeaponMelee` (lnxded 0x8120a70): nothing while `ps.eFlags` holds
  0x300 and `ent+0x162` is set; else `Weapon_Melee` from
  `G_GetPlayerViewOrigin` along `G_GetPlayerViewDirection` (0x80f8af8:
  `AngleVectors` of `ps.viewangles`, not the shot's angles) with the
  dvars `player_meleeRange` 64, `player_meleeWidth` 10 and
  `player_meleeHeight` 10 (each 0..1000, registered at 0x81084a4).
  VERIFIED, the decompile.
- `Melee_Trace` (0x811f6b0): five traces when the width or the height is
  above 0, else one. Trace `i` runs from the eye to `eye + forward *
  range + right * width * x_i + up * height * y_i` (three `VectorMA`s),
  with `traceOffsets` (0x815ed20) (0, 0), (1, 1), (1, -1), (-1, 1),
  (-1, -1), as `G_LocationalTrace` under mask 0x2802831 passing the
  swinger, with `bulletPriorityMap`. The first trace's leg goes to
  `G_CheckHitTriggerDamage` with `meleeDamage` and `MOD_MELEE` (7). The
  first trace that ends short of 1 on a surface without `SURF_NOIMPACT`
  (0x10) is the contact; none is a miss. VERIFIED, the decompile.
- `Weapon_Melee` (0x811f844) on a contact: a temp entity at the contact,
  `EV_MELEE_HIT` (173) on a client, `EV_MELEE_MISS` (174) on anything
  else (the world too), `otherEntityNum` the struck entity, the parm the
  normal's byte, `weapon` the swinger's. An entity other than the world
  with `takedamage` takes `G_Damage(meleeDamage + rand() % 5)`, the
  swinger attacker and inflictor, along the view's forward, `dflags` 0,
  `MOD_MELEE`, the trace's hit location. VERIFIED, the decompile. The
  roll is drawn only for such a target. INFERRED, the branch order.
- The swing's reach from the eye is 64 along the view, and a body whose
  hit boxes the centre trace passes by can still be met by a corner
  trace 10 units across and up at that range. INFERRED, the geometry.

## 3. `G_Damage` on a client

Mac 0x1c4272. VERIFIED:

- A client takes it only with `takedamage`, connected, and not in the two
  intermission states.
- The multiplier is the inflictor's (else the attacker's) weapon's `loc*`
  field for its hit location when that weapon is a bullet weapon, else
  `g_fHitLocDamageMult`, which `G_ParseHitLocDmgTable` (Mac 0x1c3c7e)
  reads from `info/mp_lochit_dmgtable`, an info string behind
  `LOCDMGTABLE`.
- Stock table: 1 none; 1.5 helmet, head and neck; 0.9 torso upper; 0.8
  torso lower; 0.6/0.5/0.4 down the limbs; 0 the gun. VERIFIED, the
  asset.
- `(int)(mult * damage)` above 0 goes to `Scr_PlayerDamage` (Mac
  0x19d312) with ten arguments, `timeOffset` the tenth.

## 4. `finishPlayerDamage`

Mac 0x1c2e32 (lnxded 0x80fb170). Each bullet carries its own label:

- Ten arguments. A damage under 1 does nothing. The inflictor argument,
  when an entity, is read as the attacker (`Scr_GetEntity(1)`), as in 1.1. INFERRED, the decompile's flow, no address range.
- Knockback, unless the entity's flag 8 or `dflags` 4: 0.02 of the damage
  prone, 0.15 crouched, 0.3 standing, truncated, at most 60, times
  `g_knockback` (1000) over 250 along the direction. A `pm_time` of twice
  it clamped to 50..200 with `pm_flags` 0x400 when none runs. Rodata
  0x326568, 0x32631c, 0x3262ac, 0x32656c. VERIFIED, the constants; the
  conditions on them are INFERRED, no address range.
- A bullet weapon raises 182/183 at the point for every client but the
  victim (`r.clientMask` with the victim's bit) and 185/186 for the victim
  alone (`clientNum` the victim, every other bit set), both `surfType` 7,
  `otherEntityNum` the attacker. INFERRED, the decompile's flow, no address
  range.
- `damageTimer` (ps+0x90) grows `damage * player_dmgtimer_timePerPoint`
  (100), at most `player_dmgtimer_maxTime` (750). `damageDuration`
  (+0x94) takes it. `flinchYaw` (+0x98) is the direction's yaw less the
  view's (9.2 has lnxded's arithmetic). INFERRED, no address range.
- The health drops and `damage` is notified with the damage and the
  attacker. At 0 or below (clamped at -999) the die handler runs with
  `psOffsetTime`. `stats[0]` takes the health. INFERRED, the decompile's flow, no address
  range.
- The order: the velocity and `pm_time` (0x80fb518), the two events, the
  blood and flinch, the health, `damage`, then the die handler. The means
  of death only reaches the callbacks, so a bullet, a melee blow and a
  grenade push alike. VERIFIED, the instructions.
- So the killed callback finds the push in `ps.velocity`, uncapped. No
  CoD2 script method reads it but `clonePlayer`, whose cap lands on the
  clone alone (6.2). vcod keeps a copy of the velocity for the scripts
  (`BlastBody::velocity`): the call pushes it at once, the playerstate
  takes its push when the thread returns.

## 5. `player_die`

Mac 0x1c4a7c (lnxded 0x810175a). VERIFIED, the stores and calls:

- Returns for a client already dead (`pm_type` above 1).
- `death` is notified with the attacker (an MG's gunner for a turret).
- A grenade still in hand drops from 40 up at `160 * (crandom, crandom,
  random)` on the fuse left.
- `pm_type` becomes 6 (7 linked), then `BG_AnimScriptEvent(ps,
  ANIM_ET_DEATH, 0, 1)` (Mac 0x18729a) draws `rand() % count` among the
  first matching `DEATH` clause's lines and returns the anim's duration
  (the line's own or the clip's length) plus 50. That is
  `deathAnimDuration`. INFERRED from 1.1's `BG_PlayAnim` for
  `BG_ExecuteCommand`.
- `Scr_PlayerKilled` (lnxded 0x8118492) with `timeOffset` and
  `deathAnimDuration` after the seven 1.1 arguments.
- `takedamage` stays on, contents 0x4000000, `stats[1]` the yaw toward
  the attacker (or the inflictor; the client's own when neither), the
  box's top 30, `health` 0, die handler 11.
- So he stops nobody from the next cmd on, the same frame's included: a
  player's tracemask is 0x2810011 (`ClientThink_real`, lnxded 0x80f5d2e).
  Live (`combat/hit-through`), a shooter pressed against his target kills
  him on cmd 9611, and cmds 9623 and 9635, still ahead of the frame at
  9650, carry him forward at 15 a second. VERIFIED, the capture.

`ClientEndFrame` (Mac 0x1a47a8) gives a client the script made `dead`
(`sessionState` 1) `pm_type` 6 or 7, and a playing one 0 or 1, every
frame, and marks the dead one `SVF_NOCLIENT`. VERIFIED, the stores.

vcod draws the death anim off the `DEATH` clause the playerstate's anim
conditions select (`MOVETYPE` and `STRAFING` included) and runs the event
on the playerstate (cod2-player-anims.md 9, 10).

## 6. `cloneplayer` and `obituary`

- `PlayerCmd_ClonePlayer` (Mac 0x1c3574). VERIFIED, the stores: a player
  clone entity (`G_SpawnPlayerClone`) with `eType` 2, `clientNum` the
  player, `eFlags` the playerstate's with bit 2 cleared and 0xa0000
  (`EF_DEAD` and the fresh-corpse bit), the player's origin and angles,
  `pos` `TR_GRAVITY` at the velocity clamped by
  `g_clonePlayerMaxVelocity`, `legsAnim` and `torsoAnim` the player's,
  the DObj's anim tree cloned, contents 0x4002000, a think at
  `deathAnimDuration`. vcod lets the corpse fall in the body queue (6.2).
- `GScr_Obituary` (Mac 0x1980cc). VERIFIED, the stores: temp entity 198 at
  the origin, broadcast (`svFlags` 8), `otherEntityNum` the victim,
  `attackerEntityNum` an entity attacker or 1022, `eventParm` the weapon's
  index, or `0x80 | mod` for `MOD_MELEE`, `MOD_HEAD_SHOT`, `MOD_CRUSH`,
  `MOD_FALLING` and `MOD_SUICIDE` (7, 8, 9, 11, 12).

### 6.1 The obituary on the client

`CG_EntityEvent` (Mac 0x1e4650) case 198. VERIFIED, the reads:

- Victim `otherEntityNum`, attacker `attackerEntityNum`, parm `eventParm`.
- A parm with bit 7 picks the icon by `parm & 0x7f`: 7 `killiconmelee`, 8
  `killiconheadshot`, 9 `killiconcrush`, 11 `killiconfalling`, 12
  `killiconsuicide`, anything else `killicondied`.
- Without bit 7 the parm is a weapon index and the icon is the weapon's
  `killIcon` (`killicondied` when empty), wide by `wideKillIcon`, flipped
  by `flipKillIcon`.
- A victim past 63 is an error. A victim or attacker under 64 whose
  client info is not valid draws nothing. An attacker of 64 or more is
  none.
- Unless attacker and victim are the same, a kill by the local client
  centre prints `CGAME_YOUKILLED` ("You killed &&1") with the victim's
  name, and a death of the local client `CGAME_YOUWEREKILLED` ("Killed by
  &&1") with the attacker's, each with `^1&&2^7 ` and `CGAME_TEAMMATE`
  ahead of the name on a teammate (`CG_PriorityCenterPrint`).
- Then `CL_DeathMessagePrint` writes the kill line: attacker name, icon,
  victim name, each name in its team's colour.

Both prints are skipped while `cg+0x2cd14` is set. INFERRED, what that
flag is.

Live retail `cod2_lnxded` with a probe sending `kill`: the obituary's parm
was `0x8c` and its attacker the victim, which draws `killiconsuicide`,
the victim's name and no centre print. VERIFIED. vcod-server sends the
same on its `kill` (cod2-protocol.md 3.4.1). vcod's CoD2 HUD
(`cod2_hud::obituary`) draws the kill line in CoD2's game message window,
the icon mirrored by `flipKillIcon`, and the centre print where CoD2 puts
it (cod2-hud.md 14, 15).

### 6.2 The corpse's own fall

- `PlayerCmd_ClonePlayer` (Mac 0x1c3574) gives the clone `pos`
  `TR_GRAVITY` (5) at `level.time` from the player's origin at its
  velocity. The velocity's x and y are capped above (not below) at
  `g_clonePlayerMaxVelocity` (default 80, `Dvar_RegisterFloat`).
  `clipmask` 0x10001, contents 0x4002000, a think at `level.time +
  deathAnimDuration` (its one argument), handler 12. VERIFIED, the stores.
- Its box is the player's `r.mins` and `r.maxs`, copied in the killed
  callback, which `player_die` runs before it lowers the top to 30: 70, 50
  or 30 by the stance he died in. VERIFIED, the stores. Live
  (`bodies/toujane-bodies.txt`), thrown under a slab 56 off the floor a
  standing man's corpse stops at its edge and a crouched one's passes;
  under one at 40 the crouched one's stops and a prone one's passes.
  VERIFIED, the capture.
- Its velocity holds the push of the blow that killed him (4). Live (the
  same capture), one blow of 5000 on a standing man: along (-1, 0, 0.2) the
  clone is 11.767 off and 1.353 up a frame after its first and lands 26.676
  off; a brush model 41 ahead stops it at 18.875; along (1, 0, 0.2) the cap
  leaves 4 a frame and it lands 9.068 off; along (0, -1, 0.2) it goes
  uncapped again; with `dflags` 4 it stays. A bullet, a melee blow and a
  grenade's splash do not differ. A level push, (-1, 0, 0), moves the clone
  of a man on the floor nowhere: its first fall frame meets the floor at
  once and zeroes the velocity. So only a rising blow, or one on a man in
  the air, throws a corpse. VERIFIED, the capture.
- `clonePlayer` (lnxded 0x80fcc76) reads `ps.origin` (+0x14) and
  `ps.velocity` (+0x20) whenever it is called. VERIFIED, the reads. So a
  callback that waits first throws the clone just as far. Stock `tdm`'s waits:
  its `Callback_PlayerKilled` runs `checkScoreLimit`, whose first line is
  `waittillframeend`, ahead of its `clonePlayer`; `ctf`'s has no such line.
  VERIFIED, the scripts. Live (the same capture), with a frame's wait there the
  man thrown under the slab at 56 and the one on the floor are cloned where the
  playerstate has them, with the push. VERIFIED, the capture.
- A clone made after the dead man's own end frame never slides. That frame puts
  the death anim on his tree at node time 1, since he has no fresh bit
  (`BG_RunLerpFrameRate`, 0x80d9d00), and the clone's copy of tree and
  `clientInfo_t` holds it already, so its own update starts nothing. VERIFIED,
  the decompile. Live, of 14 men shot on the floor the 7 cloned at once slide
  and the 7 cloned a frame late lie still. VERIFIED, a run of the same probe.
- `PlayerCmd_ClonePlayer` (lnxded 0x80fcc76) gives the corpse a `0x4c8`
  byte slot at 0x884e7b8: the anim tree cloned from the player's
  (`XAnimCloneAnimTree` 0x80c2c18), the player's `clientInfo_t` copied
  whole (0x4b8 bytes from 0x87035bc), a falling flag at +0x4c4 set to 1.
  VERIFIED, the stores.
- `G_RunCorpse` (Mac 0x1b0882, lnxded 0x8107dbc) runs `G_RunCorpseMove`
  (Mac 0x1b00ae, lnxded 0x8107846), then the DObj and lerp-frame update
  (lnxded 0x8107d30: `BG_UpdatePlayerDObj` and 0x80dbdbc on the corpse's
  own `clientInfo_t`), then the think. VERIFIED, the calls.
- The move first takes `XAnimCalcDelta(tree, 0, rot, trans, 1)`
  (0x80c1504 through 0x80c07cc): each node's goal weights (tree byte 7
  set), a leaf's `XAnimCalcRelDeltaParts` (0x80bde02) from its old node
  time (+0x10) to its time (+0xc). VERIFIED, the calls and reads.
- The leaf samples its delta part at each time (0x80bdc5a: the last key
  at time 1, else the keys around `time * numframes` lerped, the rotation
  as two shorts), takes the translation's difference, adds a looping
  clip's whole travel when it wrapped, and turns it by the inverse of the
  yaw at the new time (0x80bdd54, `2 / (z^2 + w^2)` off rodata
  0x815001c). VERIFIED, the decompile.
- `G_RunFrame` (0x810a13a) eases every DObj's weights and sets each old
  node time to its time (0x80bf112 from 0x80920d0) before the script
  threads, then steps each time from its old time by `0.001 *
  level.frametime * rate * frequency`, each product stored (0x80beb06
  from 0x8109f14), before the entity pass. VERIFIED, the calls and stores.
- So the corpse's delta is the frame's own step. The death anim starts at
  0 in the corpse's first anim update, after its first move, so a resting
  corpse moves from its second frame on. INFERRED from the order and the
  kill runs' first slide 50 ms after the corpse's first snapshot.
- While the falling flag is clear and the delta's squared length is above
  1, the move sweeps the capsule from `r.currentOrigin` to `pos.trBase`
  plus `delta.x` along `AngleVectors(r.currentAngles)`'s forward and
  `delta.y` along its right negated, both normalized (`Vec3Normalize`
  0x80a4424 stores the length). `r.currentOrigin` takes `Vec3Lerp` to the
  stop. A clear sweep rests it there (`TR_INTERPOLATE`, `trBase` the end,
  no delta). When a sweep a unit lower meets nothing (0x810a57e) it sets
  the falling flag and drops under `TR_GRAVITY` with the delta's move as
  its velocity. A blocked sweep leaves `pos` alone. VERIFIED, the
  decompile.
- Live, the tdm corpse slides 2.3 units a frame for three frames 50 ms
  after it rests, and 3.8 a frame back for three more 550 ms later, its
  angles fixed. VERIFIED, the fixture.
- A falling corpse sweeps the box from `r.currentOrigin` to the
  trajectory's point under the clipmask and lerps to the stop by the raw
  fraction, which then reads 0 for `startsolid` (+0x23, 0x8107a5c). A stop
  whose origin is in `CONTENTS_NODROP` frees the corpse. A sweep `allsolid`
  (+0x22) is taken again from 64 over the origin (rodata 0x815a534) down to it,
  with player clip (0x10000) out of the mask, and the origin goes to that one's
  stop unless it is `allsolid` too (0x8107c4d..0x8107d08). Then the velocity is
  zeroed, and a stop on a face with a positive z normal, or one still
  `allsolid`, rests it and clears the flag (0x810758e): `TR_INTERPOLATE` at the
  stop, `groundEntityNum` the struck entity, the angles turned onto the face
  (forward projected onto it, `AxisToAngles`) unless `allsolid`. Any other moves
  it out a unit along the normal and drops it again from there. VERIFIED, the
  stores; the bytes are cod2-movement.md's `trace_t`.
- Live (`bodies/toujane-bodies.txt`), a man sunk into the floor by `setOrigin`
  in the frame he dies: his corpse stands on the floor from 20 and from 40
  under it, 90 under it stays there. With a brush model of player clip alone
  put into him the second sweep is clear, so the corpse stays where it is.
  With that model half a unit into his head in the air he only starts in solid
  a frame later, and falls out of it. VERIFIED, the capture. A man who dies on a
  mantle is inside the wall he climbs, so his corpse comes up onto it: one set
  at (1257.49, 1793.37, 50.99), where a bot died so, lands at z 97.685. VERIFIED,
  a run of the same probe.
- In that model on the floor the corpse rests in the next frame, since
  `SV_Trace` (0x809d884) clips no entity once the world has stopped the sweep
  at 0. VERIFIED, gdb at 0x8107a45. vcod's trace goes on to the model, so there
  the corpse falls again on the spot each frame.
- `BodyEnd` (Mac 0x1c14d4): `eFlags` 0x80000 off, contents 0x4000000.
  VERIFIED.

vcod: `game::cod2_corpse` (`launch`, `run`, `Cod2Level::run_corpses`,
after the missiles) moves the body through `game::corpse::step`, the frame
CoD2 and CoD4 share. `BodyMove::anim` keeps the death anim's node time,
and `vcod_common::rootdelta::rel_delta` with `vcod_cod2::rootdelta`'s
`step_time` is `XAnimCalcDelta` over the one leaf with a goal weight. The root track's yaw keys keep the
loader's shorts (`xanim::Track::rot_raw`, each key's sign turned to its
predecessor's as `XAnimLoadFile` 0x80c3f8a turns it). `BodyEnd`'s fresh
bit is the body queue's own think at `deathAnimDuration`
(`BodyQueue::push_raw`'s `fresh`, cod2-player-anims.md 10). `kill` draws
the death anim as `player_die` does, so its `cloneplayer` gets the
duration. The kill runs' corpses match retail's bit for bit
(cod2-protocol.md 15.7). VERIFIED, the gate. Open: a tree
blending two weighted leaves (a corpse has only one with a goal weight).
Tests `a_corpse_falls_and_rests` (`game::cod2_gaps`) and the gate
`game::cod2_bodies_ab`.

#### 6.2.1 The script traces over a corpse

- `bodies/toujane-corpse-trace.txt` (2027-01-02): a test client dies standing in
  the open on mp_toujane, and the script traces down and across him.
  `bulletTrace` stops on the clone and names it, with and without
  `hitCharacters`, and `bulletTracePassed` answers 0: from the killed callback
  that made it up to the script pass of the frame in which `deathAnimDuration`
  runs out. From the next frame on both pass it. `sightTracePassed` passes it
  always. A trace whose last argument is the clone passes it. VERIFIED (the
  capture).
- That is the masks: the clone's 0x4002000 shares 0x2000 with 0x2802831 and with
  0x802831 (0x8113874), nothing with `sightTracePassed`'s 0x2801803, and
  `BodyEnd` leaves 0x4000000. VERIFIED (the instructions).
- The clone is a capsule 15 wide and 70 high, the living man's numbers to the
  last digit, surface `default`. 16 off its middle a trace misses. VERIFIED
  (the capture).
- `CanDamage`'s probes run the same `G_LocationalTracePassed` (0x81020db,
  0x8102276) under 0x802891, which holds 0x2000 too. So a fresh corpse covers
  what lies behind it from a blast. INFERRED (no live blast over one).
- Inside the killed callback the dying man still stops a `hitCharacters` trace
  and `sightTracePassed`, over his own clone too, and no more once `suicide()`
  returns. VERIFIED (the capture, its `dying` and `cloned` rows). `player_die`
  stores the contents (0x8101a45), the top of 30 (0x8101ab3) and the relink
  (0x8101ac4) behind the callback and the follower walk. VERIFIED (the
  instructions). The other games are alike (cod11-combat.md 5.1.3).
- vcod: `builtins::cod2::corpse_hit` over `BodyQueue::fresh_corpses`, which
  CoD4's script traces read too.

### 6.3 The dropped weapon

- The stock killed callbacks call `_weapons::dropWeapon` and
  `dropOffhand`: `dropItem` of the weapon in hand when its slot has
  rounds, and of the offhand when it has any. VERIFIED, `dm.gsc` 318-319,
  `_weapons.gsc` 396-433.
- `PlayerCmd_dropItem` (Mac 0x1c053c): a weapon name goes to
  `Drop_Weapon` with the second argument as a tag (default a script
  constant); anything else to `G_FindItem` and `Drop_Item`. VERIFIED.
- `Drop_Weapon` (Mac 0x1b165e). VERIFIED, the stores:
  - a weapon not held is taken and nothing drops; a `clipOnly` one with an
    empty clip likewise;
  - else the item takes the reserve and the clip (0 read as -1, both 0
    clears contents 0x200000), the weapon is taken, and from a tag the
    item starts at the tag swept from the box's centre.
- `Drop_Weapon`'s tag arm (lnxded 0x81064de): `G_DObjGetWorldTagMatrix`
  (0x811e542) poses the player (`G_DObjCalcPose` under the skeleton stamp,
  `G_PlayerController` 0x80f729a easing the controls off the
  `clientInfo_t`) and turns the tag by `AnglesToAxis(r.currentAngles)`
  onto `r.currentOrigin` (`MatrixTransformVector43`). A capsule of the
  item's box goes from `0.5 * (mins + maxs) + r.currentOrigin` to the tag
  under the item's clipmask (0x491 for none, 0x810847a), passing the
  player. `pos.trBase` and `r.currentOrigin` take `Vec3Lerp` to the stop,
  `pos.trTime` the level's. VERIFIED, the calls and stores.
- Its angles are the player's `r.currentAngles`: `AxisToAngles` of the tag
  and the 90 of roll (rodata 0x815a3e4) land in a local that
  `G_SetAngle(item, player+0x144)` never reads. VERIFIED, the decompile.
  Live, the tdm kill run's two items fly at (0, -144.30542, 0), the dying
  view's yaw. VERIFIED, the fixture.
- The spin is `(50 c3, 40 c2, 60 c1)` degrees a second, `TR_LINEAR` from
  the level's time, `c1`..`c3` three `crandom()` draws in that order
  (rodata 0x815a3e8 60, 0x815a3ec 40, 0x815a3f0 50). VERIFIED, the calls
  and stores.
- `G_RunItem` (lnxded 0x8107de6). VERIFIED, the decompile:
  - with no ground, or on an entity whose `pos.trType` is not 0, an item not
    falling already turns to `trType` 5 from `r.currentOrigin` at
    `level.time`, no velocity (0x8107df2..0x8107e6a), unless `spawnflags & 1`
    (+0x170) hangs it. So one on a mover under way falls and lands again
    each frame, and falls for good when the mover is no longer under it
    (cod2-movement.md 23). A client's entity and a linked one always have a
    `trType`, and a drop in flight has ground 0, client 0's number. The use
    key's swap gives the drop the `spawnflags` and the ground of the item it
    was swapped for (`Pickup_Weapon`, 0x810561d..0x8105632), so it hangs or
    lies as that one did;
  - reads the arc 50 ms ahead (a unit lower when that is under 0.1
    squared from `r.currentOrigin`, rodata 0x815a538) and sweeps to it;
  - on a stop: `Vec3Lerp` to it, then a second sweep along a face met
    under 0.01 of the way whose normal's z is under 0.5 (rodata 0x815a53c,
    0x815a540) unless the first started in solid (`cmp BYTE PTR
    [ebp-0x25]`, 0x8107f7e, the `trace_t` at `ebp-0x48`: +0x23,
    `startsolid`, cod2-movement.md 3), then `TR_LINEAR_STOP` from `r.currentOrigin` at 20 times
    the move over 50 ms;
  - a stop under 0.01 of the way on a face whose normal climbs rests the
    item (`G_SetOrigin`, the angles turned onto the face with the weapon's
    90 of roll, 0x810773a, the ground entity); otherwise, or in
    `CONTENTS_NODROP`, it frees it.
- A flying item is linked on each frame (`SV_LinkEntity` 0x809c63a, called at
  0x810812b), as on 1.1. But none deleted in the air comes back on the wire:
  `Scr_Delete` (0x8111ea2) calls `G_FreeEntity` itself (0x8111f0a), which
  unlinks the item (0x809c596, called at 0x811ee88) and clears its whole
  record, touch and use included (`memset` of 0x230 bytes, 0x811ef1c). CoD1
  frees it 100 ms later (cod11-gsc-object-model.md 14). VERIFIED (the
  instructions).
- vcod: `game::item::run_ahead`, the step CoD2 and CoD4 share. CoD2
  stores the lerp's end, the slide's `1 - dot` and the move before the
  times 20; 1.7 keeps them on the stack (cod4-combat.md 6.1).
- Live, the tdm items fly from 21200, stop at 21500 (`trType` 3,
  `trDuration` 50) and rest at 21550. VERIFIED, the fixture.
- `Drop_Item` (Mac 0x1b1128). VERIFIED: `eType` 3, the item index in
  `index`, a weapon's box (-1, -1, -1)..(1, 1, 1), contents 0x407c0108,
  owner the dropper. It launches from the player's origin raised half its
  box's height, along its yaw at `g_dropForwardSpeed` (10) and up at
  `g_dropUpSpeedBase + crandom() * g_dropUpSpeedRand` (10, 5),
  `TR_GRAVITY`, a think at +1000. It is kept in the drop ring (6.3.1).
- On `cod2_lnxded` the launch is 0x81063d4: from `r.currentOrigin` raised
  `0.5 * (r.maxs[2] - r.mins[2])` (0x815a3d8), 25 for a crouched man and 15
  for a prone one (7.1), at the speeds above. VERIFIED (the decompile).
- `crandom` is `2 * rand() / 2^31 - 1` (Mac 0x2cf1a). VERIFIED.
- `Touch_Item` (Mac 0x1b1bea) is 1.1's (`cod11-items.md` 7) on CoD2's item
  rows (a weapon's row is its index). VERIFIED:
  - a weapon not held that needs a slot is taken only by the use key
    (`touched` 0), which drops the weapon in hand where the item lay
    (`Drop_Weapon` with no tag) and selects the new one (`a <index>`,
    `G_SelectWeaponIndex`); held, it gives rounds;
  - the event on the player is 0x90 (`EV_ITEM_PICKUP`) with a weapon
    given, 0x91 (`EV_AMMO_PICKUP`) with only rounds.
- `BG_CanItemBeGrabbed` (0x80df39e, Mac 0x6a3ca) on a weapon. VERIFIED (the
  instructions, `toujane-takes.txt`):
  - held, or one that needs no slot (`BG_DoesWeaponNeedSlot` 0x80ebfb6: the
    class `item`, or an `offhandClass`): touched or used alike, as long as
    `BG_GetMaxPickupableAmmo` (0x80ec514) has room (0x80df481..0x80df4c1);
  - any other: by the use key alone, and with room too (0x80df4cf..0x80df4ee),
    so a gun whose `ammoName` a held one has full stays.
  1.1d (0x2c561..0x2c584), 1.5b (0x1b745..0x1b79a) and UO (0x1fd31..0x1fd86) ask
  for room only of a held weapon and give any other by the use key; 1.7's is
  another rule (0x8052ecc, cod4-gsc.md 9.1). VERIFIED (the instructions).
- `Pickup_Weapon` (0x8105072) gives a weapon that needs no slot past the whole swap
  (0x8105350..0x8105371): no gun goes, no `a`. `G_GivePlayerWeapon` picks the
  offhand (`C <index>`) before the rounds are in. VERIFIED (the instructions, the
  capture).
- The four nations' frags share a cap of 3 (`WEAPON_FRAGGRENADE`), the smokes one
  of 1: a man full of his own leaves the enemy's. VERIFIED (the files, the
  capture). The use key takes no grenade at all: the hint walk passes over them
  (cod2-gsc-diff.md 5.4). VERIFIED (the capture: room for two, `cursorHint` 0).
- Capture `toujane-takes.txt` (`probe_takes.gsc`, `move_probe --script uses`): a
  still client with an enfield and a thompson, one item a step. At its feet: a
  frag it has not (taken), the same again (a round), again (full, stays), a
  German one (the cap, stays), an mp40 (stays), a thompson (rounds). 60 ahead,
  the use key tapped: the German frag full and with room (both stay), a gun with
  the enfield's rounds full (stays) and with room (swapped).
- A weapon walked over with a slot free (`touched` 1) is given with no
  `a`: only the use key's swap selects the new weapon (`Touch_Item`'s
  `param_3 == 0` arm before `G_SelectWeaponIndex`). VERIFIED, the branch.
- `BG_TakePlayerWeapon` (Mac 0x7bec4) clears `ps.weapon` when it takes the
  weapon in hand; 1.1's leaves it for pmove. VERIFIED, the store at its
  end. So the swap's snapshot carries `weapon` 0.
- The cgame's `a <index>` (`CG_ServerCommand` case 0x61, Mac 0x1e2ea4) is
  `CG_SelectWeaponIndex` (Mac 0x1d7ef6): `cg_weaponSelect` becomes the
  index, and the sight toggle drops unless it is the old weapon's
  `altWeapon`. VERIFIED. The next cmd's weapon byte names the new weapon,
  and `PM_Weapon` on an empty hand starts the change (`weaponstate` 2 for
  no time) and raises it. INFERRED. Trap: a client that ignores the `a`
  keeps asking for the dropped weapon and the hand stays empty until a
  manual switch.
- Capture `crates/cod2/tests/fixtures/pickup/carentan-swap.txt` (retail
  1.3, `probe_pickup.gsc`: a kar98k (4) in hand and a thompson (5) given
  by two `giveWeapon`s, an mp40 (6) spawned 30 ahead at eye height,
  `+activate` tapped). VERIFIED, the capture:
  - before the press: `weapons[0]` 0x30, `weaponslots[0]` 0x50400 (slot 1
    the kar98k, slot 2 the thompson), the kar98k 5 + 55 rounds;
  - the press's snapshot: server command `a 6`, `EV_ITEM_PICKUP` (0x90)
    with parm 6, `weapon` 0, `weapons[0]` 0x60, `weaponslots[0]` 0x50600
    (the mp40 in slot 1), the kar98k's rounds 0 and the mp40's 32 in the
    clip, a new item entity of `index` 4 at the mp40's spot;
  - the next snapshot, on cmds that name 6: `weapon` 6, `weaponstate` 1
    (raising), `weapAnim` 10 (raise, under the toggle), ready 300 ms on;
  - the mp40's reserve (72) is a draw between its `dropAmmoMin` 96 and
    `dropAmmoMax` 128 less the clip.
- `PlayerCmd_giveWeapon` (Mac 0x1c2438): a weapon that needs a slot
  (`BG_DoesWeaponNeedSlot`: not type 9, no `offhandClass`) takes the first
  empty of the two (`BG_GetEmptySlotForWeapon`, ps+0x555 then +0x556; a
  script error with both full), then `Add_Ammo` of `startAmmo` less the
  reserve held, filling the clip first when the weapon was not held.
  VERIFIED, the calls and the capture's 5 + 55 on a kar98k of `startAmmo`
  60. Every stock rifle, smg and pistol reads `weaponSlot primary`, so
  1.1's slot-by-class would put two given primaries both in slot 1.
  VERIFIED, the stock files.

vcod:

- `builtins::cod2::drop_item` runs 1.1's `dropItem`. `item::launch` names
  CoD2's row off the level's weapon list (`weapon_<name>`, INFERRED) and
  `cod2_items::launch_off` launches it, its climb off the game's `rand()`
  (`cod2_items::crandom`).
- A thrown drop waits in `Cod2HostState::tag_drops` until
  `Cod2Level::place_drops` (each frame's start and after its threads)
  poses the dropper, controls eased toward the frame its last end frame
  read, and moves it to the tag (`world_tag`). `cod2_items::spin` draws
  its spin and `cod2_items::run_flight` is CoD2's `G_RunItem`.
- The wire gate replays retail's draws, read off the items in flight
  (`Cod2HostState::drop_pins`). The kill runs' items fly, spin and rest as
  retail's except their start, whose pose is 0.01 off on the tdm run and
  two ulps of x off on the sd run (cod2-protocol.md 15.7). VERIFIED, the
  gate.
- The touch is the shared touch pass. The use key and the item's cursor
  hint (`weapon + 4`, no string) are the one use list of cod2-gsc-diff.md
  5.4 (`game::cod2_use`).
- `item::write_back` empties a CoD2 hand whose weapon was taken,
  `builtins::cod2::give_weapon` takes CoD2's slots and `Add_Ammo`, and the
  client's `Cod2Session` selects on `a`.
- Gate `retail_use_key_swap_replays_on_the_cod2_server`
  (`game::cod2_pickup_ab`) replays the capture: `weapon`, `weaponstate`,
  `weapAnim`, `weapons`, `weaponslots`, the events, the commands and the
  kar98k's spot match each snapshot. Test
  `a_dead_players_weapon_drops_and_is_swapped_up` (`game::cod2_gaps`).
- `item::hold_drop` keeps a drop in the ring of 6.3.1
  (`ItemRules::drop_ring_farthest` and `drop_ring_free_now`). Test
  `a_full_cod2_ring_frees_the_drop_farthest_from_the_players_at_once`
  (`game::item`), gate `game::cod2_dropring_ab` (6.3.1.2).
- `pickup::can_grab` and `pickup::pickup_weapon` are all games' one rule;
  `WeaponTable::needs_slot` and the room asked for a gun are CoD2's part. Gate
  `retail_touched_items_replay_on_the_cod2_server` (`game::cod2_pickup_ab`)
  replays `toujane-takes.txt`: the hands, the rounds, the hint, the events, the
  commands and the game log. `Weapon;0;0;<player>;thompson_mp` names the weapon's
  file, `nosuch_mp` for one that has none. VERIFIED (that run's `games_mp.log`).
- Open: the clear of contents 0x200000.

#### 6.3.1 The drop ring

Addresses are `cod2_lnxded`'s unless marked Mac.

- **The cvar.** `g_maxDroppedWeapons` is a `Dvar_RegisterInt` of default
  16, min 1, max 32, flags 0x1000 (0x8108740..0x810875f, the name at
  0x815a63f, the dvar pointer stored at 0x87a2438). VERIFIED (the
  instructions). The ring's code clamps nothing: the dvar's domain is the
  bound, and the dvar never holds a value off it (6.3.1.1).
- **The slot pick** (0x8105ffa..0x810612e, one function; the Mac build
  inlines it in `Drop_Item`, Mac 0x1b1128). Its one caller, 0x81061cc
  (the item's spawn, box, contents and think: `LaunchItem` by its shape,
  INFERRED), calls it (0x8106201) after `G_Spawn` (0x81061f9), so the new
  item never takes the evicted one's number. VERIFIED (the instructions):
  - it walks the ring (`level+0x1d58`, 0x864e0d8, 32 entity pointers) up
    to the dvar's integer (`+8` of the dvar, 0x810600f) and returns the
    first null slot (0x810603b);
  - each held slot scores the squared distance (`Vec3DistanceSq`,
    0x80a4116, the result stored as a float at 0x81060b8) from the item's
    `r.currentOrigin` (`+0x138`) to each client's entity's
    `r.currentOrigin` (0x8716538, `g_entities + 0x138`) over
    `level.maxclients` (0x864c564), keeping the smallest (`ja` at 0x81060c6,
    strict), counting only clients whose `pers.connected` (`+0x26c4`) is 2
    and `sessionState` (`+0x26a8`) is 0 (playing), from 9.99998e11
    (0x5368d487, 0x810604c) with none;
  - the highest score strictly above the last wins, from -1.0 (0xbf800000,
    0x8106007), the first slot on a tie (`ja` at 0x81060e4);
  - with every slot up to the cap held, the winner is freed then and there
    (`G_FreeEntity`, 0x8106111) and its slot nulled (0x8106119); no think
    is scheduled.
- **The ring holds pointers that a free clears.** `G_FreeEntity`
  (0x811ee50) calls 0x811eb3e (0x811eebf; `G_FreeEntityRefs` by its shape,
  INFERRED), whose last loop (0x811ec91..0x811ecbb, `cmpl $0x1f`) nulls
  each of the 32 ring slots holding the freed entity (the store at
  0x811ecab). VERIFIED (the instructions). So a slot whose drop was taken
  or deleted is empty, and a reused entity number is never held, unlike
  1.1d's ring of numbers (`cod11-items.md` 8).
- **Against 1.5b and UO** (`coduo-diff.md` 12.1): the same cap, clients,
  score, start values and tie rule; the difference is the free, which
  1.5b and UO defer to a `G_FreeEntity` think at `level.time + 1`. On
  CoD2 the evicted drop is gone from the snapshot of the frame that
  dropped the new one. VERIFIED, the capture (6.3.1.2).
- **No timer.** A drop lives until it is taken, deleted, freed by
  `G_RunItem` (6.3) or evicted here. INFERRED, from the absence of any
  other free of an item.

##### 6.3.1.1 A size off the domain

- **The registration clamps.** A `+set` on the command line makes the
  dvar before the game registers it. `Dvar_RegisterInt` then reaches
  0x80b3740 (the call at 0x80b3bae, when flag 0x4000 is set and the type
  changes: the tests at 0x80b3b67 and 0x80b3b77), which calls 0x80b20b8 at
  0x80b3811. Its int arm
  (0x80b20ed..0x80b2112) raises a value under the min to the min and lowers
  one over the max to the max. VERIFIED (the instructions).
- **A later set is refused.** 0x80b2afa (`Dvar_SetVariant` by its shape,
  INFERRED) tests the value against the domain (the call to 0x80b21dc at
  0x80b2b5f). Off it, it prints `'%s' is not a valid value for dvar '%s'`
  (0x814f2a0, at 0x80b2b8b) and the domain (0x80b2866), then, for a dvar
  of any type but 6, returns with no store (the `jne` at 0x80b2bc0 to
  0x80b2e51). VERIFIED (the instructions).
- Live, with `probe_dropring.gsc` (6.3.1.2). VERIFIED, the captures:
  - `+set g_maxDroppedWeapons 0` and `-1` read back 1, and each drop frees
    the one before; `33` reads back 32, and the 33rd drop is the first
    eviction. The console prints nothing for the clamp.
  - with 2 set, a script `setCvar` of 0, -1 or 33 prints the refusal and
    `  Domain is any integer from 1 to 32`; `getCvar` still reads 2 and the
    third drop still evicts. A `setCvar` of 3 takes.
  - The command-line 0 and 33 runs and the script 0 run are committed; the
    -1 runs and the script 33 and 3 runs took the same recipe with that
    value and were not kept.
- So the ring's walk never reads a size off 1..32, and the 32-slot array
  is never overrun.

vcod: `Cvars::register_domain` registers the CoD2 game's int and float
dvars vcod reads with their domains at the level's load
(`builtins::cvar::COD2_DVARS`, `cod2-protocol.md` 15.4.1) and clamps a
value already set; `Cvars::set` refuses a value off a domain, and the CoD2
console prints `Cvars::refusal`'s two lines. `item::hold_drop` still
clamps what it reads to 1..32, for 1.5b and UO, whose cvar has no domain.
Test
`an_int_dvar_clamps_at_registration_and_refuses_off_its_domain`
(`cvars`).

##### 6.3.1.2 The capture

`crates/cod2/tests/fixtures/dropring/`: `probe_dropring.gsc` on mp_toujane,
the client spawned at (-299, 997, 43) facing 90 and moved by `setOrigin`
to the floor at y + 0, 240, 40 and 200 for the four drops (y + 0 for any
after). Each drop gives an mp40 in the thompson's slot, drops it and gives
the thompson back, so no drop is walked up. The recipe is in each file's
header. VERIFIED, the captures:

- `toujane-cap2.txt` (`g_maxDroppedWeapons 2`): the third drop frees the
  second (200 off the client, against 40 for the first), not the oldest;
  the fourth frees the first (200 off, against 160). `isDefined` is false
  on the evicted item in the statement after `dropItem`.
- The snapshot at the third drop's time (9800, `pos.trTime` 0x2648 on the
  new item) carries the new item (74) and the evicted one's removal
  (`e- 73`) together; the fourth's (11300) likewise (75 in, 72 out).
- Each drop launches from where `setOrigin` moved the client in the
  statement before it: the second item's `pos.trBase[1]` is 0x449aa000
  (1237), the client's new y. So `setOrigin` moves `r.currentOrigin` at
  once, and the ring scores from it too.
- `toujane-cmd0.txt`, `toujane-cmd33.txt` and `toujane-set0.txt` are
  6.3.1.1's command-line 0, command-line 33 and script 0 runs.

vcod: gate `game::cod2_dropring_ab` runs the same gametype over each
capture's cmds and `+set`s, and matches the `PROBE cvar` reads, each drop's
survivors and the drops each drop's frame holds. It caught the launch:
`cod2_items::launch_off` reads the client's `BlastBody`, which only the
next think moved after a `setOrigin`, so the drop left from the old spot
and the ring evicted the wrong one. `builtins::client::set_player_origin`
now moves that body with the client.

#### 6.3.2 A weapon a script spawns

`spawn(classname, origin, flags)` is `GScr_Spawn` (0x81112bc): `G_Spawn`, the
three fields, then 0x811ab62, which asks `G_GetItemForClassname` (0x811a9ba)
ahead of the spawn table. VERIFIED (the instructions):

- behind an exact `weapon_` the rest is a weapon's name in any case
  (`BG_FindWeaponIndexForName`, 0x80ebbd0, `I_stricmp`); while the level
  starts, `G_GetWeaponIndexForName` (0x8120dd0) loads one it has not. Anything
  else is compared with rows 129 and 130, `item_health_small` and
  `item_health_large`;
- `G_SpawnItem` (0x8107342) gives a weapon the box, contents and `eType` of a
  drop (6.3), `clientNum` 0x3fe and, without `spawnflags` 1, 90 degrees of roll
  and no ground, so `G_RunItem` drops it from the next frame. With 1 it hangs
  where it is. No think, no place in the drop ring;
- a name that is neither an item's nor in the table is a script error,
  `unable to spawn "<classname>" entity`.

Live, retail 1.3 on mp_toujane (throwaway runs of a script without a client).
VERIFIED live:

| Call | Result |
|---|---|
| `weapon_mp40_mp` 60 over the floor, flags 0 or 8 | falls 1, 3, 5, .. a frame, at rest after 400 ms a unit clear of the floor, angles (0, 0, 90), `model` the weapon's `worldModel`, `count` 0 |
| flags 1 | stays, angles (0, 0, 0) |
| `weapon_MP40_mp` | the same item, the classname as written |
| `weapon_ppsh_mp` not precached, `weapon_nosuch_mp`, `weapon_none`, `Weapon_mp40_mp` once the level runs | `unable to spawn` |
| `weapon_defaultweapon_mp` once the level runs, flags 1 | an item with `xmodel/defaultweapon`: every level has registered it, as weapon 1 |
| the first in `startGameType` | loads the ppsh and falls the same |
| the second there | an item with `xmodel/defaultweapon` |
| 40 under the floor | gone within a frame |
| `item_health_small` not registered at the start | `game tried to register the item 'Small Health' after initialization finished` |

A map's own `weapon_*` or `item_health_*` entity takes the same lookup
(0x811aa7a). While the level's entities spawn `G_SpawnItem` sets its angles and
a think 100 ms on, and links nothing (0x81074ca..0x81074fe). The think is
`FinishSpawningItem` (0x8106a90), CoD1's (`cod11-items.md` 14.9) but for the
trace: with `spawnflags` 1 the item is linked where it stands, its ground the 0
of `G_Spawn` (0x8106aad..0x8106ac6); else its box is swept 4096 down
(0x815a42c) under its `clipmask` or 0x491 (0x810847a), again from 15 lower
(0x815a430) when that starts solid, and it is printed and freed when that does
too (0x8106ce4). VERIFIED (the instructions). No stock map has one. VERIFIED
(the entity strings).
`Touch_Item` (0x8105cac) frees any item that was taken, a placed one too, on
the spot (`G_FreeEntity` at 0x8105feb). VERIFIED (the instructions).

vcod: `GameHost::item_of_class` is the lookup, for a script's `spawn` and a
map's entity, `item::spawn_in_place` the rest for a script's and
`spawn::finish_spawning_item` for a map's. The health items' rows are registered,
refused past the start and named in configstring 8; taking one is 6.3.3. Gates `game::cod2_movers_ab` (the gun's rows from its
fall to the end), `game::cod2_pickup_ab` (hung with flags 1, taken with the
use key) and `game::cod2_gaps` (the names and the errors).

A weapon's name with no file. `BG_LoadWeaponDef` (0x80f2844) loads the file
(0x80f3382) and, when that fails, `defaultweapon_mp`'s, then writes the asked
name into the def (0x80f32c2). VERIFIED (the instructions). So while the level
starts every lookup by name registers a new weapon: `precacheItem`,
`getWeaponModel` and `spawn` of a `nosuch_mp` each read
`xmodel/defaultweapon`, with no script error. VERIFIED live, the same runs. An
empty name and `none` stay 0 (0x80ebc2d, 0x80ebc45). VERIFIED (the
instructions). vcod: `vcod_cod2::weapon::load`, `builtins::cod2::register_weapon`.

`.model` of an item is `G_SetModel` (0x811d87a) off its row, in `G_SpawnItem`
(0x8107394) and in `LaunchItem` (0x810634d), so a dropped weapon has one too.
VERIFIED (the instructions). 1.1, 1.5, UO and 1.7 do the same:
cod11-gsc-object-model.md 20, "`spawn` is two builtins under one name".

#### 6.3.3 The health items

Rows 129 and 130 of the item table (0x81850c0, 44 bytes a row): `giType` 3,
quantity 10 and 50, pickup sounds `health_pickup_small` and
`health_pickup_large`. VERIFIED (the table).

- **The grab test.** `BG_CanItemBeGrabbed` (0x80df39e) wants `stats[0]` under
  `stats[2]` (0x80df508..0x80df51a), touched or used alike. A refused health
  item says nothing: `Touch_Item`'s refusal lines are for `giType` 1 (0x8105d7a).
  VERIFIED (the instructions).
- **The arithmetic.** `Pickup_Health` (0x81059c0) is 1.1's (`cod11-items.md` 6),
  the 5 and 100 rows' doubled cap and the item's `count` in the quantity's place
  included. VERIFIED (the instructions). Live, VERIFIED (the capture):

  | item | health of max | after |
  |---|---|---|
  | small | 30 of 100 | 40 |
  | large | 30 of 100 | 80 |
  | large | 80 of 100 | 100 |
  | small | 100 of 100, then 95 | not taken at 100, then 100 |
  | small | 50 of 150 | 64 |
  | large | 1 of 40 | 20 |
  | small, `count` 5 | 30 of 100 | 35 |

- **What goes out.** In order: `Item;<guid>;<slot>;<name>;<classname>` in the log,
  `f "GAME_PICKUP_HEALTH\x15<amount>"` (0x815a34c; "Picked up 10 health."), `I
  "0"` (0x815a29b, `CG_MenuShowNotify`, Mac 0x1e243c, case 0: the health bar's
  fade clock, which MP does not draw at `cg_drawHealth` 0), the item's `trigger`
  with the player alone, and `EV_ITEM_PICKUP` (0x90) with the row on the player.
  1.1 sends no `I`. VERIFIED (the instructions, the capture).
- **The item** is freed in the take: it is out of that frame's snapshot, and a
  thread its `trigger` wakes reads it undefined. VERIFIED (the capture).
- The client plays the row's pickup sound on the player (`CG_EntityEvent`, Mac
  case 0x90), both `misc/pu_health01.wav` in the stock aliases. VERIFIED (the
  decompile, `iw_sound2.csv`).

Capture `crates/cod2/tests/fixtures/pickup/toujane-health.txt`
(`probe_health.gsc`: a still client, an item spawned at its feet a step). vcod:
`pickup::pickup_health`, `item::touch`. Gate
`retail_touched_items_replay_on_the_cod2_server` (`game::cod2_pickup_ab`)
compares each step's health, event, items and commands and the script's log.

#### 6.3.4 The take's last command

Every take ends with `I "<element>"` to the player, for `CG_MenuShowNotify`'s fade
clocks: `I "4"` for a weapon with an `offhandClass` (def+0x84), else `I "1"`
(`Pickup_Weapon` 0x810591f..0x81059aa), `I "0"` for health (6.3.3). It follows the
`a` of a weapon selected and the `f` line of rounds added, and a take that added
no round sends it too. `giveWeapon` sends `I "1"` for a grenade as well
(0x80f9cf5). VERIFIED (the instructions; live, the swap capture and
`toujane-takes.txt`).
The client shows nothing at the stock `hud_fade_ammodisplay` and
`hud_fade_offhand`, both 0. vcod: `item::touch`.

## 7. Missiles and blasts

- `G_RunMissile` (Mac 0x1ca0e4). VERIFIED, the calls:
  - a `G_LocationalTrace` from where the missile is to where its
    trajectory puts it, passing its owner;
  - a `SURF_NOIMPACT` contact frees it;
  - a world contact with the bounce flag runs `G_BounceMissile` and raises
    `EV_GRENADE_BOUNCE` (187) with the surface when that reports a real
    bounce;
  - an entity that takes damage takes the missile's impact damage
    (`ent+0x19c`, the weapon's `damage`), and the missile explodes with
    `EV_ROCKET_EXPLODE` (189) or its no-marks twin;
  - the think runs after.
- `G_BounceMissile` (Mac 0x1c9db0). VERIFIED: the velocity at the contact
  reflected; with the bounce flag, scaled by the surface's `parallel` and
  `perpendicular` bounce lerped by how square it struck (`dot / -speed`);
  on a floor (normal z over 0.7) a speed under 20 stops it there. The
  origin moves 0.1 along the normal (z only downward). It reports a
  bounce when not in water and the velocity changed by over 100. Rodata
  0x340d50 (0.7), 0x32624c (20), 0x326388 (0.1), 0x326350 (100).
- `G_ExplodeMissile` (Mac 0x1c94f4). VERIFIED: at the trajectory's point
  truncated to whole units, `eType` 0, `eFlags` 0x20, a 16-unit trace
  down for the normal, `EV_CUSTOM_EXPLODE` (191) for `projExplosionType`
  none else `EV_GRENADE_EXPLODE` (188), the parm the normal's byte,
  `surfType` 20 in water, and `G_RadiusDamage` with
  `explosionInnerDamage`, `explosionOuterDamage` and `explosionRadius`
  when the inner is non-zero.
- `G_RadiusDamage` (lnxded 0x81022a0). VERIFIED, rodata
  0x815982c..0x8159838:
  - no attacker, no walk;
  - every entity in the box of `radius * sqrt 2` except the one to skip,
    with `takedamage`, within `radius` (a brush model by its bounds, else
    its origin), clients not under `setPlayerIgnoreRadiusDamage`, takes
    `(inner - outer) * (1 - d / r) + outer`, stored as a float, times
    `CanDamage`'s share, truncated under the 0xc00 control word (0x810262d;
    the tenth below at 0x810280d), `d` the squared length stored as a
    float before `sqrt` (0x8102a12). VERIFIED, the disassembly;
    `hit-rocket-body`'s shooter takes 105 where rounding gives 106 (9.7);
  - one `CanDamage` misses takes a tenth when a capsule trace (mask 0x811)
    to its box's centre is short and that centre is within a fifth of the
    radius;
  - `dflags` 1, hit location 0, the direction the victim's origin less the
    point, raised 24.
- `CanDamage` (Mac 0x1c3f18, lnxded 0x8101ee6). VERIFIED: each probe is
  `G_LocationalTracePassed` (0x810a622, into `SV_TracePassed` 0x809dbbe
  with the locational and static model flags set), so the world, the
  static models and the entities under the mask stop it; a client gets
  five probes from the blast (mask 0x802891, passing the victim) to the
  middle of eye and feet and four points 15 either side across the line
  to the blast, half the eye height up and down. None clear is 0, one to
  three `n / 3`, four or five 1. A non-client's centre and four corners
  pass on the first clear one.
- `GScr_RadiusDamage` (Mac 0x19947a) is `G_RadiusDamage(origin, NULL,
  &g_entities[1022], maxDamage, minDamage, range, NULL, 14)`, with the
  level's `setPlayerIgnoreRadiusDamage` flag copied into the walk's word
  (`level+0x35f4`) for the call only. VERIFIED. `G_Damage` (Mac
  0x1c4272) makes a missing inflictor the world; the client arm's weapon
  is then the world's (0), so the multiplier is the hit-location table's
  `none` row. VERIFIED. `G_RadiusDamage` measures a brush model from the
  nearest point of its box (`absmin`/`absmax`), anything else from its
  origin. `CanDamage`'s arm for an entity with no client traces its centre
  and four corners 15 out on x and y to the blast, passing on the first
  clear one. VERIFIED (Mac 0x1c45b8, 0x1c3f18; rodata 0x326570 sqrt 2,
  0x3262dc 0.2, 0x326388 0.1, 0x326470 24, 0x3264c4 15).

vcod: `game::cod2_blast` holds the one `G_RadiusDamage` measure and
`CanDamage` both walks take (`victim_damage`, `client_share`,
`entity_share`) and their one clear-test, `cod2_blast::passed`: a probe
clips the world's clip map, the static models, then the brush and script
model entities, passing the victim; the tenth's capsule clips the world's
clip map alone. The host holds the level's clip map (`Cod2HostState::clip`)
and its world with the static models, so the script's `radiusDamage` sees the
blockers a missile's blast does, as retail's one function does. VERIFIED,
the gate: `hit-rocket-cover`'s target behind the static panzer takes
nothing from the builtin's blast at the rocket's point either
(`radius_damage_stops_on_a_static_model`), where the world-only probes the
builtin had before killed it. An entity victim's probes pass the entity
itself. INFERRED. The builtin
(`builtins::cod2::radius_damage`) and the missiles' blast walk the clients
(their body as the last think, end frame or `setOrigin` left it) and the
entities with `takedamage` in the area tree's order (7.1,
`cod2_blast::victims_near`). The builtin measures each on his turn, after the
last one's damage callback ran to its first `wait`, as retail's one loop does
(0x81022a0; `game::blast_walk`, the three games' walk). Tests `radius_damage_reaches_a_cod2_body` and
`a_blasts_callback_reaches_the_rest_of_its_walk` (`game::cod2_gaps`) and
`cod2_blast`'s.

vcod's missiles are its own (`game::cod2_combat::Missile`), not 1.1's
`Missiles`. A grenade's and a rocket's clip mask is the blast mask with
bodies, 0x2802891 (2.6). The missile's entity goes out `SVF_BROADCAST`.

### 7.1 Where the clients stand in the area tree

VERIFIED (lnxded, the decompile): `G_RadiusDamage` (0x81022a0) and
`GScr_positionWouldTelefrag` (0x811322c) read `CM_AreaEntities` (0x805e986),
the first under every contents bit, the second under 0x2000000 over the
standing box at the asked origin, where it answers 1 for a client whose
`pm_type` is below 6. The walk (0x805e76e) takes a node's own list, then the
child above its plane, then the one below, as 1.1's does (cod11-combat.md
14.7).

VERIFIED (the calls), who links a client:

| Function | Address | What |
|---|---|---|
| `ClientThink_real` | 0x80f5d2e | `SV_LinkEntity` after `Pmove` and `ClientEvents`, before the triggers, at the origin truncated by `BG_PlayerStateToEntityState` (`fistp` under 0xc00, 0x80dfd2b) with pmove's box |
| `SpectatorThink` | 0x80f4eb2 | unlinks |
| `ClientSpawn` | 0x80f910e | unlinks, then its own `ClientThink_real` links |
| `ClientEndFrame` | 0x80f7516 | `G_SetClientContents` (0x80f5682) writes `r.contents` with no link: 0x2000000, or 0 dead or under `noclip` and `ufo` |
| `player_die` | 0x810175a | contents 0x4000000, unlink, `maxs[2]` 30, link |
| `setOrigin`, `TeleportPlayer` | 0x80fa838, 0x810a708 | unlink, then link at the new origin a unit up |
| the gunner's placement | 0x810aa50 | links |
| `G_AntiLagRewindClientPos`, `G_AntiLag_RestoreClientPos` | 0x811fc76, 0x811fdec | unlink and link each rewound client, in slot order |

**His velocity.** `setOrigin` writes `ps.origin`, the teleport bit and the
entity state, `linkTo` and `unlink` (0x811181a, 0x8111a30) the link record and,
let go, the view. None writes `ps.velocity`: the linked arm of the next cmd's
pmove zeroes it. VERIFIED (the decompile). Live (`bodies/toujane-bodies.txt`), a
blow along (-1, 0, 0.3) and then, in the same thread, a `setOrigin` 60 up or a
`linkTo` with an `unlink` behind it: he flies on at (-229.9, 0, 69.0) either
way. VERIFIED, the capture. vcod: `Cod2Level::apply_sim_ops`, `apply_link_ops`.

**The box.** `ClientThink_real` copies `pm.mins` and `pm.maxs` into `r.mins`
and `r.maxs` ahead of its link, so a man is linked 70 tall standing, 50
crouched and 30 prone (`PM_CheckDuck`, 0x80e4644, cod2-movement.md 10), and a
dead man 30 until his next cmd, then `ps.maxs` again, 70. VERIFIED (the
decompile). `ps.maxs` never changes, dying included. VERIFIED (the captures
of a dying client). So the dead slide in a box 70 tall whatever stance they
died in: under a slab 56 off the floor one stops at its edge, and a trigger
45 up still reads `isTouching`. VERIFIED (`bodies/toujane-bodies.txt`). Everything that reads `r.maxs` or
`r.absmax` meets that box: the area tree, `G_TouchTriggers` (0x80f4c1a),
`isTouching` (0x8111be8), `StuckInClient` (0x80f6e9e), the tenth's centre in
`G_RadiusDamage`, a drop's launch height (6.3) and the wire's `solid`.
VERIFIED (the decompile).

Live, retail 1.3 on mp_toujane (`stance/toujane-poses.txt`, its probe beside
it): one player stands, crouches, lies down and gets up, the other watches.
VERIFIED, the capture:

| Stance | `positionWouldTelefrag` is 1 up to | `isTouching` a trigger 40 up, 60 up | the lower one's `trigger` | `solid` |
|---|---|---|---|---|
| standing | 65 over him, not at 75 | yes, yes | yes | 0x66010f |
| crouched | 45, not at 55 | yes, no | yes | 0x52010f |
| prone | 25, not at 35 | no, no | no | 0x3e010f |

Each changes in the frame of the cmd that changes the stance.

**A turned trigger.** `SV_LinkEntity` (0x809c63a) grows a turned entity's
box to its radius only for `r.bmodel`. A `trigger_radius` has none
(`SP_trigger_radius`, 0x811c6e0), so it keeps its own box at any angles.
VERIFIED (the decompile). Live (`bodies/toujane-bodies.txt`), `axis_flag`,
turned about (1.5, 359.5, -1), hangs 60 over a standing man's origin:
`isTouching` is 1, but `trigger` is never notified, since
`G_TouchTriggers` asks the tree for 52 over the origin. 45 over him it is.
VERIFIED, the capture. vcod: `trigger::link`.

**A turned brush model.** Turned on yaw alone it is linked in a square of
`RadiusFromBounds2` about its origin (0x80a8660, x and y) with its own `mins[2]`
and `maxs[2]`; with any pitch or roll in a cube of `RadiusFromBounds`
(0x80a85d2), where 1.1's takes the cube on any angle (0x8090b20). The radius is
stored, and each side grown a unit after. VERIFIED (0x809c7f1..0x809c9d0). Live
(the same capture), the map's `trigger_hurt` `*21`, 8 high and 7745 about its
origin, hangs over the man: turned (0, 5, 0) and 60 up it touches him and is
never notified, 45 up it is; turned (0.1, 5, 0) it is notified at 60 too.
VERIFIED, the capture. vcod: `area::Link::brush_cod2`.

INFERRED, off the prepending lists: a shot that rewinds puts every client it
moved at the head of his node's list, twice, so the highest slot of a node is
met first by the next blast.

vcod: `Cod2Level::link_body`, and `GameHost::link_client`, `die` and
`set_player_origin`, which the games share, a push's own links and
`Cod2Level::run_client_link` (cod2-movement.md 23). The box is
`PlayerState::stance_box`, in `HostClient::height` for the shared readers and in
`BlastBody` for the blasts and drops. Tests `a_spot_a_player_moved_to_would_telefrag`
and `a_blasts_callback_reaches_the_rest_of_its_walk` (`game::cod2_gaps`), gates
`game::cod2_stance_ab` and `game::cod2_bodies_ab`.

## 8. What vcod does and does not

vcod-server's CoD2 level (`Cod2Level`) runs, per cmd: the sight flag and
the aim spread, pmove, `PM_Weapon`, the weapon tables mirrored in and out
of the script's, then the events: shots, the melee, the offhand throw, a
cooked grenade's suicide (as a blast where its holder stands) and the
falls. The melee is `Melee_Trace`'s five traces and `Weapon_Melee`'s
event and roll (2.7, `fire_melee`). Rockets fly, wobble and strike as
`fire_rocket` and `G_RunMissile` have them (2.6, `fire_rocket`,
`wobble_rocket`, `rocket_impact`): the wobble off `holdrand`
(`GameRand::flrand`, 2.6.1), none under `setStableMissile`
(`FL_STABLE_MISSILE`, cleared at each spawn), and the blast passing the
struck body or entity (`Struck`). The script's `random*` builtins draw
from the same `holdrand` (`builtins::cod2`). Damage goes through the stock callbacks. A kill, the corpse,
the obituary and the respawn are the script's.

The temp entities (impacts, the obituary, every script one) are raised in
1.1's numbering, as the shared builtins raise theirs, and the snapshot
builds them in CoD2's by name (`cod2_wire::temp_entity`,
`event_to_cod2`). One CoD2 has no event for (`EV_PLAY_FX_DIR`) stays off
the wire. The players' and the missiles' own rings carry CoD2's numbers
from the start.

Done: the binoculars (1.8), the breath hold (`pmove::weapon::
update_hold_breath`, cod2-movement.md 18), `G_CheckHitTriggerDamage` and
rounds on entities (2.4.1), the corpse's fall, its root motion and
`BodyEnd` (6.2), the dropped weapon, its pickup and its ring (6.3), the
`radiusDamage` builtin (7), the shot's angles and the bobbed muzzle,
glibc's `rand()` and `holdrand` once a test pins their seed (9.6, 9.7),
and `setWeaponSlotWeapon`'s and `giveMaxAmmo`'s rounds through CoD2's
`Add_Ammo` (9.7).

Open:

- the binoculars' hold mode and `ps+0x128` test (1.8);
- the weapon slots' alt-weapon bookkeeping (`ps+0x555`, header of
  `pmove/weapon.rs`);
- the contents clear (6.3);
- the look-at trace's smoke test (9.2);
- the aim block's leftovers (9.6).

Tests: `moves_ab`'s weapon captures (9.1), `game::cod2_combat_ab`'s
two-client ones (9.2 to 9.4, 9.6, 9.7) and `game::cod2_hitpose_ab` (9.5)
with `COD2_DIR`; `vcod_cod2::pmove::weapon`'s unit tests (a bolt rifle's shot
and rechamber, an smg's rate, an empty clip's reload, the offhand
sequence, the damage falloff); `game::cod2_fight` with `COD2_DIR` (two
clients on mp_toujane `dm`: a sighted rifle round kills, scores and the
victim respawns; an mp40 burst lands several pistol-bullet hits; the frag
key throws and a grenade at the victim's feet kills by its blast).

## 9. Against retail

The captures are retail `cod2_lnxded` 1.3 under
`crates/cod2/tests/fixtures/combat/probe_combat.gsc` on mp_toujane, made by
`tools/run_probe_cod2.sh` with `GT=combat` (the recipe heads each file).

### 9.1 The weapon replay

`moves_ab` replays five captures through pmove and `PM_Weapon`, comparing
each snapshot's weapon words, `ammo[]` and `ammoclip[]`: `rifle` (kar98k,
colt in primaryb), `smg` (thompson), `pistol` (colt), `switch` (kar98k and
colt by the cmd's weapon byte), `frag` (the frag key held, tapped and
sighted). All five match in every resynced row and every free-run row up
to the first server-side change (below). VERIFIED, the captures.

- The level's weapon table is `CS_WEAPONS` in order. With the probe's
  three weapons: `defaultweapon_mp` 1, the map's turret
  (`mg42_bipod_stand_mp`) 2, then the precaches. `G_SetupWeaponDef` (Mac
  0x1c8c0c) names `defaultweapon_mp` before the spawn, and `SP_turret` its
  `weaponinfo` during it. `BG_SetupAmmoIndexes` and `BG_SetupClipIndexes`
  (Mac 0x7a4e4, 0x7a22a) match a name against the types so far from type
  0, the `none` weapon's empty name: a new name takes the next index from
  1, and the turret's empty `ammoName` shares 0. defaultweapon's
  `enfield` is 1, kar98k's ammo and clip 2, colt's 3, the frag's
  `usgrenade` clip 4. VERIFIED, the decompile and the captures' `ammo[2]=60`,
  `ammo[3]=21`, `ammoclip[2..4]`. Trap: numbering from the first weapon in
  CS order, or giving the turret's empty name its own index, puts every
  rifle's rounds a slot high.
- `eFlags` 0x40 (`EF_FIRING`) is `PmoveSingle`'s, inlined in Mac `Pmove`
  (0x70c7e): cleared every step, set outside the intermission while the
  attack key is down, `pm_flags` 0x1000 clear, the weapon ready (0) or
  firing (3) and `PM_WeaponAmmoAvailable` (Mac 0x7a8d2, the weapon's clip
  at `ps+0x344`) non-zero. VERIFIED, the decompile and the captures (0x42
  while held on a loaded gun, 0x2 once the clip is empty). vcod:
  `weapon::update_firing_flag`, before the step.
- The throw (state 14 to 15 in `PM_Weapon`, Mac 0x7cbb2) takes the
  grenade out of the offhand's clip after `EV_USE_OFFHAND`, then raises
  `EV_EMPTY_OFFHAND` (148) when clip and reserve are both 0. VERIFIED, the
  decompile and `frag`'s `ammoclip[4]` 3, 2, 1, 0 at each throw.
  `G_UseOffHand` (Mac 0x1c8192) takes nothing.
- `fire_grenade` (Mac 0x1c9796) zeroes the thrower's `grenadeTimeLeft`
  once it has read it as the fuse, the same server frame, so the snapshot
  after a throw carries 0. VERIFIED, the decompile and `frag`.
- `PM_UpdateAimDownSightLerp` (Mac 0x7c762) adds `msec * rate` to
  `fWeaponPosFrac` on the x87 stack and rounds once at the store. Two
  float roundings leave 9 rows a bit off. VERIFIED, `rifle`, `smg`,
  `pistol`, `frag`.
- `frag`'s three rows after each blast carry the server's knockback:
  the thrower's own grenade lands beside him and `finishPlayerDamage`
  pushes him (`pm_flags` 0x400, `pm_time`, the push). Their numbers are
  section 4's knockback: the pushes are 108, 100 and 96 long (to the
  float), `knockback * g_knockback / 250` for 27, 25 and 24, with
  `pm_time` 54, 50 and 50 (48 clamped up), and `velocity[0]` stays 0.
  VERIFIED, the capture's bits and the arithmetic. The replay writes the
  push itself (9.1.1).

#### 9.1.1 The server's writes in the replay

`moves_ab` applies the one write the server makes into its capture's
playerstate outside pmove, the blast's knockback, after the cmds of the
snapshot it lands in (`server_writes`). With it every `frag` row is exact,
263 of 263 free and resynced (118 free before). VERIFIED (the gate).

- The store. `PlayerCmd_finishPlayerDamage` (`cod2_lnxded` 0x80fb170)
  picks the share by stance off `pm_flags` (ps+0xc) bit 1 (0.02,
  0x3ca3d70a), bit 2 (0.15, 0x3e19999a), else 0.3 (0x3e99999a)
  (0x80fb38d..0x80fb3cb); `fildl` the damage, `fmuls` the share and
  `fistpl` under a 0xc00 control word, so the extended product truncates
  (0x80fb3ce..0x80fb3f5); at most 60 (0x80fb3fb); nothing for 0 or with
  `eFlags` (ps+0xa0) & 0x300 (0x80fb408..0x80fb42b); `knock * g_knockback /
  250` (0x437a0000) on the stack, stored once as `VectorScale`'s argument
  (0x80fb44b..0x80fb464), the scaled direction added to the velocity
  (ps+0x20, `VectorAdd` 0x80fde8a); with `pm_time` (ps+0x10) 0, `2 knock`
  clamped to 50..200 into it and `pm_flags` | 0x400 (0x80fb49d..0x80fb518).
  VERIFIED (the instructions). vcod: `vcod_cod2::pmove::knock_back`, which
  `Cod2Level::damaged` and the replay both call. Trap: 0.02 as a float is
  below 0.02, so 50 prone damage is 0.99999998 on the x87 stack and
  truncates to 0, where an `f32` product rounds to 1. INFERRED (the
  arithmetic); no capture holds a prone blast.
- When. `G_RunFrame` runs the missiles after the cmds that arrived since
  the last frame, and the snapshot follows the frame, so the push lands
  after the row's cmds and before its snapshot. INFERRED; each row
  carries `pm_time` as set and the replay meets it there. VERIFIED (the
  gate).
- The inputs, off the capture. The burst's point is the `e` line whose
  delta raises `EV_GRENADE_EXPLODE` (188): its `pos.trBase`, the truncated
  point `G_ExplodeMissile` hands `G_RadiusDamage` (section 7), (-299,
  1179, 29) for the first. The direction is the body's origin less it,
  raised 24, normalized by `Vec3NormalizeTo` as `finishPlayerDamage`
  does (9.2). The damage is the frame's `damageCount` on a new
  `damageEvent`: `P_DamageFeedback`'s `damage * 100 / maxhealth` is the
  damage at a max health of 100 (`stats[2]`), 93, 84 and 81 here. The
  health is no input: it regenerates off the wire, `stats[0]` taking it
  only at the next damage (7, then 16 and 19). VERIFIED (the capture).

### 9.2 Two clients: damage and the end frame

`game::cod2_combat_ab` replays eight two-client captures (a `still`
target and a shooter, `SECOND=still`): kar98k rounds sighted at the head,
torso and legs from 220 units, a thompson burst there and from 1340,
kar98k rounds from 1340 that meet a wall, a killing head shot
(`probe_mortal 1`), and a frag at the target's feet.

- Each body starts from retail's playerstate at its own first snapshot as
  a player (9.3).
- Each frame runs the cmds retail had run by its snapshot's
  `commandTime`, packet by packet in the order of each packet's newest
  cmd (the `p` lines), then `G_RunFrame`.
- Compared: the callback's `PROBE` lines (damage, flags, means, weapon,
  hit location, health, point, direction), the target's health, damage
  words, `pm_flags`, `pm_time` and velocity, the shooter's weapon words
  and rounds, the event entities and the missiles.

All match. VERIFIED, the gate.

- `P_DamageFeedback` (Mac 0x1a3366), from `ClientEndFrame` (0x1a47a8)
  after `Player_UpdateLookAtEntity` and once `gclient+0x2810` has taken
  `aimSpreadScale / 255`. VERIFIED, the decompile and the captures
  (`damageYaw` 189 for a round along yaw 266.4, `damageCount` 99, 127 for
  the killing 270):
  - nothing past `pm_type` 5; `damageCount` 0;
  - with damage gathered since the last end frame (`gclient+0x27e0`,
    which each `finishPlayerDamage` adds to) and a max health above 0, the
    count is `damage * 100 / maxhealth`, 127 at most, and it is added to
    `aimSpreadScale` (255 at most);
  - `damageYaw` and `damagePitch` are the gathered direction's
    `vectoangles` as `angle / 360 * 256` truncated (rodata 0x3261f0 360,
    0x326468 256), both 255 when the damage came with no direction
    (`gclient+0x27f0`);
  - `damageEvent` counts up and the gathered damage clears.

  Trap: a real direction whose yaw and pitch both lie in 358.6..360 (a
  blow along yaw -1.4..0 from up to 1.4 degrees below) packs as 255 both,
  the no-direction value, so a reader of the two bytes takes it for none.
  INFERRED, the truncation above. vcod's CoD2 bots read the gathered
  direction and flag (`Cod2Player::damage_dir`) instead of the bytes.
- `ClientSpawn` (Mac 0x1930a6) memsets the gclient's first 0x28a4 bytes,
  keeping only +0x26a8..+0x27a8 (the session and `pers`) and playerstate
  word +0x140 (`stats[5]`, stored plus one). So the four damage fields
  (ps +0x11c..+0x128) and the gathered damage, direction and no-direction
  flag (+0x27e0..+0x27f0) read 0 after a spawn. VERIFIED, the decompile.
  Trap: a blow on a dead body is gathered but never fed back (`pm_type` 6
  is past 5), so without the memset it reaches the next life's first end
  frame as a new `damageEvent` and the respawned client draws the killing
  blow's direction icon (vcod: `Cod2Level::client_spawn`). The same
  memset clears the event ring: a script respawn's first frame read
  `eventSequence` 0. VERIFIED live (cod2-killcam.md 5, `killerdies`).
  The rest of the function on lnxded (0x80f910e). VERIFIED, the
  instructions:
  - a gunner's `G_ClientStopUsingTurret` comes first (0x80f9172), then
    `ent->flags` is stored as 0x1000 (0x80f9202) and the memset runs
    (0x80f928f);
  - stored after it: `spectatorClient` (+0x27a8) -1 (0x80f92b4), the use
    target (+0x2830) and `viewlocked_entNum` 1023 (0x80f92c1, 0x80f9314),
    `pm_flags` 0x1000 (0x80f93f9);
  - cleared with no store: the death yaw (`stats[1]`), the `noclip` and
    `ufo` toggles (+0x27ac, +0x27b0), the latched presses (+0x27c8),
    `lastVoiceTime` (+0x2808), the use press's time (+0x2834), the aim
    block (+0x2840) and the lag time (+0x289c);
  - the last cmd's buttons go to +0x27bc (0x80f943c) before
    `ClientEndFrame` (0x80f947b) and `ClientThink_real` (0x80f9492) run, so
    a key held across the spawn reads as held and latches no press.
- `flinchYaw` on lnxded (`PlayerCmd_finishPlayerDamage` 0x80fb170) is
  `(int)vectoyaw(vDir) - (int)viewYaw` (the yaw wrapped into 0..360): two
  truncations and an int subtraction. The Mac build subtracts in float.
  VERIFIED, the lnxded decompile and the captures (181 where the float
  subtraction gives 180). A suicide runs `player_die` alone and leaves the
  flinch and the damage timer as they were. VERIFIED (a recording off retail's
  server: 0 after one).
- `Player_UpdateLookAtEntity` (Mac 0x1cd1d4) clears `pm_flags` 0x300000,
  then traces 15000 units (rodata 0x326400) along the view under mask
  0x22802801. A playing body met there sets 0x100000 for a teammate
  inside `g_friendlyfireDist` (default 256), or 0x200000 for anyone else
  inside the held weapon's `enemyCrosshairRange` (def +0x260). VERIFIED,
  the decompile and the target's 0xa00000 while the shooter stands in its
  view. Under `eFlags` 0x300 the range and the rifle's priority map are the
  manned gun's (`s.weapon` off `viewlocked_entNum`, 0x8122077..0x81220da), as
  long as he holds a weapon at all (0x81220ce). VERIFIED (the instructions). The
  stock MGs' range is 4000, a held weapon's 384 to 1600. VERIFIED (the weapon
  files). 1.1 (0x4f8d1), 1.5b (0x4e72f) and UO (0x57cf4) take the held weapon's
  priority and have no range; CoD4's client takes the held weapon's range
  (`iw3mp.exe` 0x42dd4f). VERIFIED (the instructions). The smoke test (`SV_FX_GetVisibility` 0.2) is open in vcod.
  `isLookingAt` compares its argument with `gclient+0x282c` (lnxded
  0x80fd976), which the same function zeroes (0x8122039) and fills: an
  entity of classname `trigger_lookat` (contents 0x20000000 alone, 0x811d246)
  met by the trace is stored (0x8122183) and goes through `G_Trigger`
  (0x8122196), and a second trace under 0x2802801 (0x81221d1) finds the body
  behind it for the flags. With nothing stored yet the body met is
  (0x8122299, 0x812233f): a teammate inside `g_friendlyNameDist` (0x87a24bc,
  default 15000), anyone else inside `enemyCrosshairRange`. VERIFIED (the
  instructions). CoD4 has no `isLookingAt`, and the store at 0x80a405e is
  the one direct reference to its `trigger_lookat` constant (`cod4_lnxded`
  0x836f164). VERIFIED. INFERRED: CoD4's never fires. The trace's
  cost on a full server is in `cod4-server-frame.md` 10.
- The knockback's `pm_time` (`knockback * 2` in 50..200) and the velocity
  after it match to the bit once the two clients' packets run in send
  order. VERIFIED, the gate. The push runs along the shot's forward (9.6)
  after `PlayerCmd_finishPlayerDamage` (lnxded 0x80fb170) renormalizes the
  script's direction through `Vec3NormalizeTo` (length and reciprocal
  stored), then `VectorScale` and `VectorAdd`, each component stored.
  VERIFIED, the calls. Trap: normalizing in `f32` sends the gunner's
  (`hit-turret`) velocity a last bit off (-35.84677 against -35.846775).

### 9.3 Rounds

- `SV_Trace` under `G_LocationalTrace` clips the static models
  (`misc_model` xmodel collision) after the world, before the bodies.
  VERIFIED, `hit-smg-far`: four of retail's rounds raise temp entity 182 on
  wood (`surfType` 21) between (211, 461, 42) and (211, 478, 47), and
  vcod's land there. vcod: the placements
  (`vcod_common::props::static_models`) in the level's world, where only
  the locational traces read them (`CollisionWorld::static_trace`).
- The static walk (0x805ec2c into 0x805e9ca) goes down a tree to each
  placement whose contents (0x80c59a6) meet the mask and whose box (+0x38)
  the segment crosses, and clips it a surface at a time in the model's
  frame (0x8058194 into 0x80c59da), as a script model. So the 0.125 a trace
  stops short is the model's length: on a `modelscale` 1.2 it is 0.15 in the
  world. VERIFIED, the disassembly, and the live probe
  (cod2-d3dbsp-format.md 8).
- `SV_TracePassed` (0x809dbbe) asks the world (`CM_BoxSightTrace`
  0x805cefe), then with its ninth argument set the static models (0x805ef22:
  the same tree and model clip, over at the first hit), then the entities
  (0x805faca). There a player is his box's capsule: 0x809d5fe takes script
  models alone to their surfaces. The sight test of a brush (0x805bbe6)
  differs from the trace's: a start inside the brush is met, though the
  segment leaves it, and an end less than 0.125 short of a face is not.
  Triangles take the trace's test (0x8055f02). `SV_SightTrace` (0x809de38)
  is the same without static models. VERIFIED, the disassembly, and the live
  probe.
- A brush entity goes through the same kernel there: 0x805faca calls
  0x809d4ea an entity, which hands one without a DObj to 0x805d328
  (`CM_TransformedBoxSightTrace`: the ends less the origin, each stored,
  then turned) and on to 0x805cefe with its submodel. VERIFIED, the
  disassembly, and live (`probe_pallets.gsc` on mp_leningrad, two brush
  models a script moved, one of them turned 30 degrees, fixture
  `scriptmodel/pallets.txt`): over 102 lines both script calls pass one that
  ends 0.1, 0.06 and 0.005 short of a face, on it, or that starts on it and
  leaves, and one that goes by a board's edge inside the trace's 0.125. They
  stop one that ends 0.005 behind the face or starts inside the board,
  though `bulletTrace` clears the last. vcod:
  `CollisionWorld::entity_sight_clear`.
- `SV_Trace` (0x809d884) hands its one mask to the world (0x809d8be), the
  static models (0x809d93c) and the entity walk (0x809d993 into the
  clip's +0x2c). The entity clip (0x809cf08) reads that word every time:
  the entity's `r.contents` (+0x11c) against it (0x809cf40), a script
  model's surfaces (`DObjHasContents` 0x80bbcd0 at 0x809cffb, the
  surface trace 0x80bbb32 at 0x809d1b9), a brush model's contents
  (+0x160, 0x809d255) and its box trace (0x805b8f6 at 0x809d31e).
  VERIFIED, the disassembly. So a round meets a brush entity or a script
  model under 0x2802831, a grenade and a blast's probe under 0x802891
  (missile clip 0x80 in, water 0x20 out) and the look under 0x22802801
  (neither, nor glass 0x10). INFERRED, the masks' bits. A world or static
  model contact at fraction 0 ends the trace before the entities
  (0x809d915, 0x809d951). VERIFIED, the disassembly.
- A brush entity's contact has no surface: past the brush model's box trace
  the point clip stores 0 over the trace's surface flags (0x809d33a), its
  part name and group. The model arm stores the struck surface's (0x809d20d),
  and the box clip that `pmove` runs (0x809cd64) stores the entity number
  alone, so a step names the material. VERIFIED, the disassembly, and live on
  mp_leningrad with a man on the wooden pallet `*9`: two m1garand_mp rounds
  into it raise temp entity 183 with no `surfType`, four into the wooden floor
  and wall under it with 21, and his steps on it are event 20, a run on snow
  (19). `bulletTrace` calls all 84 contacts on the two pallets `default`.
  VERIFIED (`pallets.txt`). So the client plays a door's or a pallet's impact
  as `default`. INFERRED. 1.1d (0x809142a..0x8091487), 1.5b (0x8099bed..0x8099c69), UO
  (0x809abe5..0x809ac61) and CoD4 (0x817de39..0x817de65) write no surface
  flags there: a brush entity keeps its material's. VERIFIED, the
  disassembly. vcod: `builtins::combat::point_surface`.
- The struck body: see 9.5. The rifle captures' and the smg burst's first
  rounds strike retail's point to the log's digits. VERIFIED, the gate.
  Trap: the replay must start each client the frame before its first
  snapshot as a player, from that snapshot's playerstate, and run its own
  cmds from there. Starting both at a shared later start put the target's
  legs clip change (spawn's 0x8a to idle 0x99) two seconds late and
  landed the rounds 0.12 to 0.46 units nearer the shooter (`hit-head`
  0.12, `hit-legs` 0.24, `hit-smg`'s arm 0.46).
- The burst's later rounds. After two blows the target backs off under
  the knockback with legs 0x1d, `pb_stumble_forward`, a 0.6 s looping clip
  whose root travels 161.08 units. VERIFIED, the paks and the wire's 541.
  Retail blends it in over the idle 0x99 in 400 ms. The 400 is the
  setter's stance window (`ci+0x4ac`, cod2-player-anims.md 7): a legs
  change whose new and old anims differ in the crouched class opens it,
  and `pb_stumble_forward` reads crouched because `stumble_crouch_forward`
  plays it too (`+0x58 & 0x180`, lnxded 0x80d9c02). VERIFIED, the
  decompile and `mp/playeranim.script`. vcod's records keep movetypes past
  31, so with the window `hit-smg` strikes all six rounds where retail
  does. VERIFIED, the gate. Trap: a 120 ms blend (the stumble read
  standing) passes the later rounds by the arm (`combat/hit-tags`, "The
  knocked body").
- The stumble's start phase is the setter's `0.36 * clientNum + (time %
  period) / period` less its whole part, both truncations under the
  control word or-ed 0xc00 (`BG_RunLerpFrameRate` 0x80d9d00, 0x80c0d8c).
  VERIFIED, the disassembly. `period` is the old anim's `XAnimGetLength`
  plus 200 when the old node is a clip, else 1000 (0x80d9d00's
  `XAnimIsPrimitive` arm). VERIFIED, the decompile. The idle's 3300 ms
  give 3500, and the stumble set at 8800 starts at 0.5143. INFERRED, the
  arithmetic. The fit on `hit-tags` below starts there. VERIFIED, the fit.
- A clip's node time steps as vcod's `Play::step` does. `G_RunFrame`
  (0x810a13a) steps every DObj's weights first (0x80920d0 to 0x80bf112:
  each weight moves `dt / goalTime` of the way to its goal), then, after
  the trigger queue, each entity's times (0x8109f14 to 0x80c114e to
  0x80beb06: a leaf's `time` is `oldTime + dt * rate * frequency`, `dt`
  the frametime times 0.001 at rodata 0x815eca0). VERIFIED, the
  decompile. A notetrack splits the step but each call starts from the
  same `oldTime`, so the frame ends where an unsplit step does. INFERRED,
  the control flow.
- `XAnimCalc` (Mac 0x3bf76) samples a clip at its node time times the
  parts' `numframes`, the key below and the fraction past it, the last
  key at time 1. VERIFIED, the decompile. `XAnimLoadFile` (Mac 0xba204)
  stores `numframes` as the header's frame count plus one for a looping
  clip, less one, and the frequency as the frame rate over it. VERIFIED,
  the decompile. So a loop runs over the header's frames, as vcod's
  `XAnim::frame_pos` wraps over `frame_count - 1`. INFERRED, the two
  together.
- The goal weight (0x80c20de): with a blend time, a weight of 0 starts at
  `0.001 * goal` (rodata 0x8150274); a rise takes `(goal - weight) * time
  / goal`, a fall `(weight - goal) * time / weight`, a clear to 0 the
  whole time; each ancestor with no goal goes to 1 at rate 1. VERIFIED,
  the decompile. vcod's `Ramp::raised` gives a rise from 0 the whole blend
  where retail's takes 0.999 of it, a weight 0.0004 off at 50 ms into a
  120 ms blend. INFERRED, the arithmetic.
- The rate: 0x80da42a measures it off `pos.trBase` between end frames
  (`bgs+0xb3be0`, which `G_RunFrame` sets to `level.time` beside
  `bgs+0xb3bdc`, 0x810a13a), as vcod does. VERIFIED, the decompile.
  `moveSpeed` (+0x44) is the root's travel over `XAnimGetLength` in float
  seconds (0x80d72e6, `BG_LoadAnim`'s array fill): 268.47 for the
  stumble, not a truncated 268. VERIFIED, the decompile and the paks.
  vcod divides by the float on CoD2 (`animclock::Flavour::Cod2`).
- The body's place. The rounds' lag times run ahead of `level.time`, so
  neither side rewinds. VERIFIED, the gate. `probe_combat.gsc` never
  calls `setarchive`, so retail would not rewind here at any lag (2.3.1).
  INFERRED. vcod reads the same archive (`Cod2Level::rewound_origin`).
- The spread's draws: 9.6. Retail's one thompson round on the far target
  dealt 16 (35 to 10 over 800..1500 at about 1330). VERIFIED,
  `hit-smg-far`.

#### The knocked body

`combat/hit-tags` is `hit-smg`'s burst with `+set probe_tags 1` (recipe in
its header): `probe_combat.gsc`'s `tags()` links eight script_origins to
the target's bones and logs where they stand every frame from 8500 to
10000. Addresses lnxded unless named Mac.

- CoD2 1.3's game module has no `getTagOrigin`. VERIFIED, `strings` on
  `cod2_lnxded`. A `linkTo` on a player's tag works once the spawn's end
  frame has built the DObj; in the spawn's own frame it fails with
  "parent model 'xmodel/playerbody_german_africa01' is invalid".
  VERIFIED, the retail log.
- Script `bulletTrace` with `hitCharacters` stops on the body's capsule,
  not on its bones: `probe_fan 1`'s depths draw one upright cylinder about
  the origin with a rounded top, the rows from 32 to 54 above the origin
  equal to six digits. VERIFIED, a retail run. `Scr_BulletTrace` (Mac
  0x19bf2a) hands `G_LocationalTrace` no priority map. VERIFIED, the
  decompile. Its `surfacetype` there is `default`: the capsule's hit has no
  surface flags. INFERRED.
- `G_RunFrame` (Mac 0x1af284) runs the script threads, then
  `G_RunFrameForEntity` over every entity, then `ClientEndFrame`.
  VERIFIED, the call order. So a link moves in the entity pass after the
  frame's cmds and before its end frame, and a line logged at a frame's
  time holds what the frame before posed. INFERRED, the order. The pinned
  replay below matches retail at that offset. VERIFIED, the gate.
- Pinned to retail's snapshots (the target's playerstate set from each one
  before its frame runs, `cod2_hitpose_ab::
  retail_bones_follow_a_knocked_body`), vcod's bones stand within 0.011
  units of retail's in all 31 frames, through the stumble, its blend and
  the torso anim after it. VERIFIED, the gate. The 0.011 left is not
  explained.
- Without the crouched stumbles' window 11 frames go off, the left wrist
  by up to 6.2 units at 9000 and again from 9850, where the change back to
  the idle opens the window too. VERIFIED, the gate. Dividing by the float
  `moveSpeed` takes the frames past 0.002 from 23 to 16. VERIFIED, the
  gate.
- Retail's stumble share over the idle rises 0.125 a frame from the frame
  after the set, 1 at 400 ms. Its node time is the start phase plus each
  frame's `0.05 * rate / 0.6`, the rate off retail's own `trBase`.
  VERIFIED, a fit of vcod's pose on the capture (shares on a 0.01 grid).
- The capture does not replay through `cod2_combat_ab`. Its first round's
  packet ran before the target's cmds 8741..8765 on retail (the target's
  snapshot at 8800 has moved 1.548 units) and after them in the replay,
  which orders packets by their newest cmd. VERIFIED, the capture and the
  replay.

### 9.4 The frag

- `BG_EvaluateTrajectory`'s `TR_SINE` arm (lnxded 0x80df61f..0x80df6b6):
  `fild` of `at - trTime` over `fild` of `trDuration`, stored as a float;
  that float times the double pi at rodata 0x8154d30 (`0x400921fb54442d18`),
  doubled (`fadd st,st`), stored as a double and passed to libm `sin` (the
  `sin@plt` call, not `sinf` or `fsin`); the result stored as a float, then
  the vec-ma helper at 0x80e11b8 computes `delta * phase + base` with one
  float store per component. VERIFIED (the instructions). `vcod-cod2`
  mirrors it (`Trajectory2::sine`); an all-float `sin` differs by an ulp
  at 100 ms of a 2 s period.
- The throw matches to the bit: `pos` from the muzzle at
  `projectileSpeed` and `projectileSpeedUp`, `trTime` the frame.
  VERIFIED, `hit-throw`.
- `G_RunMissile` (Mac 0x1ca0e4): a bouncing missile (`eFlags` 0x1000000)
  whose trace ran clear or met a floor (normal z over 0.7, rodata
  0x326264) traces 1.5 down (0x3261b8). A world contact there replaces
  the trace, and the missile rides 1.5 above it, `trBase` z raised by the
  same, so `G_BounceMissile` reads the velocity at that trace's fraction
  of the frame. A trace that ran clear sets `groundEntityNum` 1023.
  VERIFIED, the decompile and `hit-throw`'s first bounce (z 65.625 over a
  floor at 64.125, the velocity to the bit). Trap: resting the grenade on
  the floor, or keeping 1022 in the air, breaks this.
- `G_BounceMissile` (Mac 0x1c9db0) reflects with -2 (0x3261e0), lifts 0.1
  along the normal (0x326388) with z only downward, and rests a bounce
  slower than 20 on a floor. VERIFIED.
- The second bounce strikes the target's body (9.5) and leaves along the
  normal retail's does: the blast, its damage and the target's words
  after it match. The flight after the body is off only in the last bits
  of `trBase` (81.89673 against 81.896774 at 10050, before the pose and
  the walk below) and `trDelta` (6e-5 at most). VERIFIED, `hit-throw`'s frames
  (`COMBAT_MISSILES=hit-throw`). Posed in retail's arithmetic
  (cod2-player-anims.md 11), `trDelta[2]` goes wrong in 3 rows where it
  went in 6, the rest as they were. VERIFIED, the gate. With the body's
  trace in `DObjTraceline`'s arithmetic (cod2-player-anims.md 12, word for
  word on retail's dumped traces) `trBase[2]` goes right in every row and
  `trDelta[2]` wrong in 6 again, the rest as they were. VERIFIED, the
  gate. With each anim time step stored as a float and the cross-fade's
  goal time as `cod2_lnxded` sets it (cod2-player-anims.md 7) `trBase` and
  `trDelta[0]` and `[1]` go right in every row, and `trDelta[2]` is off
  in 3, one bounce's (10200 to 10300) by a last bit: 43.12476 against
  43.124756. VERIFIED, the gate. This needs the target's idle clip on
  retail's clock (9.3); off it the flight was 0.01 to 0.9 off with the
  strike 0.19 along the throw's path. VERIFIED, the gate.
- The struck body's bones are retail's to the bit once the idle's node
  time steps by a stored increment (cod2-player-anims.md 7): a retake of
  the recipe under `tools/re/cod2_skel_gdb.py` matched all 61 traced bones
  of the four builds around the strike, where before the node time sat 16
  ulps high and 60 bones a few ulps off. VERIFIED (gdb, the replay of the
  retake). That closed `trDelta[1]` (6 rows). What is left (`trBase[1]`
  58, `trBase[2]` 3, `trDelta[0]` 6, `trDelta[2]` 3) comes after the pose:
  the box walk's floats against `DObjTraceline`'s stores, or the bounce's
  own arithmetic. INFERRED, the bones matching. With the walk in
  `DObjTraceline`'s arithmetic as well (cod2-player-anims.md 12) all four
  but `trDelta[2]` go right in every row, and its 3 are the 10200 bounce
  by a last bit. VERIFIED, the gate. So what is left is the bounce's own
  arithmetic, the bones and the walk matching. INFERRED.
- `G_BounceMissile` is lnxded 0x810d1a8. The hit time is
  `level.previousTime + (int)((level.time - level.previousTime) * fraction)`,
  the product on the stack and truncated under the control word or-ed with
  0xc00. VERIFIED, the instructions. The velocity comes off
  `BG_EvaluateTrajectoryDelta` (0x80df948): its `TR_GRAVITY` arm stores
  the seconds `(time - trTime) * 0.001f` (rodata 0x8154dbc) as a float,
  copies `trDelta`, and takes `t * 800` (rodata 0x8154dc0) off the copy's
  z on the stack, one store. VERIFIED, the instructions.
- The bounce's arithmetic, each float variable a store: `DotProduct`
  (0x810ecf2) sums on the stack; the reflection is `VectorMA(velocity,
  dot * -2, normal)` (rodata 0x815ae28; 0x810ec9e, each component `s n + v`
  on the stack, stored); `VectorLength` (0x810ed26) stores the square sum
  before libm `sqrt` and the root after (0x810ed64); the factor is
  `(perpendicular - parallel) * square + parallel` on the stack, `square`
  the stored `dot / -speed`, and `VectorScale` (0x810ec66) stores each
  product; the lift is `VectorScale(normal, 0.1f)`. VERIFIED, the
  instructions. vcod rounded `800 * t` to a float before the subtraction:
  that put the 10200 bounce's `trDelta[2]` a last bit off (43.12476
  against 43.124756), and with the z taken in one store `hit-throw`'s
  missile matches in every row; the bounce's own stores move no row.
  VERIFIED, the gate.
- `BG_EvaluateTrajectory` (lnxded 0x80df5d4) stores the seconds as a
  float, then runs `VectorMA` (0x80e11b8) on the stack with one store
  per component; `TR_GRAVITY` then takes `t * 400 * t` off the stored z
  on the stack (rodata 0x8154d38 400). VERIFIED, the disassembly. Trap:
  rounding the product and the sum each to a float put the first
  bounce's `trBase[1]` a last bit off retail's in 67 rows. VERIFIED, the
  gate.

### 9.5 The hit pose

The capture is `crates/cod2/tests/fixtures/hitpose/` (recipe in
`probe_hitpose.gsc`): a ppsh sighted and held, the gametype setting the
shooter's view on a new spot of a target that stands, crouches, lies
prone and strafes. Every round is logged and dropped, so nothing knocks
or flinches the body. Addresses lnxded unless named Mac.

- The server keeps each client's body in a `clientInfo_t` at `0x87035bc
  + client * 0x4b8`, which `ClientConnect` (0x80f8e7a) zeroes, keeping
  +0x4a4 (the anim tree). VERIFIED, the memset. Nothing in `ClientSpawn`
  clears it, so the legs and torso yaw swing from 0 at the connect and
  keep their history across lives. INFERRED.
- `ClientEndFrame` (0x80f7516), after `BG_PlayerStateToEntityState(ps,
  ent, 1, 1)`, runs `BG_UpdatePlayerDObj` (0x80dbeb0) and 0x80dbdbc: the
  angle updater 0x80da9c8, the conditions 0x80dafa6, then the legs and
  torso lerp frames (0x80da42a on the entity's `legsAnim` and
  `torsoAnim`), with no controllers. VERIFIED, the calls.
- The angle updater reads the view at ci+0x3e8, which `ClientEndFrame`
  copies from ps+0xe8, the unsnapped `viewangles`. VERIFIED, the copy and
  the read. The lerp frames measure the rate off es+0x18, `pos.trBase`.
  VERIFIED, the read.
- Both of `BG_PlayerStateToEntityState`'s snaps (`pos.trBase`,
  `apos.trBase`) truncate toward zero: each `fistp` runs under the control
  word or-ed with 0xc00 (0x80dfd2b, 0x80dfdc3). VERIFIED, the disassembly.
  The wire carries the same: the strafing target's x 1929.648 goes out
  1929. VERIFIED, the whole capture (in git at 3d5a0e8a4).
- `G_RunFrame` (0x810a13a) first steps every entity's anim tree by
  `level.frametime` times 0.001 (rodata 0x815ab4c) through 0x80920d0.
  VERIFIED, the loop and the constant. So a clip is sampled at its node
  time, as on 1.5's and UO's server (cod11-combat.md 3.1.4). INFERRED.
- A trace builds the body's skeleton through `G_DObjCalcPose` (0x811e3c0)
  only when none exists under the current `SV_ResetSkeletonCache`
  (0x8091edc) stamp, which `SV_PacketEvent` (each client packet),
  `SV_RunFrame` and 0x8096952 (once before the bots' cmds) bump.
  VERIFIED, the test and the calls. The build runs the entity type's
  controller hook, for a player `G_PlayerController` (0x80f729a):
  `BG_Player_DoControllers` with `level.frametime`. VERIFIED, the call.
  So the controls ease one frame per build, and a body nobody traces
  keeps them; the shooter's own look trace (`Player_UpdateLookAtEntity`,
  9.2) builds his target every frame. INFERRED.
- `DObjTraceline` (Mac 0x76600) skips every model whose bit is set in the
  DObj's `+0x1a` mask, and `BG_UpdatePlayerDObj` passes each attachment's
  `ignoreCollision` bit. VERIFIED, the test and the loop. The stock
  characters and `probe_combat.gsc` attach the head and helmet with it, so
  their boxes take no round and a head shot reads the body's own `j_head`
  box. VERIFIED, the capture: retail never logs `helmet`.

vcod: `Combat`'s `ServerBody` per client (reset in `Cod2Level::connect`),
`PlayerBody::animate` in `end_frame`, `PlayerBody::ease_controls` and
`PlayerBody::dobj_mats` (retail's anim calc and skeleton build word for
word, cod2-player-anims.md 11) once per stamp in `body_pose`,
`Cod2Level::packet` before each packet's cmds, and
`Character::ignore_collision` stripping the boxes in
`PlayerRig::assemble`. The look of a bot nobody follows
(`Cod2Level::look_at_bounds`) eases every body whose actor box it meets
before the world and builds no skeleton: its flag, which only a later
killcam shows, comes off the nearest body's bounds. Trap: a fresh body posed per trace (legs 18
degrees off the view, head and neck eased one step from 0) with the
helmet scored lands every point 0.5 to 2.7 units nearer the shooter and
moves the second round of `hit-head` and `hit-legs` to another bone.

- `SV_UserMove` (0x8090e34) runs every new cmd of a packet through
  `SV_ClientThink` (the call at 0x809113d) in one loop, so a shot falls
  between two of the target's packets, never inside one. VERIFIED, the
  loop. Each `ClientThink_real` (Mac 0x1a3d00) ends with
  `r.currentOrigin` set to `ps.origin` (after a `SV_LinkEntity` on the
  snapped `pos.trBase`) and `r.currentAngles` to (0, the view's yaw, 0),
  which the trace reads. VERIFIED, the stores.
- `SV_PointTraceToEntity` (Mac 0x1bf0e8; lnxded 0x809d0b1 reads the box)
  culls a body under a priority map by `actorLocationalMins` and `Maxs`,
  (-64, -64, -32) and (64, 64, 72) at lnxded 0x817db88 and 0x817db94,
  about `r.currentOrigin`, not by its bounds, then runs `G_DObjCalcPose`
  and `DObjTraceline`. VERIFIED, the decompile and `.data`. So the
  shooter's look-at builds the target's skeleton (and eases its controls)
  for any view within that box, and a bone past the bounds (a prone
  body's legs) takes rounds. INFERRED. vcod culls by the same box; no
  gate row moved with it. VERIFIED, the gates.
- `DObjTraceline` (Mac 0x76600) tests each box's circumscribed sphere
  first: `XModelLoad` (Mac 0xbb616) stores the box's centre and `|maxs -
  centre|^2` beside it. VERIFIED, the decompile. The test only skips boxes
  that cannot be struck nearer. INFERRED. The walk's arithmetic on lnxded:
  cod2-player-anims.md 12.

`game::cod2_hitpose_ab`'s capture is a retake of the recipe under
`tools/re/cod2_trace_gdb.py` (2026-11-16), its traces in
`crates/cod2/tests/fixtures/trace/poses.txt`. The gate traces each round
along the line retail's `SV_PointTraceToEntity` took (of the frame's
struck traces, the one whose contact sits nearest the logged point): all
72 rounds strike retail's bone at retail's fraction, word for word, and
their 3672 traced bones are retail's words. VERIFIED, the gate. The gate
runs the target's cmds in whole packets, those its log sends by the
shooter's packet carrying the shot's cmd (by the newest cmd each packet
carries, the target's first on a tie). On the capture before it, running
them up to the shot's cmd time instead split a packet and put the
strafe's four rounds 0.08 to 0.26 off (20500, 20850, 21000, 21100); by
packets they sat within 0.009. VERIFIED, the gate. That order is the
harness's guess at the arrival, the two clients' cmd times being no one
clock: in two of six retakes a strafing round on its dumped line met the
body where it stood before a target packet retail had run first (the
dump's origin for the round is the later one), 5 and 22 units along; the
other four, the gate's capture among them, have no such round. VERIFIED,
the dumps.

Posed in retail's arithmetic (cod2-player-anims.md 11) no round moved
bone and both rows below stay. VERIFIED, the gates. So what is left is
the pose's inputs (the clips' node times, 15.7 of cod2-protocol.md, and
the controls) or the box walk's own floats, not the walk and the build.
INFERRED.

The capture before the retake left 13400 in the gate's `GAPS`, crouched
and still, 0.0204 along the line, which the gate drew along the logged
direction through the logged point. The round met the left thigh's box on
a grazing face (normal against the line -0.195), where the log's 0.01 in
x and y moves a hit by up to 0.0248 along the line. INFERRED, the
arithmetic. Drawn from the shooter's eye through the point (below) it sat
at -0.020 still. VERIFIED, the gate. So it rested on the log's rounding,
which a dumped line has none of. INFERRED. On the old capture neither row
moved with the phase rule (9.3's variants). A legs node that faded to 0
restarts; one that kept its node time instead put 18 of its 67 rounds
off. VERIFIED, the gate.

Row 16950 of `game::cod2_antilag_ab`'s first capture (in git at 3d5a0e8a4,
`antilag/antilag.txt`), now closed: the target stands still
3 s after a strafe and retail's round strikes `torso_lower`. The gate's
line, along the logged direction through the logged point, first clipped
a corner of `j_thumb_ri_2`'s box, a 0.4-unit chord 4.7 units before the
torso. VERIFIED, the gate. The same line 0.02 units across clears it.
VERIFIED, a run of the gate. The logged direction is not the round's:
`G_Damage` takes the view's forward (2.4), and `Bullet_Endpos` turns the
round off it by the spread (2.3). On the hit pose retake's dump the round
at 11200 runs (-0.0497, -0.9523, -0.3011) from the eye (1937, 1888,
124.125) where its log prints (-0.0473, -0.9523, -0.3015), the forward
the look-at's line of that frame takes. VERIFIED, the dump. The antilag
gate now draws each round from the shooter's eye
(`Cod2Level::player_view_origin` on his snapshot of the frame) through
the logged point, and 16950 strikes `torso_lower`; no other round of the
three antilag captures moved. VERIFIED, the gate.

The box walk is retail's word for word now (cod2-player-anims.md 12):
neither row moved with it, and no other round moved by more than 0.001
along its line. VERIFIED, the gates. So both rows rest on the pose's
inputs. INFERRED.

Both replays left out a build retail runs every frame: the shooter's
look-at (`Player_UpdateLookAtEntity`, 9.2) builds the target whenever his
view meets its actor box, so its controls ease once a frame, and the
gates keep the shooter out of the level. A fresh antilag run dumped
under gdb (`tools/re/cod2_trace_gdb.py`) traces the target at every frame
from 7050 to 17350, twice at a round's frame under two stamps (the
look-at's, then the round's packet's), each a new build (0x811e3f9).
VERIFIED, the dump. The gates now run that look-at off the shooter's
captured playerstate after each frame (`Cod2Level::look_trace_from`). On
the fresh run it moved the one round off retail's bone (13350, a miss for
`right_arm_lower`) onto it, and that body from 1.3 units off retail's to
a few ulps. VERIFIED, the gate. On the two old captures no row moved.
VERIFIED, the gates.

16950 was not the log's rounding: each of 363 lines through points
within the log's last digit of the round's (x and y in steps of 0.001
over 0.005 each way, z 0.0005 each way) still clipped the thumb first.
VERIFIED, a run of the gate. Each ran along the logged direction, the
error above. Nine fresh antilag runs under `tools/re/cod2_trace_gdb.py`,
replayed on the anim rate of cod2-player-anims.md 7, pose every traced
bone of their 320 rounds to retail's word, the still body 3 s after the
strafe included; one has the old capture's legs anims to a frame (the
idle blip at 13150, the idle from 13950). VERIFIED, the dumps. So the
hand was not off. INFERRED.

`game::cod2_antilag_ab`'s capture `antilag-gdb` (its header the
recipe, the first capture's under `GDB_PY`) is that fresh run, its traces in
`crates/cod2/tests/fixtures/trace/antilag-gdb.txt`. All 42 rounds take
retail's rewound origin and bone, and every round's traced bones are the
ones retail's `DObjTraceline` read, word for word (2142 bones). VERIFIED,
the gate. Its other, `antilag-slow`, is the recipe under
`tools/re/cod2_gdb_all.py`, whose breakpoints slow the server into frames
with no snapshot between (cod2-player-anims.md 7): its 26 rounds alike,
word for word (1326 bones). VERIFIED, the gate. The eight
rounds a frame or two after the target's `legsAnim` changes (9150 and
9200 after 9100's, 9800, 10350, 11600, 12200, 13350, 14250) had every
bone from `j_mainroot` down up to 7e-3 units off, the look-at's build of
those frames alike, and back within the bound two to four frames on.
VERIFIED, the gate and the dump. That was the cross-fade's weights: CoD2's
setter takes the goal time off the raised weight (cod2-player-anims.md 7).
With it all eight match, the first three word for word. VERIFIED, the
gate. The four rows the gate then held (13150, 13550, 13700, 13800, up to 3e-5
off in one bone, retail's index 21) and the few ulps most rounds sat off
from 10100 on were the rate: a word off now and then, as vcod took the
measure's seconds as a stored float (cod2-player-anims.md 7). With
retail's arithmetic every bone matches and the gate holds no tolerance.
VERIFIED, the gate. The hit pose gate's 18050 moved from 0.014 to -0.002
along its line with the setter's goal time, its 13400 and the antilag
16950 not at all; with the rate, the movetype condition and the frames
with no snapshot none of the three moved, nor `cod2_combat_ab`'s
`hit-throw`. VERIFIED, the gates. The two rows closed on their lines
(above), `hit-throw` on the gravity velocity's store (9.4).

### 9.6 The aim block and the game's `rand()`

Addresses are lnxded unless named Mac. `cod2_lnxded` is an unoptimized
gcc build: each assignment to a float is a store, each expression runs on
the x87 stack. VERIFIED, the disassembly of every function below.

- `ClientThink_real` (0x80f5d2e, Mac 0x1a3d00) runs the block before
  `Pmove`, on the cmd's ms (`level.time - commandTime` clamped to 200;
  under 1 the whole think returns). VERIFIED, the calls and the stores:
  - `BG_CalculateViewAngles` (0x80f24c8) into offsets added to
    `ps.viewangles`;
  - `BG_CalculateWeaponPosition_Sway` (0x80f2524) at scale 1.0 on the
    gclient's +0x284c (the last view), +0x2858 (offset) and +0x2864
    (angles);
  - `BG_CalculateWeaponAngles` (0x80f1c60) on a copy of +0x2870..+0x2898
    written back after;
  - when `ps.weapon` is `aimDownSight` (+0x32c), `fWeaponPosFrac` is not 0
    and `adsOverlayReticle` (+0x278) is `none`, the shot's angles are
    `AxisToAngles(AnglesToAxis(weapon) * AnglesToAxis(view + offsets))`
    (`MatrixMultiply` 0x80a58f2), else the view plus offsets; pitch and
    yaw go to +0x27d8, +0x27dc.
- The state lives at gclient +0x2840..+0x289c. VERIFIED, the offsets and
  the memset's span:

  | Offset | Field |
  |---|---|
  | +0x2840, +0x2844, +0x2848 | damage kick's time, roll, pitch |
  | +0x284c, +0x2858, +0x2864 | sway's last view, offset, angles |
  | +0x2870 | movement tilt |
  | +0x287c | idle factor |
  | +0x2880 | gun spring's angles |
  | +0x288c | gun spring's speeds |
  | +0x2898 | idle clock (int, stepped by the view's and the weapon's idle) |

  `ClientSpawn`'s memset zeroes it (9.2).
- `ClientSpawn`'s own `ClientThink_real` (9.2, 100 ms) runs the block too,
  on empty hands: the idle clock starts at 100, the stance factor at 0.05,
  and the sway takes the spawn's view. VERIFIED, by replay: the rifle
  rounds' forwards match retail's to the printed digit only with it, the
  forward's z 1.6e-5 off without.
- `BG_CalculateViewAngles`: the damage kick (0x80f1d52: up over 100 ms,
  down over 400, scaled `1 - 0.5 frac`), an overlay's idle drift and walk
  bob (0x80f1ede, 0x80f21ba), the sighted view bob (0x80f237e: `frac *
  adsViewBobMult` (+0x288) of the vertical and horizontal bob at the flat
  speed, capped at 45, off a turret). VERIFIED.
- A scoped round leaves along the view with the overlay's drift on it: the
  offsets go to +0x27d8 whether or not the multiply runs. VERIFIED, the
  stores and `hit-scope` (`kar98k_sniper_mp`, five sighted rounds at a
  target 223 units off, recipe in its header). Off its spawn's view of pitch
  5.114 and yaw -93.593 the two standing rounds leave at 5.251, -93.742 and
  5.123, -93.754; the one with the breath held (`holdBreathScale` 0.25) at
  5.114, -93.594; the ones walking up and back carry the sighted view bob
  too. The gate replays all five to the log's digits, and without the drift
  four miss retail's points. VERIFIED. `adsBobFactor` is 0 on the four stock
  scopes, so the overlay's own walk bob (0x80f21ba) is 0 at a frac of 1 and
  no capture shows it. VERIFIED, the weapon files.
- The drift on the picture is the same wave on another clock: `ClientSpawn`
  zeroes the server's, `CG_Respawn` keeps the client's (cod2-hud.md 18). So
  retail's round can leave off the picture's centre by up to twice the drift.
  INFERRED, no client was run against it. vcod's client starts our own clock over
  too, at the 100 `ClientSpawn` leaves the server's at, so that a round goes
  where the scope points. A demo's and a followed player's keep retail's.
- `BG_CalculateWeaponAngles`, less the sway's angles. VERIFIED:
  - the lean roll, `frac * adsAimPitch` (+0x46c);
  - the movement tilt (0x80f0d74: the stance's `*Rot` past its
    `*RotMinSpeed`, eased at `posRotRate`, at least 0.1 a second);
  - the idle drift (0x80f11b0: `hipIdleAmount` or 80, blended to
    `adsIdleAmount` by the frac, times the stance factor eased at 0.5 a
    second; the clock steps by `(int)(1000 * ms * speed)` under a
    truncating control word; sines of the clock at 0.0005, 0.0007 and
    0.001 on roll, yaw, pitch times a hundredth);
  - the walk bob (0x80f14aa: the cycle a quarter turn past
    `BG_GetBobCycle`, at 0.16 of the speed, capped at 10);
  - the damage kick (0x80f166c);
  - on an `aimDownSight` weapon the gun spring (0x80f1a6a:
    `BG_CalculateWeaponPosition_GunRecoil_SingleAngle` 0x80f1862 on pitch
    then yaw in 0.005 s slices, cod2-weapons.md's recoil keys).
- The 0.01 to 0.02 degrees the rifle rounds sit off the bare view are the
  idle drift. VERIFIED, by replay.
- The spring is kicked by `BG_WeaponFireRecoil` (0x80f095a) from
  `G_PlayerEvent` (0x80f7b38), which `g_smoothClients`' entity copy
  (0x80f56f8) runs after `Pmove` for each new event; events 158, 159, 160
  and 175 kick. Four `G_random()` draws: view pitch, view yaw (both
  dropped), gun pitch, gun yaw, each `min + (max - min) * G_random()`,
  stored. The view kick takes the `ads` ranges at a frac of 1.0, the gun
  kick at any frac above 0. The scale is 1, or 0.01 times
  `*GunKickReducedKickPercent` while `weaponRestrictKickTime` is above 0.
  VERIFIED, the decompile; the Mac build's branches differ.
- `G_random` (0x80a3774) is `rand()` over 2147483648.0 (rodata 0x814cfe4),
  on the stack. VERIFIED. `G_InitGame` (0x8109096) seeds `srand` with its
  second argument, which the caller (0x80925e6) takes from
  `Sys_MillisecondsRaw` (0x80d5e20): `tv_sec * 1000 + tv_usec / 1000` of
  `gettimeofday`, the wall clock in ms, cut to 32 bits. VERIFIED, the
  decompile.
- Nothing seeds per shot or per frame: the one glibc `rand()` runs on from
  `G_InitGame`'s `srand` (0x810911e) for the whole level. VERIFIED, the
  15 `call rand@plt` sites and the two `srand@plt` ones. 0x80925e6 is
  reached from 0x80926b0 (a spawn, from `SV_SpawnServer` 0x8093520 at
  0x80938ad) and from 0x809267e (`G_ShutdownGame` then the init with
  restart 1, from `SV_MapRestart` 0x808be3e at 0x808bf7e), so a
  `fast_restart` reseeds too. VERIFIED, the calls.
- `G_InitGame` hands the same seed to `Rand_Init` (0x80aaa76) right after
  `srand`: `holdrand` at 0x817e338 (2.6.1), which `randomInt` (0x8113ca4
  to 0x80aaada) and `randomFloat` (0x8113cfe to 0x80aaa84) draw from
  beside the rocket's wobble. VERIFIED, the disassembly. So a script's
  draws never move glibc's stream, but they do move a rocket's wobble.
- `SV_SpawnServer` seeds `srand(Sys_MillisecondsRaw())` itself (0x80936ac)
  and draws `checksumFeed` off it (`rand() << 16 ^ rand()` xor
  `Sys_Milliseconds()`, 0x80936b1, 0x80936bb) before the game's init
  reseeds. VERIFIED, the disassembly.
- The engine draws from the same stream. `SV_GetChallenge` (0x808d18e)
  takes `rand() << 16 ^ rand()` xor `svs.time` (0x808d25f first, shifted,
  then 0x808d269), so each `getchallenge` during a level moves the game's
  draws by two. VERIFIED, the disassembly and the trace below. A loose
  (not iwd) file's open draws one at 0x80a0081 (`rand() + 1` into
  0x849fd70, under 0x809f958): the probe's gametype, once at the process's
  start and once inside `G_InitGame`. VERIFIED, the trace. What 0x849fd70
  is for is not known.
- `tools/re/cod2_rand_trace.c` (an `LD_PRELOAD` shim; `RAND_TRACE=1` in
  `tools/run_probe_cod2.sh`) logs every `srand()` and `rand()` with its
  call site and `level.time` (0x864c56c, stored by `G_RunFrame`). The
  `combat/hit-spray` trace (a thompson at the hip from 110 units, the
  target under `probe_noknock`): `SV_SpawnServer`'s seed and two draws,
  `G_InitGame`'s seed and the loose file's draw, two at each client's
  challenge, then per round at the hip, standing or crouched, seven: the
  torso fire event's pick (0x80d977a, `BG_AnimScriptEvent`), the
  spring's four (`G_random` 0x80a377a, drawn at `fWeaponPosFrac` 0 too),
  `Bullet_Endpos`' two. The jump's and the land's anim events draw one
  each (0x80d977a, at 11750 and 12350). The burst fired walking backward
  draws six a round, no torso pick. VERIFIED, the trace. Its fire event
  meets no clause with a command. INFERRED.
- The other sites, not met in a capture so far: `rand()` at 0x80d9698
  (under 0x80d9600), 0x80d99a9 (0x80d9920), 0x8105194 (0x8105072),
  0x8106756 and 0x81067c5 (0x81064de), 0x810d17f (0x810cf4c), 0x811e82c
  (0x811e78a), 0x811f94e (0x811f844); `G_random` from 0x80a3792
  (`G_crandom`), 0x80f095a (`BG_WeaponFireRecoil`, eight call sites,
  four draws a kick in the trace), 0x810175a, 0x8105072, 0x81064de, 0x810cf4c, 0x811fa70
  (`Bullet_Endpos`' pair) and 0x809676c, nine a call, which steps a
  test client's cmd. VERIFIED, the call sites; their callers' names are
  not.
- `BG_AnimScriptEvent` (0x80d96ee) draws `rand() % n` for every matching
  clause with a command, one command or more. VERIFIED. So a fire event's
  torso anim draws once inside `Pmove`, before the spring's four.
  INFERRED, the call order; VERIFIED, by replay below.
- A held burst draws seven a round: the torso event, the spring's four,
  then `Bullet_Endpos`' two in `ClientEvents`. VERIFIED: glibc `rand()`
  seeded 1679727541 (wall clock 1792681089973 ms) gives `hit-smg`'s six
  rounds' spread draws, read back off their points, at draws 10, 17, ...
  45. The replay pinned there (`Combat::pin_rand`, the gate's `SEEDS`,
  five draws before its start) sends every round along retail's forward
  to the printed digit and through retail's line. `recover_spread_seed`
  (`crates/server/src/game/cod2_combat_ab.rs` at commit `e4203eef5`, ignored,
  `COMBAT_SEED_FROM`/`_TO` in Unix seconds) was the search; a capture
  under `RAND_TRACE=1` logs its seed.

vcod: `vcod_cod2::pmove::aim` (`AimState::fire_angles` in
`Cod2Level::client_think` and the spawn's think, `AimState::fire_recoil`
from `Combat::fire_recoil` after the step), the damage kick in
`damage_feedback`, and `Combat::rand` the one `rand()`, glibc's
(`GameRand`): the torso events' picks, pmove's own events' picks
(`AnimInput::pick`), the spring, the spread, the grenade's tumble, the
death anim, and a level's challenges (`Cod2Server::get_challenge`). Each
level's load seeds it and the script's draws with `Carry::seed`, which
`Cod2Server` takes off its engine's generator, not the wall clock
(`pin_game_seed` fixes it).

`cod2_combat_ab` seeds both generators with a traced capture's seed at
the load, so the spawns' script draws take `holdrand` from it, pins
glibc's draws before its start off the trace, and compares the level time of every later draw with
retail's (`rand draws`). `hit-spray` replays clean: its 15 rounds strike
retail's points, its world impacts retail's, and its 103 draws each fall
in retail's frame. VERIFIED, the gate. Without pmove's jump and land
draws the stream runs one draw behind from 11750 and the rounds after it
leave along other lines. VERIFIED, the gate. Without `probe_noknock` the
knocked target's later rounds struck up to 3.6 units off retail's points,
each along the round's own line. VERIFIED, a capture and its replay. The
cause is where the shots' packets fell among the target's cmds, which the
log does not keep (9.3, "The knocked body"); no single shift of one
client's packets put them right. INFERRED. Open:

- the shellshock scale on the sway;
- the loose file's draw and the test clients' (0x809676c), which vcod does
  not make, and the sites above no capture has met.

`hit-smg-far` and `hit-turret`, first captured untraced, had rounds that
mostly strike the world, whose impact events carry whole units, too
coarse at 1340 units for the seed search: 45 and 326 rows off retail
under the unseeded stream. Both are retaken with the trace (recipes in
their headers): `G_InitGame`'s seed is 3506044450 and 3506025739, and the
gate pins it and the draws before its start off the trace. Both replay
with no row off retail, every draw in retail's frame. VERIFIED, the gate.
The last `hit-smg-far` row was the range's damage, 16 where retail's
truncation gives 15 (2.4). The old `hit-turret`'s rounds struck the
corpse from a second after the death and knocked it along
(cod2-turrets.md 11); the retake's pass it as vcod's do, and its one
later round on the corpse (12650) strikes where retail's does.

### 9.7 The rocket and the melee

`hit-rocket` (in git at 3d5a0e8a4; its retakes below hold its scene) and
`hit-rocket-wall` (recipes in their headers): a panzerschreck shooter
with the target 45 units to its left. It waits out the spawn's reload,
sights 90 degrees off the target and fires one rocket, raised 40 (into
the sky) or 30 (into a wall), waits out the reload, then swings at the
target seven times, stepping in between some and turning 15 and 30 off it
for the last two. `hit-rocket-wall`'s
target left before the swings.

- Retail's spawn hands the panzerschreck an empty clip and 4 in reserve,
  then reloads for 4 s: `setWeaponSlotWeapon` runs `Add_Ammo` with
  `startAmmo` (0) less the reserve held, and `giveMaxAmmo` tops up the
  reserve alone. VERIFIED, the captures' `A[2]=4` with `C[2]` 0 and
  `weaponstate` 5, and the Mac decompile (0x1c0a08, 0x1c2a02, 0x1b0e30).
  vcod's 1.1 shape (a full clip on both) put the replay's shooter a
  reload out of step.
- The rocket: `trTime` 50 ms before the frame (15250 in a frame at
  15300), `s.time` 50 after, `eFlags` 0x400, `apos` stationary.
  VERIFIED, the captures.
- `hit-rocket`'s rocket wobbles ten times before it leaves through the
  sky at 16550: at 15800, 15950, 16050, 16150, 16250, then every frame to
  16500. Each `trBase`, `trDelta` and `apos.trBase` matches vcod's to the
  bit. VERIFIED, the gate.
- `hit-rocket-wall`'s wobbles twice and strikes a wall at 16300: `eType`
  0, `eFlags` 0x422, `trBase` (461, -125, 214) snapped, `trTime` 0,
  `surfType` 15, `EV_ROCKET_EXPLODE` with parm 0x20. VERIFIED, the
  capture and the gate.
- The seeds. The first wobble's `trDelta` against the launch's fixes its
  three `flrand` draws (one triple replays exactly), a 2^17 search the
  32-bit `holdrand` behind them, and walking that back lands on a value
  inside the run's wall clock with no draw between: 3500530290
  (`hit-rocket`, wall clock 1794501892722 ms) and 3500459442
  (`hit-rocket-wall`, 1794501821874). VERIFIED, `recover_rocket_seed`
  (beside 9.6's search).
  Pinning glibc's `srand` to the same seed 5 draws in puts both
  launches' spread, and so their whole flights, on retail's. VERIFIED,
  the gate (`SEEDS`; every other skip from 0 to 40 fails). So
  `G_InitGame` seeds the two generators alike, and nothing drew
  `holdrand` before the rocket. VERIFIED.
- The melee: four swings land (`torso_lower`, 121, 121, 121 and 120
  after the location's multiplier) at retail's points within the log's
  digits, each with its `EV_MELEE_HIT`; the three that miss meet nothing
  in reach and raise nothing, as retail's. VERIFIED, the gate. The damage
  rolls come out right only from the pinned glibc stream. No capture has
  a swing meet the world or an entity (`EV_MELEE_MISS`), or a corner
  trace make the contact.

The captures below are traced (`RAND_TRACE=1`) and the recipes head each
file.

- `hit-rocket-rand`: `hit-rocket`'s script with `probe_rand 3` and
  `probe_noknock 1`. The shooter's spawn logs three rounds of
  `randomInt(32768)`, `randomIntRange(-500, 500)`, `randomFloat(1000)`
  and `randomFloatRange(-1, 1)`; all twelve values are `irand` and
  `flrand` off `holdrand` seeded with `G_InitGame`'s `srand` seed, and
  the rocket's first wobble draws the thirteenth. VERIFIED, the gate: the
  values print alike and every wobble's `trDelta` matches to the bit. So
  the script's builtins and the rocket share `holdrand` (2.6.1).
- `hit-rocket-stable`: the same with `probe_stable 1`, the spawn calling
  `setStableMissile(1)`. The rocket flies its whole flight on its launch
  `trDelta` and `trTime`; no wobble. VERIFIED, the capture and the gate.
- `hit-rocket-cover`: a rocket aimed at a target 400 units off strikes
  mp_toujane's `vehicle_panzer_ii_static` (a `misc_model` at 77 1060 -6)
  about 155 units from the target, `surfType` 13, `EV_ROCKET_EXPLODE`. The
  target takes nothing: every `CanDamage` probe meets the static model.
  VERIFIED, the capture; vcod's probes clipped only the world and dealt
  316 before they went through `locational_trace` (7).
- `hit-rocket-body`: a rocket at the target 223 units off (`hit-smg`'s
  spots, `probe_noknock 1`). The target takes `MOD_PROJECTILE` 1000 with
  hit location `none`, the direction the rocket's `trDelta` as it is
  (-186, -1984, -159), and no splash; the shooter, 225 units from the
  blast, takes `MOD_PROJECTILE_SPLASH` 105 with `dflags` 1. VERIFIED, the
  capture. So the blast passes the struck body (2.6) and truncates (7).
- `hit-melee`: a kar98k shooter 50 units from the target (`probe_noknock
  1`) swings with the view turned 10, 14, 18, 22, -14, -18 and -22
  degrees off it, then at the floor (turned 90, pitched 60 down), then at
  a `script_model` of `xmodel/crate01` (`probe_model`) 36 units behind.
  Six of the seven body swings land, and five of those through a corner
  trace: the contact sits off the view's line (the swing at 14 meets
  `torso_upper` 0.97 along x where the forward's x is 0.90). The 22 swing
  meets nothing. The floor raises `EV_MELEE_MISS` with `otherEntityNum`
  1022, the crate `EV_MELEE_MISS` with its number (619); neither takes
  damage or draws `rand()`. VERIFIED, the capture and the gate: each
  swing's event, hit location, damage and roll as retail's.

#### 9.7.1 The melee's contact on a still body

A swing's contact on a body that stands still lands on retail's digits
only when the body's idle runs at retail's phase. Every body contact in
`hit-melee` and `hit-rocket-rand` and each `eventParm` print retail's
digits, the last within 0.0001. VERIFIED, the gate. Three rules hold it:

- `Melee_Trace` (Mac 0x1c823a) traces from `G_GetPlayerViewOrigin` along
  `G_GetPlayerViewDirection` under `bulletPriorityMap`, mask 0x2802831.
  VERIFIED, the decompile.
- A body whose playerstate carries no legs anim in its stance's idle is
  posed with no clip: retail sets none at the spawn's own end frame and
  starts the idle at the next one (cod2-player-anims.md 7). VERIFIED (gdb,
  the gate). `BG_RunLerpFrameRate` (Mac 0x183492) gives a new legs clip a
  start time (`XAnimSetTime`) only when it loops, has a non-zero
  `moveSpeed` (+0x44) and its node's weight reads 0; an idle's
  `moveSpeed` is 0, so its set takes no time of its own. VERIFIED, the
  decompile.
- Retail runs a client's `begin` between frames and the script's `spawn`
  in the next `G_RunFrame`, whose `ClientThink_real` stamps `commandTime`
  with that frame's time: every capture's first playing snapshot carries
  a `commandTime` equal to its own time. VERIFIED, the fixtures. The
  replay begins each client in that snapshot's frame. Begun a frame
  earlier, the target's `pb_stand_bombplant` read 0.67 at the 19350 swing
  against retail's 0.64 under gdb. VERIFIED (gdb).

The contact is that sensitive to the phase: `pb_stand_alert` (legs 153,
100 frames at 30 fps, a 3.3 s loop) sampled 100 ms off moves
`hit-melee`'s contacts by up to 0.157 units along the swing's line.
VERIFIED, the gate with a test-only shift of every node frame.

#### 9.7.2 The look-at flag on a turned body

In `hit-melee` and `hit-throw` the target's `pm_flags` 0x200000 (its
look-at trace meeting the shooter, 9.2) matches retail's every snapshot
on four rules, each read off retakes under gdb
(`tools/re/cod2_skel_gdb.py` with `CODSKEL_BT=1`). VERIFIED, the gate.

- `Player_UpdateLookAtEntity` (lnxded 0x812200a) is called inside
  `ClientEndFrame` (0x80f7516) at 0x80f7803, before
  `BG_PlayerAnimation` (0x80f7aac), one client at a time. VERIFIED, the
  disassembly; every per-frame build of a body returned through
  0x80f7808. VERIFIED (gdb). So the target's (slot 0) trace meets the
  shooter's body before the shooter's anims step that frame, and vcod
  runs it there too.
- The build reads the `clientInfo_t` the body's last end frame filled
  (its view copy at ci+0x3e8): at 21050 retail's shooter controls were
  its 21000 ones while its playerstate view had turned 90 degrees.
  VERIFIED (gdb). vcod poses a traced body off that copy, not the live
  playerstate.
- A body with no DObj is clipped as its temp box model:
  `SV_ClipMoveToEntity` takes `Com_GetServerDObj` (0x8062bc4) and on
  null (0x809cfbb) traces the capsule of `r.mins` and `r.maxs` about
  `r.currentOrigin` with no part (0x809d24f..0x809d372). VERIFIED, the
  disassembly. A spawning client's first build came the frame after its
  spawn: its DObj appears at its first `G_RunFrame` end frame
  (`G_DObjUpdate` 0x811e37e at 0x80f7a5c), after the lower slots' traces.
  VERIFIED (gdb, no build of the spawning body in its spawn frame);
  INFERRED, that the spawn's own end frame makes none because the
  script sets the model after `spawn`.
- `ClientSpawn` (0x80f910e) sets the view to the spawn's whole angles
  (`SetClientViewAngle` 0x80f85d8 at 0x80f940e) and ends in
  `ClientEndFrame` (0x80f947b), so the swings step twice in the spawn's
  frame: the anim dump reads two end frames for the spawning client at
  one level time (legs 0, then 650), and the shooter's first build
  carried a torso pitch two steps in (14.2 at `clientInfo_t` +0x3b8).
  VERIFIED (gdb, the disassembly). vcod's spawn sets the whole angles
  and runs that end frame, so its swings step twice too.
