//! A configstring's server commands, one form in every game: `d <index>
//! <text>`, or a long text in pieces, `x` the first, `y` any between and
//! `z` the last (CoDMP.exe 0x4014e0, CoDUOMP.exe 0x401630,
//! cod2-protocol.md 3.4, cod4-handshake.md 5).

use super::codec::BIG_INFO_STRING;

/// The client's half: joins the pieces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigstringJoin {
    big: Option<(usize, Vec<u8>)>,
}

impl ConfigstringJoin {
    /// The slot and the text a server command completes. `None` for any
    /// other command, a piece before the last, a `y` or `z` of a slot no
    /// `x` opened, and a join past retail's 8192-byte buffer.
    pub fn feed(&mut self, cmd: &[u8]) -> Option<(usize, Vec<u8>)> {
        let (&[letter @ (b'd' | b'x' | b'y' | b'z'), b' '], rest) = cmd.split_first_chunk()? else {
            return None;
        };
        let at = rest.iter().position(|&b| b == b' ').unwrap_or(rest.len());
        let i: usize = std::str::from_utf8(&rest[..at]).ok()?.parse().ok()?;
        let text = rest.get(at + 1..).unwrap_or(&[]);
        match letter {
            b'd' => return Some((i, text.to_vec())),
            b'x' => self.big = Some((i, text.to_vec())),
            _ => {
                let (_, whole) = self.big.as_mut().filter(|(open, _)| *open == i)?;
                whole.extend_from_slice(text);
            }
        }
        if self.big.as_ref()?.1.len() >= BIG_INFO_STRING {
            log::warn!("configstring {i}: chunked update past {BIG_INFO_STRING} bytes");
            self.big = None;
        }
        if letter == b'z' {
            self.big.take()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pieces_of_a_configstring_join() {
        let mut j = ConfigstringJoin::default();
        assert_eq!(j.feed(b"d 9 a  b"), Some((9, b"a  b".to_vec())));
        assert_eq!(j.feed(b"d 9 "), Some((9, Vec::new())));
        assert_eq!(j.feed(b"d 9"), Some((9, Vec::new())));
        assert_eq!(j.feed(b"v 9 a"), None);
        assert_eq!(j.feed(b"d"), None);
        assert_eq!(j.feed(b"x 1 a "), None);
        assert_eq!(j.feed(b"d 9 c"), Some((9, b"c".to_vec())), "beside a join");
        assert_eq!(j.feed(b"y 1  \xe9"), None);
        assert_eq!(j.feed(b"z 1 d"), Some((1, b"a  \xe9d".to_vec())));
        assert_eq!(j.feed(b"z 1 d"), None, "nothing open");
    }

    #[test]
    fn a_piece_of_no_open_join_is_dropped() {
        let mut j = ConfigstringJoin::default();
        assert_eq!(j.feed(b"y 1 a"), None);
        assert_eq!(j.feed(b"z 1 b"), None);
        j.feed(b"x 1 a");
        assert_eq!(j.feed(b"z 2 b"), None, "another slot's");
        assert_eq!(j.feed(b"z 1 c"), Some((1, b"ac".to_vec())));
    }

    /// Retail's buffer is 8192 bytes; a run of `y` past it is dropped.
    #[test]
    fn a_join_is_bounded() {
        let mut j = ConfigstringJoin::default();
        let piece = format!("y 1 {}", "a".repeat(999));
        j.feed(b"x 1 a");
        for _ in 0..100 {
            assert_eq!(j.feed(piece.as_bytes()), None);
            let held = j.big.as_ref().map_or(0, |(_, s)| s.len());
            assert!(held < BIG_INFO_STRING, "{held}");
        }
        assert_eq!(j.feed(b"z 1 b"), None);
    }
}
