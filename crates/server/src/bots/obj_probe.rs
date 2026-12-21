//! `bot_match`'s respawn-mode measures read the objectives through this:
//! the script's side of them, as each server type's `test_obj_state`
//! reads it.

use crate::game::cod4::bot_feed::Cod4Objectives;
use crate::game::script::{TEAM_ALLIES, TEAM_AXIS, UoObjectives};

/// One frame of `dom`, `hq`, `koth`, `ctf`, `bas` or `sab` as the script
/// holds it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ObjProbe {
    /// `dom` flags and the `hq`/`koth` radio up: each live zone's owner
    /// (`TEAM_AXIS`, `TEAM_ALLIES`, 0).
    pub zones: Vec<i32>,
    /// `ctf`, indexed axis 0, allies 1: the slot carrying that team's
    /// flag, and whether it is home.
    pub flags: [(Option<usize>, bool); 2],
    /// `bas`: each base's team, breached, killed, and a charge on it (from
    /// the plant to the kill), in `level.bases` order.
    pub bases: Vec<(i32, bool, bool, bool)>,
    /// `bas`: where each base's charge goes, in `bases` order.
    pub rooms: Vec<[f32; 3]>,
    /// The bots playing a taker's part last tick (`BotView::take_part`).
    pub takers: Vec<usize>,
}

impl ObjProbe {
    /// United Offensive's and CoD2's `ctf`, `dom` and `hq`. A `bas` probe
    /// takes its bases from `ScriptRuntime::test_bas_bases`, which keeps
    /// the killed ones [`UoObjectives::Bas`] leaves out.
    pub(crate) fn from_uo(o: &UoObjectives) -> ObjProbe {
        let mut p = ObjProbe::default();
        match o {
            UoObjectives::Ctf(flags) => {
                for f in flags {
                    let i = match f.team {
                        TEAM_AXIS => 0,
                        TEAM_ALLIES => 1,
                        _ => continue,
                    };
                    p.flags[i] = (f.carrier, f.home.is_some());
                }
            }
            UoObjectives::Dom(flags) => p.zones = flags.iter().map(|f| f.team).collect(),
            UoObjectives::Hq { radios, .. } => p.zones = radios.iter().map(|r| r.team).collect(),
            UoObjectives::Bas(_) => {}
        }
        p
    }

    /// CoD4's `dom` flags and the `koth` radio while up; `sab`'s bomb is
    /// read off [`Cod4Objectives::Bomb`] itself.
    pub(crate) fn from_cod4(o: &Cod4Objectives) -> ObjProbe {
        let zones = match o {
            Cod4Objectives::Zones(z) => z.iter().filter(|z| z.live).map(|z| z.team).collect(),
            Cod4Objectives::Bomb(_) => Vec::new(),
        };
        ObjProbe {
            zones,
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::cod4::bot_feed::Zone;
    use crate::game::script::CtfFlag;

    #[test]
    fn ctf_flags_index_by_their_team() {
        let b = ([0.0; 3], [1.0; 3]);
        let flag = |team, home: bool, carrier| CtfFlag {
            team,
            home: home.then_some(b),
            dropped: None,
            goal: b,
            carrier,
        };
        // `ctf.gsc`'s order: the allied flag, then the axis one.
        let o = UoObjectives::Ctf(vec![
            flag(TEAM_ALLIES, false, Some(4)),
            flag(TEAM_AXIS, true, None),
        ]);
        assert_eq!(
            ObjProbe::from_uo(&o).flags,
            [(None, true), (Some(4), false)]
        );
    }

    #[test]
    fn a_cod4_zone_counts_while_live() {
        let zone = |team, live| Zone {
            team,
            bounds: ([0.0; 3], [1.0; 3]),
            live,
            contested: false,
            claim: 0,
        };
        let o = Cod4Objectives::Zones(vec![zone(TEAM_AXIS, true), zone(TEAM_ALLIES, false)]);
        assert_eq!(ObjProbe::from_cod4(&o).zones, vec![TEAM_AXIS]);
    }
}
