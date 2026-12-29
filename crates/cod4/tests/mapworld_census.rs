//! Every stock MP map (`zone/english/mp_*.ff`, `_load` aside) through
//! `vcod_cod4::mapworld::to_mapworld`, which checks every index the renderer and the cell vis
//! follow: the lightmap pages are whole, no surface is reached twice, and the dpvs walk ([`Map::cell_at`]) and the converted tree
//! agree on a sample of points. Prints a line per map. `COD4_MAPS=a,b` keeps only maps whose name
//! holds one of those words.

use vcod_cod4::map::Map;
use vcod_cod4::mapworld::{LightmapImages, to_mapworld};
use vcod_cod4::source::Cod4Source;
use vcod_common::mapworld::{LIGHTMAP_SIZE, MapWorld, NO_LIGHTMAP};
use vcod_common::vis::WorldVis;

/// The lightmaps and tangents, which [`MapWorld::checked`] leaves to the loader.
fn check_pages(name: &str, w: &MapWorld) {
    for (i, s) in w.soups.iter().enumerate() {
        assert!(
            s.lightmap == NO_LIGHTMAP || (s.lightmap as usize) < w.lightmap_basis.len(),
            "{name}: soup {i} lightmap {}",
            s.lightmap
        );
    }
    assert_eq!(w.tangents.len(), w.verts.len(), "{name}: tangents");
    assert_eq!(w.lightmaps.len(), w.lightmap_basis.len());
    for p in &w.lightmap_basis {
        assert!(
            p.coeffs
                .iter()
                .all(|c| c.len() == 4 * LIGHTMAP_SIZE * LIGHTMAP_SIZE)
        );
        assert_eq!(p.sun.len(), 4 * LIGHTMAP_SIZE * LIGHTMAP_SIZE);
    }
}

pub(crate) fn check(name: &str, map: &Map, src: &mut Cod4Source) {
    let lightmaps: Vec<LightmapImages> = map
        .lightmaps
        .iter()
        .map(|[p, s]| LightmapImages {
            primary: src.image(p.as_deref().unwrap()).unwrap(),
            secondary: src.image(s.as_deref().unwrap()).unwrap(),
        })
        .collect();
    // every probe a soup names decodes as a cube of 64 x 64 mipped
    // A8R8G8B8 faces
    for p in &map.reflection_probes {
        let faces = src.zone_cube(p.as_deref().unwrap()).unwrap();
        assert_eq!(faces.len(), 6, "{name}: {p:?}");
        assert!(
            faces.iter().all(|f| f.len() == 7 && f[0].width == 64),
            "{name}: {p:?}"
        );
    }
    let (w, built) = to_mapworld(map, &lightmaps).unwrap();
    check_pages(name, &w);
    assert_eq!(w.soup_probes.len(), w.soups.len(), "{name}: soup probes");
    // every water set's material keeps its spectrum
    let water_sets = map
        .materials
        .iter()
        .filter(|m| {
            m.class
                .is_some_and(|c| c.family == vcod_cod4::techset::Family::Water)
        })
        .count();
    assert_eq!(w.waters.len(), water_sets, "{name}: water spectra");
    for (m, s) in &w.waters {
        assert!(
            s.width >= 4 && s.omega.iter().any(|&o| o > 0.0),
            "{name} {m}"
        );
    }
    let probes = map.reflection_probes.len();
    assert!(
        w.soup_probes.iter().all(|&p| usize::from(p) < probes),
        "{name}: a soup's probe past the map's {probes}"
    );
    assert_eq!(built.repeated_surfaces, 0, "{name}: a surface drawn twice");
    let vis = WorldVis::build(&w);
    let (mut agree, mut sampled) = (0, 0);
    for s in map.surfaces.iter().step_by(5) {
        let p = [0, 1, 2].map(|k| (s.mins[k] + s.maxs[k]) * 0.5);
        sampled += 1;
        if map.cell_at(p) == vis.cell_for_point(p.into()) {
            agree += 1;
        }
    }
    assert_eq!(agree, sampled, "{name}: cell lookups differ");
    let sun = map.sun().map(|s| (s.dir, s.color));
    println!(
        "{name}: {} soups ({} loose, {} static model), {} vertices, {} pages, {} cells, {} portals, {} cell tree nodes, {} cull groups, {probes} probes, sun {sun:?}",
        w.soups.len(),
        built.loose_surfaces,
        built.static_soups,
        w.verts.len(),
        built.tiles,
        w.cells.len(),
        w.portals.len(),
        w.nodes.len(),
        w.cull_groups.len()
    );
}
