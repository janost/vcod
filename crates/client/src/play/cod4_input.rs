//! CoD4 1.7's keys -> usercmd buttons, moves and weapon bytes, as `CL_CmdButtons`, `CL_KeyMove` and
//! the stance handlers build them (cod4-netfields.md 8). While a menu or the console holds the keys
//! 0x100000 goes alone.
//!
//! The weapon byte is `cg_weaponSelect`, never an echo of `ps.weapon`.

use vcod_cod4::net::delta::PlayerState;
use vcod_cod4::pmove::button;
use vcod_cod4::pmove::weapon::WeaponDef;
use vcod_cod4::ps_word;
use vcod_common::net::snapshot::ViewOwner;

use super::cod4::INVENTORY_ALT_MODE;
use super::input::{Action, KeyState, StanceBits};
use crate::console::shell::Effect;

/// `+speed_throw`'s throw bit (`KEY_THROW`, kb 26).
pub const THROW: u32 = 0x8_0000;
pub const ACTIVATE: u32 = 0x8;
pub const RELOAD: u32 = 0x10;
pub const USE_RELOAD: u32 = 0x20;
pub const HOLD_BREATH: u32 = 0x2000;

/// The held key each button bit follows.
const HELD: [(Action, u32); 14] = [
    (Action::Attack, button::ATTACK),
    (Action::Melee, button::MELEE),
    (Action::MeleeBreath, button::MELEE | HOLD_BREATH),
    (Action::Use, ACTIVATE),
    (Action::Reload, RELOAD),
    (Action::UseReload, USE_RELOAD),
    (Action::LeanLeft, button::LEAN_LEFT),
    (Action::LeanRight, button::LEAN_RIGHT),
    (Action::HoldBreath, HOLD_BREATH),
    (Action::Frag, button::FRAG),
    (Action::Smoke, button::SMOKE),
    (Action::Ads, THROW),
    (Action::BreathSprint, HOLD_BREATH),
    (Action::ToggleAdsThrow, THROW),
];

/// `cl->stance`.
pub use super::input::Stance;

#[derive(Default)]
pub struct Cod4Input {
    /// Reset per `(clientNum, stats[4])`.
    pub keys: KeyState,
    /// The clock of the last `+actionslot` that did something
    /// (`iw3mp.exe` 0x84ca90).
    last_action_slot: Option<i32>,
    /// The last primary the selection sat on (0x79e6ac), what a weapon
    /// slot pressed on its own weapon goes back to.
    pub(super) last_primary: u8,
    /// `cg.extraButtons`: bits the next cmd carries once.
    extra: u32,
}

/// What `+actionslot` reads of the newest playerstate.
#[derive(Clone, Copy, Debug, Default)]
pub struct SlotState {
    /// `actionSlotType[n - 1]` and `actionSlotParam[n - 1]`.
    pub kind: u32,
    pub param: u32,
    pub weapon_state: i32,
    pub pm_flags: u32,
    pub weap_flags: u32,
    pub e_flags: u32,
    /// The newest snapshot's `otherFlags`.
    pub other_flags: u32,
    pub held: [u32; 4],
    /// `ps.weapon`.
    pub weapon: u8,
}

/// `actionSlotType_t`: what a slot does (the server's `setActionSlot`; 3
/// is `nightvision`).
pub mod slot_kind {
    pub const WEAPON: u32 = 1;
    pub const ALT_WEAPON: u32 = 2;
    pub const NIGHT_VISION: u32 = 3;
}

/// `cg.extraButtons`' night vision request (`+actionslot`, 0x4579fa); the
/// server's pmove toggles the goggles on it.
pub const NIGHT_VISION: u32 = 0x4_0000;
/// The extra bit a weapon slot adds while `eFlags` 0x300 (a turret or
/// vehicle) is set.
const SLOT_ON_USE: u32 = 0x20;

/// `weapons[0..3]`, a bit each, so weapons 1..=127; a higher index is held by nobody.
pub fn holds(weapons: [u32; 4], w: u8) -> bool {
    let (word, b) = (usize::from(w) / 32, u32::from(w) % 32);
    w != 0 && weapons.get(word).is_some_and(|bits| bits >> b & 1 != 0)
}

/// `ps.weapons`, for [`holds`].
pub fn held_words(ps: &PlayerState) -> [u32; 4] {
    ps_word!(4 "weapons").map(|w| ps.word(w))
}

/// The weapons `ps` holds, in index order.
pub fn held_weapons(ps: &PlayerState) -> impl Iterator<Item = u8> {
    let words = held_words(ps);
    (1..128).filter(move |&w| holds(words, w))
}

/// The tests `+actionslot`, `weapnext` (0x4573f0) and `weapprev` (0x4574b0) share: a body in the
/// world (`otherFlags` 4), not just respawned or frozen, weapons on (`weapFlags` 0x80 clear).
pub fn weapon_keys_live(pm_flags: u32, weap_flags: u32, other_flags: u32) -> bool {
    use vcod_cod4::pmove::{POF_PLAYER, pmf};
    other_flags & POF_PLAYER != 0
        && pm_flags & (pmf::RESPAWNED | pmf::FROZEN) == 0
        && weap_flags & 0x80 == 0
}

/// The weapon cycle (0x4576d0) from `selected`: an alt mode goes back to its gun (to 0 without
/// it), another `inventoryType` to `last_primary` while held, a primary to the next one `usable`.
pub fn primary_cycle(
    defs: &[WeaponDef],
    primaries: &[u8],
    selected: u8,
    last_primary: u8,
    forward: bool,
    usable: impl Fn(u8) -> bool,
) -> Option<u8> {
    let held = |w: &u8| primaries.contains(w);
    let def = defs.get(usize::from(selected));
    match def.map_or(0, |d| d.inventory_type) {
        INVENTORY_ALT_MODE => {
            let gun = def.map(|d| d.alt_weapon as u8);
            Some(gun.filter(held).unwrap_or(0))
        }
        kind if kind != 0 && held(&last_primary) => Some(last_primary),
        _ => next_primary(primaries, selected, forward, usable),
    }
}

/// The cycle's walk by index (0x457772), wrapping; an empty hand starts at 1.
fn next_primary(
    primaries: &[u8],
    selected: u8,
    forward: bool,
    usable: impl Fn(u8) -> bool,
) -> Option<u8> {
    let from = selected.max(1);
    let others = primaries.iter().copied();
    let others = others.filter(|&w| w != from && usable(w));
    let key = |&w: &u8| (w < from, w);
    match forward {
        true => others.min_by_key(key),
        false => others.max_by_key(key),
    }
}

impl Cod4Input {
    /// `+talk` for voice chat (`IN_IsTalkKeyHeld`).
    pub fn held(&self, action: Action) -> bool {
        self.keys.held(action)
    }

    /// A `+button` bind's edge. `IN_GoStandDown` and `IN_UpDown` (`iw3mp.exe` 0x462f40, 0x4628a0)
    /// are gated on the held `+prone` (kb byte 0x8f1708) and `+movedown` (0x8f1604).
    pub fn key(&mut self, action: Action, pressed: bool) {
        let was = self.keys.key(action, pressed);
        // `IN_ToggleADS_Throw_Down`: the press flips the sight toggle.
        if action == Action::ToggleAdsThrow && pressed && !was {
            self.keys.ads_toggle = !self.keys.ads_toggle;
        }
    }

    /// `CL_SetStance` (0x462870), what a forced-stance event calls: refused while `+prone` or
    /// `+movedown` is held.
    pub fn set_stance(&mut self, stance: Stance) {
        if self.keys.held_stance().is_none() {
            self.keys.stance = stance;
        }
    }

    /// True when the console effect a bind raised was the input's. `primaries` are the held weapons
    /// of `inventoryType` 0, in index order; `defs` the level's weapons by index.
    pub fn effect(&mut self, effect: &Effect, primaries: &[u8], defs: &[WeaponDef]) -> bool {
        match effect {
            Effect::Button(action, down) => self.key(*action, *down),
            Effect::Impulse(action) if self.keys.stance_or_sight(*action) => {}
            Effect::Impulse(action) => match action {
                Action::NextWeapon | Action::PrevWeapon => {
                    let forward = *action == Action::NextWeapon;
                    let (from, last) = (self.keys.selected, self.last_primary);
                    if let Some(w) = primary_cycle(defs, primaries, from, last, forward, |_| true) {
                        self.select(w);
                    }
                }
                Action::Slot(n) => {
                    if let Some(&w) = n.checked_sub(1).and_then(|i| primaries.get(i)) {
                        self.select(w);
                    }
                }
                _ => return false,
            },
            _ => return false,
        }
        true
    }

    /// Lets go of every held key; the stance and the selection stay.
    pub fn release_all(&mut self) {
        self.keys.release_all();
    }

    /// `CG_SelectWeaponIndex`: another weapon drops the sight toggle.
    pub fn select(&mut self, w: u8) {
        self.keys.select(w);
    }

    /// `+actionslot` (`iw3mp.exe` 0x457960, client-view doc 9) over the held `primaries` and each
    /// weapon's alt (`alt_of`). True when the press selected a weapon or asked for the goggles.
    pub fn action_slot(
        &mut self,
        s: &SlotState,
        alt_of: &dyn Fn(u8) -> u8,
        primaries: &[u8],
        now_ms: i32,
    ) -> bool {
        if !self.slot_usable(s, now_ms) {
            return false;
        }
        // vcod's stand-in for the select's own bookkeeping (0x458f7d).
        if let Some(&p) = [self.keys.selected, alt_of(self.keys.selected)]
            .iter()
            .find(|p| primaries.contains(p))
        {
            self.last_primary = p;
        }
        let acted = match s.kind {
            slot_kind::WEAPON => self.weapon_slot(s, primaries),
            slot_kind::ALT_WEAPON => self.alt_mode_slot(s, alt_of, primaries),
            slot_kind::NIGHT_VISION => {
                self.extra |= NIGHT_VISION;
                true
            }
            _ => false,
        };
        if acted {
            self.last_action_slot = Some(now_ms);
            if s.kind == slot_kind::WEAPON && s.e_flags & 0x300 != 0 {
                self.extra |= SLOT_ON_USE;
            }
        }
        acted
    }

    /// 0x457969..0x4579bd: the weapon keys live and the weapon not going down (states 3 and 4).
    fn slot_usable(&self, s: &SlotState, now_ms: i32) -> bool {
        let lowering = matches!(s.weapon_state, 3 | 4);
        let too_soon = self
            .last_action_slot
            .is_some_and(|t| now_ms.wrapping_sub(t) < 250);
        weapon_keys_live(s.pm_flags, s.weap_flags, s.other_flags) && !lowering && !too_soon
    }

    /// 0x457a19: pressed on the selection itself, the last held primary, else the next primary.
    fn weapon_slot(&mut self, s: &SlotState, primaries: &[u8]) -> bool {
        let w = s.param as u8;
        if w != self.keys.selected {
            let usable = holds(s.held, w) && s.weapon != w;
            if usable {
                self.select(w);
            }
            return usable;
        }
        let back = self.last_primary;
        if back != w && holds(s.held, back) {
            self.select(back);
            return true;
        }
        let next = next_primary(primaries, w, true, |_| true);
        next.inspect(|&n| self.select(n)).is_some()
    }

    /// 0x4578b0: not while the weapon raises, drops or switches mode (states 2..4). 1.7 looks for
    /// an alt with ammo first (0x457630); vcod takes the first.
    fn alt_mode_slot(
        &mut self,
        s: &SlotState,
        alt_of: &dyn Fn(u8) -> u8,
        primaries: &[u8],
    ) -> bool {
        if (2..=4).contains(&s.weapon_state) {
            return false;
        }
        let after = primaries
            .iter()
            .position(|&p| p == self.keys.selected)
            .map_or(0, |i| i + 1);
        let next_alt = || {
            primaries
                .iter()
                .cycle()
                .skip(after)
                .take(primaries.len())
                .map(|&p| alt_of(p))
                .find(|&a| a != 0)
        };
        let Some(alt) = Some(alt_of(self.keys.selected))
            .filter(|&a| a != 0)
            .or_else(next_alt)
        else {
            return false;
        };
        self.select(alt);
        true
    }

    /// `cg.extraButtons` for the cmd going out, cleared.
    pub fn take_extra(&mut self) -> u32 {
        std::mem::take(&mut self.extra)
    }

    /// The server's `C <n>`: the equipped offhand.
    pub fn set_offhand(&mut self, w: u8) {
        self.keys.offhand = w;
    }

    /// A new spawn (`stats[4]`) sets the selection to the spawn weapon and stands up; a selection
    /// the playerstate no longer holds falls back to its weapon.
    pub fn sync(&mut self, spawn: ViewOwner, weapon: u8, offhand: u8, held: [u32; 4]) {
        let holds_selected = holds(held, self.keys.selected);
        self.keys.respawn(spawn, weapon, offhand, holds_selected);
    }

    /// A gamestate's clear of `cl` zeroes the cmd's weapon and offhand (`iw3mp.exe` 0xc84f84,
    /// 0xc84f88; cod4-netfields.md 14.3.3), and the level's first own playerstate is a respawn.
    pub fn new_gamestate(&mut self) {
        self.keys.selected = 0;
        self.keys.offhand = 0;
        self.keys.forget_spawn();
    }

    /// The cmd's `weapon` and `offHandIndex`.
    pub fn weapons(&self) -> (u8, u8) {
        self.keys.weapons()
    }

    /// Spectators jump on a held `+gostand`; `talking` while a menu or the console holds the keys,
    /// which sends that bit alone.
    pub fn buttons(&self, pm_type: i32, talking: bool) -> u32 {
        if talking {
            return button::TALK;
        }
        let mut b = self.keys.held_bits(&HELD);
        // `CL_KeyMove` (0x4631b0). `CL_CmdButtons`' kb 12, which `+gostand` and `+moveup` hold, is
        // held by a noclip, UFO or spectator body.
        b |= self.keys.stance_and_jump_bits(
            pm_type,
            &StanceBits {
                held: button::STANCE_HELD,
                crouch: button::CROUCH,
                prone: button::PRONE,
                jump: button::JUMP,
                ads: button::ADS_MODE,
            },
        );
        if self.sprints() {
            b |= button::SPRINT;
        }
        b
    }

    fn sprints(&self) -> bool {
        let key = self.keys.held(Action::Sprint) || self.keys.held(Action::BreathSprint);
        key && !self.keys.held(Action::Back)
    }

    /// 127 a held key, opposite keys cancel; nothing while a menu holds the keys. A sprint holds
    /// the turn keys off the strafe (`iw3mp.exe` 0x463307).
    pub fn moves(&self, talking: bool) -> [i8; 2] {
        if talking {
            return [0; 2];
        }
        self.keys
            .move_axes(self.keys.held(Action::Strafe) && !self.sprints())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_weapon_past_the_bit_array_is_not_held() {
        let all = [u32::MAX; 4];
        assert!(super::holds(all, 127));
        assert!(!super::holds(all, 128));
        assert!(!super::holds(all, 255));
        assert!(!super::holds(all, 0));
    }

    use super::*;

    /// A refused press selects 0.
    #[test]
    fn cod4_input_action_slot_picks() {
        use vcod_cod4::pmove::pmf;
        let held = [1 << 3 | 1 << 11 | 1 << 27 | 1 << 28, 1 << 8, 0, 0];
        let alt_of = |w: u8| match w {
            27 => 28,
            28 => 27,
            _ => 0,
        };
        let base = SlotState {
            kind: slot_kind::WEAPON,
            param: 40,
            other_flags: vcod_cod4::pmove::POF_PLAYER,
            held,
            weapon: 11,
            ..Default::default()
        };
        let press = |s: SlotState, selected: u8, primaries: &[u8]| {
            let mut i = Cod4Input::default();
            i.sync(ViewOwner::life(0, 1), selected, 0, held);
            let acted = i.action_slot(&s, &alt_of, primaries, 1000);
            (if acted { i.weapons().0 } else { 0 }, i.take_extra())
        };
        let p = [11, 27];
        assert_eq!(press(base, 11, &p), (40, 0));
        for refused in [
            SlotState {
                weapon_state: 3,
                ..base
            },
            SlotState {
                weapon_state: 4,
                ..base
            },
            SlotState {
                pm_flags: pmf::RESPAWNED,
                ..base
            },
            SlotState {
                pm_flags: pmf::FROZEN,
                ..base
            },
            SlotState {
                weap_flags: 0x80,
                ..base
            },
            SlotState { param: 50, ..base },
            SlotState { weapon: 40, ..base },
            SlotState { kind: 0, ..base },
        ] {
            assert_eq!(press(refused, 11, &p), (0, 0), "{refused:?}");
        }
        assert_eq!(
            press(
                SlotState {
                    weapon_state: 2,
                    ..base
                },
                11,
                &p
            ),
            (40, 0)
        );
        assert_eq!(
            press(
                SlotState {
                    e_flags: 0x100,
                    ..base
                },
                11,
                &p
            ),
            (40, SLOT_ON_USE)
        );
        assert_eq!(
            press(
                SlotState {
                    e_flags: 0x200,
                    ..base
                },
                11,
                &p
            ),
            (40, SLOT_ON_USE)
        );
        let alt = SlotState {
            kind: slot_kind::ALT_WEAPON,
            ..base
        };
        assert_eq!(press(alt, 27, &p), (28, 0));
        assert_eq!(press(alt, 28, &p), (27, 0));
        assert_eq!(press(alt, 11, &p), (28, 0));
        assert_eq!(press(alt, 3, &[3, 11]), (0, 0));
        assert_eq!(
            press(
                SlotState {
                    weapon_state: 2,
                    ..alt
                },
                27,
                &p
            ),
            (0, 0)
        );
        assert_eq!(
            press(
                SlotState {
                    e_flags: 0x100,
                    ..alt
                },
                27,
                &p
            ),
            (28, 0)
        );
        let nv = SlotState {
            kind: slot_kind::NIGHT_VISION,
            ..base
        };
        let mut i = Cod4Input::default();
        let acted =
            [i32::MIN, i32::MAX, i32::MIN + 250].map(|now| i.action_slot(&nv, &alt_of, &p, now));
        assert_eq!(
            acted,
            [true, false, true],
            "a clock that jumps, then 250 ms"
        );
        assert_eq!(press(nv, 11, &p).1, NIGHT_VISION);
        assert_eq!(
            press(
                SlotState {
                    weap_flags: 0x80,
                    ..nv
                },
                11,
                &p
            ),
            (0, 0)
        );
        // One press a 250 ms window, whatever slot made it.
        let mut i = Cod4Input::default();
        i.sync(ViewOwner::life(0, 1), 11, 0, held);
        assert!(i.action_slot(&base, &alt_of, &p, 1000));
        assert!(!i.action_slot(&alt, &alt_of, &p, 1249));
        assert!(i.action_slot(&alt, &alt_of, &p, 1250));
        assert!(!i.action_slot(&nv, &alt_of, &p, 1400));
        // The goggles' bit rides one cmd.
        assert!(i.action_slot(&nv, &alt_of, &p, 1500));
        assert_eq!((i.take_extra(), i.take_extra()), (NIGHT_VISION, 0));
        // A refused press starts no window.
        let mut i = Cod4Input::default();
        i.sync(ViewOwner::life(0, 1), 11, 0, held);
        assert!(!i.action_slot(
            &SlotState {
                weapon_state: 3,
                ..base
            },
            &alt_of,
            &p,
            1000
        ));
        assert!(i.action_slot(&base, &alt_of, &p, 1010));
    }

    /// 0x457960.
    #[test]
    fn cod4_input_action_slot_follows_1_7() {
        let held = [1 << 11 | 1 << 27, 1 << 8, 0, 0];
        let c4 = SlotState {
            kind: slot_kind::WEAPON,
            param: 40,
            other_flags: vcod_cod4::pmove::POF_PLAYER,
            held,
            weapon: 27,
            ..Default::default()
        };
        let none = |_: u8| 0;
        let mut i = Cod4Input::default();
        i.sync(ViewOwner::life(0, 1), 27, 0, held);
        assert!(!i.action_slot(
            &SlotState {
                other_flags: 0,
                ..c4
            },
            &none,
            &[11, 27],
            1000
        ));
        assert!(!i.action_slot(
            &SlotState {
                other_flags: 0xa,
                ..c4
            },
            &none,
            &[11, 27],
            1000
        ));
        assert!(i.action_slot(
            &SlotState {
                e_flags: 0x2_0000,
                ..c4
            },
            &none,
            &[11, 27],
            1000
        ));
        assert_eq!(i.weapons().0, 40);
        let in_hand = SlotState { weapon: 40, ..c4 };
        assert!(i.action_slot(&in_hand, &none, &[11, 27], 1300));
        assert_eq!(i.weapons().0, 27);
        // With no last primary held, the press cycles the primaries.
        let mut i = Cod4Input::default();
        i.sync(ViewOwner::life(0, 1), 40, 0, held);
        assert!(i.action_slot(&in_hand, &none, &[11, 27], 1000));
        assert_eq!(i.weapons().0, 11);
    }

    #[test]
    fn cod4_stance_jump_and_sight() {
        let mut i = Cod4Input::default();
        i.effect(&Effect::Impulse(Action::Crouch), &[], &[]);
        assert_eq!(i.buttons(0, false), button::CROUCH);
        // The first press stands up, the next jumps.
        i.key(Action::Jump, true);
        assert_eq!(i.buttons(0, false), 0);
        i.key(Action::Jump, false);
        i.key(Action::Jump, true);
        assert_eq!(i.buttons(0, false), button::JUMP);
        i.key(Action::Jump, false);
        i.key(Action::Ads, true);
        assert_eq!(i.buttons(0, false), button::ADS_MODE | THROW);
        i.key(Action::Ads, false);
        i.effect(&Effect::Impulse(Action::ToggleAds), &[], &[]);
        assert_eq!(i.buttons(0, false), button::ADS_MODE);
        assert_eq!(i.buttons(0, true), button::TALK);
    }

    /// `CL_KeyMove` (0x4631b0) and `CL_SetStance` (0x462870); `togglecrouch` keeps the stance
    /// alone.
    #[test]
    fn cod4_held_and_toggled_stances() {
        let mut i = Cod4Input::default();
        i.key(Action::MoveDown, true);
        assert_eq!(i.buttons(0, false), button::CROUCH | button::STANCE_HELD);
        i.set_stance(Stance::Prone);
        i.effect(&Effect::Impulse(Action::ToggleCrouch), &[], &[]);
        i.key(Action::MoveDown, false);
        assert_eq!(i.buttons(0, false), 0);
        i.effect(&Effect::Impulse(Action::ToggleCrouch), &[], &[]);
        assert_eq!(i.buttons(0, false), button::CROUCH);
        i.key(Action::HoldProne, true);
        assert_eq!(i.buttons(0, false), button::PRONE | button::STANCE_HELD);
    }

    #[test]
    fn cod4_selection_is_the_clients_own() {
        let mut i = Cod4Input::default();
        let held = [1 << 11 | 1 << 27 | 1 << 28, 1 << (40 - 32), 0, 0];
        i.sync(ViewOwner::life(2, 3), 27, 40, held);
        assert_eq!(i.weapons(), (27, 40));
        // `weapnext` walks the primaries; the playerstate's weapon does
        // not pull it back while the selection is held.
        i.effect(&Effect::Impulse(Action::NextWeapon), &[11, 27], &[]);
        assert_eq!(i.weapons().0, 11);
        i.sync(ViewOwner::life(2, 3), 27, 40, held);
        assert_eq!(i.weapons().0, 11);
        // 27 the rifle, 28 its launcher, 40 a C4 between the primaries 11, 27 and 45.
        let mut defs = vec![WeaponDef::default(); 46];
        (defs[27].alt_weapon, defs[28].alt_weapon) = (28, 27);
        defs[28].inventory_type = INVENTORY_ALT_MODE;
        defs[40].inventory_type = 2;
        for (case, selected, last, primaries, next, prev) in [
            ("a launcher to its rifle", 28, 11, &[11, 27][..], 27, 27),
            ("a launcher without its rifle", 28, 11, &[11], 0, 0),
            ("a C4 to the last primary", 40, 27, &[11, 27, 45], 27, 27),
            ("a C4, the last primary gone", 40, 27, &[11, 45], 45, 11),
            ("a primary to the next", 27, 11, &[11, 27, 45], 45, 11),
            ("the last primary wraps", 45, 11, &[11, 27, 45], 11, 27),
        ] {
            for (action, want) in [(Action::NextWeapon, next), (Action::PrevWeapon, prev)] {
                let mut i = Cod4Input::default();
                i.select(selected);
                i.last_primary = last;
                i.effect(&Effect::Impulse(action), primaries, &defs);
                assert_eq!(i.weapons().0, want, "{case}, {action:?}");
            }
        }
        // A respawn takes the spawn weapon.
        i.sync(ViewOwner::life(2, 4), 27, 40, held);
        assert_eq!(i.weapons().0, 27);
        i.select(9);
        i.sync(ViewOwner::life(2, 4), 27, 40, held);
        assert_eq!(i.weapons().0, 27);
    }

    #[test]
    fn cod4_default_binds_fire_sight_and_switch() {
        use crate::console::shell::Shell;
        const PRIMARIES: [u8; 2] = [11, 27];
        fn key(shell: &mut Shell, i: &mut Cod4Input, k: &str, down: bool) {
            for e in shell.key_event(k, down) {
                assert!(i.effect(&e, &PRIMARIES, &[]), "{k}: {e:?}");
            }
        }
        fn tap(shell: &mut Shell, i: &mut Cod4Input, k: &str) {
            key(shell, i, k, true);
            key(shell, i, k, false);
        }
        fn held(shell: &mut Shell, i: &mut Cod4Input, k: &str) -> u32 {
            key(shell, i, k, true);
            let b = i.buttons(0, false);
            key(shell, i, k, false);
            assert_eq!(i.buttons(0, false), 0, "{k} let go");
            b
        }
        let mut shell = Shell::cod4();
        shell.use_stock_binds(vcod_common::game::Game::Cod4, false, false);
        let sh = &mut shell;
        let mut i = Cod4Input::default();
        let i = &mut i;
        i.sync(ViewOwner::life(0, 1), 27, 40, [1 << 11 | 1 << 27, 0, 0, 0]);
        assert_eq!(held(sh, i, "MOUSE1"), button::ATTACK);
        assert_eq!(held(sh, i, "R"), RELOAD);
        assert_eq!(held(sh, i, "F"), ACTIVATE);
        assert_eq!(held(sh, i, "G"), button::FRAG);
        assert_eq!(held(sh, i, "4"), button::SMOKE);
        // `default_mp_controls.cfg`'s `bind SHIFT "+breath_sprint"` and
        // `bind v "+melee"`; backing, the sprint drops.
        assert_eq!(held(sh, i, "SHIFT"), button::SPRINT | HOLD_BREATH);
        key(sh, i, "S", true);
        assert_eq!(held(sh, i, "SHIFT"), HOLD_BREATH);
        key(sh, i, "S", false);
        assert_eq!(held(sh, i, "V"), button::MELEE);
        // MOUSE2 is `+toggleads_throw`: held, the throw key; a tap sights,
        // the next one lets go.
        key(sh, i, "MOUSE2", true);
        assert_eq!(i.buttons(0, false), button::ADS_MODE | THROW);
        key(sh, i, "MOUSE2", false);
        assert_eq!(i.buttons(0, false), button::ADS_MODE);
        tap(sh, i, "MOUSE2");
        assert_eq!(i.buttons(0, false), 0);
        tap(sh, i, "MOUSE2");
        assert_eq!(i.buttons(0, false), button::ADS_MODE);
        tap(sh, i, "MOUSE2");
        assert_eq!(i.buttons(0, false), 0);
        // `+speed` sights while held, with the throw bit.
        sh.execute("bind MOUSE4 +speed");
        assert_eq!(held(sh, i, "MOUSE4"), button::ADS_MODE | THROW);
        // 1 and 2 are `weapnext`; the wheel is free, as in 1.7.
        sh.execute("bind MWHEELDOWN weapnext; bind MWHEELUP weapprev");
        assert_eq!(i.weapons(), (27, 40));
        tap(sh, i, "1");
        assert_eq!(i.weapons().0, 11);
        tap(sh, i, "MWHEELUP");
        assert_eq!(i.weapons().0, 27);
        tap(sh, i, "MWHEELDOWN");
        assert_eq!(i.weapons().0, 11);
        // A switch drops the sight toggle (`CG_SelectWeaponIndex`).
        tap(sh, i, "MOUSE2");
        tap(sh, i, "2");
        assert_eq!((i.weapons().0, i.buttons(0, false)), (27, 0));
        sh.execute("bind 3 weaponslot 1");
        tap(sh, i, "3");
        assert_eq!(i.weapons().0, 11);
        // 5 is `+actionslot 3`, the slot `_class.gsc` makes `altMode`.
        assert_eq!(
            sh.key_event("5", true),
            [crate::console::shell::Effect::Impulse(Action::UseSlot(3))]
        );
        assert!(sh.key_event("5", false).is_empty());
        // Z is `+talk`, which no cmd carries; T and Y open the chat field.
        assert_eq!(held(sh, i, "Z"), 0);
        assert_eq!(
            sh.key_event("T", true),
            vec![crate::console::shell::Effect::MessageMode { team: false }]
        );
        assert_eq!(
            sh.key_event("Y", true),
            vec![crate::console::shell::Effect::MessageMode { team: true }]
        );
        // Tab is the board's, never the cmd's.
        assert_eq!(
            sh.key_event("TAB", true),
            vec![crate::console::shell::Effect::Scores(true)]
        );
    }

    #[test]
    fn cod4_sprint_and_moves() {
        let mut i = Cod4Input::default();
        i.key(Action::Forward, true);
        i.key(Action::Sprint, true);
        assert_eq!(i.buttons(0, false), button::SPRINT);
        assert_eq!(i.moves(false), [127, 0]);
        i.key(Action::Back, true);
        assert_eq!(i.buttons(0, false), 0);
        assert_eq!(i.moves(false), [0, 0]);
        assert_eq!(i.moves(true), [0, 0]);

        let mut i = Cod4Input::default();
        i.key(Action::Strafe, true);
        i.key(Action::TurnRight, true);
        assert_eq!(i.moves(false), [0, 127]);
        i.key(Action::Sprint, true);
        assert_eq!(i.moves(false), [0, 0], "a sprint holds the turn keys off");
    }
}
