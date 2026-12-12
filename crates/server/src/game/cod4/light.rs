//! `SP_light` (`cod4_lnxded` 0x80b88da) and its `ET_PRIMARY_LIGHT` on the
//! wire (cod4-world.md 3.5.2.1).

use std::collections::BTreeMap;

use vcod_cod4::light_entity::{ET_PRIMARY_LIGHT, KEY, LightState};
use vcod_cod4::net::delta::EntityState;
use vcod_common::bsp::spawn_string;
use vcod_gsc::{Cx, EntId, Value};

use super::level::Cod4Level;
use crate::game::host::GameHost;

/// `SP_light`: a block whose `pl#` key (`G_SpawnInt`) names a comworld
/// light stays, at the light's origin and facing down its beam
/// (`vectoangles` of `-dir`), sending the light's seed
/// ([`LightState::spawn`]); one without the key is freed. A key past the
/// map's lights, which retail reads out of bounds, is freed too.
pub fn spawn(host: &mut GameHost, cx: &mut Cx, id: EntId, pairs: &[(String, String)]) -> bool {
    let Some(v) = spawn_string(pairs, KEY) else {
        return false;
    };
    let n = crate::game::builtins::cvar::atoi(v);
    let lights = host.cod4().primary_lights.clone();
    let Some(l) = usize::try_from(n).ok().and_then(|i| lights.get(i)) else {
        log::warn!(
            "cod4: light entity {} names primary light {n} of {}",
            id.0,
            lights.len()
        );
        return false;
    };
    let back = l.dir.map(|c| -c);
    let angles = crate::game::builtins::math::vectoangles_1_7(back);
    for (name, v) in [("origin", l.origin), ("angles", angles)] {
        let atom = cx.intern_folded(name);
        let _ = host.write_field(cx, id, atom, Value::Vector(v));
    }
    // `s.index` takes the key's low 16 bits (0x80b8926)
    host.cod4_mut()
        .light_ents
        .insert(id, (n as u16, LightState::spawn(l)));
    true
}

impl Cod4Level {
    /// Each kept light the host built (a general entity at its pose) as
    /// 1.7 sends it: `ET_PRIMARY_LIGHT`, the light in `index`, its seed in
    /// `lerp.u.anonymous.data[0..5]`. A deleted one's record goes.
    pub(super) fn light_entities(&mut self, out: &mut BTreeMap<u32, EntityState>) {
        let host = &mut self.rt.host;
        let dead: Vec<EntId> = host
            .cod4()
            .light_ents
            .keys()
            .filter(|id| host.ents.get(**id).is_none())
            .copied()
            .collect();
        for id in dead {
            host.cod4_mut().light_ents.remove(&id);
        }
        let table = EntityState::table(ET_PRIMARY_LIGHT);
        let word = |name: &str| table.iter().find(|f| f.name == name).map(|f| f.word());
        for (id, (index, st)) in &self.rt.host.cod4().light_ents {
            let Some(e) = out.get_mut(&id.0) else {
                continue;
            };
            e.0[1] = ET_PRIMARY_LIGHT;
            if let Some(w) = word("index") {
                e.0[w] = u32::from(*index);
            }
            for (k, v) in st.words().into_iter().enumerate() {
                if let Some(w) = word(&format!("lerp.u.anonymous.data[{k}]")) {
                    e.0[w] = v;
                }
            }
        }
    }
}
