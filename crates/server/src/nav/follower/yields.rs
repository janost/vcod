//! Giving way: to a climber, a bot abreast or head on, a body, a press.

use super::*;

/// How near a mantle's landing another body stands, flat, for the climb
/// to end in him ([`Follower::mantle_held`]): two half-widths and a margin.
const MANTLE_HELD_REACH: f32 = 2.0 * vcod_common::pmove::HALF_WIDTH + 2.0;
/// How near the landing, flat, a body under it gives the climb up.
const MANTLE_HELD_NEAR: f32 = 96.0;
/// A body this slow on the landing stands still on it.
const MANTLE_HELD_STILL: f32 = 10.0;
/// How far the push off another body carries (`game::stuck::stuck_in_client`): a run's 190 units/s
/// over the 300 ms it lasts.
const PUSHED: f32 = 57.0;

/// Whether a push takes a body standing at `p` over a drop that hurts.
fn pushed_off(world: &CollisionWorld, p: Vec3) -> bool {
    (0..8).any(|i| {
        let (s, c) = (i as f32 * 45.0).to_radians().sin_cos();
        let dir = Vec3::new(c, s, 0.0);
        drop_ahead(world, p, dir, PUSHED, &mut Creases::default()) == Some(f32::INFINITY)
    })
}

impl Follower {
    /// Whether the body's mantle edge, before the climb runs, ends in another standing still there
    /// (`others`, off the rungs: origin, velocity): the caller plans round it ([`Self::stuck`]).
    /// With `jumps` a jump up too, where the push apart takes him over a drop that hurts.
    pub fn mantle_held(
        &self,
        g: &NavGraph,
        jumps: Option<&CollisionWorld>,
        at: Vec3,
        others: &[(Vec3, Vec3)],
    ) -> bool {
        use vcod_common::pmove::STEPSIZE;
        let Some((_, top)) = self.edge_under_way() else {
            return false;
        };
        let jumps = jumps.filter(|_| self.jumping(g) && !self.jump_spent());
        if !self.mantling(g) && jumps.is_none() {
            return false;
        }
        let land = self.mantle_land(g).unwrap_or(g.nodes[top as usize]);
        !self.climbing
            && land.z - at.z > STEPSIZE
            && (land - at).truncate().length() < MANTLE_HELD_NEAR
            && others.iter().any(|&(o, v)| {
                v.length() < MANTLE_HELD_STILL
                    && (o - land).truncate().length() < MANTLE_HELD_REACH
                    && (o.z - land.z).abs() < STEPSIZE
                    && jumps.is_none_or(|w| pushed_off(w, o))
            })
    }

    /// Where to wait aside while another player on the rungs of the ladder the path takes next is
    /// about to step off at the bot's end or hangs there: two meeting head-on pin each other.
    /// `climbers` are the others on a ladder, as (origin, velocity); `off_rungs` those off one.
    pub fn ladder_yield(
        &mut self,
        g: &NavGraph,
        at: Vec3,
        body: Footing,
        climbers: &[(Vec3, Vec3)],
        off_rungs: &[(Vec3, Vec3)],
    ) -> Option<Vec3> {
        self.yield_rest = self.yield_rest.saturating_sub(1);
        let spot = self.yield_spot(g, at, body, climbers, off_rungs);
        if let Some((p, moving, under_way)) = spot
            && self.yield_ticks < YIELD_TICKS
            && self.yield_hung < YIELD_HUNG
        {
            // Passed already: the end is the waypoint again once the wait is over. Straight for the
            // foot from the spot aside, a body backs down off the rim and misses the rungs.
            if under_way {
                self.next -= 1;
            }
            self.yield_ticks += 1;
            self.yield_hung += u32::from(!moving);
            return Some(p);
        }
        if self.yield_ticks > 0 {
            if spot.is_some() {
                self.yield_rest = YIELD_REST;
            }
            self.yield_ticks = 0;
            self.yield_hung = 0;
            // The way back to the waypoint is progress afresh.
            self.best = f32::INFINITY;
            self.idle = 0;
        }
        None
    }

    /// Whether the body, climbing, lets a climber abreast of it go first, still climbing and
    /// higher, or level and first in (y, x): a hatch can let only one through. It climbs down until
    /// the other is off the rungs. `climbers` as in [`Self::ladder_yield`].
    pub fn abreast_yield(
        &self,
        g: &NavGraph,
        at: Vec3,
        body: Footing,
        climbers: &[(Vec3, Vec3)],
    ) -> bool {
        use vcod_common::pmove::HALF_WIDTH;
        if !body.on_ladder || !self.climbing(g) {
            return false;
        }
        climbers.iter().any(|&(c, v)| {
            let dz = c.z - at.z;
            v.z > 1.0
                && (c - at).truncate().length() < 2.0 * HALF_WIDTH + 2.0
                && dz.abs() < ABREAST_HEIGHT
                && (dz > 1.0 || (dz.abs() <= 1.0 && (c.y, c.x) < (at.y, at.x)))
        })
    }

    /// On the rungs backing down with a climber coming up under the body: the head to climb back
    /// to, where the bot waits aside ([`Self::ladder_yield`]). A body that backs down onto a
    /// climber's head slides off it and falls. `climbers` as in [`Self::ladder_yield`].
    pub fn head_on_yield(
        &self,
        g: &NavGraph,
        at: Vec3,
        body: Footing,
        climbers: &[(Vec3, Vec3)],
    ) -> Option<Vec3> {
        use vcod_common::pmove::{HALF_WIDTH, JUMP_HEIGHT};
        if !body.on_ladder {
            return None;
        }
        let i = self.next.checked_sub(1)?;
        let (head, foot) = (
            g.nodes[*self.path.get(i)? as usize],
            g.nodes[*self.path.get(self.next)? as usize],
        );
        if foot.z > head.z - self.deadly_fall().max(JUMP_HEIGHT) {
            return None;
        }
        // A climber holding still under the body counts too: it holds for
        // this body to climb back ([`Self::under_hold`]).
        climbers
            .iter()
            .any(|&(c, v)| {
                (v.z > 1.0 || v.length() < 1.0)
                    && c.z < at.z
                    && at.z - c.z < HEAD_ON
                    && (c - at).truncate().length() < 2.0 * HALF_WIDTH + 2.0
            })
            .then_some(head)
    }

    /// Whether a climber holds still under a body (`others`: every player) over it on the rungs
    /// that is not rising, at most [`RISING_TICKS`]: the two would be pushed apart
    /// (`game::stuck::stuck_in_client`). Not under one on the head's floor, waiting for this climb.
    pub fn under_hold(
        &mut self,
        g: &NavGraph,
        at: Vec3,
        body: Footing,
        others: &[(Vec3, Vec3)],
    ) -> bool {
        use vcod_common::pmove::HALF_WIDTH;
        let head = self.path.get(self.next).map(|&n| g.nodes[n as usize]);
        let over = body.on_ladder
            && self.climbing(g)
            && others.iter().any(|&(c, v)| {
                let dz = c.z - at.z;
                let on_head = head.is_some_and(|h| c.z > h.z - 1.0 && v.z.abs() < 1.0);
                v.z < 1.0
                    && !on_head
                    && dz > 1.0
                    && dz < HEAD_ON
                    && (c - at).truncate().length() < 2.0 * HALF_WIDTH + 2.0
            });
        if !over || self.under_ticks >= RISING_TICKS {
            if !over {
                self.under_ticks = 0;
            }
            return false;
        }
        self.under_ticks += 1;
        true
    }

    /// Where to stand while a step toward `waypoint` would meet a climber rising under the body:
    /// overlapping boxes are thrown apart (cod11-player-clip.md 6). At most [`RISING_TICKS`]; not
    /// toward a waypoint more than a jump down, [`Self::ladder_yield`]'s.
    pub fn rising_hold(
        &mut self,
        at: Vec3,
        waypoint: Vec3,
        body: Footing,
        climbers: &[(Vec3, Vec3)],
    ) -> Option<Vec3> {
        use vcod_common::pmove::HEIGHT_STAND;
        let toward = (waypoint - at).truncate().normalize_or_zero();
        let step = at.truncate() + toward * ARRIVE;
        let rising = body.on_ground
            && !body.on_ladder
            && waypoint.z > at.z - vcod_common::pmove::JUMP_HEIGHT
            && climbers.iter().any(|&(c, v)| {
                let (now, next) = (
                    c.truncate().distance(at.truncate()),
                    c.truncate().distance(step),
                );
                v.z > 1.0
                    && c.z < at.z
                    && c.z + HEIGHT_STAND > at.z - RISING_BELOW
                    && next < RISING_REACH
                    && next < now
            });
        if !rising || self.rising_ticks >= RISING_TICKS {
            if !rising {
                self.rising_ticks = 0;
            }
            return None;
        }
        self.rising_ticks += 1;
        Some(at)
    }

    /// Plans round a body (`others`, off the rungs) that held this one up for [`BODY_TICKS`];
    /// returns whether the plan was dropped. Its nodes are kept off for [`SHUN_TICKS`], or until it
    /// has left the spot and the way and no one's plan keeps off this body's spot (`rounding`).
    pub fn bodies_in_way(
        &mut self,
        g: &NavGraph,
        at: Vec3,
        body: Footing,
        others: &[(Vec3, Vec3)],
        rounding: &[Vec3],
    ) -> bool {
        use vcod_common::pmove::{HALF_WIDTH, STEPSIZE};
        let near = |o: Vec3, s: Vec3| {
            (o - s).truncate().length() < 2.0 * HALF_WIDTH && (o.z - s.z).abs() < STEPSIZE
        };
        let gone = |s: &Vec3| !others.iter().any(|o| near(o.0, *s));
        if self.aside.is_none()
            && !self.shunned.is_empty()
            && self.shunned.iter().all(gone)
            && !rounding.iter().any(|&r| near(r, self.shun_from))
            && !self.held_way_taken(g, others)
        {
            self.shun = Arc::default();
            self.shun_through = false;
            self.shunned.clear();
            self.body_ticks = 0;
            if at.distance(self.shun_from) > LET_GO_REACH {
                return false;
            }
            self.path.clear();
            self.search = None;
            self.tail.clear();
            self.held = None;
            self.pull_base = None;
            self.fell = true;
            return true;
        }
        let Some(&n) = self.path.get(self.next) else {
            self.body_ticks = 0;
            return false;
        };
        // Toward the next node, or the one after it when on the next.
        let to = [Some(n), self.path.get(self.next + 1).copied()]
            .into_iter()
            .flatten()
            .map(|n| (g.nodes[n as usize] - at).truncate())
            .find(|d| d.length() > 8.0);
        let ahead = |o: Vec3| {
            let d = (o - at).truncate();
            d.length() < BODY_REACH
                && (o.z - at.z).abs() < BODY_RISE
                && to.is_some_and(|w| d.dot(w) > 0.5 * d.length() * w.length())
        };
        let held = self.shun.is_empty()
            && body.on_ground
            && !body.on_ladder
            && body.velocity.truncate().length() < BODY_HELD_SPEED;
        let in_way: Vec<Vec3> = if held {
            others.iter().map(|o| o.0).filter(|&o| ahead(o)).collect()
        } else {
            Vec::new()
        };
        if in_way.is_empty() {
            self.body_ticks = 0;
            return false;
        }
        self.body_ticks += 1;
        if self.body_ticks < BODY_TICKS {
            return false;
        }
        self.body_ticks = 0;
        let mut nodes: Vec<u32> = in_way
            .iter()
            .flat_map(|&o| {
                g.nodes_in_box(o, 2.0 * HALF_WIDTH, STEPSIZE)
                    .into_iter()
                    .chain(g.nearest(o.into()))
            })
            .collect();
        // The node under way, when the others stand on the edge to it.
        if let Some(&from) = self.next.checked_sub(1).and_then(|i| self.path.get(i)) {
            let (a, b) = (g.nodes[from as usize], g.nodes[n as usize]);
            if in_way
                .iter()
                .any(|&o| seg_dist_flat(a, b, o) < 2.0 * HALF_WIDTH)
            {
                nodes.push(n);
            }
        }
        nodes.sort_unstable();
        nodes.dedup();
        self.held_way = self.path[self.next..].into();
        self.shun = nodes.into();
        self.shun_still = others
            .iter()
            .filter(|o| ahead(o.0))
            .all(|o| o.1.length() < BODY_HELD_SPEED);
        self.shunned = in_way;
        self.shun_from = at;
        self.shun_until = self.clock + SHUN_TICKS;
        self.path.clear();
        self.search = None;
        self.held = None;
        self.pull_base = None;
        self.fell = true;
        true
    }

    /// Whether another body stands on the way this one was held up on ([`Self::held_way`]), within
    /// [`HELD_WAY_REACH`] along it: off the spot but not off the way, it holds the body up again.
    /// One walking on down the way faster than [`BODY_HELD_SPEED`] does not count.
    fn held_way_taken(&self, g: &NavGraph, others: &[(Vec3, Vec3)]) -> bool {
        use vcod_common::pmove::{HALF_WIDTH, STEPSIZE};
        let Some(&first) = self.held_way.first() else {
            return false;
        };
        let along = (g.nodes[first as usize] - self.shun_from).truncate();
        let mut left = HELD_WAY_REACH;
        let mut a = self.shun_from;
        for &n in self.held_way.iter() {
            let b = g.nodes[n as usize];
            let down = (b - a).truncate().normalize_or_zero();
            if others.iter().any(|&(o, v)| {
                (o - self.shun_from).truncate().dot(along) > 0.0
                    && v.truncate().dot(down) < BODY_HELD_SPEED
                    && seg_dist_flat(a, b, o) < 2.0 * HALF_WIDTH
                    && o.z > a.z.min(b.z) - STEPSIZE
                    && o.z < a.z.max(b.z) + STEPSIZE
            }) {
                return true;
            }
            left -= (b - a).truncate().length();
            if left <= 0.0 {
                break;
            }
            a = b;
        }
        false
    }

    /// Where to stand aside for an oncoming body where no plan goes round: a node clear of the line
    /// between them, else [`ASIDE_BACK`] back, until it has passed or for [`ASIDE_TICKS`].
    /// `oncoming`: origin and way of those this body gives way to, read at most once and last.
    pub fn stand_aside(
        &mut self,
        g: &NavGraph,
        at: Vec3,
        body: Footing,
        oncoming: impl FnOnce() -> Vec<(Vec3, Vec3)>,
    ) -> Option<Vec3> {
        use vcod_common::pmove::HALF_WIDTH;
        self.aside_rest = self.aside_rest.saturating_sub(1);
        if let Some((spot, dir, left)) = self.aside {
            let ahead = oncoming().iter().any(|&(o, _)| {
                let d = (o - at).truncate();
                d.length() < 2.0 * BODY_REACH && d.dot(dir.truncate()) > 0.0
            });
            if left == 0 || !ahead {
                self.aside = None;
                self.aside_rest = ASIDE_REST;
                self.shun = Arc::default();
                self.shun_through = false;
                self.shunned.clear();
                self.drop_path();
                self.search = None;
                self.tail.clear();
                self.fell = true;
                return None;
            }
            self.aside = Some((spot, dir, left - 1));
            return Some(spot);
        }
        if !self.shun_through
            || self.aside_rest > 0
            || !body.on_ground
            || body.on_ladder
            || body.velocity.truncate().length() >= BODY_HELD_SPEED
        {
            return None;
        }
        let to = self
            .path
            .get(self.next)
            .map(|&n| (g.nodes[n as usize] - at).truncate())?;
        let &(o, _) = oncoming().iter().find(|&&(o, way)| {
            let (d, way) = ((o - at).truncate(), way.truncate());
            d.length() < BODY_REACH
                && (o.z - at.z).abs() < BODY_RISE
                && d.dot(to) > 0.5 * d.length() * to.length()
                && (-d).dot(way) > 0.5 * d.length() * way.length()
        })?;
        let dir = (o - at).truncate().normalize_or_zero();
        let clear = |p: Vec3| {
            let off = (p - at).truncate();
            off.perp_dot(dir).abs() > 2.0 * HALF_WIDTH
                && (p - o).truncate().length() > 2.0 * HALF_WIDTH
        };
        let spot = g
            .sidestep(at, dir.extend(0.0), clear)
            .unwrap_or(at - dir.extend(0.0) * ASIDE_BACK);
        self.aside = Some((spot, dir.extend(0.0), ASIDE_TICKS - 1));
        Some(spot)
    }

    /// Whether `path`, from a body at `here`, runs into one of the bodies [`Self::shun`] keeps off
    /// on its first two legs: the search never keeps off the plan's start, which can be a node
    /// beside or under one.
    pub(super) fn meets_shunned(&self, g: &NavGraph, here: Vec3, path: &[u32]) -> bool {
        let pts: Vec<Vec3> = std::iter::once(here)
            .chain(path.iter().take(2).map(|&n| g.nodes[n as usize]))
            .collect();
        pts.windows(2).any(|w| {
            self.shunned
                .iter()
                .any(|&o| seg_dist_flat(w[0], w[1], o) < 2.0 * vcod_common::pmove::HALF_WIDTH)
        })
    }

    /// Whether a plan round the still bodies [`Self::shun`] keeps off may start at node `n`: on
    /// `here`'s floor, neither under one of them nor past it. The search never keeps off its start.
    /// By a ladder any node: the plan through a climber is what gives way to him.
    pub(super) fn starts_clear(&self, g: &NavGraph, here: Vec3, n: u32) -> bool {
        use vcod_common::pmove::{HALF_WIDTH, STEPSIZE};
        let to = g.nodes[n as usize];
        self.shun.is_empty()
            || !self.shun_still
            || g.by_ladder(here)
            || self.shunned.iter().any(|&o| g.by_ladder(o))
            || ((to.z - here.z).abs() < STEPSIZE
                && self.shun.binary_search(&n).is_err()
                && self.shunned.iter().all(|&o| {
                    let now = (o - here).truncate().length();
                    seg_dist_flat(here, to, o) >= (2.0 * HALF_WIDTH).min(now) - 1.0
                }))
    }

    /// Where the bodies the plan keeps off ([`Self::bodies_in_way`])
    /// stood: what another body's [`Self::bodies_in_way`] reads as
    /// `rounding`.
    pub fn shunned(&self) -> &[Vec3] {
        &self.shunned
    }

    /// Whether the plan round still bodies ([`Self::bodies_in_way`]) keeps
    /// off node `n` now.
    pub fn shuns(&self, n: u32) -> bool {
        self.shun.binary_search(&n).is_ok()
    }

    /// The waypoint the follower handed out this tick, for the bodies
    /// that give way to it ([`Self::stand_aside`]).
    pub fn heading(&self) -> Option<Vec3> {
        self.last.filter(|_| self.waited == 0)
    }

    /// Where to step for [`GIVE_TICKS`] when the body and another stand pressed together on the
    /// ground for [`PRESSED_TICKS`]: [`GIVE_STEP`] back from the other. The one farther from the
    /// body's waypoint gives way (level: the later in (y, x)). `off_rungs`: [`Self::ladder_yield`].
    pub fn pressed_yield(
        &mut self,
        at: Vec3,
        waypoint: Vec3,
        body: Footing,
        off_rungs: &[(Vec3, Vec3)],
    ) -> Option<Vec3> {
        use vcod_common::pmove::{HALF_WIDTH, STEPSIZE};
        if let Some((spot, left)) = self.give {
            self.give = (left > 1).then_some((spot, left - 1));
            return Some(spot);
        }
        let slow = |v: Vec3| v.truncate().length() < UNPIN_SPEED;
        let flat = |p: Vec3| (p - waypoint).truncate().length();
        let me = flat(at);
        let other = (body.on_ground && !body.on_ladder && slow(body.velocity) && me < 2.0 * REACH)
            .then(|| {
                off_rungs.iter().find(|&&(o, v)| {
                    slow(v)
                        && (o - at).truncate().length() < 2.0 * HALF_WIDTH + 2.0
                        && (o.z - at.z).abs() < STEPSIZE
                })
            })
            .flatten();
        let Some(&(o, _)) = other else {
            self.pressed_ticks = 0;
            return None;
        };
        self.pressed_ticks += 1;
        let them = flat(o);
        let gives = me > them + 1.0 || ((me - them).abs() <= 1.0 && (at.y, at.x) > (o.y, o.x));
        if self.pressed_ticks < PRESSED_TICKS || !gives {
            return None;
        }
        self.pressed_ticks = 0;
        let back = (at - o).truncate().normalize_or_zero().extend(0.0);
        let spot = at + back * GIVE_STEP;
        self.give = Some((spot, GIVE_TICKS - 1));
        Some(spot)
    }

    fn yield_spot(
        &self,
        g: &NavGraph,
        at: Vec3,
        body: Footing,
        climbers: &[(Vec3, Vec3)],
        off_rungs: &[(Vec3, Vec3)],
    ) -> Option<(Vec3, bool, bool)> {
        use vcod_common::pmove::{HALF_WIDTH, JUMP_HEIGHT, STEPSIZE};
        let waiting = self.yield_ticks > 0;
        if body.on_ladder || self.yield_rest > 0 || (climbers.is_empty() && !waiting) {
            return None;
        }
        // The edge under way, else the one on from the waypoint.
        let i = self.next;
        let (e, f, under_way) = [i.checked_sub(1).map(|h| (h, i)), Some((i, i + 1))]
            .into_iter()
            .flatten()
            .filter_map(|(a, b)| Some((*self.path.get(a)?, *self.path.get(b)?, b == i)))
            .find(|&(a, b, _)| {
                (g.nodes[b as usize].z - g.nodes[a as usize].z).abs() > JUMP_HEIGHT
            })?;
        let (end, far) = (g.nodes[e as usize], g.nodes[f as usize]);
        // The nearest: another ladder can stand within reach of both ends.
        let near_both = |b: &&(Vec3, Vec3)| box_flat(b, end) + box_flat(b, far);
        let rungs = *g
            .ladder_boxes
            .iter()
            .filter(|b| box_flat(b, end) < LADDER_NEAR && box_flat(b, far) < LADDER_NEAR)
            .min_by(|a, b| near_both(a).total_cmp(&near_both(b)))?;
        // A wait under way holds at its spot, which may stand farther off.
        if (at.z - end.z).abs() > STEPSIZE || (!waiting && box_flat(&rungs, at) > YIELD_NEAR) {
            return None;
        }
        // At the head of a ladder a fall off kills, from a lip over its node too, a climber counts
        // from [`HEAD_ON`] under it: a body that backs down onto his head slides off the rungs.
        let deadly_head = end.z.max(at.z) - far.z > self.deadly_fall();
        let close = if deadly_head { HEAD_ON } else { CLIMBER_CLOSE };
        let floor = |m: &u32| (g.nodes[*m as usize].z - end.z).abs() < STEPSIZE;
        let farthest = |ms: &mut dyn Iterator<Item = u32>| {
            ms.map(|m| g.nodes[m as usize])
                .max_by(|a, b| box_flat(&rungs, *a).total_cmp(&box_flat(&rungs, *b)))
        };
        let near = || g.next(e).filter(floor);
        let on =
            |ms: &[u32]| -> Vec<u32> { ms.iter().flat_map(|&m| g.next(m).filter(floor)).collect() };
        let two = on(&near().collect::<Vec<_>>());
        let three = if deadly_head { on(&two) } else { Vec::new() };
        // Where a fall off kills, a body's width clear of every exit too, or the waiter holds the
        // climber over the hatch.
        let exits: Vec<Vec3> = near().map(|m| g.nodes[m as usize]).collect();
        let clear = |m: &u32| {
            let q = g.nodes[*m as usize];
            !deadly_head || exits.iter().all(|x| x.distance(q) >= 2.0 * HALF_WIDTH)
        };
        // A neighbour clear of the rungs, else the node two steps off on the same floor farthest
        // from them, or at such a head three: with no spot the bot backs down onto the climber.
        let spot = farthest(&mut near())
            .filter(|q| box_flat(&rungs, *q) >= YIELD_CLEAR)
            .or_else(|| farthest(&mut two.iter().copied().filter(clear)))
            .or_else(|| farthest(&mut three.iter().copied().filter(clear)))
            .filter(|q| box_flat(&rungs, *q) > box_flat(&rungs, end) + HALF_WIDTH)?;
        let mut coming = climbers
            .iter()
            .filter(|&&(c, v)| {
                box_flat(&rungs, c) < CLIMBER_NEAR
                    && c.z > rungs.0.z - STEPSIZE
                    && c.z < rungs.1.z + STEPSIZE
                    && (end.z - c.z).abs() < close
                    // Or bobbing under such a head: the rungs let go there and the body falls back
                    // onto them.
                    && ((end.z - c.z) * v.z >= 0.0 || (deadly_head && end.z - c.z < JUMP_HEIGHT))
            })
            .map(|&(_, v)| v.z.abs() > 1.0)
            .peekable();
        // A wait at such a head lasts while a body off the rungs stands between the spot and the
        // rungs, or it is shoved down the hatch. One pressed on the waiter is on its way out.
        let mut on_head = off_rungs
            .iter()
            .filter(|&&(c, _)| {
                waiting
                    && (c.z - end.z).abs() < STEPSIZE
                    && box_flat(&rungs, c) < box_flat(&rungs, spot)
                    && (deadly_head || (c - at).truncate().length() > 2.0 * HALF_WIDTH + 2.0)
            })
            .map(|&(_, v)| v.truncate().length() > 1.0)
            .peekable();
        if coming.peek().is_none() && on_head.peek().is_none() {
            return None;
        }
        let moving = coming.chain(on_head).any(|m| m);
        // Well past the head toward the rungs, back onto the head first: straight for the spot the
        // body slides down the hatch. Not from beside the head, in the climber's way.
        let p = if box_flat(&rungs, at) + HALF_WIDTH < box_flat(&rungs, end) {
            end
        } else {
            spot
        };
        Some((p, moving, under_way))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nav::build::tests::map_world;

    /// One walking past, off to the side or on the next edge does not. On a jump's top only one a
    /// push takes over a drop that hurts.
    #[test]
    fn a_body_still_on_a_mantle_landing_holds_the_climb() {
        let (foot, top, on) = (
            Vec3::new(1440.0, 180.0, 127.0),
            Vec3::new(1400.0, 190.0, 188.0),
            Vec3::new(1300.0, 190.0, 188.0),
        );
        let mut g = NavGraph::from_parts(vec![foot, top, on], vec![vec![1], vec![2], vec![]]);
        g.edge_mut(0, 1).unwrap().mantle = true;
        let mut f = Follower {
            path: vec![0, 1, 2],
            next: 1,
            ..Follower::default()
        };
        let at = foot + Vec3::new(-10.0, 0.0, 0.0);
        let still = |o: Vec3| [(o, Vec3::ZERO)];
        let mate = Vec3::new(1403.0, 196.0, 188.0);
        assert!(f.mantle_held(&g, None, at, &still(mate)));
        // In the jump that starts the climb too: from it the bot climbed
        // into him. Not once the climb runs.
        assert!(f.mantle_held(&g, None, at + Vec3::Z * 12.0, &still(mate)));
        f.climbing = true;
        assert!(!f.mantle_held(&g, None, at, &still(mate)));
        f.climbing = false;
        assert!(!f.mantle_held(&g, None, at, &[(mate, Vec3::new(150.0, 0.0, 0.0))]));
        assert!(!f.mantle_held(&g, None, at, &still(mate + Vec3::new(0.0, 40.0, 0.0))));
        // The landing the probe proved, off the node, is the one read.
        g.edge_mut(0, 1).unwrap().land = Some(Landing {
            at: Vec3::new(1380.0, 150.0, 188.0),
            fall: 0.0,
        });
        assert!(!f.mantle_held(&g, None, at, &still(mate)));
        g.edge_mut(0, 1).unwrap().land = None;
        f.next = 2;
        assert!(!f.mantle_held(&g, None, at, &still(mate)));
        // A jump up: onto mp_ship's mast rail, 550 over the deck, and level with a spawn.
        let Some(world) = map_world("mp_ship") else {
            return;
        };
        f.next = 1;
        let rail = Vec3::new(3335.0, 0.0, 1030.125);
        let spawn = Vec3::from(world.spawn_points[0]);
        for (top, mate, want) in [
            (rail, rail + Vec3::new(2.9, -23.7, 0.0), true),
            (spawn, spawn, false),
        ] {
            let foot = top + Vec3::new(33.0, 0.0, -38.0);
            let mut g = NavGraph::from_parts(vec![foot, top], vec![vec![1], vec![]]);
            g.edge_mut(0, 1).unwrap().jump = true;
            let jumps = Some(&world.collision);
            assert_eq!(f.mantle_held(&g, jumps, foot, &still(mate)), want, "{top}");
            assert!(!f.mantle_held(&g, None, foot, &still(mate)), "{top}");
        }
    }

    /// The one whose plan goes through the other stands in the alcove off node 1 until the other
    /// has passed, then plans again.
    #[test]
    fn a_body_met_head_on_in_a_corridor_is_stood_aside_for() {
        use crate::bots::Goal;
        let mut nodes: Vec<Vec3> = (0..6)
            .map(|i| Vec3::new(i as f32 * 32.0, 0.0, 0.0))
            .collect();
        nodes.push(Vec3::new(32.0, 48.0, 0.0));
        let mut edges: Vec<Vec<u32>> = (0..6u32)
            .map(|i| {
                [i.wrapping_sub(1), i + 1]
                    .into_iter()
                    .filter(|&n| n < 6)
                    .collect()
            })
            .collect();
        edges[1].push(6);
        edges.push(vec![1]);
        let g = NavGraph::from_parts(nodes, edges);
        let at = [8.0, 0.0, 0.0];
        let mut f = Follower::default();
        let step = |f: &mut Follower| {
            f.waypoint(
                &g,
                None,
                Goal::To([160.0, 0.0, 0.0]),
                at,
                Footing::STANDING,
                &mut 100,
                &mut || 0,
            )
        };
        let other = Vec3::new(40.0, 0.0, 0.0);
        let coming = [(other, Vec3::new(-100.0, 0.0, 0.0))];
        assert_eq!(step(&mut f), Some([32.0, 0.0, 0.0]));
        // Room to pass: no give way.
        assert_eq!(
            f.stand_aside(&g, at.into(), Footing::STANDING, || coming.to_vec()),
            None
        );
        let held = |f: &mut Follower| {
            f.bodies_in_way(
                &g,
                at.into(),
                Footing::STANDING,
                &[(other, Vec3::ZERO)],
                &[],
            )
        };
        assert!((0..BODY_TICKS).any(|_| held(&mut f)));
        assert!((0..3).find_map(|_| step(&mut f)).is_some());
        // One standing still is waited on, not given way to.
        let still = [(other, Vec3::ZERO)];
        assert_eq!(
            f.stand_aside(&g, at.into(), Footing::STANDING, || still.to_vec()),
            None
        );
        let spot = Some(Vec3::new(32.0, 48.0, 0.0));
        assert_eq!(
            f.stand_aside(&g, at.into(), Footing::STANDING, || coming.to_vec()),
            spot
        );
        assert_eq!(
            f.stand_aside(&g, at.into(), Footing::STANDING, || coming.to_vec()),
            spot
        );
        // Past the bot: plan again.
        let past = [(Vec3::new(-24.0, 0.0, 0.0), Vec3::new(-100.0, 0.0, 0.0))];
        assert_eq!(
            f.stand_aside(&g, at.into(), Footing::STANDING, || past.to_vec()),
            None
        );
        assert_eq!(step(&mut f), Some([32.0, 0.0, 0.0]));
        assert_eq!(f.path, [0, 1, 2, 3, 4, 5]);
        // The shun's bodies went with it: their leaving drops no plan.
        assert!(!f.bodies_in_way(&g, at.into(), Footing::STANDING, &past, &[]));
        assert_eq!(f.path, [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn a_let_go_drops_the_way_round_the_body_left() {
        let nodes = (0..4).map(|i| Vec3::X * 64.0 * i as f32).collect();
        let g = NavGraph::from_parts(nodes, vec![vec![1], vec![2], vec![3], vec![]]);
        let round = || Follower {
            shun: vec![1].into(),
            shunned: vec![Vec3::X * 64.0],
            tail: vec![2, 3],
            ..Follower::default()
        };
        let mut f = round();
        assert!(f.bodies_in_way(&g, Vec3::ZERO, Footing::STANDING, &[], &[]));
        assert!(f.tail.is_empty(), "let go: {:?}", f.tail);
        let mut f = round();
        f.aside = Some((Vec3::ZERO, Vec3::X, 0));
        let spot = f.stand_aside(&g, Vec3::ZERO, Footing::STANDING, Vec::new);
        assert_eq!(spot, None);
        assert!(f.tail.is_empty(), "after a wait aside: {:?}", f.tail);
    }

    /// The shun holds while the other keeps off where this one stood; let go before, the two walk
    /// round each other, let go together and meet again.
    #[test]
    fn a_body_met_head_on_is_not_let_go_while_it_walks_round_this_one() {
        let nodes: Vec<Vec3> = (0..6)
            .map(|i| Vec3::new(i as f32 * 32.0, 0.0, 0.0))
            .collect();
        let edges: Vec<Vec<u32>> = (0..6u32)
            .map(|i| {
                [i.wrapping_sub(1), i + 1]
                    .into_iter()
                    .filter(|&n| n < 6)
                    .collect()
            })
            .collect();
        let g = NavGraph::from_parts(nodes, edges);
        let (at, met) = (Vec3::new(8.0, 0.0, 0.0), Vec3::new(40.0, 0.0, 0.0));
        let still = |o: Vec3| [(o, Vec3::ZERO)];
        let mut f = Follower {
            path: vec![0, 1, 2, 3, 4, 5],
            next: 1,
            ..Follower::default()
        };
        let held = |f: &mut Follower| f.bodies_in_way(&g, at, Footing::STANDING, &still(met), &[]);
        assert!((0..BODY_TICKS).any(|_| held(&mut f)));
        assert!(f.shuns(1));
        let (back, his) = (at - Vec3::X * 32.0, still(met + Vec3::X * 160.0));
        assert!(!f.bodies_in_way(&g, back, Footing::STANDING, &his, &[at]));
        assert!(f.shuns(1));
        assert!(f.bodies_in_way(&g, back, Footing::STANDING, &his, &[]));
        assert!(!f.shuns(1));
    }

    /// He steps on along the way, off the spot he stood on. Off the way, past [`HELD_WAY_REACH`]
    /// along it or walking on down it, he is let go.
    #[test]
    fn a_body_still_on_the_held_way_is_not_let_go() {
        let nodes: Vec<Vec3> = (0..10)
            .map(|i| Vec3::new(i as f32 * 32.0, 0.0, 0.0))
            .collect();
        let edges: Vec<Vec<u32>> = (0..10u32)
            .map(|i| {
                [i.wrapping_sub(1), i + 1]
                    .into_iter()
                    .filter(|&n| n < 10)
                    .collect()
            })
            .collect();
        let g = NavGraph::from_parts(nodes, edges);
        let (at, met) = (Vec3::new(8.0, 0.0, 0.0), Vec3::new(40.0, 0.0, 0.0));
        let still = |o: Vec3| [(o, Vec3::ZERO)];
        let held = || {
            let mut f = Follower {
                path: (0..10).collect(),
                next: 1,
                ..Follower::default()
            };
            assert!((0..BODY_TICKS).any(|_| f.bodies_in_way(
                &g,
                at,
                Footing::STANDING,
                &still(met),
                &[]
            )));
            assert!(f.shuns(1));
            f
        };
        let back = at - Vec3::X * 32.0;
        let mut f = held();
        for on in [met + Vec3::X * 40.0, met + Vec3::new(64.0, 20.0, 12.0)] {
            assert!(!f.bodies_in_way(&g, back, Footing::STANDING, &still(on), &[]));
            assert!(f.shuns(1));
        }
        // Off the way across, behind where the bot was held, or past the
        // reach along it (the last leg read ends at x 192).
        for off in [
            met + Vec3::new(40.0, 48.0, 0.0),
            at - Vec3::X * 40.0,
            Vec3::new(240.0, 0.0, 0.0),
        ] {
            let mut f = held();
            assert!(f.bodies_in_way(&g, back, Footing::STANDING, &still(off), &[]));
            assert!(!f.shuns(1));
        }
        // On the way, walking on down it: let go too.
        let mut f = held();
        let on = [(met + Vec3::X * 40.0, Vec3::X * 190.0)];
        assert!(f.bodies_in_way(&g, back, Footing::STANDING, &on, &[]));
        assert!(!f.shuns(1));
    }

    /// Within [`LET_GO_REACH`] of where he held the bot up the plan is made again.
    #[test]
    fn a_body_let_go_far_off_on_the_way_round_keeps_the_plan_round() {
        let nodes: Vec<Vec3> = (0..6)
            .map(|i| Vec3::new(i as f32 * 32.0, 0.0, 0.0))
            .collect();
        let edges: Vec<Vec<u32>> = (0..6u32)
            .map(|i| {
                [i.wrapping_sub(1), i + 1]
                    .into_iter()
                    .filter(|&n| n < 6)
                    .collect()
            })
            .collect();
        let g = NavGraph::from_parts(nodes, edges);
        let (at, met) = (Vec3::new(8.0, 0.0, 0.0), Vec3::new(40.0, 0.0, 0.0));
        let gone = [(met + Vec3::new(0.0, 96.0, 0.0), Vec3::ZERO)];
        for (back, dropped) in [(40.0, true), (LET_GO_REACH + 8.0, false)] {
            let mut f = Follower {
                path: (0..6).collect(),
                next: 1,
                ..Follower::default()
            };
            let still = [(met, Vec3::ZERO)];
            assert!((0..BODY_TICKS).any(|_| f.bodies_in_way(
                &g,
                at,
                Footing::STANDING,
                &still,
                &[]
            )));
            let round = vec![0, 1];
            f.path = round.clone();
            let here = at - Vec3::Y * back;
            assert_eq!(
                f.bodies_in_way(&g, here, Footing::STANDING, &gone, &[]),
                dropped
            );
            assert!(!f.shuns(1));
            assert_eq!(f.path.is_empty(), dropped, "{back}");
        }
    }

    /// The guard stands over node 2, the bot nearest it: the plan starts at node 1 behind the bot,
    /// not under him or at node 6 past his side.
    #[test]
    fn a_plan_round_a_body_does_not_start_under_him() {
        use crate::bots::Goal;
        let mut nodes: Vec<Vec3> = (0..4)
            .map(|i| Vec3::new(i as f32 * 48.0, 0.0, 0.0))
            .collect();
        nodes.extend((0..4).map(|i| Vec3::new(i as f32 * 48.0, 45.0, 0.0)));
        let mut edges: Vec<Vec<u32>> = vec![Vec::new(); 8];
        let mut link = |a: u32, b: u32| {
            edges[a as usize].push(b);
            edges[b as usize].push(a);
        };
        for i in 0..3 {
            link(i, i + 1);
            link(i + 4, i + 5);
            link(i, i + 5);
            link(i + 4, i + 1);
        }
        for i in 0..4 {
            link(i, i + 4);
        }
        let g = NavGraph::from_parts(nodes, edges);
        let w = vcod_common::collision::test_world(&[]);
        let at = [74.0, -7.0, 0.0];
        let guard = [(Vec3::new(102.0, 6.0, 0.0), Vec3::ZERO)];
        let mut f = Follower::default();
        let step = |f: &mut Follower| {
            f.waypoint(
                &g,
                Some(&w),
                Goal::To([144.0, 0.0, 0.0]),
                at,
                Footing::STANDING,
                &mut 100,
                &mut || 0,
            )
        };
        assert!(step(&mut f).is_some());
        assert_eq!(f.path, [2, 3]);
        assert!((0..BODY_TICKS).any(|_| f.bodies_in_way(
            &g,
            at.into(),
            Footing::STANDING,
            &guard,
            &[]
        )));
        assert!((0..3).find_map(|_| step(&mut f)).is_some());
        assert_eq!(f.path.first(), Some(&1), "{:?}", f.path);
        assert!(!f.path.contains(&2), "{:?}", f.path);
        assert!(!f.shun_through);
        // Kept while he stands; let go once he has left, and the plan takes node 2 again.
        assert!(!f.bodies_in_way(&g, at.into(), Footing::STANDING, &guard, &[]));
        assert!(f.shuns(2));
        let gone = [(Vec3::new(102.0, 96.0, 0.0), Vec3::ZERO)];
        assert!(f.bodies_in_way(&g, at.into(), Footing::STANDING, &gone, &[]));
        assert!(!f.shuns(2));
        assert!((0..3).find_map(|_| step(&mut f)).is_some());
        assert_eq!(f.path, [2, 3]);
    }

    /// The lower, or of two level the later in (y, x). One a body's height above, off to the side
    /// or not climbing changes nothing.
    #[test]
    fn of_two_climbers_abreast_one_gives_way() {
        let g = NavGraph::from_parts(
            vec![
                Vec3::new(3808.0, 65.0, 304.0),
                Vec3::new(3783.0, 64.0, 623.0),
            ],
            vec![vec![1], vec![]],
        );
        let f = Follower {
            path: vec![0, 1],
            next: 1,
            ..Follower::default()
        };
        let rungs = Footing {
            still: false,
            on_ground: false,
            on_ladder: true,
            velocity: Vec3::new(0.0, 0.0, 53.0),
        };
        let (a, b) = (
            Vec3::new(3808.1, 46.2, 600.0),
            Vec3::new(3808.1, 76.3, 600.0),
        );
        let up = Vec3::Z * 53.0;
        assert!(!f.abreast_yield(&g, a, rungs, &[(b, up)]), "first in y");
        assert!(f.abreast_yield(&g, b, rungs, &[(a, up)]), "gives way");
        let higher = b + Vec3::Z * 10.0;
        assert!(
            f.abreast_yield(&g, a, rungs, &[(higher, up)]),
            "lower gives way"
        );
        assert!(!f.abreast_yield(&g, higher, rungs, &[(a, up)]));
        let above = b + Vec3::Z * 80.0;
        assert!(
            !f.abreast_yield(&g, a, rungs, &[(above, up)]),
            "in a column"
        );
        let aside = b + Vec3::Y * 10.0;
        assert!(!f.abreast_yield(&g, a, rungs, &[(aside, up)]), "40 apart");
        assert!(
            !f.abreast_yield(&g, b, Footing::STANDING, &[(a, up)]),
            "off the rungs"
        );
        let down = Follower {
            path: vec![1, 0],
            next: 1,
            ..Follower::default()
        };
        assert!(
            !down.abreast_yield(&g, b, rungs, &[(a, up)]),
            "climbing down"
        );
    }

    /// A 296-unit fall kills the hurt bot: it waits from two bodies' height under the head, a whole
    /// one from 64. A bot hurt less dies off a lip 8 over the head alone.
    #[test]
    fn a_hurt_bot_waits_for_a_climber_further_down() {
        let nodes = vec![
            Vec3::new(0.0, 0.0, 352.0),
            Vec3::new(40.0, 0.0, 56.0),
            Vec3::new(-48.0, 0.0, 352.0),
        ];
        let mut g = NavGraph::from_parts(nodes, vec![vec![1, 2], vec![], vec![0]]);
        g.ladder_boxes = vec![(Vec3::new(4.0, -12.0, 56.0), Vec3::new(5.0, 12.0, 352.0))];
        let body = Footing {
            still: false,
            ..Footing::STANDING
        };
        let at = Vec3::new(-2.0, 0.0, 352.0);
        let up = [(Vec3::new(20.0, 0.0, 262.0), Vec3::new(0.0, 0.0, 60.0))];
        let h = vcod_common::pmove::FallHeights::default();
        let spot = Some(g.nodes[2]);
        for (health, lip, want) in [
            (100, 0.0, None),
            (20, 0.0, None),
            (20, 8.0, spot),
            (10, 0.0, spot),
        ] {
            let mut f = Follower {
                path: vec![0, 1],
                next: 1,
                fall_kills: Some(fall_that_kills(health, 100, h)),
                ..Default::default()
            };
            assert_eq!(
                f.ladder_yield(&g, at + Vec3::Z * lip, body, &up, &[]),
                want,
                "health {health} lip {lip}"
            );
        }
    }

    /// The spot lies farther than [`YIELD_NEAR`] from the rungs, past a doorway the climber walks
    /// through.
    #[test]
    fn a_wait_aside_lasts_until_the_climber_is_past_the_spot() {
        let nodes = vec![
            Vec3::new(0.0, 0.0, 352.0),
            Vec3::new(40.0, 0.0, 56.0),
            Vec3::new(-70.0, 20.0, 352.0),
        ];
        let mut g = NavGraph::from_parts(nodes, vec![vec![1, 2], vec![], vec![0]]);
        g.ladder_boxes = vec![(Vec3::new(4.0, -12.0, 56.0), Vec3::new(5.0, 12.0, 352.0))];
        let mut f = Follower {
            path: vec![0, 1],
            next: 1,
            ..Default::default()
        };
        let body = Footing {
            still: false,
            ..Footing::STANDING
        };
        let (head, spot) = (Vec3::new(-2.0, 0.0, 352.0), g.nodes[2]);
        let up = [(Vec3::new(20.0, 0.0, 300.0), Vec3::new(0.0, 0.0, 60.0))];
        assert_eq!(f.ladder_yield(&g, head, body, &up, &[]), Some(spot));
        assert_eq!(
            f.ladder_yield(&g, spot, body, &up, &[]),
            Some(spot),
            "at the spot"
        );
        let out = [(Vec3::new(-20.0, 0.0, 352.0), Vec3::new(-150.0, 0.0, 0.0))];
        assert_eq!(
            f.ladder_yield(&g, spot, body, &[], &out),
            Some(spot),
            "coming out"
        );
        let past = [(Vec3::new(-90.0, 0.0, 352.0), Vec3::new(-150.0, 0.0, 0.0))];
        assert_eq!(
            f.ladder_yield(&g, spot, body, &[], &past),
            None,
            "past the spot"
        );
    }

    /// Never on the rungs themselves, nor while the climber goes down or is far below.
    #[test]
    fn a_bot_at_a_ladders_end_waits_aside_for_a_climber() {
        let nodes = vec![
            Vec3::new(0.0, 0.0, 352.0),
            Vec3::new(40.0, 0.0, 56.0),
            Vec3::new(-48.0, 0.0, 352.0),
            Vec3::new(-24.0, 20.0, 352.0),
        ];
        let mut g = NavGraph::from_parts(nodes, vec![vec![1, 2, 3], vec![], vec![0], vec![0]]);
        g.ladder_boxes = vec![(Vec3::new(4.0, -12.0, 56.0), Vec3::new(5.0, 12.0, 352.0))];
        let mut f = Follower {
            path: vec![0, 1],
            next: 1,
            ..Default::default()
        };
        let body = Footing {
            still: false,
            ..Footing::STANDING
        };
        let at = Vec3::new(-2.0, 0.0, 352.0);
        let up = [(Vec3::new(20.0, 0.0, 300.0), Vec3::new(0.0, 0.0, 60.0))];
        let hung = [(Vec3::new(20.0, 10.0, 352.5), Vec3::ZERO)];
        let down = [(Vec3::new(20.0, 0.0, 300.0), Vec3::new(0.0, 0.0, -60.0))];
        // Far down the rungs: the two pass on the ladder.
        let low = [(Vec3::new(20.0, 0.0, 200.0), Vec3::new(0.0, 0.0, 60.0))];
        assert_eq!(f.ladder_yield(&g, at, body, &low, &[]), None);
        assert_eq!(f.ladder_yield(&g, at, body, &up, &[]), Some(g.nodes[2]));
        assert_eq!(f.ladder_yield(&g, at, body, &hung, &[]), Some(g.nodes[2]));
        assert_eq!(f.ladder_yield(&g, at, body, &down, &[]), None);
        assert_eq!(f.ladder_yield(&g, at, body, &[], &[]), None);
        let rungs = Footing {
            on_ladder: true,
            ..body
        };
        assert_eq!(f.ladder_yield(&g, at, rungs, &up, &[]), None);
        // Walking to the head with the ladder next waits too.
        f.next = 0;
        assert_eq!(f.ladder_yield(&g, at, body, &up, &[]), Some(g.nodes[2]));
        // A wait that runs out is not taken again for a while.
        for _ in 1..YIELD_TICKS {
            assert!(f.ladder_yield(&g, at, body, &up, &[]).is_some());
        }
        assert_eq!(f.ladder_yield(&g, at, body, &up, &[]), None);
        assert_eq!(f.ladder_yield(&g, at, body, &up, &[]), None);
        // A climber hanging still is waited for a shorter while.
        let mut f = Follower {
            path: vec![0, 1],
            next: 1,
            ..Default::default()
        };
        let waited =
            (0..YIELD_TICKS).take_while(|_| f.ladder_yield(&g, at, body, &hung, &[]).is_some());
        assert_eq!(waited.count() as u32, YIELD_HUNG);
    }

    #[test]
    fn a_bot_backing_down_onto_a_climber_climbs_back_up() {
        let head = Vec3::new(0.0, 0.0, 1219.0);
        let foot = Vec3::new(-4.0, 0.0, 692.0);
        let g = NavGraph::from_parts(vec![head, foot], vec![vec![1], vec![]]);
        let mut f = Follower {
            path: vec![0, 1],
            next: 1,
            ..Default::default()
        };
        let rungs = Footing {
            still: false,
            on_ground: false,
            on_ladder: true,
            velocity: Vec3::new(0.0, 0.0, -120.0),
        };
        let at = Vec3::new(-4.0, 1.0, 1131.0);
        let up = |z: f32| [(Vec3::new(-4.0, 2.0, z), Vec3::new(0.0, 0.0, 100.0))];
        assert_eq!(f.head_on_yield(&g, at, rungs, &up(1054.0)), Some(head));
        assert_eq!(f.head_on_yield(&g, at, rungs, &up(900.0)), None, "far down");
        let held = [(Vec3::new(-4.0, 2.0, 1054.0), Vec3::ZERO)];
        assert_eq!(
            f.head_on_yield(&g, at, rungs, &held),
            Some(head),
            "a climber holding still for it"
        );
        let down = [(Vec3::new(-4.0, 2.0, 1054.0), Vec3::new(0.0, 0.0, -100.0))];
        assert_eq!(
            f.head_on_yield(&g, at, rungs, &down),
            None,
            "going down too"
        );
        let ground = Footing {
            on_ground: true,
            on_ladder: false,
            ..rungs
        };
        assert_eq!(
            f.head_on_yield(&g, head, ground, &up(1180.0)),
            None,
            "off the rungs"
        );
        // Climbing up, the climber below is behind.
        f.path = vec![1, 0];
        assert_eq!(f.head_on_yield(&g, at, rungs, &up(1054.0)), None);
        // Off a ladder no fall off kills, a body slides off the climber's head and lives.
        f.path = vec![0, 1];
        let short = NavGraph::from_parts(
            vec![head, foot.with_z(1219.0 - 296.0)],
            vec![vec![1], vec![]],
        );
        assert_eq!(f.head_on_yield(&short, at, rungs, &up(1054.0)), None);
    }

    /// Not for one rising, far above, aside, below or standing on the head, and not past
    /// [`RISING_TICKS`].
    #[test]
    fn a_climber_holds_under_a_body_over_it_that_is_not_rising() {
        let foot = Vec3::new(-4.0, 0.0, 692.0);
        let head = Vec3::new(0.0, 0.0, 1219.0);
        let g = NavGraph::from_parts(vec![foot, head], vec![vec![1], vec![]]);
        let mut f = Follower {
            path: vec![0, 1],
            next: 1,
            ..Default::default()
        };
        let rungs = Footing {
            still: false,
            on_ground: false,
            on_ladder: true,
            velocity: Vec3::new(0.0, 0.0, 95.0),
        };
        let at = Vec3::new(-4.0, 0.0, 1105.0);
        let over = |p: Vec3, vz: f32| [(p, Vec3::new(0.0, 0.0, vz))];
        let above = Vec3::new(-4.0, -3.0, 1197.0);
        assert!(
            f.under_hold(&g, at, rungs, &over(above, -150.0)),
            "falling back"
        );
        assert!(f.under_hold(&g, at, rungs, &over(above, 0.0)), "still");
        assert!(!f.under_hold(&g, at, rungs, &over(above, 95.0)), "rising");
        let far = Vec3::new(-4.0, 0.0, 1105.0 + HEAD_ON + 1.0);
        assert!(!f.under_hold(&g, at, rungs, &over(far, 0.0)), "far above");
        let aside = Vec3::new(-4.0, 40.0, 1197.0);
        assert!(!f.under_hold(&g, at, rungs, &over(aside, 0.0)), "aside");
        let below = Vec3::new(-4.0, 0.0, 1040.0);
        assert!(!f.under_hold(&g, at, rungs, &over(below, 0.0)), "below");
        // Waiting on the head's floor for this climber: under a hold both would give up at once and
        // meet in the hatch.
        let waiting = Vec3::new(4.0, -24.0, 1219.1);
        assert!(
            !f.under_hold(&g, at, rungs, &over(waiting, 0.0)),
            "on the head"
        );
        let ground = Footing {
            on_ladder: false,
            on_ground: true,
            ..rungs
        };
        assert!(
            !f.under_hold(&g, at, ground, &over(above, 0.0)),
            "off the rungs"
        );
        let held = (0..2 * RISING_TICKS)
            .filter(|_| f.under_hold(&g, at, rungs, &over(above, 0.0)))
            .count();
        assert_eq!(held as u32, RISING_TICKS, "at most RISING_TICKS on end");
    }

    /// At the foot, and on a shorter ladder, the window stays 64.
    #[test]
    fn a_bot_at_a_ladders_head_waits_for_a_climber_two_bodies_down() {
        let nodes = vec![
            Vec3::new(0.0, 0.0, 1219.0),
            Vec3::new(40.0, 0.0, 692.0),
            Vec3::new(-48.0, 0.0, 1219.0),
            Vec3::new(88.0, 0.0, 692.0),
        ];
        let mut g = NavGraph::from_parts(nodes, vec![vec![1, 2], vec![0, 3], vec![0], vec![1]]);
        g.ladder_boxes = vec![(Vec3::new(4.0, -12.0, 692.0), Vec3::new(5.0, 12.0, 1219.0))];
        let body = Footing {
            still: false,
            ..Footing::STANDING
        };
        let mut f = Follower {
            path: vec![0, 1],
            next: 1,
            ..Default::default()
        };
        let at = Vec3::new(-2.0, 0.0, 1219.0);
        let up = [(Vec3::new(20.0, 0.0, 1127.0), Vec3::new(0.0, 0.0, 60.0))];
        assert_eq!(f.ladder_yield(&g, at, body, &up, &[]), Some(g.nodes[2]));
        let mut f = Follower {
            path: vec![1, 0],
            next: 1,
            ..Default::default()
        };
        let at = Vec3::new(42.0, 0.0, 692.0);
        let down = [(Vec3::new(20.0, 0.0, 784.0), Vec3::new(0.0, 0.0, -60.0))];
        assert_eq!(
            f.ladder_yield(&g, at, body, &down, &[]),
            None,
            "at the foot"
        );
        // A ladder no fall off kills keeps the 64.
        let short = 1219.0 - 296.0;
        g.nodes[1].z = short;
        g.nodes[3].z = short;
        g.ladder_boxes[0].0.z = short;
        let mut f = Follower {
            path: vec![0, 1],
            next: 1,
            ..Default::default()
        };
        let at = Vec3::new(-2.0, 0.0, 1219.0);
        assert_eq!(
            f.ladder_yield(&g, at, body, &up, &[]),
            None,
            "a short ladder"
        );
    }

    /// Its two exits on the hatch's rim stand 26 from the ladder, none clear of it.
    #[test]
    fn the_crows_nest_head_has_a_spot_to_wait_at() {
        let Some(world) = map_world("mp_ship") else {
            return;
        };
        let g = graph_for("mp_ship", &world);
        let head = g.nearest([4963.9, 64.0, 1219.125]).unwrap();
        let foot = g.nearest([4959.0, 64.0, 692.125]).unwrap();
        assert!(g.linked(head, foot));
        let mut f = Follower {
            path: vec![head, foot],
            next: 1,
            ..Default::default()
        };
        let body = Footing {
            still: false,
            ..Footing::STANDING
        };
        let at = g.nodes[head as usize] + Vec3::new(-2.0, 0.0, 0.0);
        let up = [(Vec3::new(4960.0, 64.0, 1110.0), Vec3::new(0.0, 0.0, 95.0))];
        let spot = f.ladder_yield(&g, at, body, &up, &[]).expect("a spot");
        assert!((spot.z - 1219.125).abs() < 1.0, "on the rim: {spot}");
        assert!(spot.distance(g.nodes[head as usize]) > 2.0 * vcod_common::pmove::HALF_WIDTH);
        // A body's width clear of both exits: 21 off one, the waiter holds the climber on the plate
        // over the hatch.
        for exit in [[4963.9, 35.5, 1219.125], [4963.9, 92.5, 1219.125]] {
            let exit = g.nodes[g.nearest(exit).unwrap() as usize];
            assert!(
                spot.distance(exit) >= 2.0 * vcod_common::pmove::HALF_WIDTH,
                "{spot} by {exit}"
            );
        }
        // The head was passed: it is the waypoint again after the wait.
        assert_eq!(f.current().0, Some(head));
    }

    /// The climber bobs under the plate, stands on it or on an exit; a body on the plate starts no
    /// wait.
    #[test]
    fn a_wait_at_the_crows_nest_lasts_until_the_climber_is_off_the_head() {
        let Some(world) = map_world("mp_ship") else {
            return;
        };
        let g = graph_for("mp_ship", &world);
        let head = g.nearest([4963.9, 64.0, 1219.125]).unwrap();
        let foot = g.nearest([4959.0, 64.0, 692.125]).unwrap();
        let body = Footing {
            still: false,
            ..Footing::STANDING
        };
        let at = g.nodes[head as usize] + Vec3::new(-2.0, 0.0, 0.0);
        let still = Vec3::ZERO;
        let plate = (Vec3::new(4963.9, 64.0, 1219.125), still);
        let mut f = Follower {
            path: vec![head, foot],
            next: 1,
            ..Default::default()
        };
        assert_eq!(
            f.ladder_yield(&g, at, body, &[], &[plate]),
            None,
            "no wait under way"
        );
        let up = (Vec3::new(4960.0, 64.0, 1110.0), Vec3::new(0.0, 0.0, 95.0));
        let spot = f.ladder_yield(&g, at, body, &[up], &[]).expect("a spot");
        let bob = (Vec3::new(4959.9, 62.0, 1208.0), Vec3::new(0.0, 0.0, -80.0));
        assert_eq!(
            f.ladder_yield(&g, spot, body, &[bob], &[]),
            Some(spot),
            "back onto the rungs"
        );
        let air = (Vec3::new(4959.9, 62.0, 1216.0), Vec3::new(0.0, 0.0, -40.0));
        assert_eq!(
            f.ladder_yield(&g, spot, body, &[], &[air]),
            Some(spot),
            "off them in the bob"
        );
        assert_eq!(
            f.ladder_yield(&g, spot, body, &[], &[plate]),
            Some(spot),
            "on the plate"
        );
        let exit = (
            Vec3::new(4963.9, 35.5, 1219.125),
            Vec3::new(0.0, -150.0, 0.0),
        );
        assert_eq!(
            f.ladder_yield(&g, spot, body, &[], &[exit]),
            Some(spot),
            "on the exit"
        );
        let rail = (Vec3::new(4932.9, 32.6, 1254.125), still);
        assert_eq!(
            f.ladder_yield(&g, spot, body, &[], &[rail]),
            None,
            "up on the rail"
        );
    }

    /// Straight for the spot the body slides along the hatch's side and falls through; from the
    /// head it goes on to the spot.
    #[test]
    fn a_yield_from_over_the_lip_steps_back_onto_the_head_first() {
        let Some(world) = map_world("mp_ship") else {
            return;
        };
        let g = graph_for("mp_ship", &world);
        let head = g.nearest([3760.0, 65.0, 616.0]).unwrap();
        let foot = g.nearest([3809.0, 65.0, 304.0]).unwrap();
        assert!(g.linked(head, foot));
        let body = Footing {
            still: false,
            ..Footing::STANDING
        };
        // Hurt: a fall of 300 kills, so the head's climber is looked for [`HEAD_ON`] under it.
        let up = [(Vec3::new(3808.1, 63.1, 485.6), Vec3::new(0.0, 0.0, 95.0))];
        let mut f = Follower {
            path: vec![head, foot],
            next: 1,
            fall_kills: Some(300.0),
            ..Default::default()
        };
        let lip = Vec3::new(3806.5, 60.0, 623.125);
        assert_eq!(
            f.ladder_yield(&g, lip, body, &up, &[]),
            Some(g.nodes[head as usize])
        );
        let spot = f
            .ladder_yield(&g, g.nodes[head as usize], body, &up, &[])
            .expect("a spot");
        assert_ne!(spot, g.nodes[head as usize]);
        // Come to rest just past the head, it goes on to the spot: at the head it would stand in
        // the climber's way off the rungs.
        let beside = g.nodes[head as usize] + Vec3::X * 5.0;
        assert_eq!(f.ladder_yield(&g, beside, body, &up, &[]), Some(spot));
    }

    /// The waiter stands on the climber's way out. A body on the head holds the wait.
    #[test]
    fn a_climber_pressed_on_the_waiter_ends_the_wait() {
        let Some(world) = map_world("mp_ship") else {
            return;
        };
        let g = graph_for("mp_ship", &world);
        let head = g.nearest([3760.0, 65.0, 616.0]).unwrap();
        let foot = g.nearest([3809.0, 65.0, 304.0]).unwrap();
        let body = Footing {
            still: false,
            ..Footing::STANDING
        };
        let mut f = Follower {
            path: vec![head, foot],
            next: 1,
            ..Default::default()
        };
        let up = (Vec3::new(3808.1, 65.7, 554.5), Vec3::new(0.0, 0.0, 95.0));
        let spot = f
            .ladder_yield(&g, g.nodes[head as usize], body, &[up], &[])
            .expect("a spot");
        let at = Vec3::new(3751.1, 1.9, 616.125);
        assert!(at.truncate().distance(spot.truncate()) < 16.0, "{spot}");
        let pushing = Vec3::new(0.0, -20.0, 0.0);
        let off = (Vec3::new(3785.0, 58.0, 623.125), pushing);
        assert_eq!(
            f.ladder_yield(&g, at, body, &[], &[off]),
            Some(spot),
            "on the head"
        );
        let pressed = (Vec3::new(3751.1, 32.1, 616.125), pushing);
        assert_eq!(f.ladder_yield(&g, at, body, &[], &[pressed]), None);
    }

    /// `StuckInClient` throws two overlapping bodies apart at 190 units/s.
    #[test]
    fn a_body_holds_still_over_a_climber_rising_under_it() {
        let at = Vec3::new(4936.2, 56.0, 1254.125);
        let rim = Vec3::new(4963.9, 35.5, 1219.125);
        let climber = (Vec3::new(4960.0, 63.0, 1187.0), Vec3::new(0.0, 0.0, 95.0));
        let mut f = Follower::default();
        let body = Footing::STANDING;
        assert_eq!(f.rising_hold(at, rim, body, &[climber]), Some(at));
        // Stepping away, standing on the rungs, or the climber still.
        let away = Vec3::new(4900.0, 56.0, 1254.125);
        assert_eq!(f.rising_hold(at, away, body, &[climber]), None);
        let rungs = Footing {
            on_ladder: true,
            ..body
        };
        assert_eq!(f.rising_hold(at, rim, rungs, &[climber]), None);
        let hung = (climber.0, Vec3::ZERO);
        assert_eq!(f.rising_hold(at, rim, body, &[hung]), None);
        // Nor a body bound down the ladder, which the ladder waits own.
        let foot = Vec3::new(4959.0, 64.0, 692.125);
        assert_eq!(f.rising_hold(at, foot, body, &[climber]), None);
        // A climber far under the feet holds nothing yet.
        let deep = (Vec3::new(4960.0, 63.0, 1100.0), climber.1);
        assert_eq!(f.rising_hold(at, rim, body, &[deep]), None);
        // The hold ends after RISING_TICKS (a tick without one starts it afresh).
        for _ in 0..RISING_TICKS {
            assert_eq!(f.rising_hold(at, rim, body, &[climber]), Some(at));
        }
        assert_eq!(f.rising_hold(at, rim, body, &[climber]), None);
    }

    /// Two bots off the rungs, each pressed on the other out of the hatch's lane toward the same
    /// waypoint.
    #[test]
    fn of_two_bodies_pressed_together_one_gives_way() {
        let wp = Vec3::new(3779.0, 64.0, 623.125);
        let (south, north) = (
            Vec3::new(3800.1, 48.9, 623.125),
            Vec3::new(3800.1, 79.0, 623.125),
        );
        let body = Footing::STANDING;
        let (mut s, mut n) = (Follower::default(), Follower::default());
        for _ in 1..PRESSED_TICKS {
            assert_eq!(
                s.pressed_yield(south, wp, body, &[(north, Vec3::ZERO)]),
                None
            );
            assert_eq!(
                n.pressed_yield(north, wp, body, &[(south, Vec3::ZERO)]),
                None
            );
        }
        assert_eq!(
            s.pressed_yield(south, wp, body, &[(north, Vec3::ZERO)]),
            None
        );
        let spot = n
            .pressed_yield(north, wp, body, &[(south, Vec3::ZERO)])
            .expect("the later in (y, x) gives way");
        assert!(
            (spot - Vec3::new(3800.1, 103.0, 623.125)).length() < 0.5,
            "{spot}"
        );
        // It holds the spot for the give way, the other body gone or not.
        for _ in 1..GIVE_TICKS {
            assert_eq!(n.pressed_yield(north, wp, body, &[]), Some(spot));
        }
        assert_eq!(n.pressed_yield(north, wp, body, &[]), None);
        // A body on the move is no press.
        let mut m = Follower::default();
        let moving = (south, Vec3::new(0.0, 60.0, 0.0));
        for _ in 0..2 * PRESSED_TICKS {
            assert_eq!(m.pressed_yield(north, wp, body, &[moving]), None);
        }
    }
}
