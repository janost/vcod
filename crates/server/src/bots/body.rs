//! The body rules CoD2's and CoD4's bots share: the brain's cmd in the
//! game's bits and what a frag, a mantle, a forced crouch or a turned view
//! makes of it ([`BotCmd`]). Where the two games differ [`BodyRules`] says
//! so. Apart from `bridge.rs`, whose code the kept nav graphs are keyed on.

use vcod_cod2::net::UserCmd2;
use vcod_cod4::net::clmsg::UserCmd as UserCmd4;
use vcod_common::fguard;
use vcod_common::net::msg::{self, UserCmd};

use super::BotView;

/// The bits a game gives the CoD1 usercmd's keys ([`cmd_buttons`]).
pub(crate) struct Buttons {
    pub attack: u32,
    pub melee: u32,
    pub use_key: u32,
    pub ads: u32,
    pub reload: u32,
    pub lean_left: u32,
    pub lean_right: u32,
    pub prone: u32,
    pub crouch: u32,
    pub jump: u32,
    /// The bit the brain's ask to sprint (UO's `+sprint`) goes to; 0 where
    /// the game has none. CoD4 works it into a press and release
    /// (`bots::cod4::sprint_key`).
    pub sprint: u32,
    /// The offhand keys.
    pub frag: u32,
    pub smoke: u32,
}

/// What each CoD2-family game says of the body rules here.
// No defaults: each game states its value.
pub(crate) struct BodyRules {
    pub bits: Buttons,
    /// A move key goes out as its sign times 127.
    pub whole_keys: bool,
    /// The climb is asked for only while the bot walks its path
    /// ([`super::Bot::walks_path`]).
    pub mantle_walks: bool,
    /// A body on the ground is given the climb of an edge it has climbed
    /// already.
    pub mantle_again: bool,
    /// The frag reads as in hand only while the brain is in the throw
    /// ([`frag_in_hand`]), and a body out of play holds no frag key.
    pub frag_ends: bool,
    /// `EV_STANCE_FORCE_STAND` ends a forced crouch.
    pub force_stand: bool,
    /// A forced crouch holds for the tick of its event, room to stand or
    /// not.
    pub crouch_waits: bool,
}

/// A CoD1 usercmd's keys in a game's bits `to`: the attack, melee, use,
/// sight and sprint out of `buttons`, the reload, the leans and the two stances out
/// of `wbuttons`; `upmove` is gone, so a jump is `to.jump` and a crouch
/// held through `up` is `to.crouch`, short of prone.
pub(crate) fn cmd_buttons(cmd: &UserCmd, to: &Buttons) -> u32 {
    let map = [
        (cmd.buttons & msg::BUTTON_ATTACK, to.attack),
        (cmd.buttons & msg::BUTTON_MELEE, to.melee),
        (cmd.buttons & msg::BUTTON_USE, to.use_key),
        (cmd.buttons & msg::BUTTON_ADS, to.ads),
        (cmd.buttons & msg::BUTTON_SPRINT_V22, to.sprint),
        (cmd.wbuttons & msg::WBUTTON_RELOAD, to.reload),
        (cmd.wbuttons & msg::WBUTTON_LEAN_LEFT, to.lean_left),
        (cmd.wbuttons & msg::WBUTTON_LEAN_RIGHT, to.lean_right),
        (cmd.wbuttons & msg::WBUTTON_PRONE, to.prone),
        (cmd.wbuttons & msg::WBUTTON_CROUCH, to.crouch),
    ];
    let mut b = 0;
    for (on, bit) in map {
        if on != 0 {
            b |= bit;
        }
    }
    if cmd.up > 0 {
        b |= to.jump;
    } else if cmd.up < 0 && b & to.prone == 0 {
        b |= to.crouch;
    }
    b
}

/// What the move keys do as a step turns a finished cmd's view
/// ([`BotCmd::turn_cmd`]).
#[derive(Clone, Copy)]
pub(crate) enum MoveKeys {
    /// Turned with the view, so the body runs on the way it ran.
    Follow,
    /// All up.
    Off,
    /// As they are, so the body turns with the view.
    Stay,
}

/// The brain's cmd in its game's bits, for the game's steps to work over.
/// [`Self::turn_cmd`] is their one way to set the view, and asks what the
/// move keys do.
pub(crate) struct BotCmd {
    pub rules: &'static BodyRules,
    pub buttons: u32,
    pub weapon: u8,
    pub offhand: u8,
    forward: i8,
    right: i8,
    angles: [i32; 3],
}

impl BotCmd {
    pub fn new(cmd: &UserCmd, rules: &'static BodyRules) -> BotCmd {
        let key = |m: i8| match rules.whole_keys {
            true => m.signum() * 127,
            false => m,
        };
        BotCmd {
            rules,
            buttons: cmd_buttons(cmd, &rules.bits),
            weapon: cmd.weapon,
            offhand: 0,
            forward: key(cmd.forward),
            right: key(cmd.right),
            angles: cmd.angles,
        }
    }

    /// Puts `bit` down or up.
    pub fn set(&mut self, bit: u32, down: bool) {
        self.buttons &= !bit;
        if down {
            self.buttons |= bit;
        }
    }

    /// Turns the view to `look` (pitch, yaw), the move keys as `keys` says.
    pub fn turn_cmd(&mut self, view: &BotView, look: [f32; 2], keys: MoveKeys) {
        let from = (self.angles[1] + view.delta_angles[1]) as f32 * 360.0 / 65536.0;
        self.angles = super::cmd_angles(view, look);
        match keys {
            MoveKeys::Follow => {
                (self.forward, self.right) = super::rekey(self.forward, self.right, from, look[1]);
            }
            MoveKeys::Off => {
                (self.forward, self.right) = (0, 0);
                if view.delta_deg.is_none() {
                    // `ANGLE2SHORT` as the macro divides; `cmd_angles` scales.
                    for i in 0..2 {
                        let short = (look[i] * 65536.0 / 360.0) as i32;
                        self.angles[i] = (short - view.delta_angles[i]) & 0xffff;
                    }
                }
            }
            MoveKeys::Stay => {}
        }
    }

    /// A step's turn toward `want` by at most `turn_deg` an axis, the keys
    /// following; returns the view it came to.
    pub fn turn_toward(&mut self, view: &BotView, want: [f32; 2], turn_deg: f32) -> [f32; 2] {
        let look = std::array::from_fn(|i| {
            view.view[i]
                + fguard::clamp(super::yaw_diff(want[i], view.view[i]), -turn_deg, turn_deg)
        });
        self.turn_cmd(view, look, MoveKeys::Follow);
        look
    }

    /// The brain's switch to its frag and held trigger as the offhand key:
    /// down from the ask until the trigger was held and let go, the gun
    /// `held` in hand. Takes the last cmd's state, returns the one to keep.
    pub fn throw_frag(&mut self, held: u8, frag: u8, throwing: Option<bool>) -> bool {
        let bits = &self.rules.bits;
        let trigger = self.buttons & bits.attack != 0;
        let armed = throwing.unwrap_or(false) || trigger;
        self.buttons &= !(bits.attack | bits.ads);
        if trigger || !armed {
            self.buttons |= bits.frag;
        }
        self.weapon = held;
        self.offhand = frag;
        armed
    }

    /// The jump key on a mantle edge, only once pmove offers the climb
    /// (`hint`): a jump short of it loses the hint. A body carried over the
    /// wall is offered the climb back: in the air `climbed` ends it.
    pub fn mantle(&mut self, hint: bool, walks: bool, climbed: bool, on_ground: bool) {
        let r = self.rules;
        let again = !climbed || r.mantle_again && on_ground;
        self.set(r.bits.jump, hint && again && (walks || !r.mantle_walks));
    }

    /// A forced crouch over the brain's stance.
    pub fn crouch(&mut self) {
        self.set(self.rules.bits.prone, false);
        self.set(self.rules.bits.crouch, true);
    }

    pub fn cmd2(&self, server_time: i32) -> UserCmd2 {
        UserCmd2 {
            server_time,
            buttons: self.buttons as i32,
            weapon: self.weapon,
            off_hand_index: self.offhand,
            angles: self.angles,
            forward_move: self.forward,
            right_move: self.right,
        }
    }

    pub fn cmd4(&self, server_time: i32) -> UserCmd4 {
        UserCmd4 {
            server_time,
            buttons: self.buttons,
            angles: self.angles.map(|a| a as u16),
            weapon: self.weapon,
            offhand: self.offhand,
            forwardmove: self.forward,
            rightmove: self.right,
            ..Default::default()
        }
    }
}

/// The frag the brain's cmd asks for with its `weapon`.
pub(crate) fn frag_asked(rules: &BodyRules, view: &BotView, weapon: u8) -> Option<u8> {
    (view.grenade).filter(|&g| g == weapon && (view.playing || !rules.frag_ends))
}

/// Whether the brain's frag reads as in hand: from the cmd that asked for it
/// (`throwing`). Still so after a death ended the throw, the next life held
/// the key, the trigger never pressed, until the fuse ran out in the hand.
pub(crate) fn frag_in_hand(rules: &BodyRules, throwing: bool, in_throw: bool) -> bool {
    throwing && (in_throw || !rules.frag_ends)
}

/// Whether a bot holds crouch for a mantle: from the forced crouch in its
/// own ring past `from` until it `stands` with room. `held` is the last
/// tick's answer, `force(i)` ring slot `i`'s event: crouch or stand.
pub(crate) fn forced_crouch(
    rules: &BodyRules,
    held: bool,
    from: i32,
    seq: i32,
    force: impl Fn(usize) -> Option<bool>,
    stands: impl FnOnce() -> bool,
) -> bool {
    let last = (from.max(seq - 4)..seq)
        .rev()
        .filter_map(|i| force((i & 3) as usize))
        .find(|&crouch| crouch || rules.force_stand);
    let fresh = last == Some(true) && rules.crouch_waits;
    last.unwrap_or(held) && (fresh || !stands())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::{cod2, cod4, tests};

    const GAMES: [(&str, &BodyRules); 2] = [("cod2", &cod2::RULES), ("cod4", &cod4::RULES)];

    #[test]
    fn a_turned_view_takes_the_move_keys_along() {
        for (game, rules) in GAMES {
            let mut v = tests::view();
            v.view = [0.0, 180.0, 0.0];
            let run = UserCmd {
                forward: 127,
                angles: crate::bots::cmd_angles(&v, [0.0, 180.0]),
                ..msg::NULL_USERCMD
            };
            let turned = |keys: MoveKeys| {
                let mut c = BotCmd::new(&run, rules);
                c.turn_cmd(&v, [0.0, 0.0], keys);
                assert_eq!(c.angles[1] & 0xffff, 0, "{game}");
                (c.forward, c.right)
            };
            assert_eq!(turned(MoveKeys::Follow), (-127, 0), "{game}: follow");
            assert_eq!(turned(MoveKeys::Off), (0, 0), "{game}: off");
            assert_eq!(turned(MoveKeys::Stay), (127, 0), "{game}: stay");
            let mut c = BotCmd::new(&run, rules);
            assert_eq!(c.turn_toward(&v, [0.0, 90.0], 45.0), [0.0, 135.0]);
            assert_eq!((c.forward, c.right), (127, -127), "{game}: a step's turn");
        }
    }

    #[test]
    fn a_frag_throw_holds_the_offhand_key_until_the_release() {
        for (game, rules) in GAMES {
            let bits = &rules.bits;
            let step = |buttons: u8, throwing: Option<bool>| {
                let ask = UserCmd {
                    weapon: 9,
                    buttons,
                    ..msg::NULL_USERCMD
                };
                let mut c = BotCmd::new(&ask, rules);
                let armed = c.throw_frag(3, 120, throwing);
                assert_eq!((c.weapon, c.offhand), (3, 120), "{game}");
                (c.buttons, armed)
            };
            assert_eq!(step(0, None), (bits.frag, false), "{game}: the ask");
            let held = step(msg::BUTTON_ATTACK, Some(false));
            assert_eq!(held, (bits.frag, true), "{game}: the trigger held");
            assert_eq!(step(0, Some(true)), (0, true), "{game}: let go");
            assert!(frag_in_hand(rules, true, true), "{game}");
            assert!(!frag_in_hand(rules, false, true), "{game}: not asked for");
            let left = frag_in_hand(rules, true, false);
            assert_eq!(left, !rules.frag_ends, "{game}: the brain's throw over");
            let mut v = tests::view();
            (v.grenade, v.playing) = (Some(9), true);
            assert_eq!(frag_asked(rules, &v, 9), Some(9), "{game}");
            assert_eq!(frag_asked(rules, &v, 3), None, "{game}: the gun asked for");
            v.playing = false;
            let dead = frag_asked(rules, &v, 9).is_some();
            assert_eq!(dead, !rules.frag_ends, "{game}: out of play");
        }
    }

    #[test]
    fn the_jump_key_climbs_only_what_pmove_offers() {
        for (game, rules) in GAMES {
            let jumps = |hint, walks, climbed, on_ground| {
                let up = UserCmd {
                    up: 127,
                    ..msg::NULL_USERCMD
                };
                let mut c = BotCmd::new(&up, rules);
                c.mantle(hint, walks, climbed, on_ground);
                c.buttons & rules.bits.jump != 0
            };
            assert!(jumps(true, true, false, true), "{game}");
            assert!(!jumps(false, true, false, true), "{game}: no hint");
            assert!(!jumps(true, true, true, false), "{game}: over the wall");
            let again = jumps(true, true, true, true);
            assert_eq!(again, rules.mantle_again, "{game}: back on the ground");
            let fights = jumps(true, false, false, true);
            assert_eq!(fights, !rules.mantle_walks, "{game}: a fight's keys");
        }
    }

    #[test]
    fn a_forced_stance_reads_the_ring_past_the_mark() {
        for (game, rules) in GAMES {
            let holds = |held, from, events: &[Option<bool>], stands| {
                let ring = |i| {
                    (0..events.len())
                        .rev()
                        .find(|n| n & 3 == i)
                        .and_then(|n| events[n])
                };
                forced_crouch(rules, held, from, events.len() as i32, ring, || stands)
            };
            let crouch = [Some(true), None];
            assert!(holds(false, 0, &crouch, false), "{game}: forced");
            let roomy = holds(false, 0, &crouch, true);
            assert_eq!(roomy, rules.crouch_waits, "{game}: forced with room");
            assert!(!holds(false, 1, &crouch, false), "{game}: read last tick");
            let old = [Some(true), None, None, None, None];
            assert!(!holds(false, 0, &old, false), "{game}: rolled out");
            assert!(holds(true, 0, &[], false), "{game}: no room yet");
            assert!(!holds(true, 0, &[], true), "{game}: room to stand");
            let stood = holds(false, 0, &[Some(true), Some(false)], false);
            assert_eq!(stood, !rules.force_stand, "{game}: forced to stand");
        }
    }
}
