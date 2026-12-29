//! Every stock MP map zone, loaded once, through each census that reads all of them; the census
//! files hold the checks. `COD4_MAPS=a,b` keeps only maps whose name holds one of those words.

use crate::{
    clip_census, drawsurf_census, lightgrid_census, look_census, map_census, mapworld_census,
    sunshadow_census,
};
use std::sync::Mutex;
use vcod_cod4::map::Map;
use vcod_cod4::source::Cod4Source;
use vcod_cod4::testing::{cod4_install, stock_maps, zone};

/// Says which map a census failed on.
struct OnMap<'a>(&'a str);

impl Drop for OnMap<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("every_stock_map: failed on {}", self.0);
        }
    }
}

#[test]
fn every_stock_map() {
    let Some(install) = cod4_install() else {
        return;
    };
    let maps = stock_maps(&install);
    let common = zone("common_mp").unwrap();
    let next = Mutex::new(maps.iter());
    let images = Mutex::default();
    let clips = Mutex::default();
    let looks = Mutex::default();
    let outside = Mutex::default();
    let casters = Mutex::default();
    let falloff = Mutex::default();
    std::thread::scope(|s| {
        // Two maps at a time: four lift the binary's peak by most of a gigabyte.
        for _ in 0..2 {
            s.spawn(|| {
                let mut src = Cod4Source::open(&install).unwrap();
                loop {
                    // The queue's lock drops at the end of the statement.
                    let Some(name) = next.lock().unwrap().next() else {
                        break;
                    };
                    let _on = OnMap(name);
                    let (mut map, walked) = Map::load(&install, "english", name).unwrap();
                    let assets = &walked.assets;
                    src.add_zone(assets.clone());
                    map_census::check(name, &map, &mut src, &images);
                    mapworld_census::check(name, &map, &mut src);
                    sunshadow_census::check_primary_lights(name, &map, &mut src);
                    sunshadow_census::check_falloff(name, &map, assets, &mut src, &falloff);
                    src.pop_zone();
                    sunshadow_census::check_casters(name, &map, &casters);
                    lightgrid_census::check(name, &map, assets, &outside);
                    look_census::check(name, assets, &common, &looks);
                    clip_census::check(&install, name, &map, assets, &clips);
                    // Last: it writes the map's material orders.
                    drawsurf_census::check(name, &mut map, assets, &common);
                }
            });
        }
    });
    map_census::finish(images.into_inner().unwrap());
    clip_census::finish(clips.into_inner().unwrap());
    look_census::finish(&common, looks.into_inner().unwrap());
    lightgrid_census::finish(outside.into_inner().unwrap());
    sunshadow_census::finish_casters(casters.into_inner().unwrap());
    sunshadow_census::finish_falloff(falloff.into_inner().unwrap());
}
