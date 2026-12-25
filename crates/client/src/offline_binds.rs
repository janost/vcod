//! The binds of `vcod <map>`'s fly camera: a key reaches them through the
//! console's bind table (`console::shell::Shell::key_event`), as it reaches a
//! session, and its button or one-shot lands in one [`KeyState`].

use crate::camera::InputState;
use crate::play::input::{Action, KeyState, StanceBits};

/// The held binds and the kept stance (`cl_stance`) of the fly camera.
pub(crate) type OfflineKeys = KeyState<()>;

const CROUCH: u8 = 1;
const PRONE: u8 = 2;
const JUMP: u8 = 4;
const BITS: StanceBits<u8> = StanceBits {
    held: 0,
    crouch: CROUCH,
    prone: PRONE,
    jump: JUMP,
    ads: 0,
};

/// The fly camera's keys. Rise and sink as a spectator's `upmove`
/// (`CL_KeyMove`, CoDMP.exe 0x40afc2..0x40b010): a held `+gostand` or
/// `+moveup` rises, a crouched or prone stance, kept or held, sinks.
/// `+sprint` (CoD4's `+breath_sprint`) boosts.
pub(crate) fn fly(keys: &OfflineKeys) -> InputState {
    let bits = keys.stance_and_jump_bits(vcod_common::net::flags::PM_SPECTATOR, &BITS);
    let [forward, right] = keys.move_axes();
    InputState {
        forward: forward > 0,
        back: forward < 0,
        right: right > 0,
        left: right < 0,
        up: bits & JUMP != 0,
        down: bits & (CROUCH | PRONE) != 0,
        boost: keys.held(Action::Sprint) || keys.held(Action::BreathSprint),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::play::input::Stance;

    #[test]
    fn fly_moves_on_the_move_binds_and_boosts_on_sprint() {
        let mut k = OfflineKeys::default();
        k.key(Action::Forward, true);
        k.key(Action::Left, true);
        k.key(Action::Sprint, true);
        let i = fly(&k);
        assert!(i.forward && i.left && i.boost);
        assert!(!i.back && !i.right && !i.up && !i.down);
        k.key(Action::Forward, false);
        k.key(Action::Sprint, false);
        let i = fly(&k);
        assert!(!i.forward && !i.boost && i.left);
    }

    /// `gocrouch` keeps the camera sinking until `+gostand` stands it, as
    /// a spectator's kept stance does; the held `+gostand` then rises.
    #[test]
    fn fly_sinks_on_a_kept_stance_and_rises_on_gostand() {
        let mut k = OfflineKeys::default();
        assert!(k.stance_or_sight(Action::Crouch));
        assert!(fly(&k).down);
        k.key(Action::Jump, true);
        let i = fly(&k);
        assert!(i.up && !i.down);
        assert_eq!(k.stance, Stance::Stand);
        k.key(Action::Jump, false);
        let i = fly(&k);
        assert!(!i.up && !i.down);
        k.key(Action::MoveDown, true);
        assert!(fly(&k).down);
    }
}
