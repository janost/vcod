# The client console (CoD 1.1 MP)

The retail client's drop-down console, read out of `CoDMP.exe` 1.1 (image
base `0x00400000`, md5 in `cod11-events-and-fx.md`) and pak4's
`scripts/gfx.shader`. Addresses are virtual. `CoDMP.exe` has no symbols;
function names follow the Quake III functions of the same shape. Floats
are read out of `.rdata` at the address given. vcod's implementation is
`crates/client/src/console/`.

## 1. Toggle and focus

`toggleconsole` is registered at `0x408a90` (VERIFIED, the string at
`0x5686f0` passed to the command registrar `0x428840` with `0x4083a0`).
Beside it the same function registers `messagemode`, `messagemode2`,
`messagemode3`, `clear` and `condump`, and the cvars `scr_conspeed`
(default `"3"`, the string at `0x568730`), `con_debug` and `con_restricted`
(VERIFIED).

The key handler at `0x40dc30` (`CL_KeyEvent`) compares the key number
against `0x60` (`` ` ``) and `0x7e` (`~`) ahead of the bind lookup and calls
`0x4083a0` on a press of either (VERIFIED, the two compares and the call at
the top of the function). Both keys open the console whatever they are
bound to; the stock `config_mp.cfg` also binds both to `toggleconsole`.
INFERRED, off the branch order: an auto-repeat of either key is dropped while
the console or a message field holds the keys.

`0x4083a0` clears the input field and flips bit 1 of the key-catcher word
`0x155f2c4` (VERIFIED, the 64-dword clear of `0x142f65c` and the `xor 1`).
INFERRED: while that bit is set the key handler routes keys to the console
field instead of the binds, which stops game input. Escape with the console
up does not close it: in game the handler opens the menu under it and the
console stays down (`cod11-front-end.md` section 13). With no game up the
main menu is always open under it, and Esc reaches that (the same
section). vcod matches both on CoD1; a CoD2 or CoD4 install with no game up
closes the console on Escape.

## 2. Entering a line

The console field's key handler is `0x40d050`. On Enter (key `0x0d` or
keypad Enter `0xbf`):

- VERIFIED, the format strings: the line is echoed as `]%s\n` (`0x5679c8`),
  and a line with no leading `\` or `/` is rewritten as `\%s` (`0x5679d0`)
  first when the client is not in game.
- INFERRED, off the branches at `0x40d22b`..`0x40d2b7`: a line with a leading
  `\` or `/` runs as a command without that character; in game (`cls.state`
  at `0x155f2c0` equal to 6) any other non-empty line runs as
  `cmd say <line>` (chat; the string `cmd say ` at `0x5679b4`); an empty
  line does nothing. Out of game the rewrite makes every line a command.
- VERIFIED: history is a 32-entry ring (`& 0x1f` on the index at
  `0x40d2cd`), each entry a copy of the 0x47-dword field record; the field
  text is 256 bytes (the 0x40-dword clears).

Tab (key 9) calls `0x40ce80` (VERIFIED, the compare and call), which is the
completion. INFERRED from the `    %s\n` format at `0x5679d4` beside it: a
prefix with several matches lists them, four spaces in.

The rest is Q3's shape, and vcod follows it: an unknown command is forwarded
to the server while connected, except a `+` or `-` one, and prints
`Unknown command "%s"` (VERIFIED, the string) otherwise. `Not connected to a
server.` and `usage: connect [server]` are VERIFIED strings; which command
prints which is INFERRED from Q3.

### 2.1 CoD2 1.3 and CoD4 1.7

VERIFIED (the instructions): both send a line without a slash as chat too,
as `cmd say <line>`, and both leave out one whose first four bytes are
`rcon` (case-sensitive): it is echoed and kept in the history, and nothing
runs.

- VERIFIED (the instructions), CoD2 (Mac `Console_Key` 0x1405ce;
  `CoD2MP_s.exe` 0x40ac89..0x40ad42): 1.1's rule. With the client state
  (Windows 0x609fe0) other than 8 the line is rewritten with a `\` first,
  so it runs as a command. The `rcon` test is 0x40aa40.
- VERIFIED (the instructions), CoD4 (`iw3mp.exe` 0x467485..0x467547): the
  line is chat unless 0x4686c0 finds no client at state 3 or later, so
  already while it connects. With none it runs as a command, but a line
  that starts with `quit` (0x6d00d0) or `kill` (0x6c7acc) still takes the
  chat arm. The `rcon` test is at 0x4674fe..0x467526.

vcod: chat from the first drawn snapshot on, on every game
(`App::client_active`), and a held-back line returns to the field with its
slash (`console::rcon_typed_as_chat`), in any case of letters and on CoD1
and UO too.

The letters. VERIFIED (the instructions): `Field_CharEvent` (CoD2 Mac
0x140004, CoD4 0x4665a0) stores the low byte of any character from 0x20 up,
so bytes over 0x7f land in the console and the say field; `CL_CharEvent`
(Mac 0x140194, CoD4 0x468490) drops `` ` `` and `~` before that. That
Windows hands a letter over as its code page's byte is INFERRED. vcod:
Latin-1 on CoD2 and CoD4, ASCII on CoD1 and UO, whose servers turn a byte
over 0x7f into `.` (`console::typed`).

### 2.2 Paste

`Field_Paste` is `0x40c870`: every byte of the clipboard's text goes through
the character handler `0x40ca70`. Two keys call it, Shift with Ins or the
keypad's Ins (`0x40c8d9..0x40c8f6`) and the character `0x16`, Ctrl+V
(`0x40ca89..0x40ca91`). `Sys_GetClipboardData` (`0x463300`) takes `CF_TEXT`
and cuts it with `strtok` at a newline, a return or a backspace
(`0x55c924`), so the first line that is not empty is pasted and nothing is
entered. VERIFIED (the decompilation, the instructions).

vcod (`clipboard.rs`) pastes into the chat field and the menus' fields too,
and drops what a field does not take when it is typed. The keypad's Ins does
not paste. A program that holds the clipboard and does not answer costs half
a second.

## 3. Drawing

`0x40a1e0` (`Con_DrawConsole`) draws through `0x409f30`
(`Con_DrawSolidConsole`) with the fraction 1.0 when the client state word
`0x155f2c0` is 0 and the key catcher has neither bit 2 nor bit 8 set, and
with the sliding fraction `0x142ef60` otherwise (VERIFIED, the `0x3f800000`
argument and the two state compares). INFERRED: state 0 is disconnected,
so with no menu up a disconnected client shows a full-screen console, which
on 1.1 lasts no frame: `CL_Frame` reopens `main` (`cod11-front-end.md`
section 13). vcod shows it full-screen whenever there is neither a map nor
a server and no menu, which on CoD1 means no UI loaded.

The slide, at `0x40a260` (VERIFIED, the arithmetic): the target is 0.5 while
key-catcher bit 1 is set and 0 otherwise, and the fraction moves toward it
by `frametime * scr_conspeed * 0.001` a frame (`0x568e6c` is 0.001), clamped
at the target. With the default 3 the console is fully down in 1/6 s.

`0x409f30`, with `w` and `h` the window's size in pixels:

- VERIFIED: `0x416810` scales x by `w * 0.0015625` (`0x568fe4`, 1/640) and
  y by `h * 0.00208333` (`0x568fe0`, 1/480), so the rectangles are placed on
  a 640x480 grid.
- VERIFIED: the background is the `console` shader, registered at
  `0x411540` beside `white`, drawn from (0, 0) 640 units wide. pak4's
  `scripts/gfx.shader` defines `console` as `$whiteimage` with
  `rgbGen constLighting ( 0.15 0.15 0.15 )` and no blend: an opaque dark
  grey.
- VERIFIED: a separator follows, the `white` shader at width 640.0
  (`0x44200000`) and height 2.0 (`0x40000000`), under the colour (0, 0, 0,
  0.6) (`0x3f19999a`).
- INFERRED, the FPU arguments being invisible in the decompile: as in Q3,
  the background is `frac * 480 - 2` units tall, skipped below 1 unit, and
  the separator sits right under it.
- VERIFIED: text goes through `0x416a30`, `0x416aa0` and `0x416980`, which
  pass font handle 5 and a scale of `0.3333 * 480 / h` (`0x568fe8`), and
  add 16.0 (`0x568ec8`) to the row's y. `0x416aa0` also passes a cell of
  `640 / w * 8` (`0x568ef4` is 8.0), so a row is laid out one glyph per
  8-pixel cell. Handle 5 is `consoleFont`, `fontImage_18`
  (`cod11-hud-protocol.md`, section 8, "Font slots"). INFERRED: the text
  call's y is the baseline, as in Q3's UI text, and the scale times the
  font's `glyphScale` is its size in window pixels, since the coordinates
  were converted from pixels to the 640x480 grid first.
- VERIFIED, pak5's `fonts/fontImage_18.dat`: every printable glyph is an
  8x16 image with a `glyphScale` of 3, so the console font is a fixed 8x16
  pixel cell. vcod multiplies the cell, the rows and the offsets below by
  `con_scale`, by default 1 to 1080p, 1.5 at 1440p and 2 at 2160p.
- VERIFIED, the integer arithmetic: with `lines` the console's height in
  pixels, the version string sits at x `w - len * 8`, row y `lines - 18`;
  the input line's row is `lines - 32`; the scrollback's first row is
  `lines - 48`, or `lines - 64` when scrolled back, in which case the
  `lines - 48` row draws a marker every 4 columns from x 8; rows step 16
  pixels up. The column count is `max(w, 640) / 8 - 2` (`0x408860`).
- INFERRED from Q3's `Con_DrawSolidConsole`: the prompt `]` is at x 8, the
  field at x 16, scrollback rows at x 8, and the marker is `^`.
- VERIFIED: the colour is reset to white (`0x5419c0`, four 1.0s) before the
  scrollback, and the stored text cells start as `0x0720`, a space in
  colour 7.

## 4. Binds, `cl_run` and the ads key

VERIFIED: `bind`, `unbind`, `unbindall` and `bindlist` are registered beside
the strings `bind <key> [command] : attach a command to a key` (`0x5678f0`),
`"%s" isn't a valid key` (`0x567924`), `"%s" = "%s"` (`0x5678e0`) and
`"%s" is not bound` (`0x5678cc`). The key names are the `KEY_*` table and its
short twin at `0x567a34`..`0x5682ec`. The config writer's formats are
`bind %s "%s"` (`0x5678b0`) and `seta %s "%s"` (`0x562134`), after an
`unbindall` (`0x5678c0`). vcod writes the same lines with `"`, CR and LF
dropped from the value, so a server's forced value cannot add a line to the
config; vcod's rule. A cvar is printed as `"%s" is:"%s^7"
default:"%s^7"` (`0x56225c`) and `cvarlist` ends on `%i total cvars`.

VERIFIED: on a key-up whose bind starts with `+`, the key handler formats
`-%s %i %i` and queues it (the call at the top of the release branch of
`0x40dc30`), so a `+` command gets its `-` twin on release.

VERIFIED: `cl_run` is registered at `0x411e60` with the default
`"1"` (`0x5685e4`) and flag `0x100`. The `+speed` handler loads the button
record at `0x87a100` (`0x40a8a1`); its `active` word is `0x87a110`. The
usercmd builder sets `buttons` bit `0x10`, ads, when `cl_run`'s integer
equals that `active` word and clears it otherwise (`0x40aefb`..`0x40af0e` and
again at `0x40b130`). So `+speed` is the ads key, held to aim by default;
`toggle cl_run` makes it a toggle. vcod: `play::input::ClRun`.

## 5. Client cvars: mouse, fov, rate and snaps

VERIFIED, `CL_Init` (0x411e60) registers, with the default string at the
address given and the flags word: `sensitivity` `"5"` (0x5686b0) flags 1,
`cl_mouseAccel` `"0"` flags 1, `m_pitch` and `m_yaw` `"0.022"` flags 1,
`m_filter` `"0"` flags 1, the userinfo `name` `"Unknown Soldier"` flags 3,
`rate` (0x5667b4) `"5000"` (0x5667bc) flags 3 and `snaps` `"20"`
(0x5667b0) flags 3.
VERIFIED: the `name` row's push is at 0x41236b; 1.5's and UO's `CL_Init`
register `name` (1.5 0x5a2e60, UO 0x59381c) `"Unknown Soldier"` flags 3
too. vcod's shell defaults `name` to it.

VERIFIED: the flag bits are Q3's. `Cvar_Set2` (0x439650) prints `%s is read
only.` on 0x40, `%s is write protected.` on 0x10 and `%s is cheat
protected.` on 0x200 while `sv_cheats`' integer is 0. `sv_cheats` is
registered at 0x4375c0 with `"0"` and flags 0x48. So 1 is `CVAR_ARCHIVE`,
2 is `CVAR_USERINFO` and 0x200 is `CVAR_CHEAT`.

VERIFIED, `cgame_mp_x86.dll`: the cvar table row at 0x300749e0 is `cg_fov`
`"80"` with flags 0x201, so `cg_fov` is archived and cheat-protected.
`xmodel-v14-format.md`, "The view fov", has the 80..160 clamp that reads it.

VERIFIED, `localized_english_pak0.pk3` `default_mp.cfg`: `set sensitivity
5`, `set m_pitch "0.022"`, `set m_filter 0`, `set cl_mouseAccel 0`. It sets
no `rate`, `snaps` or `cg_fov`.

VERIFIED, `CL_MouseMove` (0x40b240): the rate is `cl_mouseAccel * speed +
sensitivity` (values at cvar `+0x1c`) times the scale cgame hands over
(0x143a97c). Yaw takes `mx * rate * m_yaw` off `cl.viewangles[YAW]`
(0x143a9a4); pitch adds `my * rate * m_pitch` to 0x143a9a0. The scale is
stored by the cgame syscall switch (0x401df0), case 0x55, from its second
argument. INFERRED, off the branch on `0x1432a00 & 0xc000` (the mounted
`eFlags` bits): there the rate is the double `2.5` (0x5690b8) for yaw, and
pitch is `2 * my * m_pitch` with no sensitivity.

VERIFIED, `CL_MouseMove` (0x40b240): `speed` is
`sqrt(mx * mx + my * my) / frame_msec` (`sqrt` 0x538fe0 at 0x40b2ee, the
filtered counts; `frame_msec` the int at 0x142f608), stored as a float, and
`cl_mouseAccel` is the cvar at 0x15ce848 (`"0"`, flags 1, registered at
0x41210d). `CL_CreateNewCommands` (0x40b8d0) sets `frame_msec` to the ms
since its last run, capped at 200 (0x40b8ef..0x40b8fc). vcod:
`play::input::MouseLook::scaled`.

VERIFIED, `CL_AdjustAngles` (0x40ade0), the first call of `CL_CreateCmd`
(0x40b738), before `CL_CmdButtons`, `CL_KeyMove`, `CL_MouseMove` and
`CL_JoystickMove`: `speed = cls.frametime` (int 0x155f3dc) times
`cl_anglespeedkey` (0x142f61c, `"1.5"`, flags 0) while `+speed`'s `active`
word (0x87a110) is set, times 0.001 (0x568e6c), stored as a float. Unless
`+strafe` is held (0x87a0f8), the yaw (0x143a9a4) loses `CL_KeyState(+right)
* cl_yawspeed * speed` and gains the same for `+left`; the pitch (0x143a9a0)
loses it for `+lookup` and gains it for `+lookdown` at `cl_pitchspeed`.
`cl_yawspeed` (0x142f5f4) and `cl_pitchspeed` (0x142f610) are `"140"`, flags
1 (`CL_Init` 0x41201f..0x412056). The records: `+left` 0x87a028 (handler
0x40a7a0), `+right` 0x87a040 (0x40a7c0), `+lookup` 0x87a088 (0x40a820),
`+lookdown` 0x87a0a0 (0x40a840). `CL_KeyState` (0x40a5a0) is Q3's, the
key's down ms over `frame_msec`, clamped to 0..1. Under `+strafe`,
`CL_KeyMove` adds `CL_KeyState(+right) * 127` and `CL_KeyState(+left) *
-127` to `rightmove` ahead of `+moveright` and `+moveleft`
(0x40af20..0x40af5e). vcod: `play::input::PlayInput::adjust_angles`, once a
frame, where a held key counts its whole frame.

VERIFIED, `CL_MouseMove` (0x40b240): `CL_MouseEvent` adds the motion to
one of two slot pairs (`0x143a948`/`0x143a950`, index `0x143a958`). With
`m_filter` (cvar `0x161732c`, read as its integer at `+0x20`) 0 the
frame takes its own slot; otherwise the sum of both slots times 0.5
(`0x568e70`). The index then flips and the new slot is cleared, so a
filtered frame spends the mean of its motion and the last frame's. A
frame whose two scaled axes are both 0 does nothing more (`0x40b3e8`).

VERIFIED, same function: with `+strafe` held (its `active` word
`0x87a0f8`; `+strafe` 0x40a8c0) the horizontal motion goes to
`rightmove` instead of yaw: `rightmove + _ftol(mx * rate * m_side)`
(`m_side` cvar `0x1617320`, `_ftol` 0x538be0, which truncates), clamped to
-128..127 (`0x40b400`..`0x40b42a`). The vertical motion pitches the view
when `+mlook` is held (`0x87a2f0`) or `cl_freelook` (cvar `0x1617354`) is
non-zero, and `+strafe` is not (`0x40b4e6`..`0x40b507`); otherwise it goes
to `forwardmove - _ftol(my * rate * m_forward)` (`m_forward` cvar
`0x15ce840`), clamped the same way (`0x40b5c3`..`0x40b5f1`). On a mounted
gun `my` is doubled in place of the rate, so `cl_freelook` 0 there moves
by `2 * my * m_forward`.

VERIFIED: `CL_Init` registers `cl_freelook` `"1"` (`0x5685e4`),
`m_forward` and `m_side` `"0.25"` (`0x5668e8`) and `m_filter` `"0"`, all
flags 1. `+mlook` (0x40a450) sets `0x87a2f0`; `-mlook` (0x40a460) clears
it and, while `cl_freelook` is 0, stores `-(delta_angles[PITCH] *
360/65536)` (`0x14329c8` times `0x568f64`) into `cl.viewangles[PITCH]`
(`0x143a9a0`), Q3's `IN_CenterView`. `centerview` (0x40ab60) stores the same
whatever `cl_freelook` says, as CoD2's does (Mac 0x1875f0, `CoD2MP_s.exe`
0x407f80) and CoD4's while its client is loading or active (`iw3mp.exe`
0x462d10, state 5 or more at 0xc5f900). VERIFIED (the instructions, the
Mac decompile). VERIFIED: 1.5 (CoDMP.exe
`0x40bd60`, `+mlook` 0x40af60, `+strafe` 0x40b3d0) and UO (CoDUOMP.exe
`0x40c330`, `+mlook` 0x40b530, `+strafe` 0x40b990) read `m_filter` and
`cl_freelook` at the same two points with the same branches (their
decompilations).

vcod builds cmds on its own clock, not one a frame, so the move counts go to
the next cmd built.

VERIFIED, cgame: the fov function (0x30032e20) ends by storing `fov_x /
cg_fov` (0x30032fe2, into 0x3020b5f4), and the frame passes it to trap 0x55
(0x30033ede) with `cg_weaponSelect`, multiplied first by a second factor at
0x3020d5c0 when that is not 1. VERIFIED: that factor is the shellshock's
mouse scale; 0x3002f5b0 writes it off the active shock's record (`+0x70`)
and resets it to 1 when no shock runs (`cod11-shellshock.md`, "Mouse").
vcod multiplies it into the fov ratio (`lib.rs`, `App::look_zoom`).

The default turn is 5 x 0.022 = 0.11 degrees a count both ways, and a sight
that zooms to half the fov halves it. vcod's `play::input::MouseLook` and
`console::shell` carry these. vcod's own `rate` default is 25000, not
retail's 5000 (section 8); `snaps` is 20. The userinfo carries both from
the cvars and resends on a change. The probes keep 25000, so a retail
server never throttles a capture.

### 5.1 CoD2 1.3 and CoD4 1.7

CoD2 is the Mac client, CoD4 `iw3mp.exe`. VERIFIED (the instructions): the
order is 1.1's on both, `CL_AdjustAngles`, `CL_CmdButtons`, `CL_KeyMove`,
`CL_MouseMove` (CoD2 `CL_CreateCmd` 0x189f0e; CoD4 0x463d22, 0x463d61,
0x463d68, 0x463d70).

- VERIFIED (the instructions), the cvars: `cl_yawspeed` and `cl_pitchspeed`
  140, `cl_anglespeedkey` 1.5, `cl_freelook` 1, `m_forward` and `m_side`
  0.25 on both, as on 1.1 (CoD2 `CL_InitOnceForAllClients` 0x1485e2, CoD4
  0x46dd00..0x46df2b, 0x46e17d, 0x46e6b5..0x46e81c).
- VERIFIED (the instructions), the turn keys on CoD2 (`CL_AdjustAngles`
  0x1895bc), 1.1's function: the held `+speed` multiplies by
  `cl_anglespeedkey`, `+strafe` stops the yaw and not the pitch, a frozen
  player still turns and no shellshock cap applies.
- VERIFIED (the instructions), the turn keys on CoD4 (0x462ff0): it returns
  at once for a frozen player (`pm_flags` 0x800 at 0x463002), and lowers
  `cl_yawspeed` and `cl_pitchspeed` to the shellshock's caps (0xc84f94,
  0xc84f90) where those are over 0 (0x463048..0x463104).
- VERIFIED (the instructions): under `+strafe` the turn keys add to
  `rightmove` (CoD2 0x18996e). On CoD4 they do not while the cmd carries
  the sprint bit 0x2 (0x4632fe..0x46330b).
- VERIFIED (the instructions), the mouse on CoD2 (`CL_MouseMove` 0x18908e):
  1.1's branches on `+strafe`, `+mlook` and `cl_freelook`, each count
  truncated. On a mounted gun (`eFlags` 0x300) the rate is 2.5 for the
  horizontal and 2 for the vertical motion, as on 1.1. A frozen player's
  mouse (`pm_flags` 0x8000) does nothing.
- VERIFIED (the instructions), the mouse on CoD4 (0x463490): the same
  branches, each count rounded (`fistp` at 0x4635f5 and 0x46379c after
  adding 2^-30 at 0x70b088), nothing for a frozen player (0x463577), and no
  rate of its own on a mounted gun.
- VERIFIED (the instructions), the rate's scale on CoD2: the fov over
  `cg_fov` times the shellshock's (`CG_DrawActive` 0x1cefca).
- VERIFIED (the instructions), the rate's scale on CoD4: 0x450510 stores
  `tan(fov_x / 2) / 0.6370702` (the double at 0x70b538, tan 32.5 degrees,
  so half of `cg_fov`'s default 65) into 0x79d6d4, and 0x42f7f0 multiplies
  it by the shellshock's scale. `fov_x` is `CG_GetViewFov`'s (0x4503a0) as
  it stands: the aspect ratio (0x74a918) widens only the drawn half
  tangents (0x450551..0x450567), so the scale is 1 at 65 in any window. So
  a wider `cg_fov` turns faster and a sight slower, and a mounted gun's 55
  slows the mouse through the fov alone.
- VERIFIED (the instructions): `-mlook` (CoD2 0x18957e, CoD4 0x462690)
  clears the key and, while `cl_freelook` is 0, sets the view's pitch to
  `-delta_angles[PITCH]`, which is level. CoD4 does it, and clears the key,
  only from client state 5 on.
- VERIFIED (the instructions): CoD4's location selector takes the mouse
  (0x463b50) in place of the buttons, the move keys and the view's mouse,
  after the turn keys turned the view. vcod's turn keys do nothing under
  it.

vcod: `play::input::AngleSpeeds::turn`, `move_axes` and `MouseLook::moves`
for every game, `Cod4Client::look_zoom`.

The options screens' cvars (`mss_volume`, `r_mode`, `r_fullscreen` and the
inert ones), `setfromcvar`, `exec` and `vid_restart` are in
`cod11-front-end.md`, section 14; `ui_load` and `ui_menuFiles` in its
section 1.

## 6. The talk button

VERIFIED, `0x40b600` (`CL_CmdButtons`, called from the cmd builder
`0x40b720`): after the key buttons it ORs `buttons` 0x2 (`BUTTON_TALK`)
when the key-catcher word `0x155f2c4` is non-zero and
`cl_bypassMouseInput` (the cvar pointer at `0x142f604`) reads 0 as an
integer. INFERRED: its default, the string at `0x56871c`, is `"0"`, the
value the cmd builder also writes back into `cl_viewPitchCompensate`. The catcher
bits are 1 for the console (section 1), and INFERRED off the routing in
the mouse handler `0x40b0a0` (bit 2 sends a motion to the UI, bit 8 to
the cgame) and the key handler `0x40dc30` (bit 4 to the chat field
`0x40d380`): 2 for a menu, 4 for the `messagemode` line, 8 for the cgame.
So the console, a menu (the main menu over the game, a script menu) or
the chat line up sets the bit on every cmd, whatever keys were held.

VERIFIED, pak0's `ui_mp/wm_quickmessage.menu` and
`ui_mp/scriptmenus/quick{commands,responses,statements}.menu` set
`cl_bypassMouseInput` 1 on open and 0 on close, so a quick message menu
never sends the bit and the player keeps moving under it.

VERIFIED, 1.5 `CoDMP.exe` `0x40c130` (catcher word `0x15b8aa4`,
`cl_bypassMouseInput` at `0x1488824`) and UO `CoDUOMP.exe` `0x40c700`
(`0x4ad3d64`, `0x4e1cbdc`) make the same test and set the same 0x2.

What the server does with the bit (the masked cmd, `eFlags` 0x40000) is in
`cod15-movement.md` 5, "The talk button". vcod: `play::input::talking`
(the console open, `Ui::active`, the HUD's chat field; the bypass read
off the cvar) sets `PlayInput::talking` before each frame's cmds;
`play::loopback`'s `a_key_catcher_lights_the_talk_flag` sees the server
light `EF_TALK` for it. vcod has no cgame key catcher. The cgame draws
the bit as `headiconTalkBalloon` over a teammate's head
(`cod11-gametypes-re-bel.md` 7.3, "The second sprite").

## 7. `rcon`

VERIFIED, `CL_Init` (0x411e60) registers `rconPassword` with the default
`""` (0x559228) and flags 0x100 (Q3's `CVAR_TEMP`, never saved), and
`rconAddress` with `""` and flags 0. 1.5 `CoDMP.exe` and UO
`CoDUOMP.exe` register both with the same defaults and flags. There is no
`rcon_password` cvar; the name survives only in a message (below).

VERIFIED, the command `rcon` (name at 0x566570) is registered with the
handler 0x40f880 (`push 0x40f880` at 0x4126d7). What it does, read off
its disassembly:

- It tests `rconPassword`'s string pointer, not its first byte
  (`mov eax,[edx+4]; test eax,eax` at 0x40f8a1). VERIFIED. INFERRED: a
  cvar's string is never null, so `You must set 'rcon_password'
  before\nissuing an rcon command.\n` (0x5673fc) never prints, and an
  empty password goes out as it stands.
- It builds the message in a 0x400-byte buffer: four 0xff bytes, `rcon `
  (0x5673f4), the password, then for each argument from argv 1 a space
  (0x568a9c) and the argument, wrapped in `"` when it is empty or holds a
  byte at or below 0x20 (0x40f926..0x40f9cd). VERIFIED. So the line is
  rebuilt from its tokens, not sent as typed, as the server rebuilds it
  again (`cod11-server-handshake.md`, "rcon").
- A message that reaches 0x400 bytes prints `rcon command too long\n`
  (0x5673dc) and sends nothing (0x40f9d3). VERIFIED.
- With `cls.state` (0x155f2c0) at 3 or more it sends to the connection's
  address (the 20 bytes at 0x15ef028), whatever `rconAddress` says
  (0x40f9f1). VERIFIED. INFERRED: 3 is the state the `connectResponse`
  branch of `CL_ConnectionlessPacket` (0x4109d0) sets, so a client still
  challenging or connecting uses `rconAddress`.
- Otherwise an empty `rconAddress` prints `You must either be
  connected,\nor set the 'rconAddress' cvar\nto issue rcon commands\n`
  (0x567388, one string) and sends nothing; a set one goes through
  `NET_StringToAdr` (0x449690) and a port of 0 becomes `htons(0x7120)`,
  28960 (0x40fa0c..0x40fa61). VERIFIED.
- It sends `strlen + 1` bytes, the NUL included (0x40fa66..0x40fa8f).
  VERIFIED.

VERIFIED, 1.5 `CoDMP.exe` 0x410490 and UO `CoDUOMP.exe` 0x4111c0 are the
same function: the pointer test, `rcon command too long` (1.5 0x5a6a3c, UO
0x594704), the not-connected message (0x5a69e8, 0x5946b0), the state
compare against 3 (`cls.state` at 0x15b8aa0, 0x4ad3d60) and the port
0x7120. The packet is the same on all three protocols.

The reply: `CL_ConnectionlessPacket`'s `print` branch (the word at
0x566e68, branch at 0x410db1) reads the rest of the packet
(`MSG_ReadString`, 0x444e00), copies up to 255 bytes into `clc`'s server
message (0x15ce888) and prints it with `%s` (0x568b34). VERIFIED. INFERRED
off the branch order: nothing on that path tests the state or the sender,
so a reply prints whether the client is connected or not. Not connected, vcod
prints only what comes from an address it sent an `rcon` to.

vcod tells the player when `rconAddress` does not resolve. Retail's
`NET_StringToAdr` leaves a bad address that sends nothing (INFERRED from Q3's
`NET_SendPacket`, which drops `NA_BAD`).

CoD2 1.3 and CoD4 1.7 have neither cvar nor the not-connected string:
their `CL_Rcon_f` logs in (`rcon login`, `rcon host`). VERIFIED
(cod2-protocol.md 1.6, cod4-handshake.md 14.2). vcod runs theirs on
those games (`Session::login_rcon`).

## 8. vcod's config stamp

`vcod_mp.cfg` archives every `CVAR_ARCHIVE` cvar at its value, so a value
written under an older vcod default outlives a default change. An existing
install kept `r_aaSamples 4` after the default became retail's 1
(cod11-client-perf.md 4, cod4-client-perf.md 19); CoD2 kept
`r_vc_depthprepass 0` from the opt-in builds (cod2-client-perf.md 12; that
cvar is no longer archived).

vcod archives a cvar of its own, `vc_cfgVersion`. When a config of vcod's has
an older stamp or none, `Shell::upgrade_config` puts each `STALE_DEFAULTS` row
past that stamp back to the current default, if the cvar still holds the row's
old value. A value the player picked stays, and any other game's config is
left alone.

| Stamp | Cvar | Old vcod default | Games | Now |
|---|---|---|---|---|
| 1 | `r_aaSamples` | 4 | CoD1, CoD4 | 1 |
| 1 | `name` | `vcod` | all | `Unknown Soldier` |
| 2 | `ui_browserShowCoD4x` | 0 | all | 1 (cod4x-protocol.md 18.4) |
| 4 | `cg_gameMessageWidth` | 70 | CoD4 | 455 (cod4-hud.md 4) |
| 4 | `cg_gameBoldMessageWidth` | 60 | CoD4 | 390 (cod4-hud.md 4) |
| 5 | `r_textureMode` | `GL_LINEAR_MIPMAP_NEAREST` | CoD2 | `bilinear` (cod2-fonts-menus.md 4.3) |
| 6 | `com_maxfps` | 0 | CoD4 | 250: a cmd a frame, so the 128 kept ones cover 512 ms |
| 7 | `cg_fov` | 80 | CoD4 | 65 (cod4-client-view.md 4.1) |

The rows are vcod's own defaults. An old default that was retail's
has no row: `com_maxfps` 85 (vcod's for a day, then 0), `rate` 5000
(then 25000), `r_picmip` 1, `r_picmip2` 2 and `r_swapInterval` 0 (then
0, 0 and 1). The rows cover every archived cvar in `console/shell.rs`
against each default it was ever registered with; nothing else in the
client registers an archived cvar. A default change to an archived cvar
adds a row and bumps `CONFIG_VERSION`.

A config also keeps its keys. It holds every bind after its `unbindall`,
so the stock keys go in only on a start that read no config
(`Shell::use_stock_binds`), and a key the player cleared stays free. vcod
once added two defaults at every start: UO's ALT `+sprint` and CoD2's Z
`+talk`. A config of stamp 2 has had them, so one below it gets each once,
where the key is free and no key holds the command
(`console::shell::LATE_BINDS`). Below stamp 3 a CoD1 or UO config also
gets M `togglemenu`: M opened the script menu until then, whatever it was
bound to.

## 9. Stance commands

`CL_InitInput` (`0x40bf90`) registers the stance commands through the
registrar `0x428840`. VERIFIED, the pairs of string and handler:

| Command | Handler |
|---|---|
| `+moveup`, `-moveup` | `0x40a670`, `0x40a6e0` |
| `+movedown`, `-movedown` | `0x40a700`, `0x40a750` |
| `+prone`, `-prone` | `0x40aa60`, `0x40aab0` |
| `lowerstance`, `raisestance` | `0x40ab80`, `0x40abe0` |
| `togglecrouch`, `toggleprone` | `0x40ac40`, `0x40ac90` |
| `goprone`, `gocrouch` | `0x40ace0`, `0x40ad10` |
| `+gostand`, `-gostand` | `0x40ad40`, `0x40adc0` |

The button records are 0x18 bytes with the `active` word at +0x10. VERIFIED
off the handlers' loads: `+prone` holds `0x87a2b0` (`active` `0x87a2c0`),
`+movedown` `0x87a130` (`0x87a140`), `+moveup` and `+gostand` both
`0x87a148`, and the jump record is `0x87a118`. `cl_stance` is the cvar
pointer `0x142f5e8`, set by name through `Cvar_Set` (`0x439650`, the string
at `0x5685c8`) with `"0"`, `"1"` or `"2"` (`0x56871c`, `0x5685e4`,
`0x5685c4`).

VERIFIED, what each handler does:

- `+prone`, `-prone`, `+movedown`, `-movedown`: press or release their
  record (`0x40a490`, `0x40a510`), then set `cl_stanceTemp` to `"1"` when
  either `active` word is set and to `"0"` otherwise. They never touch
  `cl_stance`.
- Every handler below tests the two `active` words first and leaves
  `cl_stance` alone when either is set.
- `gocrouch` sets 1, `goprone` 2.
- `togglecrouch`: 0 from 1, else 1, so prone goes to crouched.
  `toggleprone`: 0 from 2, else 2.
- `lowerstance`: 1 from below 1, 2 from 1, nothing from 2. `raisestance`: 1
  from above 1, 0 from 1, nothing from 0.
- `+moveup` presses `0x87a148` whatever is held; with neither key held it
  sets 1 from above 1, 0 from 1, and from 0 presses the jump record.
- `+gostand` presses `0x87a148`. With `cl_goStandJumpTime` (the pointer
  `0x142f5ec`, registered with `"0"` and flag 1) at 0 or below, it presses
  the jump record when `cl_stance` is 0, whatever is held, and otherwise
  sets 0 unless a key is held. Above 0, a press within that many
  milliseconds of the last stand (`0x163b3f0` less the stamp at
  `0x140744c`) jumps, and any other press stamps the time and sets 0.
- `-moveup` and `-gostand` both release `0x87a148` and the jump record.

VERIFIED, the cmd (`CL_KeyMove`'s stance part, `0x40ae90`): a set
`+prone` `active` writes `wbuttons` 0x40 with 0x2; else a set `+movedown`
`active` writes 0x80 with 0x2; else `cl_stance` 1 writes 0x80, 2 writes
0x40 and 0 neither, each with 0x2 clear. `upmove` starts at
`CL_KeyState(0x87a148) * 127` only while the word at `0x1432984` is 2, 3
or 4, adds `CL_KeyState(jump) * 127` (the float at `0x56906c`), then with
the crouch bit from the held key adds `CL_KeyState(movedown) * -127`
(`0x569070`), and with the crouch bit from `cl_stance` or the prone bit
subtracts 127. The sum is clamped to a signed byte (`0x40b07a`) and
skipped on a mounted gun (`eFlags` 0xc000).

INFERRED from the above: a held key's stance lasts only while it is held,
and the release goes back to `cl_stance` as it was, since nothing on the
press or release writes it and the forced-stance events skip it while
`cl_stanceTemp` is 1 (cod11-mantle.md, "The forced-stance events"). A
standing `+movedown` with `+gostand` held sends `upmove` 0: the jump's
127 and the crouch's -127 add.

VERIFIED, 1.5 `CoDMP.exe` and UO `CoDUOMP.exe` register the same commands
with handlers of the same shape: 1.5 `+moveup` `0x40b180`, `+movedown`
`0x40b210`, `+prone` `0x40b570`, `lowerstance` `0x40b690` through
`+gostand` `0x40b850`; UO `0x40b740`, `0x40b7d0`, `0x40bb30`, `0x40bc50`
through `0x40bdf0`. The held-key tests read 1.5's `0x8bbcf0` and
`0x8bbb70`, UO's `0x8ce090` and `0x8cdf10`. The stance part of the cmd is
1.1's, mask for mask (1.5 `0x40b9a0`, UO `0x40bf40`). UO's
`CL_CmdButtons` also ORs `wbuttons` 0x40 while the prone record is active
or was pressed this frame (`0x40c851`..`0x40c867`), which the stance part then
writes over (9.1).

VERIFIED (the instructions), the `upmove` part: 1.5's is 1.1's
(`0x40baa0`..`0x40bb25`, the second record `0x8bbb78`, the jump `0x8bbb48`,
`pm_type` `0x148bbc4`), the 127 of both scales too. UO's (`0x40c056`..`0x40c0f0`,
`0x8cdf18`, `0x8cdee8`) also takes the second record in a vehicle seat
(coduo-vehicles.md 2). So a crouched free spectator rises on the first press of
`+gostand` or `+moveup`; from prone `+moveup` only crouches, 127 and -127 add to
0, and the second press lifts him. vcod: `play::input::Held::lifts`.

CoD2 1.3 and CoD4 1.7 keep the same handlers (`cod2-protocol.md` 4,
`cod4-pmove.md` 8).

### 9.1 A key tapped or let go between two cmds

A button record also holds `downtime` (+0x8), `msec` (+0xc) and `wasPressed`
(+0x14). VERIFIED (the instructions), in 1.1; 1.5 and UO have the same code
where an address is given for them:

- **Buttons.** `CL_CmdButtons` (`0x40b600`, 1.5 `0x40c130`, UO `0x40c700`) sets
  the seven bits of `buttons` and of `wbuttons` for a record that is `active` or
  `wasPressed`, and clears the latter. So attack, melee, use, reload and the
  leans go out in one cmd however short the press. `CL_KeyMove` runs after it
  (`0x40b74e`, `0x40b757`; 1.5 `0x40c27e`, `0x40c287`; UO `0x40c93b`,
  `0x40c942`) and writes the sight, UO's sprint and the stance bits again from
  `active` alone: a tap of `+speed`, `+sprint`, `+movedown` or `+prone` between
  two cmds sends nothing.
- **Moves and the jump.** `CL_KeyState` (`0x40a5a0`, 1.5 `0x40b0b0`, UO
  `0x40b680`) divides the ms the key was down by `frame_msec`, the time since
  the last cmd (`0x40b8d0`), and clamps to 0..1. A press stores its event's
  time, a release adds the time since (`0x40a510`).
- **The wire** keeps no share: an axis past 10 is sent as 127, past -10 as -127,
  any other as 0 (protocol-1.1.md). So 11 of 127, 9% of a frame, moves the whole
  frame. The frame a key is let go in moves too, past its first 9%.
- **The wheel** queues its press and its release with one time (`0x466bff`,
  `0x466c3c`). That is `wasPressed` for a button and a share of 0 for a move: a
  notch on `+attack` fires, one on `+gostand` stands a crouched player up and
  never jumps.
- **The two clocks.** A key's time is `MSG.time` (`0x463721`), the frame's is
  `timeGetTime` (`0x463869`), which `timeBeginPeriod` sets to 1 ms.

INFERRED: `MSG.time` runs in steps of 10 to 16 ms, as Windows documents for
`GetTickCount`, whose clock it is. A release then often reads as before the
frame's start, and that frame does not move. Two models of a 40 ms press, the
mean ms it moves the player, over 64 key times (and 64 offsets of a 15.6 ms
clock), against a key that counts only while it is down:

| fps | exact key times | 15.6 ms steps | only while down |
|---|---|---|---|
| 60 | 53 | 47 | 40 |
| 125 | 46.5 | 42 | 40 |
| 250 | 43.5 | 40 | 40 |

No run of the retail client on Windows tells the two apart.

vcod builds a cmd every 8 ms, several a frame at low rates, and winit's events
carry no time. A move, a jump or one of the six buttons pressed since the last
cmd counts for the next one, let go or not (`play::input::PlayInput::build`).
Retail's single cmd covers the whole frame. A release counts for nothing, on
purpose: the player stops when he lets go, which is within 2 ms of the second
model at 125 fps and above.

## 10. `exec` and the command buffer

`Cbuf_Execute` (`0x428300`) takes one command at a time off the front of
`cmd_text` (data `0x1625620`, cursize `0x1625628`): it scans to a `;`
outside quotes, a `\n` or a `\r` (`0x428348..0x42836e`), copies the
command out (`0x428389..0x42839c`), moves the rest of the buffer down over
it (the call at `0x4283b8`), and only then runs it through
`Cmd_ExecuteString` (`0x428a80`, called at `0x4283c5`). VERIFIED (the
instructions).

The scan is the same in every game and starts afresh for each command, so a
quote left open ends with its line and the next line runs. Each `"` turns
the quoted state over, a `\"` too: in CoD2 and CoD4 the `;` in
`bind f "say \"a;b\""` splits the bind. VERIFIED (the instructions): the
servers 1.1d `0x805aaa9..0x805aac4`, 1.5b `0x805fd92..0x805fdca`, UO 1.51b
`0x805fbc6..0x805fbfe`, CoD2 1.3 `0x805feff..0x805ff59` and CoD4 1.7
`0x81119f8..0x8111a20`, and the clients `CoD2MP_s.exe`
`0x420c60..0x420c83` and `iw3mp.exe` `0x4f9000..0x4f901d`. vcod:
`text::split_commands`.

`Cmd_Exec_f` (`0x428410`) reads the file, prints `execing %s` (`0x5649b4`)
and hands the text to `Cbuf_InsertText` (`0x428200`, called at
`0x4284d7`), which shifts what is left of `cmd_text` up by the file's
length (`0x428234..0x42824f`), copies the file to the front and ends it
with a `\n` (`0x42826e`). VERIFIED (the instructions). A miss prints
`couldn't exec %s` (`0x5649c0`). VERIFIED.

So a file runs where its `exec` stands: in `exec a.cfg; set x 2`, or a
config holding `exec inner.cfg` and lines after it, the file's commands
run before the rest, and a nested `exec` the same way. INFERRED from the
two functions above.

vcod caps the nesting at `EXEC_DEPTH` (8) and the `exec`s and `vstr`s of one
frame at `MAX_EXECS` (64); retail has no cap, only the buffer's
`Cbuf_InsertText overflowed` (`0x564a2c`).

## 11. Comments, quotes and numbers

`Cmd_TokenizeString` is `0x4286d0`. VERIFIED (the instructions): it skips
bytes at or below `0x20`; at a token's start `//` ends the line
(`0x428730..0x428735`) and `/*` skips to the next `*/`
(`0x42873b..0x428763`), or ends the line when there is none. A quoted token
runs to the next `"`, its quotes dropped (`0x42877a..0x428792`). An
unquoted one ends at a byte at or below `0x20`, a `"`, a `//` or a `/*`
(`0x4287a3..0x4287d1`), so an unquoted `http://x` is `http:`. The compares
are on a signed `char` (`jg` at `0x428713` and `0x4287cf`), so a byte past
127 separates as a space does. At 256 tokens it stops (`0x4287e1`). The
servers' is the same (cod11-chat.md 1). vcod: `text::cmd_tokenize`, which
takes the game.

CoD2 1.3 (`Cmd_TokenizeStringInternal`, Mac `0x4e914`) differs in two
things. VERIFIED (the instructions, `CoD2MP_s.exe` `0x4210f0..0x4211e5` and
the Linux server's `0x8060359..0x80605cb`):

- Inside quotes a `\"` is a `"` (`0x421175..0x421180`, `0x8060455..0x8060461`).
  A `\` before anything else stays, and nothing escapes a `\`, so a quoted
  text cannot end in one.
- The limit is 512, and a line that reaches it has no tokens at all
  (`0x4211d3..0x4211e2`). vcod keeps the 512.

CoD4 1.7 has CoD2's `\"` and more differences. VERIFIED (the instructions,
`iw3mp.exe` `0x4f96e0..0x4f983d` and the Linux server's
`0x8110b1c..0x8110ca1`):

- `\"` at `0x4f9788..0x4f9792` and `0x8110c57..0x8110c67`.
- A `"` inside an unquoted token is a character of it: only a separator, a
  `//` or a `/*` ends one (`0x4f97cc..0x4f97ee`, `0x8110b44..0x8110b6c`).
- The separator test (`0x4f9690`, `0x8110b51..0x8110b5b`) is unsigned and
  leaves out `0x14..0x16`, so those and the bytes past 127 are text.
- A comment's `*/` is looked for behind the `/*` (`0x4f971e`, `0x8110bd8`),
  so `/*/` opens one that it does not close.
- The 512th token of all nested lines takes the rest of the line as it stands
  (`0x4f976a..0x4f982e`). vcod drops the rest.

The config writer matches: `Key_WriteBindings` writes a `"` of a bind as
`\"` in CoD2 (Mac `0x14101a`) and CoD4 (`iw3mp.exe` `0x467c6b..0x467c85`),
VERIFIED (the decompilation, the instructions), and as it stands in 1.1
(`bind %s "%s"`), VERIFIED (the decompilation). The `seta` lines are not
escaped in any of them (`seta %s "%s"`). VERIFIED. A bind such a line would
split at a `;` (10) loses its quotes in vcod's config, as every CoD1 bind
does.

What a command does with the tokens, so a trailing comment is never part of
a value or a bind:

- **`set`.** `0x439e40` joins tokens 2 on with a space (`0x568a9c`).
  VERIFIED. CoD2's `Dvar_GetCombinedString` (Mac `0x4f798`) does the same.
  VERIFIED.
- **`<cvar> <value>`.** 1.1's `Cvar_Command` (`0x439c40`) sets token 1
  alone, so `name Big Bob` is `Big`; CoD2's `Dvar_Command` (Mac `0x4f83a`)
  joins tokens 1 on. VERIFIED. vcod joins in every game.
- **`bind`.** 1.1's `Key_Bind_f` joins tokens 2 on with a space
  (`0x40d8ff..0x40d96a`). VERIFIED. CoD2's (Mac `0x13fda6`) and CoD4's
  (`0x467ae8..0x467bc0`) put a token that holds a space back in quotes when
  the bind has more than one. VERIFIED. vcod does so in every game:
  `bind k say "a b"` keeps its quotes.

A cvar's number is `atof` of its text: CoD2's `Dvar_StringToValue` (Mac
`0x512c6`, case 1). VERIFIED. So `5x` is 5. INFERRED: the Windows C
runtime's `atof` gives 0 for `nan` and `inf`. vcod reads those through
`Shell::cvar_f32`, and a number past a float (`1e39`) as 0 where retail
stores an infinity.

## 12. `vstr`, `wait`, `reset` and `writeconfig`

`Cmd_Init` (`0x428c30`) registers `vstr` and `wait` beside `exec`. The rows
are VERIFIED (the instructions) unless they say otherwise. "Else" is what any
argument count but one does.

| Command | 1.1 | Else | On a cvar that is not there |
|---|---|---|---|
| `vstr <cvar>` | `0x428500` | `vstr <variablename> : execute a variable command` (`0x564980`) | nothing |
| `wait [n]` | `0x428150` | waits 1 | |
| `reset <cvar>` | `0x43a0d0` | `usage: reset <variable>` (`0x562150`) | nothing |
| `writeconfig <name>` | `0x437ce0` | `Usage: writeconfig <filename>` (`0x56259c`) | |

- **`vstr`** hands `<value>\n` to `Cbuf_InsertText`, so the text runs ahead of
  the rest of the buffer, as an `exec`'d file does (10). The buffer holds
  `0x4000` bytes (`0x435c5e`).
- **`wait`** stores `atol` of its argument in `cmd_wait` (`0x1621614`).
  `Cbuf_Execute` tests it before each command (`0x428330`): at anything but 0
  it takes 1 off and returns (`0x4283f1`). `Com_Frame` (`0x437f40`) runs the
  buffer twice, after the event loop's wait (`0x43808a`) and ahead of
  `CL_Frame` (`0x438212`), so `wait n` from a key holds the rest for n/2
  frames, rounded up. `wait 0` holds nothing, and a negative number counts
  down through the wrap. Everything entered meanwhile stands behind the rest.
- **`reset`** is `Cvar_Set2` with no value and no `force` (`0x43a0ed..0x43a0f1`),
  which takes `resetString` and keeps every refusal and the latch.
- **`writeconfig`** keeps 63 characters of the name, adds `.cfg` when its last
  part has no dot (`Com_DefaultExtension`, `0x44a5f0`), prints `Writing %s.`
  (`0x56258c`) and writes what `config_mp.cfg` gets (`0x437c70` writes that
  one) over whatever is there; `Couldn't write %s.` (`0x562ca8`) on a miss.

Nothing takes the buffer or the wait away at a disconnect or a map change.
VERIFIED: the only writes to the size are the buffer's own, `Com_Init`
(`0x437669`) and `Com_Error` (`0x435c68`) with code 1. So a server's drop
empties the buffer, `cmd_wait` stays, and after a `disconnect` the rest runs
in the menu or on the next server.

The other clients, VERIFIED (the instructions) but for what is marked:

- **1.5** (`0x42a530`, `0x42a040`, `0x43c6a0`, `0x43a170`) and **UO**
  (`0x42c070`, `0x42bbc0`, `0x43e760`, `0x43c32c`) are 1.1's.
- **CoD2 1.3**: `reset` prints `USAGE: reset <variable>` (`0x43a370`), `vstr`
  prints `%s doesn't exist` and, for a dvar that holds no text, `%s is not a
  string-based dvar` (Mac `0x4f296`). `writeconfig` is `0x434b80`, `wait`
  `0x420a80`, and `Com_Frame` runs the buffer at `0x43501a` and `0x43505b`.
- **CoD4 1.7**: CoD2's texts, `vstr` `0x4f9550`, `wait` `0x4f8d00`, `reset`
  `0x501f90`, `writeconfig` `0x4ffc00`. The frame's two runs are `0x5000ab`
  and `0x50010a`.

vcod (`Shell::execute_one`) differs on purpose:

- A `wait` holds only the commands behind it on its own line, file or cvar.
  Keys and typed lines go on running, so a long one does not stop the game.
- The rest goes when the game it was started in ends. A map change keeps it.
- What waits is at most a buffer's `0x4000` bytes, all runs together. A `wait`
  with more behind it holds nothing and its commands run at once, where retail
  drops the text that does not fit (`Cbuf_InsertText overflowed`). A config
  read before the window is up does not wait.
- The `vstr`s of one frame bring at most `MAX_VSTR_TEXT` (64 KB), a server's
  text one buffer; the next prints the overflow line and brings nothing. An
  `exec`'d file's own lines count for neither.
- A cvar keeps who wrote it. Text a server or a menu's own script wrote runs
  with a server's rights, whoever runs the `vstr`. So does an archived cvar of
  the client's own, since a config of retail's or of an older vcod may hold a
  server's text there and does not say who wrote it.
- What a server writes over an archived cvar (a `v`, the configstring mirror,
  a systeminfo, a script or a control of its menus) holds until the connection
  ends or the player sets the cvar himself. Then his value is back, and the
  config had it all along (`Shell::lent`). Retail saves the server's value.
  The `cl_run` 1 of the cgame's map restart and respawn reset is no server's
  and stays. In a demo the end of the demo is the end. A `vid_restart` that
  ran meanwhile runs again after the game when a video cvar goes back.
- `writeconfig` writes beside `vcod_mp.cfg`, only a `.cfg`, and over no file
  but one with vcod's first line. Only the player's own lines run it.
- A server's or a menu's own script runs no `bindlist`, `cmdlist` or
  `cvarlist`.
- `vstr` has no types to test, so it never prints the string-based line.
