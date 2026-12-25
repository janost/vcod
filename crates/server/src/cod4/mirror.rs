//! The dvar mirror's writes: `SV_SetConfigValueForKey` (0x81741c8) once
//! per mirrored dvar in the walk's order (cod4-handshake.md 2.1.1).

use vcod_cod4::net::constant_cs::CONSTANT_CONFIGSTRINGS;
use vcod_cod4::net::wire::PROTOCOL_17;

/// The slot of the first `constantConfigStrings` row holding `s`, compared
/// exactly below 821 and case-blind from it (0x81851aa).
fn constant_slot(s: &str) -> Option<usize> {
    CONSTANT_CONFIGSTRINGS
        .iter()
        .find(|&&(slot, c)| {
            if slot > 820 {
                c.eq_ignore_ascii_case(s)
            } else {
                c == s
            }
        })
        .map(|&(slot, _)| slot as usize)
}

/// The configstring writes that put each `(name, value)` of `dvars` into the block over
/// `cs`: the slot of that name (case exact), else the first empty one, name first, the
/// value 128 past it, or past `s` for the text of a constant configstring `s`.
pub(super) fn writes<'a>(
    dvars: impl Iterator<Item = (&'a str, &'a str)>,
    cs: &[String],
) -> Result<Vec<(usize, String)>, &'static str> {
    let (first, last) = PROTOCOL_17.cs.cvar_names;
    let count = last + 1 - first;
    let mut cs = cs.to_vec();
    let mut out = Vec::new();
    let mut write = |cs: &mut Vec<String>, i: usize, s: &str| -> Result<(), &'static str> {
        *cs.get_mut(i).ok_or("SV_SetConfigstring: bad index")? = s.to_string();
        out.push((i, s.to_string()));
        Ok(())
    };
    for (name, value) in dvars {
        let n = match constant_slot(value) {
            Some(s) => {
                if (first..first + count).contains(&s) {
                    write(&mut cs, first + s, name)?;
                }
                s
            }
            None => {
                let n = (0..count)
                    .find(|&n| {
                        let s = &cs[first + n];
                        s.is_empty() || s == name
                    })
                    .ok_or("SV_SetConfigValueForKey: overflow")?;
                if cs[first + n].is_empty() {
                    write(&mut cs, first + n, name)?;
                }
                n
            }
        };
        if n == count {
            return Err("SV_SetConfigValueForKey: overflow");
        }
        write(&mut cs, first + count + n, value)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(names: &[(&str, &str)]) -> Vec<String> {
        let mut cs = vec![String::new(); 2442];
        for (n, (name, value)) in names.iter().enumerate() {
            cs[20 + n] = name.to_string();
            cs[148 + n] = value.to_string();
        }
        cs
    }

    /// `serverinfo-1.7.txt`, `ma` then `m7`: it sorts first.
    #[test]
    fn a_new_dvar_takes_the_first_empty_slot() {
        let cs = block(&[("friction", "5.5"), ("zz_probe_mirror", "6")]);
        let got = writes(
            [
                ("aa_probe_mirror", "7"),
                ("friction", "5.5"),
                ("zz_probe_mirror", "7"),
            ]
            .into_iter(),
            &cs,
        )
        .unwrap();
        let want = [
            (22, "aa_probe_mirror"),
            (150, "7"),
            (148, "5.5"),
            (149, "7"),
        ];
        assert_eq!(got, want.map(|(i, s)| (i, s.to_string())));
    }

    /// `serverinfo-1.7.txt`, `mf`, `mn`, `m8`: one naming a mirror slot puts the name 20
    /// past that slot, and the dvar there moves to the first empty slot.
    #[test]
    fn a_constant_value_writes_past_its_slot() {
        let mut names = vec![("x", "0"); 37];
        names.push(("inertiaMax", "50"));
        let cs = block(&names);
        let got = writes(
            [
                ("aa_probe_flash", "flashbang"),
                ("aa_probe_name", "friction"),
                ("inertiaMax", "50"),
            ]
            .into_iter(),
            &cs,
        )
        .unwrap();
        let want = [
            (2118, "flashbang"),
            (57, "aa_probe_name"),
            (185, "friction"),
            (58, "inertiaMax"),
            (186, "50"),
        ];
        assert_eq!(got, want.map(|(i, s)| (i, s.to_string())));
    }
}
