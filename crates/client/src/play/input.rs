//! Keys and mouse -> [`UserCmd`], retail's default binds
//! (`docs/protocol-1.1.md`, "Usercmd input bits"). Position is
//! server-authoritative; this only ever fills in axes, buttons, angles and
//! the weapon byte.

use super::shock::TurnCap;
use std::collections::HashSet;
use vcod_common::fguard::finite;
use vcod_common::net::flags::{EF_IN_VEHICLE_V22, EF_MOUNTED, PMF_OWN_VIEW};
use vcod_common::net::msg::{self, PlayerState, PsField, UserCmd};
use vcod_common::net::protocol::Cod1Wire;
use vcod_common::text::atoi_msvc;
use vcod_common::weapon::WeaponDef;
use vcod_common::weapon_table::alt_chain;

/// `eFlags` bits the server writes for a crouched/prone player
/// (`crates/server/src/spectate.rs`, `to_wire`).
pub use vcod_common::net::flags::{EF_CROUCH, EF_PRONE};

/// ANGLE2SHORT units per degree.
const SHORT_PER_DEG: f32 = 65536.0 / 360.0;
/// UO's `MAX_WEAPONS`, the most weapon bits a playerstate carries (1.1's and
/// 1.5's 64 read their upper words 0; coduo-diff.md 12).
pub(super) const MAX_HELD: usize = 128;

/// `CL_MouseMove` (CoDMP.exe 0x40b240; docs/research/cod11-console.md, section 5): `cl_freelook` 0
/// turns the vertical motion into `forwardmove` unless `+mlook` is held, `+strafe` the horizontal
/// one into `rightmove`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseLook {
    pub sensitivity: f32,
    pub m_yaw: f32,
    pub m_pitch: f32,
    pub m_forward: f32,
    pub m_side: f32,
    pub freelook: bool,
    /// `cl_mouseAccel`: the sensitivity grows by this times the motion's
    /// counts per ms of the frame.
    pub accel: f32,
    /// The frame's `frame_msec` (0x142f608): ms since the last cmd's
    /// frame, capped at 200.
    pub frame_ms: i32,
    /// CoD4 rounds a move count (`fistp`, iw3mp.exe 0x4635f5, 0x46379c); the others truncate it.
    pub rounds: bool,
}

impl Default for MouseLook {
    /// Retail's defaults: 5 x 0.022 = 0.11 degrees a count.
    fn default() -> Self {
        MouseLook {
            sensitivity: 5.0,
            m_yaw: 0.022,
            m_pitch: 0.022,
            m_forward: 0.25,
            m_side: 0.25,
            freelook: true,
            accel: 0.0,
            frame_ms: 0,
            rounds: false,
        }
    }
}

/// The turn in degrees `[pitch, yaw]` and the counts added to the cmd's `forwardmove` and
/// `rightmove`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MouseMove {
    pub turn: [f32; 2],
    pub forward: i32,
    pub side: i32,
}

impl MouseLook {
    /// `(sensitivity + cl_mouseAccel * |motion| / frame_msec) * zoom` on both axes
    /// (0x40b2ee..0x40b341), or on a mounted gun 2.5 on yaw and 2 on pitch with no sensitivity.
    fn scaled(&self, dx: f32, dy: f32, zoom: f32, mounted: bool) -> (f32, f32) {
        if mounted {
            (dx * 2.5, dy * 2.0)
        } else {
            // Each step is stored to a float. Retail divides by a zero
            // `frame_msec` too; with no accel that would only turn 0 into NaN.
            let accel = if self.accel != 0.0 && self.frame_ms > 0 {
                let rate = (dx * dx + dy * dy).sqrt() / self.frame_ms as f32;
                rate * self.accel
            } else {
                0.0
            };
            let s = (accel + self.sensitivity) * zoom;
            (dx * s, dy * s)
        }
    }

    /// `[pitch, yaw]`: pitch down-positive, yaw left-positive, as the view angles run. `zoom` is
    /// cgame's sensitivity scale, the view's fov over `cg_fov`.
    pub fn degrees(&self, dx: f32, dy: f32, zoom: f32, mounted: bool) -> [f32; 2] {
        let (mx, my) = self.scaled(dx, dy, zoom, mounted);
        [my * self.m_pitch, -mx * self.m_yaw]
    }

    /// `CL_MouseMove`: under `strafe` the horizontal motion goes to `rightmove` through `m_side`,
    /// and without `cl_freelook` or `mlook`, or under `strafe`, the vertical one to `forwardmove`
    /// through `m_forward`, each truncated (`_ftol`, 0x538be0) or rounded.
    pub fn moves(
        &self,
        dx: f32,
        dy: f32,
        zoom: f32,
        mounted: bool,
        mlook: bool,
        strafe: bool,
    ) -> MouseMove {
        let (mx, my) = self.scaled(dx, dy, zoom, mounted);
        let count = |v: f32| match self.rounds {
            true => v.round_ties_even() as i32,
            false => v as i32,
        };
        let mut out = MouseMove::default();
        if strafe {
            out.side = count(mx * self.m_side);
        } else {
            out.turn[1] = -mx * self.m_yaw;
        }
        if (mlook || self.freelook) && !strafe {
            out.turn[0] = my * self.m_pitch;
        } else {
            out.forward = -count(my * self.m_forward);
        }
        out
    }
}

/// `cl_yawspeed`, `cl_pitchspeed` (both "140", archived) and
/// `cl_anglespeedkey` ("1.5"), `CL_Init` (CoDMP.exe 0x41201f..0x41206c).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AngleSpeeds {
    pub yaw: f32,
    pub pitch: f32,
    pub anglespeedkey: f32,
}

impl Default for AngleSpeeds {
    fn default() -> Self {
        AngleSpeeds {
            yaw: 140.0,
            pitch: 140.0,
            anglespeedkey: 1.5,
        }
    }
}

impl AngleSpeeds {
    /// `CL_AdjustAngles` (CoDMP.exe 0x40ade0, CoD2 Mac 0x1895bc, iw3mp.exe 0x462ff0): `[pitch, yaw]`
    /// degrees in `frame_ms` (`cls.frametime`). A key counts its whole frame; retail's
    /// `CL_KeyState` weighs the part of it the key was down.
    fn turn(self, down: &HashSet<Action>, frame_ms: i32) -> [f32; 2] {
        let mut speed = frame_ms as f32;
        if down.contains(&Action::Ads) {
            speed *= self.anglespeedkey;
        }
        let speed = speed * 0.001;
        let key = |a: Action| if down.contains(&a) { 1.0f32 } else { 0.0 };
        let mut turn = [0.0f32; 2];
        if !down.contains(&Action::Strafe) {
            turn[1] = (key(Action::TurnLeft) - key(Action::TurnRight)) * self.yaw * speed;
        }
        turn[0] = (key(Action::LookDown) - key(Action::LookUp)) * self.pitch * speed;
        turn
    }
}

/// `CL_KeyMove`'s `[forwardmove, rightmove]`, 127 a held key, `+right` and `+left` too when
/// `turns_strafe`; then `CL_MouseMove`'s counts. Each step clamps to a signed byte
/// (CoDMP.exe 0x40af20..0x40af5e, 0x40b412, 0x40b5d9; CoD2 Mac 0x18996e).
fn move_axes(down: &HashSet<Action>, turns_strafe: bool, mouse: [i32; 2]) -> [i8; 2] {
    let key = |a: Action| 127 * i32::from(down.contains(&a));
    let mut right = key(Action::Right) - key(Action::Left);
    if turns_strafe {
        right += key(Action::TurnRight) - key(Action::TurnLeft);
    }
    let byte = |v: i32| v.clamp(-128, 127);
    let keys = [key(Action::Forward) - key(Action::Back), byte(right)];
    std::array::from_fn(|i| byte(keys[i] + mouse[i]) as i8)
}

/// `CL_MouseEvent`'s two motion slots (CoDMP.exe 0x40b240): a frame takes its own slot, or with
/// `m_filter` the mean of its slot and the last frame's.
#[derive(Clone, Copy, Debug, Default)]
pub struct MouseAccum {
    dx: [f32; 2],
    dy: [f32; 2],
    index: usize,
}

impl MouseAccum {
    pub fn add(&mut self, dx: f32, dy: f32) {
        self.dx[self.index] += dx;
        self.dy[self.index] += dy;
    }

    /// Once a frame, whether or not the mouse moved.
    pub fn take(&mut self, filter: bool) -> (f32, f32) {
        let i = self.index;
        let out = if filter {
            (
                (self.dx[0] + self.dx[1]) * 0.5,
                (self.dy[0] + self.dy[1]) * 0.5,
            )
        } else {
            (self.dx[i], self.dy[i])
        };
        self.index ^= 1;
        self.dx[self.index] = 0.0;
        self.dy[self.index] = 0.0;
        out
    }

    pub fn clear(&mut self) {
        *self = MouseAccum::default();
    }
}

/// `Slot(n)` is a number key, `n` the weapon slot it requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    Forward,
    Back,
    Left,
    Right,
    /// `+gostand`.
    Jump,
    /// `gocrouch` and `goprone`.
    Crouch,
    Prone,
    /// `+moveup`: a stance up, or the jump standing.
    MoveUp,
    /// `+movedown` and `+prone`: crouched or prone while held, over the
    /// stance the other binds keep.
    MoveDown,
    HoldProne,
    /// `togglecrouch`, `toggleprone`, `lowerstance`, `raisestance`.
    ToggleCrouch,
    ToggleProne,
    LowerStance,
    RaiseStance,
    LeanLeft,
    LeanRight,
    Attack,
    Ads,
    Melee,
    Use,
    Reload,
    Slot(usize),
    NextWeapon,
    PrevWeapon,
    /// `weapalt`; its outcome is [`PlayInput::alt_weapon`]'s, which the
    /// caller runs itself to print the refusal.
    AltWeapon,
    /// United Offensive's `+sprint` (`CL_CmdButtons`, CoDUOMP.exe
    /// 0x40c700), sent only to a UO server.
    Sprint,
    /// `+mlook` (CoDMP.exe 0x40a450): the mouse pitches the view whatever
    /// `cl_freelook` says.
    MLook,
    /// `+strafe` (0x40a8c0): the mouse's horizontal motion strafes, and
    /// so do `+left` and `+right`.
    Strafe,
    /// Turn the view at `cl_yawspeed` and `cl_pitchspeed` (0x40a7a0, 0x40a7c0, 0x40a820, 0x40a840;
    /// [`PlayInput::adjust_angles`]).
    TurnLeft,
    TurnRight,
    LookUp,
    LookDown,
    /// CoD2's own binds (`play::cod2_input`); CoD1 ignores them.
    Frag,
    Smoke,
    Binoculars,
    HoldBreath,
    MeleeBreath,
    UseReload,
    ToggleAds,
    LeaveAds,
    /// CoD4's `+actionslot <n>` (1..=4): the playerstate's
    /// `actionSlotType[n - 1]` says what it does (`play::cod4_input`).
    UseSlot(usize),
    /// CoD4's `+breath_sprint` (hold breath and sprint, one key) and `+toggleads_throw` (the press
    /// flips the sight toggle, the hold is the throw key).
    BreathSprint,
    ToggleAdsThrow,
    /// CoD2's and CoD4's `+talk`: push to talk, which only voice chat
    /// reads (`crate::voice`); no cmd button.
    Talk,
}

/// The client's own stance, held level on the wire
/// (`docs/protocol-1.1.md`, "Usercmd input bits").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Stance {
    #[default]
    Stand,
    Crouch,
    Prone,
}

/// What a stance bind's press does to the kept stance (`cl_stance`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StancePress {
    Set(Stance),
    /// Presses the jump: `+gostand` or `+moveup` standing.
    Jump,
    Nothing,
}

/// The stance binds' presses, alike in every game (docs/research/cod11-console.md 9). `held` is
/// `+prone` or `+movedown` down, which stops every change to the kept stance; `+gostand` still
/// jumps standing.
pub fn stance_press(action: Action, stance: Stance, held: bool) -> StancePress {
    use Stance::{Crouch, Prone, Stand};
    let set = match (action, stance) {
        (Action::Jump, Stand) => return StancePress::Jump,
        (Action::Jump, _) => Stand,
        (Action::MoveUp, _) if held => return StancePress::Nothing,
        (Action::MoveUp, Stand) => return StancePress::Jump,
        (Action::MoveUp | Action::RaiseStance, Prone) => Crouch,
        (Action::MoveUp | Action::RaiseStance, Crouch) => Stand,
        (Action::Crouch, _) => Crouch,
        (Action::Prone, _) => Prone,
        (Action::ToggleCrouch, Crouch) => Stand,
        (Action::ToggleCrouch, _) => Crouch,
        (Action::ToggleProne, Prone) => Stand,
        (Action::ToggleProne, _) => Prone,
        (Action::LowerStance, Stand) => Crouch,
        (Action::LowerStance, Crouch) => Prone,
        _ => return StancePress::Nothing,
    };
    if held {
        StancePress::Nothing
    } else {
        StancePress::Set(set)
    }
}

/// `+prone` wins over `+movedown`.
pub fn held_stance(down: &HashSet<Action>) -> Option<Stance> {
    if down.contains(&Action::HoldProne) {
        Some(Stance::Prone)
    } else if down.contains(&Action::MoveDown) {
        Some(Stance::Crouch)
    } else {
        None
    }
}

/// One game's button layout.
pub struct StanceBits<B> {
    /// `+prone` or `+movedown` held.
    pub held: B,
    pub crouch: B,
    pub prone: B,
    pub jump: B,
    pub ads: B,
}

/// The key state CoD2's and CoD4's inputs share. `S` is the spawn the selection was last reset for.
pub struct KeyState<S> {
    down: HashSet<Action>,
    pub stance: Stance,
    /// `cl.toggleADS` / `cl->usingAds`.
    pub ads_toggle: bool,
    /// The held `+gostand` / `+moveup` keys that pressed the jump rather
    /// than moving the stance.
    jump_by: HashSet<Action>,
    /// `cg_weaponSelect`, the weapon every cmd asks for.
    pub selected: u8,
    pub offhand: u8,
    /// `cg.time`, which the session sets each frame.
    pub time: i32,
    /// `cg.time` at the last select, cycle key or respawn.
    pub selected_at: i32,
    spawn: Option<S>,
    /// The mouse's `[forwardmove, rightmove]` counts the next cmd takes.
    pub mouse_axes: [i32; 2],
}

impl<S> Default for KeyState<S> {
    fn default() -> Self {
        KeyState {
            down: HashSet::new(),
            stance: Stance::default(),
            ads_toggle: false,
            jump_by: HashSet::new(),
            selected: 0,
            offhand: 0,
            time: 0,
            selected_at: 0,
            spawn: None,
            mouse_axes: [0; 2],
        }
    }
}

impl<S: Copy + PartialEq> KeyState<S> {
    pub fn held(&self, action: Action) -> bool {
        self.down.contains(&action)
    }

    /// A fresh `+gostand` or `+moveup` press steps the stance. Returns whether the key was already
    /// down.
    pub fn key(&mut self, action: Action, pressed: bool) -> bool {
        let was = self.down.contains(&action);
        if pressed {
            self.down.insert(action);
        } else {
            self.down.remove(&action);
            self.jump_by.remove(&action);
        }
        if pressed && !was && matches!(action, Action::Jump | Action::MoveUp) {
            self.stance_press(action);
        }
        was
    }

    /// `IN_GoStandDown`, `IN_UpDown` and the stance one-shots, each gated
    /// on the held `+prone` and `+movedown`.
    pub fn stance_press(&mut self, action: Action) {
        match stance_press(action, self.stance, held_stance(&self.down).is_some()) {
            StancePress::Set(s) => self.stance = s,
            StancePress::Jump => {
                self.jump_by.insert(action);
            }
            StancePress::Nothing => {}
        }
    }

    /// False for any other action.
    pub fn stance_or_sight(&mut self, action: Action) -> bool {
        match action {
            Action::Crouch
            | Action::Prone
            | Action::ToggleCrouch
            | Action::ToggleProne
            | Action::LowerStance
            | Action::RaiseStance => self.stance_press(action),
            Action::ToggleAds => self.ads_toggle = !self.ads_toggle,
            Action::LeaveAds => self.ads_toggle = false,
            _ => return false,
        }
        true
    }

    /// The stance a held `+prone` or `+movedown` forces, if either is.
    pub fn held_stance(&self) -> Option<Stance> {
        held_stance(&self.down)
    }

    /// Lets go of every held key; the stance and the selection stay.
    pub fn release_all(&mut self) {
        self.down.clear();
        self.jump_by.clear();
    }

    /// `CG_SelectWeaponIndex`: another weapon drops the sight toggle.
    pub fn select(&mut self, w: u8) {
        self.selected_at = self.time;
        if w != self.selected {
            self.selected = w;
            self.ads_toggle = false;
        }
    }

    /// `weapnext` and `weapprev`: whether `cg_weaponCycleDelay` ms ran since the last select. One
    /// that may cycle starts them again.
    pub fn may_cycle(&mut self, delay_ms: i32) -> bool {
        let may = self.time.wrapping_sub(self.selected_at) >= delay_ms;
        if may {
            self.selected_at = self.time;
        }
        may
    }

    /// `CG_Respawn` on a new `spawn`; else a selection the playerstate no longer holds
    /// (`holds_selected`) falls back to its weapon.
    pub fn respawn(&mut self, spawn: S, weapon: u8, offhand: u8, holds_selected: bool) {
        if self.spawn.replace(spawn) != Some(spawn) {
            self.selected = weapon;
            self.offhand = offhand;
            self.stance = Stance::Stand;
            self.ads_toggle = false;
            self.selected_at = self.time;
        } else if !holds_selected && weapon != 0 {
            self.selected = weapon;
        }
    }

    /// The next playerstate is a respawn.
    pub fn forget_spawn(&mut self) {
        self.spawn = None;
        self.selected_at = 0;
    }

    /// The cmd's `weapon` and `offHandIndex`.
    pub fn weapons(&self) -> (u8, u8) {
        (self.selected, self.offhand)
    }

    pub fn held_bits<B: Copy + Default + std::ops::BitOrAssign>(&self, table: &[(Action, B)]) -> B {
        let mut b = B::default();
        for &(a, bits) in table {
            if self.down.contains(&a) {
                b |= bits;
            }
        }
        b
    }

    /// The held stance (else `cl_stance`), the jump (a noclip, UFO or spectator `pm_type` jumps on
    /// a held key) and the sight toggle against `+speed_throw`.
    pub fn stance_and_jump_bits<B: Copy + Default + std::ops::BitOrAssign>(
        &self,
        pm_type: i32,
        bits: &StanceBits<B>,
    ) -> B {
        let mut b = B::default();
        let key_stance = held_stance(&self.down);
        if key_stance.is_some() {
            b |= bits.held;
        }
        match key_stance.unwrap_or(self.stance) {
            Stance::Crouch => b |= bits.crouch,
            Stance::Prone => b |= bits.prone,
            Stance::Stand => {}
        }
        let up = self.down.contains(&Action::Jump) || self.down.contains(&Action::MoveUp);
        if !self.jump_by.is_empty() || (up && (2..=4).contains(&pm_type)) {
            b |= bits.jump;
        }
        if self.ads_toggle != self.down.contains(&Action::Ads) {
            b |= bits.ads;
        }
        b
    }

    /// `forwardmove` and `rightmove`, `+right` and `+left` in the second when `turns_strafe`.
    pub fn move_axes(&self, turns_strafe: bool) -> [i8; 2] {
        move_axes(&self.down, turns_strafe, self.mouse_axes)
    }

    /// `[pitch, yaw]` degrees the turn keys turn the view in `frame_ms`.
    pub fn turn_keys(&self, frame_ms: i32, speeds: AngleSpeeds) -> [f32; 2] {
        speeds.turn(&self.down, frame_ms)
    }

    /// Whether `+mlook` and `+strafe` are held, which `CL_MouseMove` reads.
    pub fn mlook_strafe(&self) -> (bool, bool) {
        (self.held(Action::MLook), self.held(Action::Strafe))
    }

    /// Keeps a [`MouseMove`]'s move counts for the next cmd.
    pub fn mouse_counts(&mut self, m: MouseMove) {
        self.mouse_axes[0] += m.forward;
        self.mouse_axes[1] += m.side;
    }
}

/// What a cmd and the weapon selection read of the newest playerstate. Not the stance: `cl_stance`
/// never reads the playerstate's. The default stands in before the first snapshot.
#[derive(Clone, Default)]
pub struct Held {
    pub weapon: u8,
    pub slots: [u8; 8],
    /// `ps.weapons`: bit `n` while weapon `n` is carried, two words on 1.1 and 1.5 and four on UO
    /// (`BG_PlayerHasWeapon`, uo cgame 0x30047370).
    pub owned: u128,
    /// Bit `n` while weapon `n` has a round in its clip or reserve,
    /// `ammo[ammoIndex] + ammoclip[clipIndex] != 0` (cgame 0x300381b0).
    pub loaded: u128,
    /// Configstring 7's `altWeapon` links by weapon number, 0 none (the def's `+0x2fc`). Its length
    /// less one is the weapon count.
    pub alt: Vec<u8>,
    /// `pm_flags` 0x40000: our own live body's view, the gate on every weapon bind
    /// (0x30037f90..0x300382f0). Retail reads `cg.snap`'s ([`Held::cg_snap`]).
    pub own_view: bool,
    /// `(clientNum, stats[5])`: a new value is a respawn or a new followed
    /// client (0x300300b8). `None` before the first snapshot.
    pub spawn: Option<(i32, i32)>,
    /// `eFlags & 0xc000`: on a mounted gun, where `weapalt` refuses.
    pub mounted: bool,
    /// The server speaks United Offensive's protocol, whose cmd carries the
    /// sprint button.
    pub sprint_button: bool,
    /// The last weapon slot: 5 on 1.1 and 1.5, UO's 7 (`satchel` 6, `binocular` 7;
    /// cod11-hud-protocol.md, "Weapon slots"), CoD2's 2.
    pub slot_count: usize,
    /// A UO seat whose rider may not fire his own weapon: `weaponslot` refuses (uo cgame
    /// 0x3004776c). The seat bit is the predicted `eFlags`; `vehType` and `vehPos` are `cg.snap`'s
    /// ([`Held::cg_snap`]).
    pub seat_refuses_slot: bool,
    /// The same test for `weapalt` (0x30047429), which reads the predicted
    /// `vehType` and `vehPos` too.
    pub seat_refuses_alt: bool,
    /// `+gostand` and `+moveup` lift in every stance: `pm_type` 2, 3 and 4 (CoDMP.exe 0x40af90), or
    /// a UO vehicle seat (CoDUOMP.exe 0x40c056).
    pub lifts: bool,
}

/// UO's seat gate: the seat bit off `eflags_ps`, `vehType` 1 and `vehPos` 3
/// (the jeep passenger, who fires his own weapon) off `seat_ps`.
fn seat_refuses(p: &Cod1Wire, eflags_ps: &PlayerState, seat_ps: &PlayerState) -> bool {
    p.is_uo()
        && eflags_ps.get(p, PsField::EFlags) & EF_IN_VEHICLE_V22 != 0
        && !(seat_ps.get(p, PsField::VehType) == 1 && seat_ps.get(p, PsField::VehPos) == 3)
}

impl Held {
    pub fn from_ps(ps: &PlayerState, p: &Cod1Wire, weapons: &[Option<WeaponDef>]) -> Held {
        let lo = ps.get(p, PsField::Weaponslots0).to_le_bytes();
        let hi = ps.get(p, PsField::Weaponslots4).to_le_bytes();
        let mut slots = [0u8; 8];
        slots[..4].copy_from_slice(&lo);
        slots[4..].copy_from_slice(&hi);
        let owned = ps.weapon_bits(p, PsField::WEAPONS);
        let count = |a: &[i16], i: usize| a.get(i).copied().map_or(0, i32::from);
        let mut loaded = 0;
        let mut alt = vec![0u8; weapons.len()];
        for (n, def) in weapons.iter().enumerate().take(MAX_HELD) {
            let Some(def) = def else { continue };
            if count(&ps.arrays.ammo, def.ammo_index) + count(&ps.arrays.ammoclip, def.clip_index)
                != 0
            {
                loaded |= 1 << n;
            }
            alt[n] = u8::try_from(def.alt_index).unwrap_or(0);
        }
        Held {
            weapon: ps.get(p, PsField::Weapon) as u8,
            slots,
            owned,
            loaded,
            alt,
            own_view: ps.get(p, PsField::PmFlags) & PMF_OWN_VIEW != 0,
            spawn: Some((ps.get(p, PsField::ClientNum), ps.arrays.stats[5])),
            mounted: ps.get(p, PsField::EFlags) & EF_MOUNTED != 0,
            sprint_button: p.is_uo(),
            slot_count: if p.is_uo() { 7 } else { 5 },
            seat_refuses_slot: seat_refuses(p, ps, ps),
            seat_refuses_alt: seat_refuses(p, ps, ps),
            lifts: (2..=4).contains(&ps.get(p, PsField::PmType))
                || p.is_uo() && ps.get(p, PsField::EFlags) & EF_IN_VEHICLE_V22 != 0,
        }
    }

    /// The fields the weapon binds read off `cg.snap`, the older of the drawn pair, not the newest:
    /// the own-view bit (1.1 0x3003830c, UO 0x30047792) and `weaponslot`'s `vehType` and `vehPos`
    /// (UO 0x30047778).
    pub fn cg_snap(&mut self, newest: &PlayerState, snap: &PlayerState, p: &Cod1Wire) {
        self.own_view = snap.get(p, PsField::PmFlags) & PMF_OWN_VIEW != 0;
        self.seat_refuses_slot = seat_refuses(p, newest, snap);
    }

    /// The bits off the predicted playerstate, which the out-of-ammo switch reads (cgame 0x300381b0
    /// reads `0x3020715c`).
    pub fn predicted(
        &mut self,
        ps: &vcod_common::pmove::PlayerState,
        weapons: &[Option<WeaponDef>],
    ) {
        self.weapon = ps.weapon;
        self.slots = ps.weapon_slots;
        self.owned = ps.weapons_held;
        self.loaded = 0;
        for (n, def) in weapons.iter().enumerate().take(MAX_HELD) {
            let Some(def) = def else { continue };
            let count = |a: &[i16], i: usize| a.get(i).copied().map_or(0, i32::from);
            if count(&ps.ammo, def.ammo_index) + count(&ps.ammoclip, def.clip_index) != 0 {
                self.loaded |= 1 << n;
            }
        }
    }

    /// The weapon slots (`0x300382f0`, uo cgame 0x30047750); 0 is `none`.
    fn slot_range(&self) -> std::ops::RangeInclusive<usize> {
        1..=self.slot_count
    }

    pub fn owns(&self, w: u8) -> bool {
        usize::from(w) < MAX_HELD && self.owned >> w & 1 != 0
    }

    fn usable(&self, w: u8, need_ammo: bool) -> bool {
        !need_ammo || (usize::from(w) < MAX_HELD && self.loaded >> w & 1 != 0)
    }

    fn alt_of(&self, w: u8) -> u8 {
        self.alt.get(usize::from(w)).copied().unwrap_or(0)
    }

    /// The highest weapon number, the cgame's weapon count (`0x300eef38`).
    fn count(&self) -> u8 {
        u8::try_from(self.alt.len().saturating_sub(1)).unwrap_or(u8::MAX)
    }

    /// 0x3000f5c0: the slot holding `w` or a weapon `w`'s `altWeapon` links lead to, 0 for none or
    /// for a weapon not carried. Stock files leave `slotStackable` 0, so only the slot bytes are
    /// read.
    fn slot_of(&self, w: u8) -> usize {
        if !self.owns(w) {
            return 0;
        }
        std::iter::once(w)
            .chain(alt_chain(w, |a| self.alt_of(a)))
            .find_map(|at| self.slot_range().find(|&n| self.slots[n] == at))
            .unwrap_or(0)
    }

    /// Whether `of` sits further along `w`'s `altWeapon` chain (the walk at
    /// 0x30038661, which skips the selection's other modes).
    fn alt_mode_of(&self, w: u8, of: u8) -> bool {
        alt_chain(w, |a| self.alt_of(a)).any(|at| at == of)
    }

    /// 0x30038570, CoD2's `CG_CycleWeap` (Mac 0x1dbac4): the selection a cycle from `selected`
    /// leaves, 0 for one no longer carried. `need_ammo` skips the empty weapons.
    pub fn cycled(&self, selected: u8, forward: bool, need_ammo: bool) -> u8 {
        if !self.own_view {
            return selected;
        }
        let w = cycle_pick(self, selected, forward, need_ammo).unwrap_or(selected);
        if self.owns(w) { w } else { 0 }
    }

    /// 0x300381b0, CoD2's `CG_OutOfAmmoChange` (Mac 0x1dc0c2): with the held weapon in a slot, the
    /// first slot from 1 whose weapon has a round left, else the cycle forward over loaded weapons.
    pub fn out_of_ammo(&self, selected: u8) -> u8 {
        let slotted = self
            .slot_range()
            .map(|n| self.slots[n])
            .find(|&w| w != 0 && self.usable(w, true))
            .filter(|_| self.slot_of(self.weapon) != 0);
        slotted.unwrap_or_else(|| self.cycled(selected, true, true))
    }
}

/// What `weapalt` did with the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AltWeapon {
    Selected,
    /// The selection has no `altWeapon`: the cgame prints
    /// `CGAME_THIS_WEAPON_HAS_NO_ALTERNATE` as a game message.
    NoAlternate,
    /// Off our own view, on a mounted gun, or the mode is not carried.
    Refused,
}

/// The ads bit is set when `cl_run` equals the `+speed` key's state (CoDMP.exe 0x40aefb): 1, the
/// default, aims while the key is held, 0 while it is not.
#[derive(Clone, Copy, Debug)]
pub struct ClRun(pub i32);

impl Default for ClRun {
    fn default() -> Self {
        ClRun(1)
    }
}

/// `cl_goStandJumpTime`: above 0, `+gostand` jumps only this many ms after the press that stood
/// (CoDMP.exe 0x40ad40).
#[derive(Clone, Copy, Debug, Default)]
pub struct GoStand {
    pub jump_time: i32,
    /// The client's clock, ms, which the session sets with the cvar.
    pub now: i32,
    stood_at: Option<i32>,
}

impl GoStand {
    /// A `+gostand` press under the cvar, `held` as in [`stance_press`]; `None` while it is off.
    fn press(&mut self, held: bool) -> Option<StancePress> {
        if self.jump_time <= 0 {
            return None;
        }
        let soon = |at: i32| self.now.wrapping_sub(at) < self.jump_time;
        if self.stood_at.is_some_and(soon) {
            self.stood_at = None;
            return Some(StancePress::Jump);
        }
        self.stood_at = Some(self.now);
        Some(match held {
            true => StancePress::Nothing,
            false => StancePress::Set(Stance::Stand),
        })
    }
}

/// Held keys, mouse motion and the weapon selection between `build` calls.
#[derive(Default)]
pub struct PlayInput {
    down: HashSet<Action>,
    /// The keys pressed since the last cmd, and whether one pressed the jump: a key let go again
    /// still counts for the next cmd (`wasPressed`, CoDMP.exe 0x40b600).
    fresh: HashSet<Action>,
    fresh_jump: bool,
    /// Set while a wheel notch runs its bind. Retail gives its press and its release one time
    /// (0x466be0): long enough for a button, too short for a move or a jump.
    pub notch: bool,
    /// `cl_stance`: only the binds, the respawn reset, the forced-stance events and the server's `v
    /// cl_stance` write it, never the playerstate (cod11-console.md 9). A held `+prone` or
    /// `+movedown` overrides it in the cmd.
    wanted_stance: Stance,
    /// Retail's `cg_weaponSelect` (`0x301cbb0c`). The playerstate never moves it, so the ladder's
    /// empty hands and a mounted gun keep it (docs/research/cod11-combat.md, 9.8).
    selected: u8,
    /// The selection [`PlayInput::update_select`] last read, which the frame draws.
    drawn_select: u8,
    /// The `Held::spawn` the selection was last reset for; `None` until the
    /// first snapshot of a gamestate.
    spawn: Option<(i32, i32)>,
    /// The newest playerstate seen, which a bind resolves against.
    held: Held,
    /// A select or a respawn reset `cl_run` to 1 since the last
    /// [`PlayInput::take_run_reset`].
    run_reset: bool,
    /// The held `+gostand` / `+moveup` keys that pressed the jump, which
    /// they do only standing (CoDMP.exe 0x40ad40, 0x40a670).
    jump_by: HashSet<Action>,
    /// Raw view angles, ANGLE2SHORT units; pitch (index 0) down-positive, yaw (index 1) as
    /// `FlyCamera`'s own sign, index 2 unused. Unclamped: retail's server clamps pitch at 16000
    /// short units, and so does the drawn view.
    raw_angles: [i32; 3],
    /// The sub-unit rest of the mouse motion per axis [pitch, yaw], carried
    /// so slow motion still turns.
    mouse_rest: [f32; 2],
    pub cl_run: ClRun,
    pub go_stand: GoStand,
    /// The view kick, degrees per axis, wire convention
    /// (`play::recoil::Recoil::view_kick`).
    pub kick: [f32; 3],
    /// `wbuttons` 0x4 while the shellshock runs, set each frame like the
    /// kick (cgame syscall 0x57, `play::shock`).
    pub shellshock: bool,
    /// United Offensive's `wbuttons` 0x1 while the flame report holds
    /// (uo cgame trap 0x58, `fx::flame::FlameSystem::report`).
    pub in_flame: bool,
    /// `buttons` 0x2 (`BUTTON_TALK`) while a key catcher is up, set each
    /// frame from [`talking`].
    pub talking: bool,
    /// This frame's turn caps under a shellshock.
    pub turn_cap: TurnCap,
    /// The mouse's `forwardmove` and `rightmove` counts ([`MouseMove`])
    /// not yet in a cmd.
    mouse_axes: [i32; 2],
}

impl PlayInput {
    pub fn key(&mut self, action: Action, pressed: bool) {
        let was_down = self.down.contains(&action);
        if pressed {
            self.down.insert(action);
        } else {
            self.down.remove(&action);
            self.jump_by.remove(&action);
        }
        if pressed && !was_down {
            use Action::{Attack, LeanLeft, LeanRight, Melee, Reload, Use};
            if !self.notch || matches!(action, Attack | Melee | Use | Reload | LeanLeft | LeanRight)
            {
                self.fresh.insert(action);
            }
            self.on_press(action);
        }
    }

    /// While set the stance binds and the forced-stance events leave `cl_stance` alone
    /// (`cl_stanceTemp` 1, docs/research/cod11-console.md 9).
    pub fn stance_held(&self) -> bool {
        held_stance(&self.down).is_some()
    }

    fn on_press(&mut self, action: Action) {
        let held = self.stance_held();
        let timed = (action == Action::Jump)
            .then(|| self.go_stand.press(held))
            .flatten();
        match timed.unwrap_or_else(|| stance_press(action, self.wanted_stance, held)) {
            StancePress::Set(s) => self.wanted_stance = s,
            StancePress::Jump => {
                self.jump_by.insert(action);
                self.fresh_jump |= !self.notch;
            }
            StancePress::Nothing => {}
        }
        match action {
            Action::Slot(n) => self.weapon_slot(n),
            Action::NextWeapon => self.cycle(true),
            Action::PrevWeapon => self.cycle(false),
            _ => {}
        }
    }

    /// The stance an `EV_STANCE_FORCE_*` sets, retail cgame's write of
    /// `cl_stance` (0x3001df6d).
    pub fn force_stance(&mut self, stance: Stance) {
        self.wanted_stance = stance;
    }

    /// Lets go of every held key, for a grab release or focus loss. The
    /// stance and the weapon selection stay: neither is a held key.
    pub fn release_all(&mut self) {
        self.down.clear();
        self.jump_by.clear();
        self.fresh.clear();
        self.fresh_jump = false;
    }

    /// Turns the view by `[pitch, yaw]` degrees ([`MouseLook::degrees`]),
    /// the frame's sum held inside its cap.
    pub fn mouse(&mut self, delta: [f32; 2]) {
        for (axis, d) in self.turn_cap.turn(delta).into_iter().enumerate() {
            // An infinite rest would hold the axis still from here on.
            let total = finite(self.mouse_rest[axis] + d * SHORT_PER_DEG);
            let whole = total.trunc();
            self.raw_angles[axis] = self.raw_angles[axis].wrapping_add(whole as i32);
            self.mouse_rest[axis] = total - whole;
        }
    }

    /// Spends a frame's [`MouseMove`]: the turn now, the move counts in
    /// the next cmd built.
    pub fn mouse_move(&mut self, m: MouseMove) {
        self.mouse(m.turn);
        self.mouse_axes[0] += m.forward;
        self.mouse_axes[1] += m.side;
    }

    /// [`AngleSpeeds::turn`], first in every cmd. The shellshock cap is the mouse's alone.
    pub fn adjust_angles(&mut self, frame_ms: i32, speeds: AngleSpeeds) {
        for (axis, d) in speeds.turn(&self.down, frame_ms).into_iter().enumerate() {
            let total = self.mouse_rest[axis] + d * SHORT_PER_DEG;
            let whole = total.trunc();
            self.raw_angles[axis] += whole as i32;
            self.mouse_rest[axis] = total - whole;
        }
    }

    /// Whether `+mlook` and `+strafe` are held, which `CL_MouseMove` reads.
    pub fn mlook_strafe(&self) -> (bool, bool) {
        (
            self.down.contains(&Action::MLook),
            self.down.contains(&Action::Strafe),
        )
    }

    /// `centerview` (CoDMP.exe 0x40ab60) and `-mlook` under `cl_freelook` 0
    /// (0x40a460): `cl.viewangles[PITCH] = -SHORT2ANGLE(delta_angles)`.
    pub fn center_view(&mut self, delta_pitch: i32) {
        self.raw_angles[0] = delta_pitch.wrapping_neg();
        self.mouse_rest[0] = 0.0;
    }

    /// `cg_weaponSelect`.
    pub fn selected(&self) -> u8 {
        self.selected
    }

    /// `CG_UpdateCvars` at the head of a frame (0x30033980): a bind's select is in, one the frame's
    /// own snapshot makes (`CG_Respawn`, the `a` command, a pickup) draws from the next frame on.
    pub fn update_select(&mut self) {
        self.drawn_select = self.selected;
    }

    /// The selection the HUD names, counts the ammo of and grows the strip's icon for.
    pub fn drawn_select(&self) -> u8 {
        self.drawn_select
    }

    /// A new `(clientNum, stats[5])` is the cgame's respawn reset (0x30028a70): the playerstate's
    /// weapon, `cl_run` 1 and `cl_stance` 0.
    pub fn sync(&mut self, held: &Held) {
        if let Some(spawn) = held.spawn
            && self.spawn.replace(spawn) != Some(spawn)
        {
            self.selected = held.weapon;
            self.run_reset = true;
            self.wanted_stance = Stance::Stand;
        }
        self.held.clone_from(held);
    }

    /// A map load: the first snapshot resets the selection whatever its
    /// spawn count (0x3002fa8f, 0x3003037f).
    pub fn new_gamestate(&mut self) {
        self.spawn = None;
    }

    /// `cg.mapRestart` (0x30207154) takes the next snapshot through the respawn reset whatever its
    /// spawn count (0x30030009).
    pub fn map_restart(&mut self) {
        self.spawn = None;
    }

    /// Whether `cl_run` went back to 1 since the last call: the caller writes the cvar.
    pub fn take_run_reset(&mut self) -> bool {
        std::mem::take(&mut self.run_reset)
    }

    /// The cgame's select (0x30037f20): a new weapon resets `cl_run` to 1
    /// unless it is the selection's `altWeapon`, a mode switch on one gun.
    fn select(&mut self, weapon: u8) {
        if weapon == self.selected {
            return;
        }
        let alt_mode = weapon != 0 && self.held.alt_of(self.selected) == weapon;
        self.selected = weapon;
        self.run_reset |= !alt_mode;
    }

    /// The gates before a weapon bind stamps the weapon name and before `cg_weaponCycleDelay`
    /// (`weaponslot` 0x300382f0, the cycle 0x30038040, `weapalt` 0x30037f90; UO 0x30047750,
    /// 0x300474c0, 0x30047400). A select these pass stamps even when the slot or the mode is empty.
    pub fn select_allowed(&self, action: Action) -> bool {
        let h = &self.held;
        h.own_view
            && match action {
                Action::Slot(_) => !h.seat_refuses_slot,
                Action::AltWeapon => !h.mounted && !h.seat_refuses_alt,
                _ => true,
            }
    }

    /// `weapalt` (0x30037f90): the selection's `altWeapon`, when it is
    /// carried. Refused by [`PlayInput::select_allowed`].
    pub fn alt_weapon(&mut self) -> AltWeapon {
        if !self.select_allowed(Action::AltWeapon) {
            return AltWeapon::Refused;
        }
        let h = &self.held;
        let alt = h.alt_of(self.selected);
        if alt == 0 {
            return AltWeapon::NoAlternate;
        }
        if !h.owns(alt) {
            return AltWeapon::Refused;
        }
        self.select(alt);
        AltWeapon::Selected
    }

    /// `weapon <name|number>` (0x30038130), selected unchecked like `a`; a 0 does nothing. Returns
    /// whether it selected.
    pub fn weapon_command(&mut self, arg: &str, index: impl Fn(&str) -> Option<u8>) -> bool {
        if !self.held.own_view {
            return false;
        }
        // 0x3000f260's miss falls through to `atol`, which reads a leading
        // number and 0 for anything else.
        let w = index(arg)
            .filter(|&w| w != 0)
            .unwrap_or_else(|| atoi_msvc(arg) as u8);
        if w == 0 {
            return false;
        }
        self.select(w);
        true
    }

    /// The server's `a <weapon>` (0x3002e139), unchecked; a value past the weapon count or below 0
    /// reads 0 (0x30033e3e..0x30033e94).
    pub fn server_select(&mut self, arg: &str) {
        let w = arg.trim().parse::<i64>().unwrap_or(0);
        let w = u8::try_from(w)
            .ok()
            .filter(|&w| w <= self.held.count())
            .unwrap_or(0);
        self.select(w);
    }

    /// `CG_ItemPickup` (0x3001da80): it becomes the selection only while nothing is selected, and
    /// leaves `cl_run` alone.
    pub fn picked_up(&mut self, weapon: u8) {
        if self.selected == 0 {
            self.selected = weapon;
        }
    }

    /// For [`PlayInput::out_of_ammo`] (see [`Held::predicted`]). The next [`PlayInput::sync`] puts
    /// the snapshot's back.
    pub fn predict_held(
        &mut self,
        ps: &vcod_common::pmove::PlayerState,
        weapons: &[Option<WeaponDef>],
    ) {
        self.held.predicted(ps, weapons);
    }

    /// [`Held::out_of_ammo`]'s pick becomes the selection.
    pub fn out_of_ammo(&mut self) {
        self.select(self.held.out_of_ammo(self.selected));
    }

    /// `weaponslot` (0x300382f0). Slot 0 and one past the protocol's last do nothing.
    fn weapon_slot(&mut self, n: usize) {
        let h = &self.held;
        if !self.select_allowed(Action::Slot(n)) || !h.slot_range().contains(&n) {
            return;
        }
        let w = h.slots[n];
        if w != 0 && h.owns(w) {
            self.select(w);
        }
    }

    /// `weapnext` (`forward`) and `weapprev` (0x30038040, 0x300380b0).
    fn cycle(&mut self, forward: bool) {
        self.select(self.held.cycled(self.selected, forward, false));
    }

    /// The cgame's `trap_SetViewAngles` (uo cgame trap 0xf7): the view put
    /// at `[pitch, yaw]` degrees, wire convention, over `delta_angles`.
    pub fn set_view(&mut self, view: [f32; 2], delta: [i32; 3]) {
        for (i, deg) in view.into_iter().enumerate() {
            self.raw_angles[i] = ((deg * SHORT_PER_DEG) as i32).wrapping_sub(delta[i]);
            self.mouse_rest[i] = 0.0;
        }
    }

    /// `CL_FinishMove` (CoDMP.exe `0x40b6b7`): `ANGLE2SHORT(cl.viewangles + kick)`, the sum
    /// truncated once (`_ftol`), so the server aims the shot where the kicked view points (combat
    /// doc, 15.7).
    pub fn cmd_angles(&self) -> [i32; 3] {
        std::array::from_fn(|i| {
            let rest = self.mouse_rest.get(i).copied().unwrap_or(0.0);
            let units = f64::from(self.raw_angles[i]) + f64::from(rest);
            (units + f64::from(self.kick[i]) * f64::from(SHORT_PER_DEG)).trunc() as i32
        })
    }

    pub fn build(&mut self, server_time: i32, held: &Held) -> UserCmd {
        let key_stance = held_stance(&self.down);
        self.sync(held);
        let weapon = self.selected;
        // `CL_KeyMove` reads the sight, the sprint and a held stance off the key alone.
        let on = &self.down | &std::mem::take(&mut self.fresh);
        let jump = std::mem::take(&mut self.fresh_jump) || !self.jump_by.is_empty();

        // `CL_KeyMove` (CoDMP.exe 0x40ae90): the jump's 127 and a stance's -127 add
        // (0x40afc2..0x40b010).
        let mut wbuttons = 0u8;
        let mut up = if jump { 127 } else { 0 };
        if key_stance.is_some() {
            wbuttons |= msg::WBUTTON_STANCE_HELD;
        }
        match key_stance.unwrap_or(self.wanted_stance) {
            Stance::Crouch => {
                wbuttons |= msg::WBUTTON_CROUCH;
                up -= 127;
            }
            Stance::Prone => {
                wbuttons |= msg::WBUTTON_PRONE;
                up -= 127;
            }
            Stance::Stand => {}
        }
        // The record both keys press whatever the stance (0x87a148, 0x40afa9).
        if held.lifts && (on.contains(&Action::Jump) || on.contains(&Action::MoveUp)) {
            up = i8::saturating_add(up, 127);
        }
        if on.contains(&Action::LeanLeft) {
            wbuttons |= msg::WBUTTON_LEAN_LEFT;
        }
        if on.contains(&Action::LeanRight) {
            wbuttons |= msg::WBUTTON_LEAN_RIGHT;
        }
        if on.contains(&Action::Reload) {
            wbuttons |= msg::WBUTTON_RELOAD;
        }
        if self.shellshock {
            wbuttons |= msg::WBUTTON_SHELLSHOCK;
        }
        if self.in_flame {
            wbuttons |= msg::WBUTTON_IN_FLAME_V22;
        }

        let mut buttons = 0u8;
        if on.contains(&Action::Attack) {
            buttons |= msg::BUTTON_ATTACK;
        }
        if self.cl_run.0 == self.down.contains(&Action::Ads) as i32 {
            buttons |= msg::BUTTON_ADS;
        }
        if on.contains(&Action::Melee) {
            buttons |= msg::BUTTON_MELEE;
        }
        if on.contains(&Action::Use) {
            buttons |= msg::BUTTON_USE;
        }
        if held.sprint_button && self.down.contains(&Action::Sprint) {
            buttons |= msg::BUTTON_SPRINT_V22;
        }
        if self.talking {
            buttons |= msg::BUTTON_TALK;
        }

        let strafe = self.down.contains(&Action::Strafe);
        let mouse = std::mem::take(&mut self.mouse_axes);
        let [forward, right] = move_axes(&on, strafe, mouse);

        UserCmd {
            server_time,
            buttons,
            wbuttons,
            weapon,
            angles: self.cmd_angles(),
            forward,
            right,
            up,
            ..Default::default()
        }
    }
}

/// `CL_CmdButtons`' talk bit (CoDMP.exe 0x40b600, 1.5 0x40c130, UO 0x40c700): the quick message
/// menus set `cl_bypassMouseInput` 1 and never send it (docs/research/cod11-console.md, "The talk
/// button").
pub fn talking(console: bool, menus: bool, chat: bool, bypass_mouse: i32) -> bool {
    (console || menus || chat) && bypass_mouse == 0
}

/// 0x30038570, from the selection `from`: the slots past it, the carried weapons in no slot, then
/// the first slot from the end the walk started at. With `from` in no slot: the weapon numbers from
/// it, wrapping, less its own alt modes, then the slots. `need_ammo` skips the empty ones.
fn cycle_pick(h: &Held, from: u8, forward: bool, need_ammo: bool) -> Option<u8> {
    let dir: i32 = if forward { 1 } else { -1 };
    let first_slot = || {
        let mut order: Vec<usize> = h.slot_range().collect();
        if !forward {
            order.reverse();
        }
        order
            .into_iter()
            .map(|n| h.slots[n])
            .find(|&w| w != 0 && h.usable(w, need_ammo))
    };
    // 0x30038430. Forward stops short of the last weapon number, as retail's.
    let unslotted = || {
        let n = i32::from(h.count());
        let mut w = if forward { 1 } else { n };
        loop {
            if w < 1 || w > n {
                return None;
            }
            let wu = w as u8;
            if h.owns(wu) && h.slot_of(wu) == 0 && h.usable(wu, need_ammo) {
                return Some(wu);
            }
            w += dir;
            if w == 0 || w == n {
                return None;
            }
        }
    };
    let slot = h.slot_of(from);
    if slot == 0 {
        let n = i32::from(h.count());
        if n == 0 {
            return None;
        }
        let stop = if forward { 1 } else { n };
        let mut w = i32::from(from);
        loop {
            w = (n - 1 + dir + w).rem_euclid(n) + 1;
            if w == stop {
                return first_slot().or_else(unslotted);
            }
            let wu = w as u8;
            if h.owns(wu)
                && !h.alt_mode_of(wu, from)
                && h.slot_of(wu) == 0
                && h.usable(wu, need_ammo)
            {
                return Some(wu);
            }
        }
    }
    // UO wraps over its seven slots (uo cgame 0x300479d8).
    let count = h.slot_count as i32;
    let end = if forward { 1 } else { count };
    let mut s = slot as i32;
    loop {
        s = (s + count - 1 + dir).rem_euclid(count) + 1;
        if s == end {
            break;
        }
        let w = h.slots[s as usize];
        if w != 0 && h.usable(w, need_ammo) {
            return Some(w);
        }
    }
    unslotted().or_else(first_slot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::shell::{Effect, Shell};

    /// Slot 1 holds 10, slot 3 holds 3, slot 4 holds 6; 11 is 10's alt mode, 20 a carried weapon in
    /// no slot. Everything is loaded.
    fn held(weapon: u8) -> Held {
        let mut alt = vec![0; 33];
        alt[10] = 11;
        alt[11] = 10;
        let owned = [3, 6, 10, 11].iter().fold(0, |m, w| m | 1u128 << w);
        Held {
            weapon,
            slots: [0, 10, 0, 3, 6, 0, 0, 0],
            owned,
            loaded: owned,
            alt,
            own_view: true,
            spawn: Some((0, 1)),
            mounted: false,
            sprint_button: false,
            slot_count: 5,
            seat_refuses_slot: false,
            seat_refuses_alt: false,
            lifts: false,
        }
    }

    /// 1->2, 2->1, 3->1.
    #[test]
    fn alt_walks_end_on_a_loop_that_skips_the_start() {
        let mut h = held(3);
        h.alt = vec![0, 2, 1, 1];
        h.slots = [0; 8];
        h.owned = 0b1110;
        assert_eq!(h.slot_of(3), 0);
        assert!(h.alt_mode_of(3, 2));
        assert!(!h.alt_mode_of(3, 3));
        // One-way: 1->2, 2 has none.
        h.alt = vec![0, 2, 0, 0];
        assert_eq!(h.slot_of(1), 0);
        assert!(!h.alt_mode_of(1, 3));
    }

    #[test]
    fn sprint_reaches_only_a_uo_cmd() {
        let mut i = synced(10);
        i.key(Action::Sprint, true);
        assert_eq!(i.build(0, &held(10)).buttons & msg::BUTTON_SPRINT_V22, 0);
        let uo = Held {
            sprint_button: true,
            ..held(10)
        };
        assert_ne!(i.build(8, &uo).buttons & msg::BUTTON_SPRINT_V22, 0);
    }

    /// coduo-vehicles.md 2: the seated capture's cmds carry the same bytes.
    #[test]
    fn a_seat_drives_with_the_stock_keys() {
        let mut i = synced(10);
        for a in [
            Action::Forward,
            Action::Right,
            Action::Jump,
            Action::Attack,
            Action::Melee,
            Action::Use,
        ] {
            i.key(a, true);
        }
        let c = i.build(0, &held(10));
        assert_eq!((c.forward, c.right, c.up), (127, 127, 127));
        assert_eq!(
            c.buttons & (msg::BUTTON_ATTACK | msg::BUTTON_MELEE | msg::BUTTON_USE),
            msg::BUTTON_ATTACK | msg::BUTTON_MELEE | msg::BUTTON_USE
        );
    }

    #[test]
    fn set_view_lands_the_cmd_on_the_view() {
        let mut i = synced(10);
        i.mouse([3.3, -40.7]);
        let delta = [1234, 60000, 0];
        i.set_view([-10.0, 45.0], delta);
        let c = i.build(0, &held(10));
        let view = |k: usize| ((c.angles[k] + delta[k]) as i16) as f32 * 360.0 / 65536.0;
        assert!((view(0) + 10.0).abs() < 0.01, "{}", view(0));
        assert!((view(1) - 45.0).abs() < 0.01, "{}", view(1));
    }

    /// `eFlags` show the body crouched.
    fn crouched_echo() -> Held {
        let p = &vcod_common::net::protocol::PROTOCOL_V1;
        let mut ps = PlayerState::null(p);
        ps.fields[PlayerState::field_index(p, "eFlags").unwrap()] = EF_CROUCH;
        Held {
            weapon: 10,
            own_view: true,
            spawn: Some((0, 1)),
            ..Held::from_ps(&ps, p, &[])
        }
    }

    /// `held(weapon)` already seen, so binds resolve against it.
    fn synced(weapon: u8) -> PlayInput {
        let mut i = PlayInput::default();
        i.sync(&held(weapon));
        i
    }

    fn press(i: &mut PlayInput, a: Action) {
        i.key(a, true);
        i.key(a, false);
    }

    /// A key's edge through its bind, as `App::apply` runs the effects.
    fn bound(i: &mut PlayInput, shell: &mut Shell, key: &str, down: bool) {
        for e in shell.key_event(key, down) {
            match e {
                Effect::Button(a, down) => i.key(a, down),
                Effect::Impulse(a) => press(i, a),
                e => panic!("{key} ran {e:?}"),
            }
        }
    }

    /// cgame 0x300382f0, 0x30033ede.
    #[test]
    fn a_slot_key_selects_and_the_playerstate_does_not_move_it() {
        let mut i = synced(10);
        press(&mut i, Action::Slot(3));
        assert_eq!(i.build(100, &held(10)).weapon, 3);
        assert_eq!(i.build(116, &held(3)).weapon, 3);
        // The server put 10 back on its own: the cmd still asks for 3.
        assert_eq!(i.build(124, &held(10)).weapon, 3);
    }

    /// 0x30028a70; before the first snapshot nothing resets.
    #[test]
    fn a_respawn_or_a_map_load_takes_the_playerstate_weapon() {
        let mut i = synced(10);
        press(&mut i, Action::Slot(3));
        assert_eq!(i.build(100, &Held::default()).weapon, 3, "no snapshot");
        let respawn = Held {
            spawn: Some((0, 2)),
            ..held(6)
        };
        assert_eq!(i.build(108, &respawn).weapon, 6);
        press(&mut i, Action::Slot(1));
        assert_eq!(i.build(116, &respawn).weapon, 10);
        i.new_gamestate();
        assert_eq!(i.build(124, &respawn).weapon, 6, "same spawn, new map");
        // Following another client is a new `clientNum`.
        let followed = Held {
            spawn: Some((4, 2)),
            ..held(3)
        };
        assert_eq!(i.build(132, &followed).weapon, 3);
    }

    /// The `pm_flags` 0x40000 gate at 0x30038079 and its siblings.
    #[test]
    fn binds_need_our_own_view() {
        let follower = Held {
            own_view: false,
            ..held(10)
        };
        let mut i = PlayInput::default();
        i.sync(&follower);
        for a in [Action::Slot(3), Action::NextWeapon, Action::PrevWeapon] {
            press(&mut i, a);
        }
        assert_eq!(i.build(100, &follower).weapon, 10);
    }

    /// uo cgame 0x30047750, 0x300479d8. On 1.1 slot 6 is past the table and the cycle wraps at 5.
    #[test]
    fn uo_has_seven_slots() {
        let five = Held {
            slots: [0, 10, 0, 3, 6, 7, 9, 8],
            owned: [3, 6, 7, 8, 9, 10, 11]
                .iter()
                .fold(0, |m, w| m | 1u128 << w),
            ..held(10)
        };
        let five = Held {
            loaded: five.owned,
            ..five
        };
        let seven = Held {
            slot_count: 7,
            ..five.clone()
        };
        let pick = |h: &Held, a: Action| {
            let mut i = PlayInput::default();
            i.sync(h);
            press(&mut i, a);
            i.selected()
        };
        assert_eq!(pick(&five, Action::Slot(5)), 7);
        assert_eq!(pick(&five, Action::Slot(6)), 10);
        assert_eq!(pick(&five, Action::Slot(0)), 10);
        assert_eq!(pick(&seven, Action::Slot(6)), 9);
        assert_eq!(pick(&seven, Action::Slot(7)), 8);
        assert_eq!(pick(&seven, Action::Slot(8)), 10);
        // On from slot 5: 1.1 takes the lowest unslotted weapon, UO slot 6.
        let on_7 = |h: &Held| Held {
            weapon: 7,
            ..h.clone()
        };
        assert_eq!(pick(&on_7(&five), Action::NextWeapon), 8);
        assert_eq!(pick(&on_7(&seven), Action::NextWeapon), 9);
        let seated = Held {
            seat_refuses_slot: true,
            ..seven.clone()
        };
        assert_eq!(pick(&seated, Action::Slot(3)), 10);
    }

    /// 0x3001da80. Empty hands are not 0: a climber keeps asking for the rifle it climbed with.
    #[test]
    fn a_pickup_selects_only_out_of_nothing() {
        let mut i = synced(10);
        i.sync(&held(0));
        i.picked_up(6);
        assert_eq!(i.selected(), 10);
        let mut i = synced(0);
        i.picked_up(6);
        assert_eq!(i.selected(), 6);
        assert!(i.take_run_reset(), "the respawn reset's");
        i.picked_up(3);
        assert_eq!(i.selected(), 6);
        assert!(!i.take_run_reset(), "a pickup leaves cl_run alone");
    }

    /// 0x300381b0: the last frag thrown raises the rifle.
    #[test]
    fn running_dry_selects_the_first_loaded_slot() {
        let mut i = synced(10);
        press(&mut i, Action::Slot(4));
        let dry = Held {
            loaded: held(6).loaded & !(1 << 6 | 1 << 10 | 1 << 11),
            ..held(6)
        };
        i.sync(&dry);
        i.out_of_ammo();
        assert_eq!(i.selected(), 3, "slot 1 is dry too");
        // Nothing loaded anywhere: the selection stays.
        let mut i = synced(10);
        i.sync(&Held {
            loaded: 0,
            ..held(10)
        });
        i.out_of_ammo();
        assert_eq!(i.selected(), 10);
    }

    /// Empty hands are in no slot (0x300381b0's fallback, 0x30038570(1, 1)).
    #[test]
    fn running_dry_with_empty_hands_cycles_from_the_selection() {
        let mut i = synced(10);
        press(&mut i, Action::Slot(3));
        let dry = Held {
            loaded: 1 << 6,
            ..held(0)
        };
        i.sync(&dry);
        i.out_of_ammo();
        assert_eq!(i.selected(), 6);
    }

    /// 0x3002e139; out of range reads 0 (0x30033e3e).
    #[test]
    fn the_server_a_command_selects() {
        let mut i = synced(10);
        i.server_select("6");
        assert_eq!(i.build(100, &held(10)).weapon, 6);
        i.server_select("33");
        assert_eq!(i.selected(), 0);
        i.server_select("junk");
        assert_eq!(i.selected(), 0);
    }

    /// The vmCvar of `cg_weaponSelect` is read ahead of the snapshots.
    #[test]
    fn a_snapshots_select_draws_a_frame_after_a_binds() {
        let mut i = PlayInput::default();
        i.update_select();
        i.sync(&held(10));
        assert_eq!((i.selected(), i.drawn_select()), (10, 0), "a spawn");
        i.update_select();
        i.server_select("11");
        assert_eq!(i.drawn_select(), 10, "the a command");
        press(&mut i, Action::Slot(3));
        i.update_select();
        assert_eq!(i.drawn_select(), 3, "a bind runs before the frame");
    }

    /// 0x30037f20.
    #[test]
    fn a_select_resets_cl_run_unless_it_is_the_alt_mode() {
        let mut i = synced(10);
        assert!(i.take_run_reset(), "the respawn reset");
        i.server_select("11");
        assert!(!i.take_run_reset());
        i.server_select("11");
        assert!(!i.take_run_reset(), "no change");
        press(&mut i, Action::Slot(3));
        assert!(i.take_run_reset());
    }

    /// 0x30037f3e compares the new weapon against the old def's `+0x2fc`: a one-way chain resets it
    /// going back.
    #[test]
    fn the_cl_run_rule_reads_the_old_selections_alt() {
        let mut h = held(10);
        h.alt[11] = 0;
        let mut i = PlayInput::default();
        i.sync(&h);
        i.take_run_reset();
        i.server_select("11");
        assert!(!i.take_run_reset(), "11 is 10's alt");
        i.server_select("10");
        assert!(i.take_run_reset(), "10 is not 11's alt");
    }

    /// 0x30037f90.
    #[test]
    fn weapalt_selects_the_alt_mode() {
        let mut i = synced(10);
        i.take_run_reset();
        assert_eq!(i.alt_weapon(), AltWeapon::Selected);
        assert_eq!(i.selected(), 11);
        assert!(!i.take_run_reset(), "a mode switch keeps cl_run");
        assert_eq!(i.alt_weapon(), AltWeapon::Selected);
        assert_eq!(i.selected(), 10);

        let mut i = synced(3);
        assert_eq!(i.alt_weapon(), AltWeapon::NoAlternate);
        assert_eq!(i.selected(), 3);

        let mut h = held(10);
        h.mounted = true;
        let mut i = PlayInput::default();
        i.sync(&h);
        assert_eq!(i.alt_weapon(), AltWeapon::Refused);
        let mut h = held(10);
        h.owned &= !(1 << 11);
        i.sync(&h);
        assert_eq!(i.alt_weapon(), AltWeapon::Refused);
        assert_eq!(i.selected(), 10);
    }

    /// 0x30047429; the jeep passenger switches.
    #[test]
    fn uo_weapalt_refuses_in_a_seat() {
        let mut h = held(10);
        h.seat_refuses_alt = true;
        let mut i = PlayInput::default();
        i.sync(&h);
        assert_eq!(i.alt_weapon(), AltWeapon::Refused);
        assert_eq!(i.selected(), 10);
        h.seat_refuses_alt = false;
        i.sync(&h);
        assert_eq!(i.alt_weapon(), AltWeapon::Selected);
    }

    /// An empty or out-of-range slot still passes.
    #[test]
    fn select_gates_run_before_the_stamp() {
        let binds = [
            Action::Slot(1),
            Action::Slot(0),
            Action::Slot(8),
            Action::NextWeapon,
            Action::PrevWeapon,
            Action::AltWeapon,
        ];
        let i = synced(10);
        assert!(binds.iter().all(|&b| i.select_allowed(b)));
        let mut h = held(10);
        h.own_view = false;
        let mut i = PlayInput::default();
        i.sync(&h);
        assert!(binds.iter().all(|&b| !i.select_allowed(b)));
        let mut h = held(10);
        h.seat_refuses_slot = true;
        h.seat_refuses_alt = true;
        i.sync(&h);
        let passed: Vec<bool> = binds.iter().map(|&b| i.select_allowed(b)).collect();
        assert_eq!(passed, [false, false, false, true, true, false]);
    }

    /// 1.1 0x3003830c, UO 0x30047778..0x30047792.
    #[test]
    fn the_own_view_and_the_slot_seat_read_cg_snap() {
        let p = &vcod_common::net::protocol::PROTOCOL_V22;
        let ps = |pm_flags: i32, eflags: i32, veh_type: i32, veh_pos: i32| {
            let mut ps = PlayerState::null(p);
            for (name, v) in [
                ("pm_flags", pm_flags),
                ("eFlags", eflags),
                ("vehType", veh_type),
                ("vehPos", veh_pos),
            ] {
                ps.fields[PlayerState::field_index(p, name).expect(name)] = v;
            }
            ps
        };
        // Newest: the jeep's passenger, own view; cg.snap: still its driver,
        // and following.
        let newest = ps(PMF_OWN_VIEW, EF_IN_VEHICLE_V22, 1, 3);
        let snap = ps(0, EF_IN_VEHICLE_V22, 1, 1);
        let mut h = Held::from_ps(&newest, p, &[]);
        assert!(h.own_view && !h.seat_refuses_slot && !h.seat_refuses_alt);
        h.cg_snap(&newest, &snap, p);
        assert!(!h.own_view);
        assert!(h.seat_refuses_slot, "cg.snap's vehPos 1");
        assert!(!h.seat_refuses_alt, "the predicted vehPos 3");
        // Off the seat in the newest, cg.snap's seat fields no longer count.
        let afoot = ps(PMF_OWN_VIEW, 0, 1, 1);
        h.cg_snap(&afoot, &snap, p);
        assert!(!h.seat_refuses_slot);
    }

    /// 0x30038130: unchecked against what is carried.
    #[test]
    fn the_weapon_command_takes_a_name_or_a_number() {
        let index = |n: &str| (n == "colt_mp").then_some(3);
        let mut i = synced(10);
        assert!(i.weapon_command("colt_mp", index));
        assert_eq!(i.selected(), 3);
        assert!(i.weapon_command("20", index));
        assert_eq!(i.selected(), 20, "not carried, still selected");
        assert!(!i.weapon_command("junk", index));
        assert!(!i.weapon_command("", index));
        assert_eq!(i.selected(), 20);
        let mut h = held(10);
        h.own_view = false;
        i.sync(&h);
        assert!(!i.weapon_command("6", index));
    }

    /// 0x300381b0 reads `0x3020715c`.
    #[test]
    fn out_of_ammo_reads_the_predicted_ammo() {
        let mut defs: Vec<Option<WeaponDef>> = vec![None; 33];
        for (w, ammo) in [(3u8, 3usize), (6, 6), (10, 10), (11, 10)] {
            defs[usize::from(w)] = Some(WeaponDef {
                ammo_index: ammo,
                clip_index: ammo,
                ..WeaponDef::default()
            });
        }
        let mut i = synced(10);
        let mut ps = vcod_common::pmove::PlayerState::spawn(glam::Vec3::ZERO, 0.0);
        ps.weapon = 10;
        ps.weapons_held = i.held.owned;
        ps.weapon_slots = i.held.slots;
        // The snapshot still reads slot 1 loaded; in the prediction the frag in slot 4 is the first
        // with a round.
        ps.ammoclip[6] = 1;
        i.predict_held(&ps, &defs);
        i.out_of_ammo();
        assert_eq!(i.selected(), 6);
    }

    /// 0x3000f5c0.
    #[test]
    fn the_cycle_follows_alt_modes_to_their_slot() {
        let mut i = synced(11);
        press(&mut i, Action::NextWeapon);
        assert_eq!(i.selected(), 3);
        let mut i = synced(3);
        press(&mut i, Action::PrevWeapon);
        assert_eq!(i.selected(), 10, "not 11");
    }

    /// 0x30038430, 0x300383b0.
    #[test]
    fn the_cycle_takes_unslotted_weapons_before_wrapping() {
        let with_20 = Held {
            owned: held(6).owned | 1 << 20,
            loaded: held(6).owned | 1 << 20,
            ..held(6)
        };
        let mut i = PlayInput::default();
        i.sync(&with_20);
        press(&mut i, Action::NextWeapon);
        assert_eq!(i.selected(), 20);
        // From a weapon in no slot: the numbers past it, then slot 1.
        press(&mut i, Action::NextWeapon);
        assert_eq!(i.selected(), 10);
    }

    /// 0x300387d3.
    #[test]
    fn the_cycle_drops_a_selection_no_longer_carried() {
        let mut i = synced(10);
        let bare = Held {
            owned: 0,
            loaded: 0,
            slots: [0; 8],
            ..held(0)
        };
        i.sync(&bare);
        press(&mut i, Action::NextWeapon);
        assert_eq!(i.selected(), 0);
    }

    #[test]
    fn a_second_notch_steps_from_the_selection() {
        // slot 1 holds 10 (in hand), slot 3 holds 3, slot 4 holds 6.
        let mut i = synced(10);
        i.key(Action::NextWeapon, true);
        i.key(Action::NextWeapon, false);
        assert_eq!(i.build(100, &held(10)).weapon, 3);
        i.key(Action::NextWeapon, true);
        i.key(Action::NextWeapon, false);
        assert_eq!(i.build(108, &held(10)).weapon, 6);
        // Two notches inside one cmd both count; the second wraps back to
        // the weapon in hand, which cancels the switch.
        i.key(Action::PrevWeapon, true);
        i.key(Action::PrevWeapon, false);
        i.key(Action::PrevWeapon, true);
        i.key(Action::PrevWeapon, false);
        assert_eq!(i.build(116, &held(10)).weapon, 10);
    }

    /// The ladder takes `ps.weapon` to 0 and retail's pickup raises whatever the cmd names.
    #[test]
    fn empty_hands_keep_asking_for_the_weapon_held_before() {
        let mut i = PlayInput::default();
        assert_eq!(i.build(100, &held(10)).weapon, 10);
        assert_eq!(i.build(108, &held(0)).weapon, 10);
        // A wheel notch steps from it, as from the weapon in hand.
        i.key(Action::NextWeapon, true);
        i.key(Action::NextWeapon, false);
        assert_eq!(i.build(116, &held(0)).weapon, 3);
    }

    #[test]
    fn empty_slot_requests_nothing() {
        let mut i = synced(10);
        i.key(Action::Slot(2), true);
        assert_eq!(i.build(100, &held(10)).weapon, 10);
    }

    #[test]
    fn crouch_holds_up_down_until_space_stands() {
        let mut i = synced(10);
        let mut shell = Shell::new();
        for down in [true, false] {
            bound(&mut i, &mut shell, "C", down);
        }
        let c = i.build(100, &held(10));
        assert_ne!(c.wbuttons & msg::WBUTTON_CROUCH, 0);
        assert_eq!(c.up, -127);
        for down in [true, false] {
            bound(&mut i, &mut shell, "SPACE", down);
        }
        let c = i.build(108, &held(10));
        assert_eq!(c.wbuttons & msg::WBUTTON_CROUCH, 0);
        assert_eq!(c.up, 0);
    }

    /// `upmove` of a crouched client who presses `+gostand` or `+moveup`. Alive on foot he only
    /// stands.
    #[test]
    fn a_spectator_and_a_seat_rise_on_the_first_press() {
        use vcod_common::net::protocol::{PROTOCOL_V1, PROTOCOL_V6, PROTOCOL_V22};
        let seat = EF_IN_VEHICLE_V22;
        for (p, pm_type, eflags, up) in [
            (&PROTOCOL_V1, 0, 0, 0),
            (&PROTOCOL_V1, 2, 0, 127),
            (&PROTOCOL_V1, 3, 0, 127),
            (&PROTOCOL_V1, 4, 0, 127),
            (&PROTOCOL_V6, 4, 0, 127),
            (&PROTOCOL_V6, 0, seat, 0),
            (&PROTOCOL_V22, 4, 0, 127),
            (&PROTOCOL_V22, 0, 0, 0),
            (&PROTOCOL_V22, 0, seat, 127),
        ] {
            let mut ps = PlayerState::null(p);
            ps.fields[PlayerState::field_index(p, "pm_type").unwrap()] = pm_type;
            ps.fields[PlayerState::field_index(p, "eFlags").unwrap()] = eflags;
            let held = Held::from_ps(&ps, p, &[]);
            let mut shell = Shell::new();
            shell.execute("bind X +moveup");
            for key in ["SPACE", "X"] {
                let mut i = PlayInput::default();
                i.sync(&held);
                bound(&mut i, &mut shell, "C", true);
                assert_eq!(i.build(100, &held).up, -127, "crouched");
                bound(&mut i, &mut shell, key, true);
                let c = i.build(108, &held);
                assert_eq!(c.wbuttons & msg::WBUTTON_CROUCH, 0);
                assert_eq!(c.up, up, "{key}, pm_type {pm_type}, {eflags:#x}");
                bound(&mut i, &mut shell, key, false);
                bound(&mut i, &mut shell, key, true);
                assert_eq!(i.build(116, &held).up, 127, "{key} again, standing");

                for (notch, up) in [(false, up), (true, 0)] {
                    let mut i = PlayInput::default();
                    i.sync(&held);
                    bound(&mut i, &mut shell, "C", true);
                    i.notch = notch;
                    bound(&mut i, &mut shell, key, true);
                    bound(&mut i, &mut shell, key, false);
                    let ups = [100, 108].map(|t| i.build(t, &held).up);
                    assert_eq!(ups, [up, 0], "{key} tapped, by the wheel: {notch}");
                }
            }
        }
    }

    #[test]
    fn c_while_crouched_stays_crouched() {
        let mut i = synced(10);
        for t in [100, 108] {
            i.key(Action::Crouch, true);
            i.key(Action::Crouch, false);
            assert_ne!(i.build(t, &held(10)).wbuttons & msg::WBUTTON_CROUCH, 0);
        }
    }

    #[test]
    fn ctrl_while_prone_stays_prone() {
        let mut i = synced(10);
        for t in [100, 108] {
            i.key(Action::Prone, true);
            i.key(Action::Prone, false);
            assert_ne!(i.build(t, &held(10)).wbuttons & msg::WBUTTON_PRONE, 0);
        }
    }

    #[test]
    fn c_and_ctrl_switch_between_crouch_and_prone() {
        let mut i = synced(10);
        i.key(Action::Prone, true);
        i.key(Action::Prone, false);
        i.key(Action::Crouch, true);
        let c = i.build(100, &held(10));
        assert_eq!(
            c.wbuttons & (msg::WBUTTON_CROUCH | msg::WBUTTON_PRONE),
            msg::WBUTTON_CROUCH
        );
    }

    #[test]
    fn space_stands_from_prone_and_jumps_when_standing() {
        let mut i = PlayInput::default();
        i.key(Action::Prone, true);
        i.key(Action::Prone, false);
        i.key(Action::Jump, true);
        let c = i.build(100, &held(10));
        assert_eq!(c.wbuttons & msg::WBUTTON_PRONE, 0);
        assert_eq!(c.up, 0);
        i.key(Action::Jump, false);
        i.key(Action::Jump, true);
        assert_eq!(i.build(108, &held(10)).up, 127);
    }

    const STANCE_BITS: u8 = msg::WBUTTON_CROUCH | msg::WBUTTON_PRONE | msg::WBUTTON_STANCE_HELD;

    /// 0x2 and -127.
    #[test]
    fn held_movedown_crouches_until_released() {
        let mut i = synced(10);
        i.key(Action::MoveDown, true);
        let c = i.build(100, &held(10));
        assert_eq!(
            c.wbuttons & STANCE_BITS,
            msg::WBUTTON_CROUCH | msg::WBUTTON_STANCE_HELD
        );
        assert_eq!(c.up, -127);
        // The server's crouch while held is not taken as the kept stance.
        let crouched = crouched_echo();
        assert_eq!(i.build(108, &crouched).up, -127);
        i.key(Action::MoveDown, false);
        let c = i.build(116, &crouched);
        assert_eq!(c.wbuttons & STANCE_BITS, 0);
        assert_eq!(c.up, 0);
    }

    #[test]
    fn held_prone_overrides_and_freezes_the_kept_stance() {
        let mut i = synced(10);
        i.key(Action::Crouch, true);
        i.key(Action::Crouch, false);
        i.key(Action::MoveDown, true);
        i.key(Action::HoldProne, true);
        assert!(i.stance_held());
        for a in [Action::Jump, Action::ToggleCrouch, Action::Prone] {
            i.key(a, true);
            i.key(a, false);
        }
        let c = i.build(100, &held(10));
        assert_eq!(
            c.wbuttons & STANCE_BITS,
            msg::WBUTTON_PRONE | msg::WBUTTON_STANCE_HELD
        );
        assert_eq!(c.up, -127);
        i.key(Action::HoldProne, false);
        i.key(Action::MoveDown, false);
        assert!(!i.stance_held());
        let c = i.build(108, &held(10));
        assert_eq!(c.wbuttons & STANCE_BITS, msg::WBUTTON_CROUCH);
    }

    /// No 0x2, as `gocrouch`.
    #[test]
    fn togglecrouch_crouches_then_stands() {
        let mut i = synced(10);
        i.key(Action::ToggleCrouch, true);
        i.key(Action::ToggleCrouch, false);
        let c = i.build(100, &held(10));
        assert_eq!(c.wbuttons & STANCE_BITS, msg::WBUTTON_CROUCH);
        assert_eq!(c.up, -127);
        i.key(Action::ToggleCrouch, true);
        i.key(Action::ToggleCrouch, false);
        let c = i.build(108, &held(10));
        assert_eq!(c.wbuttons & STANCE_BITS, 0);
        assert_eq!(c.up, 0);
    }

    /// CoDMP.exe 0x40a670..0x40ad40.
    #[test]
    fn the_stance_binds_step_as_retail() {
        use Stance::{Crouch, Prone, Stand};
        use StancePress::{Jump, Nothing, Set};
        let cases = [
            (Action::ToggleCrouch, Prone, Set(Crouch)),
            (Action::ToggleProne, Stand, Set(Prone)),
            (Action::ToggleProne, Crouch, Set(Prone)),
            (Action::ToggleProne, Prone, Set(Stand)),
            (Action::LowerStance, Stand, Set(Crouch)),
            (Action::LowerStance, Crouch, Set(Prone)),
            (Action::LowerStance, Prone, Nothing),
            (Action::RaiseStance, Prone, Set(Crouch)),
            (Action::RaiseStance, Crouch, Set(Stand)),
            (Action::RaiseStance, Stand, Nothing),
            (Action::MoveUp, Prone, Set(Crouch)),
            (Action::MoveUp, Crouch, Set(Stand)),
            (Action::MoveUp, Stand, Jump),
            (Action::Jump, Prone, Set(Stand)),
            (Action::Jump, Stand, Jump),
        ];
        for (a, from, to) in cases {
            assert_eq!(stance_press(a, from, false), to, "{a:?} from {from:?}");
        }
        // Held keys stop every change; `+gostand` still jumps, `+moveup`
        // does not.
        assert_eq!(stance_press(Action::LowerStance, Stand, true), Nothing);
        assert_eq!(stance_press(Action::Jump, Crouch, true), Nothing);
        assert_eq!(stance_press(Action::Jump, Stand, true), Jump);
        assert_eq!(stance_press(Action::MoveUp, Stand, true), Nothing);
    }

    /// CoDMP.exe 0x40ad40.
    #[test]
    fn gostand_under_a_jump_time_jumps_on_the_second_press() {
        for (jump_time, gap, second_up) in [(300, 299, 127), (300, 300, 0), (0, 5000, 127)] {
            let mut i = synced(10);
            i.go_stand.jump_time = jump_time;
            i.go_stand.now = 1000;
            press(&mut i, Action::Crouch);
            i.key(Action::Jump, true);
            let c = i.build(100, &held(10));
            assert_eq!((c.wbuttons & STANCE_BITS, c.up), (0, 0), "the first stands");
            i.key(Action::Jump, false);
            i.go_stand.now += gap;
            i.key(Action::Jump, true);
            let up = i.build(108, &held(10)).up;
            assert_eq!(up, second_up, "{gap} ms on under {jump_time}");
        }
    }

    #[test]
    fn moveup_jumps_standing() {
        let mut i = synced(10);
        i.key(Action::MoveUp, true);
        assert_eq!(i.build(100, &held(10)).up, 127);
        i.key(Action::MoveUp, false);
        assert_eq!(i.build(108, &held(10)).up, 0);
    }

    /// CoDMP.exe 0x40b600, through the binds: the edges ahead of each cmd (`|` between two) and the
    /// cmd's `[forward, right, up]`. A release counts for no cmd.
    #[test]
    fn a_key_tapped_between_two_cmds_moves_one() {
        const NONE: [i8; 3] = [0; 3];
        const FORWARD: [i8; 3] = [127, 0, 0];
        const RIGHT: [i8; 3] = [0, 127, 0];
        const JUMP: [i8; 3] = [0, 0, 127];
        let mut shell = Shell::new();
        shell.execute("bind MWHEELUP +moveright; bind MWHEELDOWN +gostand; bind X +strafe");
        shell.execute("bind RIGHTARROW +right");
        for (script, cmds) in [
            ("D+|D-|", &[RIGHT, NONE, NONE][..]),
            ("D+ D-|", &[RIGHT, NONE]),
            ("D+ D- D+ D-|", &[RIGHT, NONE]),
            ("D+ D- D+||D-", &[RIGHT, RIGHT, NONE]),
            ("W+|W- S+|", &[FORWARD, [-127, 0, 0], [-127, 0, 0]]),
            ("X+|RIGHTARROW+ RIGHTARROW-|", &[NONE, RIGHT, NONE]),
            ("SPACE+ SPACE-|", &[JUMP, NONE]),
            ("MWHEELUP+ MWHEELUP-|", &[NONE, NONE]),
            ("MWHEELDOWN+ MWHEELDOWN-|", &[NONE, NONE]),
        ] {
            let mut i = synced(10);
            for (frame, &want) in script.split('|').zip(cmds) {
                i.notch = frame.starts_with("MWHEEL");
                for edge in frame.split_whitespace() {
                    let (key, down) = edge.split_at(edge.len() - 1);
                    bound(&mut i, &mut shell, key, down == "+");
                }
                let c = i.build(100, &held(10));
                assert_eq!([c.forward, c.right, c.up], want, "{script}, at {frame:?}");
            }
        }
    }

    /// Tapped or by a wheel notch. The last four `CL_KeyMove` reads off the key alone.
    #[test]
    fn a_button_tapped_between_two_cmds_is_sent_once() {
        let mut uo = held(10);
        uo.sprint_button = true;
        for (command, bits) in [
            ("+attack", (msg::BUTTON_ATTACK, 0)),
            ("+melee", (msg::BUTTON_MELEE, 0)),
            ("+activate", (msg::BUTTON_USE, 0)),
            ("+reload", (0, msg::WBUTTON_RELOAD)),
            ("+leanleft", (0, msg::WBUTTON_LEAN_LEFT)),
            ("+leanright", (0, msg::WBUTTON_LEAN_RIGHT)),
            ("+speed", (0, 0)),
            ("+sprint", (0, 0)),
            ("+movedown", (0, 0)),
            ("+prone", (0, 0)),
        ] {
            let mut shell = Shell::new();
            shell.execute(&format!("bind K {command}"));
            for notch in [false, true] {
                let mut i = synced(10);
                i.notch = notch;
                bound(&mut i, &mut shell, "K", true);
                bound(&mut i, &mut shell, "K", false);
                let sent = [100, 108].map(|t| {
                    let c = i.build(t, &uo);
                    (c.buttons, c.wbuttons)
                });
                assert_eq!(sent, [bits, (0, 0)], "{command}, by the wheel: {notch}");
            }
        }
    }

    #[test]
    fn a_key_catcher_talks_unless_the_mouse_is_bypassed() {
        assert!(!talking(false, false, false, 0));
        assert!(talking(true, false, false, 0));
        assert!(talking(false, true, false, 0));
        assert!(talking(false, false, true, 0));
        // A quick message menu sets `cl_bypassMouseInput` 1.
        assert!(!talking(false, true, false, 1));
        assert!(!talking(true, false, true, 1));
    }

    #[test]
    fn talking_adds_the_talk_bit_to_the_held_buttons() {
        let mut i = PlayInput::default();
        i.key(Action::Attack, true);
        let held = held(10);
        assert_eq!(i.build(0, &held).buttons & msg::BUTTON_TALK, 0);
        i.talking = true;
        let c = i.build(8, &held);
        assert_eq!(c.buttons & msg::BUTTON_TALK, msg::BUTTON_TALK);
        // `CL_CmdButtons` ORs it over the keys; the server masks the rest.
        assert_ne!(c.buttons & msg::BUTTON_ATTACK, 0);
        i.talking = false;
        assert_eq!(i.build(16, &held).buttons & msg::BUTTON_TALK, 0);
    }

    /// A swing past the cap and back nets nothing.
    #[test]
    fn shellshock_caps_a_frames_turn() {
        let mut i = PlayInput::default();
        i.turn_cap.set(10.0, [0.0, 90.0]);
        i.mouse([0.0, 2.0]);
        let yaw = i.raw_angles[1];
        assert_eq!(yaw, (0.9 * SHORT_PER_DEG) as i32);
        // The frame's sum is back at 0: so is the turn.
        i.mouse([0.0, -2.0]);
        assert!(i.raw_angles[1].abs() <= 1, "{}", i.raw_angles[1]);
        i.mouse([5.0, 0.0]);
        assert_eq!(i.raw_angles[0], (5.0 * SHORT_PER_DEG) as i32);
        i.shellshock = true;
        let held = Held::default();
        assert_eq!(
            i.build(0, &held).wbuttons & msg::WBUTTON_SHELLSHOCK,
            msg::WBUTTON_SHELLSHOCK
        );
    }

    /// -1, 1e39 and 1e38.
    #[test]
    fn hostile_shock_values_neither_panic_nor_stick() {
        use crate::play::shock::{CVARS, ShockParams};
        for bad in ["-1", "1e39", "1e38", "nan"] {
            let mut v = CVARS.map(|(_, d)| d.to_string());
            for i in [23, 24, 25] {
                v[i] = bad.into();
            }
            let p = ShockParams::from_cvars(&v);
            for frame_ms in [0.0, 10.0] {
                let mut i = PlayInput::default();
                i.turn_cap.set(frame_ms, [p.max_pitch, p.max_yaw]);
                i.mouse([5.0 * p.sensitivity; 2]);
                i.mouse([-5.0 * p.sensitivity; 2]);
                i.turn_cap.set(frame_ms, [0.0; 2]);
                i.raw_angles = [0; 3];
                i.mouse([5.0, 5.0]);
                assert_ne!(i.raw_angles[0], 0, "{bad} at {frame_ms} ms");
            }
        }
    }

    #[test]
    fn mouse_turns_raw_angles() {
        let mut i = PlayInput::default();
        i.mouse(MouseLook::default().degrees(100.0, 0.0, 1.0, false));
        let yaw = i.build(100, &held(10)).angles[1];
        assert_ne!(yaw, 0);
    }

    /// The mouse's own angles stay, so the view returns as the kick centres.
    #[test]
    fn the_view_kick_rides_the_cmd_angles() {
        let mut i = PlayInput::default();
        i.mouse([0.0, 45.0]);
        let base = i.build(100, &held(10)).angles;
        i.kick = [-1.0, 0.5, 0.0];
        let kicked = i.build(150, &held(10)).angles;
        assert_eq!(kicked[0] - base[0], -182, "one degree up, truncated");
        assert_eq!(kicked[1] - base[1], 91);
        i.kick = [0.0; 3];
        assert_eq!(i.build(200, &held(10)).angles, base);
    }

    /// The kick is under half a unit, the view half a unit the other way: the sum lands a unit
    /// below the view's own units.
    #[test]
    fn the_kick_truncates_with_the_view() {
        let mut i = PlayInput::default();
        i.mouse([0.0, 5.5 / SHORT_PER_DEG]);
        assert_eq!(i.raw_angles[1], 5);
        i.kick = [0.0, -0.75 / SHORT_PER_DEG, 0.0];
        // 5.5 - 0.75 = 4.75: 4, where the kick truncated alone (0) left 5.
        assert_eq!(i.cmd_angles()[1], 4);
        i.kick = [0.0; 3];
        assert_eq!(i.cmd_angles()[1], 5);
    }

    #[test]
    fn slow_mouse_motion_accumulates() {
        // 0.01 counts is a third of a short unit.
        let mut i = PlayInput::default();
        let look = MouseLook::default();
        for _ in 0..1000 {
            i.mouse(look.degrees(0.01, -0.01, 1.0, false));
        }
        let per_1000 = 10.0 * 0.11 * SHORT_PER_DEG;
        let [pitch, yaw, _] = i.cmd_angles();
        assert!((yaw as f32 + per_1000).abs() <= 1.0, "yaw {yaw}");
        assert!((pitch as f32 + per_1000).abs() <= 1.0, "pitch {pitch}");
    }

    #[test]
    fn mouse_look_is_retail_cl_mousemove() {
        let look = MouseLook::default();
        let [pitch, yaw] = look.degrees(100.0, 10.0, 1.0, false);
        assert!(
            (yaw + 11.0).abs() < 1e-4,
            "100 counts right is 11 degrees, {yaw}"
        );
        assert!((pitch - 1.1).abs() < 1e-4, "{pitch}");
        let [_, zoomed] = look.degrees(100.0, 0.0, 0.5, false);
        assert!((zoomed + 5.5).abs() < 1e-4, "{zoomed}");
        let [pitch, yaw] = look.degrees(100.0, 10.0, 0.5, true);
        assert!(
            (yaw + 5.5).abs() < 1e-4,
            "mounted yaw is 2.5 x m_yaw, {yaw}"
        );
        assert!(
            (pitch - 0.44).abs() < 1e-4,
            "mounted pitch is 2 x m_pitch, {pitch}"
        );
    }

    /// 0x40b2ee..0x40b341.
    #[test]
    fn mouse_accel_adds_the_motion_rate() {
        let look = MouseLook {
            accel: 0.5,
            frame_ms: 10,
            ..MouseLook::default()
        };
        // 30, 40: 50 counts in 10 ms, 5 + 0.5 x 5 = 7.5 a count.
        let [pitch, yaw] = look.degrees(30.0, 40.0, 1.0, false);
        assert!((yaw + 30.0 * 7.5 * 0.022).abs() < 1e-4, "{yaw}");
        assert!((pitch - 40.0 * 7.5 * 0.022).abs() < 1e-4, "{pitch}");
        let [_, mounted] = look.degrees(30.0, 40.0, 1.0, true);
        assert!((mounted + 30.0 * 2.5 * 0.022).abs() < 1e-4, "{mounted}");
    }

    /// `CL_AdjustAngles` (0x40ade0).
    #[test]
    fn the_turn_keys_turn_at_cl_yawspeed() {
        let speeds = AngleSpeeds::default();
        let mut i = synced(10);
        i.key(Action::TurnLeft, true);
        i.key(Action::LookDown, true);
        for _ in 0..100 {
            i.adjust_angles(10, speeds);
        }
        let [pitch, yaw, _] = i.cmd_angles();
        assert!((yaw as f32 - 140.0 * SHORT_PER_DEG).abs() <= 2.0, "{yaw}");
        assert!(
            (pitch as f32 - 140.0 * SHORT_PER_DEG).abs() <= 2.0,
            "{pitch}"
        );

        let mut i = synced(10);
        i.key(Action::TurnRight, true);
        i.key(Action::Ads, true);
        i.adjust_angles(100, speeds);
        let yaw = i.cmd_angles()[1];
        assert!((yaw as f32 + 21.0 * SHORT_PER_DEG).abs() <= 1.0, "{yaw}");

        let mut i = synced(10);
        i.key(Action::Strafe, true);
        i.key(Action::TurnRight, true);
        i.key(Action::Right, true);
        i.adjust_angles(100, speeds);
        assert_eq!(i.cmd_angles()[1], 0);
        assert_eq!(i.build(100, &held(10)).right, 127, "254 clamps to the byte");
        i.key(Action::Right, false);
        i.key(Action::Strafe, false);
        assert_eq!(i.build(150, &held(10)).right, 0);
    }

    #[test]
    fn m_filter_averages_two_frames() {
        let mut m = MouseAccum::default();
        m.add(10.0, -4.0);
        assert_eq!(m.take(true), (5.0, -2.0));
        m.add(2.0, 0.0);
        assert_eq!(m.take(true), (6.0, -2.0));
        assert_eq!(m.take(true), (1.0, 0.0));
        m.add(3.0, 1.0);
        assert_eq!(m.take(false), (3.0, 1.0));
    }

    /// Both truncate, and clamp to a byte over the keys' 127.
    #[test]
    fn freelook_off_moves_and_strafe_slides() {
        let look = MouseLook {
            freelook: false,
            ..MouseLook::default()
        };
        // 30 counts down at 5 x 0.25: 37.5, truncated, off forwardmove.
        let m = look.moves(0.0, 30.0, 1.0, false, false, false);
        assert_eq!((m.turn[0], m.forward), (0.0, -37));
        let m = look.moves(0.0, 30.0, 1.0, false, true, false);
        assert!((m.turn[0] - 3.3).abs() < 1e-4 && m.forward == 0);
        let m = MouseLook::default().moves(-7.0, 0.0, 1.0, false, false, true);
        assert_eq!((m.turn, m.side), ([0.0, 0.0], -8));
        let cod4 = MouseLook {
            rounds: true,
            ..look
        };
        let m = cod4.moves(-7.0, 3.0, 1.0, false, false, true);
        assert_eq!((m.side, m.forward), (-9, -4), "CoD4 rounds -8.75 and 3.75");

        let mut i = synced(10);
        i.key(Action::Back, true);
        i.mouse_move(look.moves(0.0, 30.0, 1.0, false, false, false));
        let c = i.build(100, &held(10));
        assert_eq!(c.forward, -128, "-127 - 37 clamps to the byte");
        assert_eq!(i.build(150, &held(10)).forward, -127, "spent once");
    }

    #[test]
    fn center_view_levels_the_pitch() {
        let mut i = synced(10);
        i.mouse([20.0, 0.0]);
        i.center_view(-300);
        assert_eq!(i.build(100, &held(10)).angles[0], 300);
    }

    #[test]
    fn prone_sets_the_wire_bit_directly() {
        let mut i = synced(10);
        i.key(Action::Prone, true);
        let c = i.build(100, &held(10));
        assert_ne!(c.wbuttons & msg::WBUTTON_PRONE, 0);
        assert_eq!(c.up, -127);
    }

    #[test]
    fn cl_run_zero_aims_while_the_ads_key_is_up() {
        let mut i = PlayInput::default();
        assert_eq!(i.build(100, &held(10)).buttons & msg::BUTTON_ADS, 0);
        i.cl_run = ClRun(0);
        assert_ne!(i.build(108, &held(10)).buttons & msg::BUTTON_ADS, 0);
        i.key(Action::Ads, true);
        assert_eq!(i.build(116, &held(10)).buttons & msg::BUTTON_ADS, 0);
    }

    #[test]
    fn buttons_and_lean_and_reload_are_level() {
        let mut i = PlayInput::default();
        i.key(Action::Attack, true);
        i.key(Action::Ads, true);
        i.key(Action::Melee, true);
        i.key(Action::Use, true);
        i.key(Action::Reload, true);
        i.key(Action::LeanLeft, true);
        let c = i.build(100, &held(10));
        assert_eq!(
            c.buttons,
            msg::BUTTON_ATTACK | msg::BUTTON_ADS | msg::BUTTON_MELEE | msg::BUTTON_USE
        );
        assert_eq!(c.wbuttons, msg::WBUTTON_RELOAD | msg::WBUTTON_LEAN_LEFT);
        i.key(Action::Attack, false);
        i.key(Action::LeanLeft, false);
        i.key(Action::LeanRight, true);
        let c = i.build(108, &held(10));
        assert_eq!(
            c.buttons,
            msg::BUTTON_ADS | msg::BUTTON_MELEE | msg::BUTTON_USE
        );
        assert_eq!(c.wbuttons, msg::WBUTTON_RELOAD | msg::WBUTTON_LEAN_RIGHT);
    }

    #[test]
    fn opposite_axes_cancel() {
        let mut i = PlayInput::default();
        i.key(Action::Forward, true);
        i.key(Action::Back, true);
        i.key(Action::Left, true);
        let c = i.build(100, &held(10));
        assert_eq!(c.forward, 0);
        assert_eq!(c.right, -127);
    }

    #[test]
    fn next_and_prev_weapon_walk_nonzero_slots_wrapping() {
        // slot 1 holds 10 (in hand), slot 3 holds 3, slot 4 holds 6.
        let mut i = synced(10);
        i.key(Action::NextWeapon, true);
        assert_eq!(i.build(100, &held(10)).weapon, 3);
        let mut i = synced(10);
        i.key(Action::PrevWeapon, true);
        assert_eq!(i.build(100, &held(10)).weapon, 6);
    }

    /// A crouch then a stand inside one round trip: the crouch's echo arrives while the stand is
    /// sent (cod11-console.md 9).
    #[test]
    fn a_lagging_snapshot_stance_does_not_override_the_keys() {
        let mut i = synced(10);
        press(&mut i, Action::ToggleCrouch);
        assert_ne!(i.build(100, &held(10)).wbuttons & msg::WBUTTON_CROUCH, 0);
        press(&mut i, Action::ToggleCrouch);
        assert_eq!(i.build(108, &held(10)).wbuttons & msg::WBUTTON_CROUCH, 0);
        // The first press's echo: the server has the body crouched.
        let crouched = crouched_echo();
        for t in [116, 124, 132] {
            assert_eq!(i.build(t, &crouched).wbuttons & msg::WBUTTON_CROUCH, 0);
        }
        // A 1.5 stand-to-prone passes through crouch on the flags.
        let mut i = synced(10);
        press(&mut i, Action::Prone);
        i.build(100, &held(10));
        let c = i.build(108, &crouched);
        assert_ne!(c.wbuttons & msg::WBUTTON_PRONE, 0);
        assert_eq!(c.wbuttons & msg::WBUTTON_CROUCH, 0);
    }

    /// 0x30028a70 writes `cl_stance 0`; `cg.mapRestart` takes the same spawn through the reset.
    #[test]
    fn a_respawn_or_a_restart_stands_and_reselects() {
        let mut i = synced(10);
        let dead = Held {
            spawn: Some((0, 1)),
            ..held(10)
        };
        i.build(100, &dead);
        i.key(Action::Crouch, true);
        i.key(Action::Crouch, false);
        assert_ne!(i.build(108, &dead).wbuttons & msg::WBUTTON_CROUCH, 0);
        let alive = Held {
            spawn: Some((0, 2)),
            ..held(10)
        };
        assert_eq!(i.build(116, &alive).wbuttons & msg::WBUTTON_CROUCH, 0);

        press(&mut i, Action::Slot(3));
        assert_eq!(i.build(124, &alive).weapon, 3);
        i.map_restart();
        assert_eq!(
            i.build(132, &alive).weapon,
            10,
            "same spawn after a restart"
        );
    }

    /// A refused prone: the server's stance never moved.
    #[test]
    fn a_forced_stance_replaces_the_wanted_one() {
        let mut i = synced(10);
        i.key(Action::Prone, true);
        assert_ne!(i.build(100, &held(10)).wbuttons & msg::WBUTTON_PRONE, 0);
        i.force_stance(Stance::Stand);
        let c = i.build(108, &held(10));
        assert_eq!(c.wbuttons & (msg::WBUTTON_PRONE | msg::WBUTTON_CROUCH), 0);
    }

    #[test]
    fn held_unpacks_the_playerstate() {
        let p = &vcod_common::net::protocol::PROTOCOL_V1;
        let mut ps = PlayerState::null(p);
        let mut set = |name: &str, v: i32| {
            ps.fields[PlayerState::field_index(p, name).unwrap()] = v;
        };
        set("weapon", 10);
        let [lo, hi] = vcod_common::pmove::weapon::pack_slots(&[0, 10, 0, 3, 6, 0, 0, 7]);
        set("weaponslots[0]", lo);
        set("weaponslots[4]", hi);
        set("eFlags", EF_PRONE);
        set("weapons[0]", 1 << 3 | 1 << 10);
        set("weapons[1]", 1);
        set("pm_flags", PMF_OWN_VIEW);
        set("clientNum", 2);
        ps.arrays.stats[5] = 7;
        // Weapon 3's clip index is 2, which holds a round; weapon 10 is dry
        // and names 3 as its alt.
        ps.arrays.ammoclip[2] = 1;
        let mut weapons = vec![None; 11];
        weapons[3] = Some(WeaponDef {
            clip_index: 2,
            ammo_index: 1,
            ..Default::default()
        });
        weapons[10] = Some(WeaponDef {
            clip_index: 4,
            ammo_index: 3,
            alt_index: 3,
            ..Default::default()
        });
        let h = Held::from_ps(&ps, p, &weapons);
        assert_eq!(h.weapon, 10);
        assert_eq!(h.slots, [0, 10, 0, 3, 6, 0, 0, 7]);
        assert_eq!(h.owned, 1 << 3 | 1 << 10 | 1 << 32);
        assert_eq!(h.loaded, 1 << 3);
        assert_eq!((h.alt_of(10), h.count()), (3, 10));
        assert!(h.own_view);
        assert_eq!(h.spawn, Some((2, 7)));
    }

    /// A mod's weapon 100; a prediction keeps it.
    #[test]
    fn uo_carries_weapons_past_64() {
        let p = &vcod_common::net::protocol::PROTOCOL_V22;
        let mut ps = PlayerState::null(p);
        let mut set = |name: &str, v: i32| {
            ps.fields[PlayerState::field_index(p, name).unwrap()] = v;
        };
        set("weapons[0]", 1 << 3);
        set("weapons[3]", 1 << 4);
        ps.arrays.ammoclip[2] = 1;
        let mut weapons = vec![None; 101];
        weapons[100] = Some(WeaponDef {
            clip_index: 2,
            ..Default::default()
        });
        let mut h = Held::from_ps(&ps, p, &weapons);
        assert!(h.owns(3) && h.owns(100) && !h.owns(99));
        assert!(h.usable(100, true));
        let pred = vcod_common::pmove::predict::from_wire(p, &ps, None);
        h.predicted(&pred.ps, &weapons);
        assert!(h.owns(3) && h.owns(100) && h.usable(100, true));
    }

    #[test]
    fn release_all_lets_go_of_keys_but_keeps_the_stance() {
        let mut i = synced(10);
        i.key(Action::Forward, true);
        i.key(Action::Attack, true);
        i.key(Action::Crouch, true);
        i.release_all();
        let c = i.build(100, &held(10));
        assert_eq!((c.forward, c.buttons), (0, 0));
        assert_ne!(c.wbuttons & msg::WBUTTON_CROUCH, 0);
    }
}
