//! A client's name as the game module holds it (`sess.netname`,
//! [`crate::game::host::HostClient::name`]): what the scripts, the chat, the
//! votes, the game's log lines and the client states read. The engine keeps
//! its own copy, the userinfo's `name` cut to length. cod2-protocol.md 3.4.3.

use crate::game::builtins::cvar::ClientNameMode;
use crate::game::host::GameHost;
use crate::game::script::ScriptRuntime;

/// The colour pairs (`^` and the character after it) `ClientCleanName`
/// takes out of a name.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DropColours {
    /// 1.1 (game.mp 0x4229a): a character whose low three bits are 0.
    LowBits,
    /// 1.5b (0x3c318), UO (0x4470d) and CoD2 (0x80f8b9b): `^0`.
    Black,
    /// 1.7 (0x80a8284): every one.
    All,
}

/// `ClientCleanName`'s rules.
pub struct NameRules {
    /// The most characters kept.
    pub max: usize,
    pub drop: DropColours,
}

impl NameRules {
    /// `ClientCleanName` (CoD2 0x80f8b2c): no leading space, no more than
    /// three spaces in a row, the version's colour pairs out, a pair whole
    /// or not at all; `UnnamedPlayer` for a name with nothing to draw.
    pub fn clean(&self, raw: &str) -> String {
        let mut out = String::new();
        let (mut len, mut drawn, mut spaces) = (0, 0, 0);
        let mut chars = raw.chars();
        while let Some(c) = chars.next() {
            if out.is_empty() && c == ' ' {
                continue;
            }
            if c == '^' {
                let Some(n) = chars.next() else { break };
                let dropped = match self.drop {
                    DropColours::LowBits => n as u32 & 7 == 0,
                    DropColours::Black => n == '0',
                    DropColours::All => true,
                };
                if dropped {
                    continue;
                }
                if len + 2 > self.max {
                    break;
                }
                out.extend([c, n]);
                len += 2;
                continue;
            }
            spaces = if c == ' ' { spaces + 1 } else { 0 };
            if spaces > 3 {
                continue;
            }
            if len == self.max {
                break;
            }
            out.push(c);
            len += 1;
            drawn += 1;
        }
        if drawn == 0 {
            return "UnnamedPlayer".into();
        }
        out
    }
}

impl GameHost {
    /// The name the game holds for `slot`, empty past the clients.
    pub fn client_name(&self, slot: usize) -> &str {
        self.clients.get(slot).map_or("", |c| &c.name)
    }

    /// `ClientUserinfoChanged`'s arm that writes the name: `raw`, the
    /// userinfo's, cleaned.
    pub fn set_client_name(&mut self, slot: usize, raw: &str) {
        let name = self.profile.names.clean(raw);
        if let Some(c) = self.clients.get_mut(slot) {
            c.new_name.clone_from(&name);
            c.name = name;
        }
    }
}

impl ScriptRuntime {
    /// `ClientUserinfoChanged` (cod2-protocol.md 3.4.3) for a new userinfo's
    /// name: under `manual_change` a client in the game keeps the one he has
    /// until `updateClientNames`.
    pub fn userinfo_changed(&mut self, slot: usize, raw: &str) {
        let name = self.host.profile.names.clean(raw);
        if !self.charge_client_strings(slot, &[&name]) {
            return;
        }
        let manual = self.host.client_name_mode == ClientNameMode::Manual;
        let c = &mut self.host.clients[slot];
        if !(manual && c.roster.is_some_and(|r| r.active)) {
            c.name.clone_from(&name);
        }
        c.new_name = name;
    }
}

#[cfg(test)]
mod tests {
    use crate::game::profile;

    #[test]
    fn a_name_is_cleaned_by_each_version_s_rule() {
        let long = "x".repeat(900);
        for (rules, cases) in [
            (
                &profile::COD1_11.names,
                [
                    ("  ^8New^1er    Name", "New^1er   Name"),
                    ("^0^1", "UnnamedPlayer"),
                ],
            ),
            (
                &profile::COD1_15.names,
                [("^8a^0b", "^8ab"), ("  ^0  a", "a")],
            ),
            (
                &profile::COD2.names,
                [("^8a^0b", "^8ab"), ("^", "UnnamedPlayer")],
            ),
            (&profile::COD4.names, [("^8a^1b^", "ab"), ("^1 a", "a")]),
        ] {
            for (raw, name) in cases {
                assert_eq!(rules.clean(raw), name, "{raw:?}");
            }
            assert_eq!(rules.clean(&long).len(), rules.max);
            assert_eq!(rules.clean(" J\u{f6}rg     B"), "J\u{f6}rg   B");
            assert_eq!(rules.clean("   "), "UnnamedPlayer");
            // A pair is never cut in half.
            let pair = format!("{}^1", "x".repeat(rules.max - 1));
            assert!(!rules.clean(&pair).contains('^'));
        }
    }
}
