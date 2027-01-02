//! The script's `radiusDamage` walk. Every retail `G_RadiusDamage` measures a victim, runs his
//! damage callback up to its first `wait` and only then measures the next (cod11-combat.md 14.5,
//! cod2-combat.md 7, cod4-combat.md 10.10).

use vcod_gsc::{Cx, EntId, Target, Value};

use super::builtins::combat::ScriptBlast;
use super::cod2_blast::ScriptBlast2;
use super::cod4::radius::ScriptBlast4;
use super::host::GameHost;
use super::slot::ClientSlot;

/// One entity a blast may reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Victim {
    Client(usize),
    Heli(EntId),
    Entity(EntId),
}

pub enum Blast {
    Cod1(ScriptBlast),
    Cod2(ScriptBlast2),
    Cod4(ScriptBlast4),
}

pub struct BlastWalk {
    blast: Blast,
    /// Those whose turn has not come, in the game's order.
    victims: std::vec::IntoIter<Victim>,
}

/// The `spawn_then` token of a victim's damage callback. Every other
/// token is a slot (`GameHost::spawn_returned`).
pub const BLAST_TOKEN: u32 = u32::MAX;

/// A blast at `at` set off by `attacker`, walked as far as its first callback.
pub fn start(
    host: &mut GameHost,
    cx: &mut Cx,
    at: [f32; 3],
    attacker: Option<EntId>,
    victims: Vec<Victim>,
    blast: Blast,
) {
    let by = attacker.and_then(|e| ClientSlot::of_entity(&host.ents, e));
    host.blast_noises.push((at, by.map(ClientSlot::index)));
    host.radius_ignore_active = host.ignore_radius_damage;
    host.blasts.push(BlastWalk {
        blast,
        victims: victims.into_iter(),
    });
    step(host, cx);
}

/// The innermost walk's next turns, up to the first client the blast reaches, whose damage
/// callback is queued to run before the walk goes on; or, with no victim left, the walk's end.
pub fn step(host: &mut GameHost, cx: &mut Cx) {
    let Some(mut walk) = host.blasts.pop() else {
        return;
    };
    while let Some(victim) = walk.victims.next() {
        let (id, notifies) = match (victim, &walk.blast) {
            (Victim::Client(slot), blast) => {
                let Some(id) = host.ents.handle(slot as u32) else {
                    continue;
                };
                if !host.clients[slot].vitals.takedamage || host.radius_ignore_active {
                    continue;
                }
                let args = match blast {
                    Blast::Cod1(b) => b.client(host, cx, slot, id),
                    Blast::Cod2(b) => b.client(host, cx, slot, id),
                    Blast::Cod4(b) => b.client(host, cx, slot),
                };
                let Some(args) = args else { continue };
                host.blasts.push(walk);
                let name = "CodeCallback_PlayerDamage";
                let callback = cx.func_ref(super::script::CALLBACK_SETUP, name);
                let args = host.callback_args(name, args);
                cx.spawn_then(callback, Some(Target::Entity(id)), args, BLAST_TOKEN);
                return;
            }
            (Victim::Heli(id), Blast::Cod4(b)) => (id, b.heli(host, cx, id)),
            (Victim::Heli(id) | Victim::Entity(id), Blast::Cod1(b)) => (id, b.entity(host, cx, id)),
            (Victim::Heli(id) | Victim::Entity(id), Blast::Cod2(b)) => (id, b.entity(host, cx, id)),
            (Victim::Entity(id), Blast::Cod4(b)) => (id, b.entity(host, cx, id)),
        };
        for (event, args) in notifies {
            let event = cx.intern_exact(event);
            cx.notify(Target::Entity(id), event, args);
        }
        // `Scr_Vehicle_Die` runs inside `G_Damage` (coduo-vehicles.md 11.2).
        if super::vehicle::die_at_once(host, cx, id, super::vehicle::die::BLAST_DIE_TOKEN) {
            host.blasts.push(walk);
            return;
        }
    }
    host.radius_ignore_active = false;
}

/// `G_Damage`'s notifies on an entity, in order.
pub type Notifies = Vec<(&'static str, Vec<Value>)>;
