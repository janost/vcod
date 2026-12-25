//! CoD4 1.7's half of the voice relay (docs/research/cod4-voice.md 3,
//! `crate::voice`): who wants voice. Addresses are `cod4_lnxded`'s.

pub(super) use crate::voice::ClientVoice;

/// A fresh slot's voice: `sendVoice` off its userinfo.
pub(super) fn client_voice(userinfo: &str) -> ClientVoice {
    ClientVoice::new(wants_voice(userinfo))
}

/// `SV_UserinfoChanged` (0x81703c6..0x817040b): `sendVoice` is
/// `cl_voice` above 0 and a `rate` over 4999, read off the userinfo (5000
/// when it has none). A LAN client's rate reads 99999 there, past the test.
pub(super) fn wants_voice(userinfo: &str) -> bool {
    let rate = match vcod_common::net::info_value_for_key(userinfo, "rate").unwrap_or("") {
        "" => 5000,
        r => crate::game::builtins::cvar::atoi(r),
    };
    crate::voice::wants(userinfo, rate)
}
