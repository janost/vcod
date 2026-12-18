//! `bot_match`'s S&D round measures read the round through this: the
//! script's side of it, as each server type's `test_sd_state` reads it.

use super::{BombView, SiteView, inside_site};

/// One `sd` frame as the script holds it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SdProbe {
    /// `game["attackers"]`: `TEAM_AXIS`, `TEAM_ALLIES`, else 0.
    pub attackers: i32,
    /// The planted bomb's origin and aim point ([`BombView`]).
    pub bomb: Option<([f32; 3], [f32; 3])>,
    /// The playing slots `linkTo` holds at a plant (inside a standing
    /// site) or a defuse (a bomb down), in slot order.
    pub held: Vec<usize>,
    /// The standing sites' stands ([`SiteView::stand`]), A before B;
    /// empty once a bomb is down.
    pub sites: Vec<[f32; 3]>,
    /// Frags the standing retakes let go this round
    /// (`BotDriver::test_retake_frags`); 0 once the bomb is gone.
    pub retake_frags: u32,
    /// The same retakes' throwers dealt a frag, those whose throw of it
    /// started, and those that dropped it away from their gather.
    pub retake_dealt: u32,
    pub retake_started: u32,
    pub retake_dropped: u32,
    /// Of those dealt a frag and never started: died, dropped, the go with
    /// the point in reach, the go with it out of reach, the latest go
    /// under 4 s; then what held each most (`FragBlock::ALL` order: other,
    /// objective, away, fight, range, busy, rest, lob, starts; then no
    /// point, then off its gather after arriving).
    pub retake_why: [u32; 16],
    /// What brought the standing retake's go (`Retake::go_by`: 1 no
    /// gather, the side going at once, 2 all arrived, 3 the cap, 4 the
    /// latest go; 0 none yet; `bot_match`'s `once`, `all`, `capped`,
    /// `late` and `none`), and
    /// the ms from its first arrival at a gather to the go.
    pub retake_go: u8,
    pub retake_wait: Option<i32>,
    /// With a bomb down, whether the attackers' deal round it found a
    /// bomb-line post (`posts::bomb_line`): `None` until that deal runs
    /// (`Bot::plant_watch` off, or no guard dealt yet).
    pub bomb_line: Option<bool>,
}

impl SdProbe {
    /// The probe off the S&D objectives and the playing slots `linkTo`
    /// holds, with their feet.
    pub(crate) fn read(
        attackers: i32,
        sites: &[SiteView],
        bomb: Option<BombView>,
        linked: impl IntoIterator<Item = (usize, [f32; 3])>,
    ) -> SdProbe {
        let mut held: Vec<usize> = (linked.into_iter())
            .filter(|(_, at)| bomb.is_some() || sites.iter().any(|s| inside_site(*at, s)))
            .map(|(s, _)| s)
            .collect();
        held.sort_unstable();
        SdProbe {
            attackers,
            bomb: bomb.map(|b| (b.origin, b.aim)),
            held,
            sites: sites.iter().map(|s| s.stand).collect(),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_is_a_planter_inside_a_site_or_anyone_with_a_bomb_down() {
        let site = SiteView {
            mins: [0.0, 0.0, 0.0],
            maxs: [200.0, 200.0, 100.0],
            stand: [100.0, 100.0, 0.0],
        };
        let linked = [(3, [100.0, 100.0, 0.0]), (1, [900.0, 0.0, 0.0])];
        let p = SdProbe::read(1, &[site], None, linked);
        assert_eq!((p.held, p.sites), (vec![3], vec![site.stand]));
        let bomb = BombView {
            origin: [900.0, 0.0, 0.0],
            aim: [900.0, 0.0, 8.0],
        };
        let p = SdProbe::read(1, &[], Some(bomb), linked);
        assert_eq!(p.held, vec![1, 3]);
        assert_eq!(p.bomb, Some((bomb.origin, bomb.aim)));
    }
}

/// A side's retake of the bomb down (`driver::retake`), for the tests.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RetakeProbe {
    /// The game's clock at the plant the retake was fixed at, ms.
    pub at: i32,
    /// The defuser's slot while one lives.
    pub defuser: Option<usize>,
    /// Way 1's and way 2's nodes, and each way's gather node.
    pub ways: Vec<[f32; 3]>,
    pub gathers: Vec<Option<[f32; 3]>>,
    /// Each retaker's slot and way, in slot order, and the ones already in.
    pub retakers: Vec<(usize, usize)>,
    pub inside: Vec<usize>,
    /// The first arrival at a gather and the side's go, ms.
    pub first_in: Option<i32>,
    pub go: Option<i32>,
    /// The defuser's own go to the bomb came.
    pub defusing: bool,
}
