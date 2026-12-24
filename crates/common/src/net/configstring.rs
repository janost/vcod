//! A configstring's server commands, one form in every game: `d <index>
//! <text>`, or a long text in pieces, `x` the first, `y` any between and
//! `z` the last (CoDMP.exe 0x4014e0, CoDUOMP.exe 0x401630,
//! cod2-protocol.md 3.4, cod4-handshake.md 5).

use super::codec::BIG_INFO_STRING;

/// The longest `d` and each piece's length, CoD1 and CoD2 (1.1 0x8089bf0,
/// UO 0x8090da8, CoD2 0x8092780).
pub const PIECE: usize = 999;

/// [`PIECE`] in CoD4: what a 1023-byte command holds past `d <index> `
/// (cod4_lnxded 0x8173f62..0x8173f6c).
pub fn piece_cod4(index: usize) -> usize {
    1020 - index.to_string().len()
}

/// `SV_SetConfigstring`'s server commands for `index` set to `text`, in
/// pieces of `piece` bytes when it is longer.
pub fn configstring_commands(index: usize, text: &str, piece: usize) -> Vec<String> {
    // A configstring holds one char per gamestate byte (`write_big_string`).
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= piece {
        return vec![format!("d {index} {text}")];
    }
    let last = chars.len().div_ceil(piece) - 1;
    chars
        .chunks(piece)
        .enumerate()
        .map(|(i, part)| {
            let letter = match i {
                0 => 'x',
                _ if i == last => 'z',
                _ => 'y',
            };
            format!("{letter} {index} {}", part.iter().collect::<String>())
        })
        .collect()
}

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

    /// CoD4's commands fill the 1023 bytes a 1.7 client keeps, whatever
    /// the index; a text of just that room still goes as `d`.
    #[test]
    fn a_cod4_piece_fills_the_command() {
        for (index, piece) in [(1, 1019), (36, 1018), (2258, 1016)] {
            assert_eq!(piece_cod4(index), piece);
            let at = |n: usize| configstring_commands(index, &"a".repeat(n), piece_cod4(index));
            assert_eq!(at(piece).len(), 1);
            assert_eq!(at(piece)[0].len(), 1023);
            let two = at(piece + 1);
            assert_eq!((two.len(), two[0].len()), (2, 1023));
            assert_eq!(two[1], format!("z {index} a"));
        }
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
