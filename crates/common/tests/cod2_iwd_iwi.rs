//! A CoD2 1.3 install's search path and every stock `.iwi`, the wavelet
//! ones through the tables in the render DLL (docs/research/cod2-iwi-iwd.md).
//! Needs `COD2_DIR`; passes vacuously without it.

use std::collections::BTreeMap;
use vcod_common::assets::ImageData;
use vcod_common::iwi::{Iwi, IwiFormat, IwiHeader, WaveletTables};
use vcod_common::laps::par_map;
use vcod_common::testing::cod2_fs;

#[test]
fn cod2_search_path_reads_and_overrides() {
    let Some(fs) = cod2_fs() else { return };
    let first: Vec<&str> = fs.paks().map(|p| p.name.as_str()).take(3).collect();
    assert_eq!(first, ["iw_15", "iw_14", "iw_13"]);
    assert!(fs.paks().last().unwrap().localized);

    let bsp = fs.read("maps/mp/mp_toujane.d3dbsp").unwrap();
    assert_eq!(&bsp[..8], b"IBSP\x04\0\0\0");

    // In iw_07 and iw_15; 1.3's copy (iw_15) is the longer one.
    let gsc = fs.read("maps/mp/mp_toujane.gsc").unwrap();
    assert!(
        fs.source_archive("maps/mp/mp_toujane.gsc")
            .unwrap()
            .ends_with("iw_15.iwd")
    );
    assert_eq!(gsc.len(), 3354);
    assert!(vcod_common::text::latin1(&gsc).contains("level.radio"));

    // In iw_06 and iw_15.
    assert!(
        fs.source_archive("ui_mp/menus.txt")
            .unwrap()
            .ends_with("iw_15.iwd")
    );
    assert_eq!(fs.read("ui_mp/menus.txt").unwrap().len(), 1786);
}

#[test]
fn cod2_iwi_census() {
    let Some(fs) = cod2_fs() else { return };
    let dir = std::path::PathBuf::from(std::env::var_os("COD2_DIR").unwrap());
    assert!(WaveletTables::from_install(&dir).is_some());
    let names = fs.names_with_suffix(".iwi");
    let images = par_map(&names, |name| {
        let data = fs.read(name).unwrap();
        let header = IwiHeader::parse(&data).unwrap_or_else(|e| panic!("{name}: {e}"));
        let iwi = Iwi::parse(&data).unwrap_or_else(|e| panic!("{name}: {e:#}"));
        assert_eq!(iwi.read_ends[0], data.len(), "{name}: trailing bytes");
        for (i, &want) in header.level_ends.iter().enumerate() {
            // A level the file does not hold repeats the smallest one's end.
            let ends = &iwi.read_ends;
            let got = ends.get(i).copied().unwrap_or(*ends.last().unwrap());
            assert_eq!(want as usize, got, "{name}: level {i} end");
        }
        if header.is_cube() {
            assert!(iwi.levels.iter().all(|l| l.faces.len() == 6), "{name}");
        }
        if let IwiFormat::Wavelet(bitmap) = header.format {
            wavelet_levels_decode(name, &header, &iwi, bitmap);
        }
        let levels = iwi.levels.len();
        let img = iwi.into_image();
        assert_eq!(
            (img.width, img.height),
            (u32::from(header.width), u32::from(header.height))
        );
        match img.data {
            ImageData::Bc { mips, .. } => assert_eq!(mips.len(), levels),
            ImageData::Rgba8(px) => {
                assert_eq!(px.len(), img.width as usize * img.height as usize * 4)
            }
        }
        (format!("{:?}", header.format), header.is_cube())
    });
    let mut per_format: BTreeMap<&str, usize> = BTreeMap::new();
    for (format, _) in &images {
        *per_format.entry(format).or_default() += 1;
    }
    let cubes = images.iter().filter(|(_, cube)| *cube).count();
    eprintln!("{} iwi, {cubes} cubes; {per_format:?}", names.len());
    assert_eq!(per_format["Wavelet(1)"], 13);
    assert_eq!(per_format["Wavelet(2)"], 12);
    let wavelets = per_format.iter().filter(|(f, _)| f.starts_with("Wavelet"));
    assert_eq!(wavelets.map(|(_, n)| n).sum::<usize>(), 25);
    assert!(names.len() > 4000, "{} images", names.len());
}

fn wavelet_levels_decode(name: &str, header: &IwiHeader, iwi: &Iwi, bitmap: u8) {
    assert_eq!(iwi.levels.len() as u32, header.level_count(), "{name}");
    for (i, level) in iwi.levels.iter().enumerate() {
        let (w, h) = (u32::from(header.width) >> i, u32::from(header.height) >> i);
        assert_eq!((level.width, level.height), (w.max(1), h.max(1)), "{name}");
        assert_eq!(
            level.faces[0].len(),
            (level.width * level.height * 4) as usize,
            "{name}"
        );
    }
    let (mut lo, mut hi) = ([255u8; 4], [0u8; 4]);
    for p in iwi.levels[0].faces[0].as_chunks::<4>().0 {
        for c in 0..4 {
            lo[c] = lo[c].min(p[c]);
            hi[c] = hi[c].max(p[c]);
        }
    }
    // stored B G R A; popups_alpha is black, its picture all alpha
    assert!((0..4).any(|c| hi[c] - lo[c] > 64), "{name}: flat");
    if bitmap == 2 {
        assert_eq!(lo[3], 255, "{name}: format 7 alpha");
    }
}
