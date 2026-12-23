//! United Offensive's objectives: `ctf`, `dom`, `hq` and `bas`.

use super::*;

/// The other side's standing base a tank's driver breaches with its gun
/// before any other part of `bas`: one it has a shot at, else the nearest,
/// driven to. `None` off a tank's gun or with none standing. The takers'
/// deal leaves the bot out on the same test.
pub(crate) fn tank_base<'a>(view: &BotView, b: &'a BasView) -> Option<&'a BasBaseView> {
    view.seat.filter(|s| s.sight.is_some())?;
    let standing = || b.bases.iter().filter(|x| !x.ours && !x.breached);
    standing().find(|x| x.shot.is_some()).or_else(|| {
        standing().min_by(|x, y| dist_sq(view.origin, x.at).total_cmp(&dist_sq(view.origin, y.at)))
    })
}

impl Bot {
    /// United Offensive's objective gametypes. Odd ranks keep their own
    /// side's objective and even ranks go for the other side's, so a lone
    /// bot attacks.
    pub(super) fn uo_target(&self, view: &BotView, uo: &UoView) -> Option<ObjTarget> {
        let rank = uo.rank();
        let defends = rank % 2 == 1;
        let guard = |at: [f32; 3]| ObjTarget::Guard {
            at,
            inner: 0.0,
            hold: GuardHold::Near,
        };
        // Held from the ways in.
        let far = |at: [f32; 3]| ObjTarget::Guard {
            at,
            inner: 0.0,
            hold: GuardHold::Far,
        };
        match uo {
            UoView::Ctf(c) => {
                let far = |at: [f32; 3]| ObjTarget::Guard {
                    at,
                    inner: 0.0,
                    hold: if self.ctf_near {
                        GuardHold::FarNear
                    } else {
                        GuardHold::Far
                    },
                };
                if c.carrying {
                    // The capture wants our flag home.
                    if c.ours.home.is_some() {
                        return Some(ObjTarget::Deliver(c.theirs.goal.stand));
                    }
                    if !self.ctf_carry {
                        return Some(ObjTarget::Occupy(c.theirs.goal));
                    }
                    // Our flag lying near: the carrier's touch returns it
                    // too. Else wait on a post near the goal, in cover
                    // from its ways in, while the rest bring it back.
                    if let Some(d) = c.ours.dropped
                        && (c.alone
                            || dist_sq(view.origin, d.stand) < CTF_RETURN_NEAR * CTF_RETURN_NEAR)
                    {
                        return Some(ObjTarget::Deliver(d.stand));
                    }
                    // Alone there is no rest: after their carrier where
                    // he was seen, else between his goal and ours, where
                    // a lone one hunting us comes.
                    if c.alone {
                        return Some(match c.hunt {
                            Some(at) => ObjTarget::Chase(at),
                            None if self.obj.ctf_back => ObjTarget::Sweep(c.theirs.goal.stand),
                            None => ObjTarget::Sweep(c.ours.goal.stand),
                        });
                    }
                    return Some(guard(c.theirs.goal.stand));
                }
                // Our flag lying out: a touch returns it, and their carrier
                // cannot score until it is home.
                if let Some(d) = c.ours.dropped
                    && (defends
                        || c.theirs.carried
                        || dist_sq(view.origin, d.stand) < CTF_RETURN_NEAR * CTF_RETURN_NEAR)
                {
                    return Some(ObjTarget::Deliver(d.stand));
                }
                // After the enemy carrying our flag, where a teammate last
                // saw him.
                if let Some(at) = c.hunt {
                    return Some(ObjTarget::Chase(at));
                }
                // Ahead of our carrier or at his side ([`Bot::ctf_escort`]).
                if let Some(at) = c.lead {
                    return Some(ObjTarget::Escort(at));
                }
                // On the carrier's way out ([`Bot::ctf_watch`]).
                if let Some(p) = c.watch {
                    return Some(ObjTarget::Guard {
                        at: p.at,
                        inner: 0.0,
                        hold: GuardHold::Watch,
                    });
                }
                if defends {
                    return Some(match c.ours.home {
                        Some(h) => far(h.stand),
                        // Carried off: hold the goal their carrier needs.
                        None => ObjTarget::Guard {
                            at: c.ours.goal.stand,
                            inner: 0.0,
                            hold: GuardHold::Near,
                        },
                    });
                }
                if let Some(at) = c.theirs.home.or(c.theirs.dropped) {
                    return Some(ObjTarget::Deliver(at.stand));
                }
                c.escort.map(ObjTarget::Escort)
            }
            UoView::Dom(d) => {
                if let Some(at) = self.obj.sweep {
                    return Some(ObjTarget::Sweep(at));
                }
                let open: Vec<usize> = (0..d.flags.len()).filter(|i| !d.flags[*i].ours).collect();
                if open.is_empty() {
                    let n = d.flags.len();
                    return (n > 0).then(|| far(d.flags[rank % n].site.stand));
                }
                // The takers' deal: a post round `koth`'s radio or a `dom`
                // flag, or the open flag this bot takes.
                match view.take_part {
                    Some(TakePart::Post(at)) => return Some(far(at)),
                    Some(TakePart::Taker(i)) if open.contains(&i) => {
                        return Some(ObjTarget::Occupy(d.flags[i].site));
                    }
                    _ => {}
                }
                let pick = self
                    .obj
                    .zone
                    .filter(|z| open.contains(z))
                    .unwrap_or_else(|| self.dom_pick(view, d, &open, rank));
                Some(ObjTarget::Occupy(d.flags[pick].site))
            }
            UoView::Hq(h) => match (h.radio, view.take_part) {
                (Some(r), _) if r.ours => Some(far(r.at)),
                // A post the takers' deal gave; a taker takes the radio.
                (Some(_), Some(TakePart::Post(at))) => Some(far(at)),
                (Some(r), _) => Some(ObjTarget::Radio {
                    at: r.at,
                    radius: r.radius,
                    height: r.height,
                    stand: r.stand,
                }),
                (None, _) => h.next.map(guard),
            },
            UoView::Bas(b) => {
                let side = |ours: bool| -> Vec<&BasBaseView> {
                    b.bases.iter().filter(|x| x.ours == ours).collect()
                };
                let (mine, theirs) = (side(true), side(false));
                if let Some(t) = tank_base(view, b) {
                    return Some(ObjTarget::Breach {
                        base: t.at,
                        stand: None,
                        aim: t.shot,
                    });
                }
                // A charge on one of ours: every defender goes for it, and
                // an attacker near it. One that does not shoot only from
                // near: the planter cannot stop it, and a side's defuser
                // back from across the map in time for every plant left
                // two lone bases standing for good (seeds 17 and 19).
                // Not one that goes off before a defuse could finish, nor
                // one whose hold under way cannot: the defuser held use
                // inside the blast to the end (seed 5). A second to settle
                // the view on the trigger.
                let fits = |x: &BasBaseView, c: BombView| {
                    let need = if self.obj.held > 0 {
                        BAS_DEFUSE_TICKS.saturating_sub(self.obj.held) as f32 / 20.0
                    } else {
                        let trip = dist_sq(view.origin, c.origin).sqrt() / BAS_RUN_SPEED;
                        BAS_DEFUSE_TICKS as f32 / 20.0 + trip + 1.0
                    };
                    x.blows_in.is_none_or(|s| s > need)
                };
                // Under the takers' deal, a plant under way at a bare base
                // of theirs goes on when the deal turns to a defuse: the
                // dealt planter's rank may pick another base. Without the
                // deal a planter's rank picks the one it plants. A
                // launcher's tap holds 1 at most.
                if self.deals_bas()
                    && self.obj.held > 1
                    && let Some(c) = (theirs.iter())
                        .filter(|x| x.breached && !x.planted)
                        .filter_map(|x| x.charge)
                        .find(|c| dist_sq(view.origin, c.origin) < BAS_HOLD * BAS_HOLD)
                {
                    return Some(ObjTarget::Defuse {
                        bomb: c,
                        reach: self.press_reach(BAS_REACH),
                        ticks: BAS_PLANT_TICKS,
                    });
                }
                // The takers' deal ([`Bot::deals_bas`]) at a charge of ours:
                // its taker defuses it as any defuser would, and a post
                // holds its room once past the dry fetch.
                let part = view.take_part;
                if let Some(TakePart::Taker(i)) = part
                    && let Some(x) = b.bases.get(i).filter(|x| x.ours && x.planted)
                    && let Some(c) = x.charge.filter(|c| fits(x, *c))
                {
                    return Some(ObjTarget::Defuse {
                        bomb: c,
                        reach: self.press_reach(BAS_REACH),
                        ticks: BAS_DEFUSE_TICKS,
                    });
                }
                let defuse_post = match part {
                    Some(TakePart::Post(at)) => (mine.iter())
                        .any(|x| x.planted && x.charge.is_some_and(|c| c.origin == at))
                        .then_some(at),
                    _ => None,
                };
                let ticking = mine
                    .iter()
                    .filter(|x| x.planted)
                    .find_map(|x| x.charge.filter(|c| fits(x, *c)));
                if let Some(c) = ticking
                    && defuse_post.is_none()
                    && ((defends && self.shoot)
                        || theirs.is_empty()
                        || dist_sq(view.origin, c.origin) < BAS_DEFUSE_NEAR * BAS_DEFUSE_NEAR)
                {
                    return Some(ObjTarget::Defuse {
                        bomb: c,
                        reach: self.press_reach(BAS_REACH),
                        ticks: BAS_DEFUSE_TICKS,
                    });
                }
                // Nothing left to fire: the nearest weapon lying within
                // `DRY_FETCH`, before the `kill` (`DRY_TICKS`). A planter
                // that ran dry in its charge's room killed itself, and the
                // charge was defused (seeds 1 and 7).
                // With a rocket left, a gun only, and from nearer.
                let dry = Self::dry(view);
                let reach = if dry { DRY_FETCH } else { ARMS_FETCH };
                if (dry || self.unarmed(view))
                    && let Some(&w) =
                        b.guns
                            .iter()
                            .chain(b.launchers.iter().filter(|l| {
                                dry && b.bases.iter().all(|x| {
                                    x.breached || dist_sq(**l, x.at) > BAS_BUNKER * BAS_BUNKER
                                })
                            }))
                            .filter(|l| dist_sq(view.origin, **l) < reach * reach)
                            .filter(|l| !self.shunned.iter().any(|s| arrived(s.0, **l)))
                            .min_by(|x, y| {
                                dist_sq(view.origin, **x).total_cmp(&dist_sq(view.origin, **y))
                            })
                {
                    return Some(ObjTarget::Pickup {
                        aim: w,
                        from: w,
                        reach: self.press_reach(PICKUP_REACH),
                    });
                }
                if let Some(at) = defuse_post {
                    return Some(guard(at));
                }
                // A defender that shoots keeps its side's bases: the charge
                // room of a breached one, the one way a plant comes, else
                // the one under fire, else one by rank. Sent to attack while
                // none was breached, both sides shelled each other's empty
                // bases from opposite ends of the map and seldom met. One that does not shoot stops
                // no plant there, and defused each charge the moment it was
                // down for good: it attacks too, and defuses what it passes
                // near.
                let open: Vec<&&BasBaseView> = mine.iter().filter(|x| x.breached).collect();
                // A charge of ours ticking: a defender that shoots joins
                // its planter in holding its room. One on one, the
                // defender in the room won most fights and defused. So does
                // one whose side has breached the other side's last base,
                // charged or not: it came from its own base after the
                // planter had died and the charge was defused (seed 23).
                let backing = theirs
                    .iter()
                    .find(|x| x.planted && x.charge.is_some())
                    .or_else(|| theirs.first().filter(|x| theirs.len() == 1 && x.breached))
                    .filter(|_| self.shoot);
                if theirs.is_empty()
                    || (defends && self.shoot && !mine.is_empty() && backing.is_none())
                {
                    if !open.is_empty() {
                        let x = open[(rank / 2) % open.len()];
                        return Some(guard(x.charge.map_or(x.at, |c| c.origin)));
                    }
                    let hit: Vec<&&BasBaseView> = mine.iter().filter(|x| x.hit).collect();
                    let keep = if hit.is_empty() {
                        mine.iter().collect()
                    } else {
                        hit
                    };
                    return (!keep.is_empty()).then(|| guard(keep[(rank / 2) % keep.len()].at));
                }
                // Without shooting, a side's two bots split over the other
                // side's bases: on one, its lone defender ran back and
                // defused every plant (seed 7's 67 defuses).
                let pick = if self.shoot { rank / 2 } else { rank };
                let t = match backing {
                    Some(x) if defends => x,
                    _ => theirs[(pick + self.deaths as usize) % theirs.len()],
                };
                // The deal at a bare base of theirs: its taker plants it. A
                // post holds its room, unless the pick is a charge of ours
                // (its room, then out of the blast) or a rocket breaches a
                // standing one.
                match part {
                    Some(TakePart::Taker(i)) => {
                        if let Some(x) =
                            (b.bases.get(i)).filter(|x| !x.ours && x.breached && !x.planted)
                            && let Some(c) = x.charge
                        {
                            return Some(ObjTarget::Defuse {
                                bomb: c,
                                reach: self.press_reach(BAS_REACH),
                                ticks: BAS_PLANT_TICKS,
                            });
                        }
                    }
                    Some(TakePart::Post(at))
                        if !(t.planted && t.charge.is_some())
                            && (t.breached || view.rocket.is_none())
                            && theirs.iter().any(|x| {
                                x.breached && !x.planted && x.charge.is_some_and(|c| c.origin == at)
                            }) =>
                    {
                        return Some(guard(at));
                    }
                    _ => {}
                }
                Some(match t.charge {
                    // Our charge: hold its room against the defuse, then
                    // clear the blast before it goes.
                    Some(c) if t.planted => ObjTarget::Guard {
                        hold: GuardHold::Near,
                        at: c.origin,
                        inner: if t.blows_in.is_some_and(|s| s > BAS_CLEAR_S) {
                            0.0
                        } else {
                            BAS_BLAST
                        },
                    },
                    Some(c) if t.breached => ObjTarget::Defuse {
                        bomb: c,
                        reach: self.press_reach(BAS_REACH),
                        ticks: BAS_PLANT_TICKS,
                    },
                    _ if t.breached => guard(t.at),
                    // Standing: rockets breach it from a stand.
                    _ if view.rocket.is_some() => ObjTarget::Breach {
                        base: t.at,
                        stand: self.breach_stand(&mine, t),
                        aim: t.shot,
                    },
                    // Without one, a launcher lying about first: the one
                    // the walk to the stand bends least for, not the
                    // nearest, often by the bot's own bases. Those in a standing base,
                    // ours or theirs, lie behind its walls.
                    _ => {
                        let to = self.breach_stand(&mine, t).unwrap_or(t.at);
                        let way =
                            |l: [f32; 3]| dist_sq(view.origin, l).sqrt() + dist_sq(l, to).sqrt();
                        match b
                            .launchers
                            .iter()
                            .filter(|l| {
                                b.bases.iter().all(|x| {
                                    x.breached || dist_sq(**l, x.at) > BAS_BUNKER * BAS_BUNKER
                                })
                            })
                            .filter(|l| !self.shunned.iter().any(|s| arrived(s.0, **l)))
                            .min_by(|x, y| way(**x).total_cmp(&way(**y)))
                        {
                            Some(&l) => ObjTarget::Pickup {
                                aim: l,
                                from: l,
                                reach: self.press_reach(PICKUP_REACH),
                            },
                            None => guard(t.at),
                        }
                    }
                })
            }
        }
    }

    /// The breach stand a bot with a rocket walks to: the stands nearest
    /// its own side's nearest base first, one given up on (`pick`) for the
    /// next.
    fn breach_stand(&self, mine: &[&BasBaseView], t: &BasBaseView) -> Option<[f32; 3]> {
        let home = mine
            .iter()
            .map(|m| m.at)
            .min_by(|a, b| dist_sq(*a, t.at).total_cmp(&dist_sq(*b, t.at)))
            .unwrap_or(t.at);
        let mut stands = t.stands.clone();
        stands.sort_by(|a, b| dist_sq(*a, home).total_cmp(&dist_sq(*b, home)));
        (!stands.is_empty()).then(|| stands[self.obj.pick as usize % stands.len()])
    }

    /// The domination flag a bot sets out for: among those its team does
    /// not hold, nearest first, dealt out by rank.
    fn dom_pick(&self, view: &BotView, d: &DomView, open: &[usize], rank: usize) -> usize {
        let mut by_dist = open.to_vec();
        by_dist.sort_by(|a, b| {
            let da = dist_sq(view.origin, d.flags[*a].site.stand);
            let db = dist_sq(view.origin, d.flags[*b].site.stand);
            da.total_cmp(&db).then(a.cmp(b))
        });
        by_dist[rank % by_dist.len()]
    }
}
