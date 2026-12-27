//! A CoD2 session's weapon files: `CS_WEAPONS`' list parsed once (`vcod_cod2::weapon`), with what
//! each consumer derives from a file.

use vcod_cod2::net::flags::{PMF_BINOCULARS, PMF_OFFHAND};
use vcod_cod2::net::{ConfigStrings, PlayerView};
use vcod_cod2::pmove::weapon::{WeaponParams, binocular_weapon};
use vcod_cod2::ps;
use vcod_cod2::weapon::WeaponDef;
use vcod_common::asset_source::AssetSource;

use crate::play::cod2_fx::WeaponFx;
use crate::play::cod2_gun::GunKeys;
use crate::play::cod2_recoil::kick_def;
use crate::play::cod2_view::SightDef;
use crate::play::recoil::KickDef;

/// One CS 7 weapon's file and the consumers' views of it.
pub struct LevelWeapon {
    pub def: WeaponDef,
    pub(crate) fx: WeaponFx,
    pub kick: KickDef,
    pub sight: (SightDef, GunKeys),
    /// Its row of [`LevelWeapons::params`].
    pub params: WeaponParams,
}

impl LevelWeapon {
    fn of(def: WeaponDef, params: WeaponParams) -> LevelWeapon {
        LevelWeapon {
            params,
            fx: WeaponFx::of(&def),
            kick: kick_def(&def),
            sight: (SightDef::of(&def), GunKeys::of(&def)),
            def,
        }
    }

    /// The model `key` (`worldModel`, `projectileModel`) names, `xmodel/` stripped.
    pub fn model(&self, key: &str) -> Option<&str> {
        let name = self.def.str(key).trim();
        Some(name.strip_prefix("xmodel/").unwrap_or(name)).filter(|n| !n.is_empty())
    }
}

/// Weapon `n` is `CS_WEAPONS`' `n`th name. [`Self::ensure`] rebuilds the table when CS 7 changes.
#[derive(Default)]
pub struct LevelWeapons {
    /// `None` before a build.
    cs7: Option<String>,
    /// By weapon index; 0 and a file that did not load are `None`.
    weapons: Vec<Option<LevelWeapon>>,
    /// The prediction's `PM_Weapon` table (`pmove::weapon::table_of`).
    params: Vec<Option<WeaponParams>>,
}

impl LevelWeapons {
    /// Reads `cs`'s weapon files unless the table holds them already.
    pub fn ensure(&mut self, fs: &dyn AssetSource, cs: &ConfigStrings) {
        let cs7 = cs.get(vcod_cod2::net::protocol::CS_WEAPONS);
        if self.cs7.as_deref() == Some(cs7) {
            return;
        }
        *self = Self::read(fs, cs);
    }

    pub(crate) fn read(fs: &dyn AssetSource, cs: &ConfigStrings) -> LevelWeapons {
        let cs7 = cs.get(vcod_cod2::net::protocol::CS_WEAPONS);
        let names: Vec<&str> = cs7.split(' ').collect();
        let defs: Vec<Option<WeaponDef>> = vcod_cod2::weapon::load_all(fs, &names)
            .into_iter()
            .zip(&names)
            .map(|(p, name)| match p {
                Ok(p) => Some(p.def),
                Err(e) => {
                    if !name.is_empty() {
                        log::warn!("cod2 weapon: {e:#}");
                    }
                    None
                }
            })
            .collect();
        let refs: Vec<Option<&WeaponDef>> = defs.iter().map(Option::as_ref).collect();
        let params = vcod_cod2::pmove::weapon::table_of(&names, &refs);
        let weapons = std::iter::once(None)
            .chain(
                defs.into_iter()
                    .zip(&params[1..])
                    .map(|(d, p)| Some(LevelWeapon::of(d?, p.clone()?))),
            )
            .collect();
        LevelWeapons {
            cs7: Some(cs7.to_string()),
            weapons,
            params,
        }
    }

    /// Weapon `index`'s file; `None` for 0, an index past the list or a
    /// file that did not load.
    pub fn get(&self, index: i32) -> Option<&LevelWeapon> {
        self.weapons.get(usize::try_from(index).ok()?)?.as_ref()
    }

    /// Weapon numbers and files, 1 up.
    pub fn iter(&self) -> impl Iterator<Item = (i32, &LevelWeapon)> {
        let numbered = self.weapons.iter().enumerate();
        numbered.filter_map(|(i, w)| Some((i as i32, w.as_ref()?)))
    }

    /// The file of the weapon CS 7 calls `name`.
    pub fn named(&self, name: &str) -> Option<&LevelWeapon> {
        self.weapons.iter().flatten().find(|w| w.def.name == name)
    }

    /// `BG_GetViewmodelWeaponIndex` (Mac 0x7b226): the first binoculars weapon under `pm_flags`
    /// 0x20000, the off hand's under 0x10, else `ps.weapon`.
    pub fn in_view(&self, ps: &PlayerView) -> i32 {
        if ps.pm_flags & PMF_BINOCULARS != 0 {
            i32::from(binocular_weapon(&self.params))
        } else if ps.pm_flags & PMF_OFFHAND != 0 {
            ps.raw.i32_at(ps!("offHandIndex"))
        } else {
            ps.weapon
        }
    }

    /// The prediction's weapon table, index 0 first.
    pub fn params(&self) -> &Vec<Option<WeaponParams>> {
        &self.params
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use vcod_common::pk3::Pk3Fs;

    /// Configstrings holding `CS_WEAPONS` as `names`.
    pub(crate) fn cs_weapons(names: &str) -> ConfigStrings {
        let gs = vcod_cod2::net::Gamestate2 {
            server_command_sequence: 0,
            configstrings: Default::default(),
            baselines: Default::default(),
            client_num: 0,
            checksum_feed: 0,
        };
        let mut cs = ConfigStrings::from_gamestate(&gs);
        let slot = vcod_cod2::net::protocol::CS_WEAPONS;
        cs.apply_command(format!("d {slot} {names}").as_bytes());
        cs
    }

    /// Weapon `n` is `files[n - 1]`: a name and its file's `\key\value` text past the `WEAPONFILE`
    /// tag.
    pub(crate) fn level(files: &[(&str, &str)]) -> LevelWeapons {
        let mut fs = Pk3Fs::empty();
        for (name, keys) in files {
            let text = format!("WEAPONFILE{keys}").into_bytes();
            fs.overlay(&format!("weapons/mp/{name}"), text);
        }
        let names: Vec<&str> = files.iter().map(|(n, _)| *n).collect();
        LevelWeapons::read(&fs, &cs_weapons(&names.join(" ")))
    }

    #[test]
    fn the_table_follows_cs_7() {
        let mut fs = Pk3Fs::empty();
        fs.overlay(
            "weapons/mp/a_mp",
            b"WEAPONFILE\\moveSpeedScale\\0.5".to_vec(),
        );
        fs.overlay(
            "weapons/mp/b_mp",
            b"WEAPONFILE\\moveSpeedScale\\0.25".to_vec(),
        );
        let mut w = LevelWeapons::default();
        w.ensure(&fs, &cs_weapons("a_mp  gone_mp b_mp"));
        assert!(w.get(0).is_none());
        assert_eq!(w.get(1).unwrap().def.float("moveSpeedScale"), 0.5);
        assert!(w.get(2).is_none(), "the gap");
        assert!(w.get(3).is_none(), "the missing file");
        assert_eq!(w.get(4).unwrap().def.float("moveSpeedScale"), 0.25);
        assert!(w.get(5).is_none());
        assert_eq!(w.params().len(), 5);
        w.ensure(&fs, &cs_weapons("b_mp"));
        assert_eq!(w.get(1).unwrap().def.float("moveSpeedScale"), 0.25);
        assert!(w.get(4).is_none());
    }

    /// CoD1's `\key\value` reader is the reference.
    #[test]
    fn stock_sound_keys_read_as_cod1s_reader_read_them() {
        let Some(fs) = vcod_common::testing::cod2_fs() else {
            return;
        };
        const KEYS: [&str; 28] = [
            "pickupSound",
            "ammoPickupSound",
            "projectileSound",
            "pullbackSound",
            "fireSound",
            "fireSoundPlayer",
            "lastShotSound",
            "lastShotSoundPlayer",
            "meleeSwipeSound",
            "rechamberSound",
            "rechamberSoundPlayer",
            "reloadSound",
            "reloadSoundPlayer",
            "reloadEmptySound",
            "reloadEmptySoundPlayer",
            "reloadStartSound",
            "reloadStartSoundPlayer",
            "reloadEndSound",
            "reloadEndSoundPlayer",
            "raiseSound",
            "putawaySound",
            "altSwitchSound",
            "projExplosionSound",
            "noteTrackSoundA",
            "noteTrackSoundB",
            "noteTrackSoundC",
            "noteTrackSoundD",
            "clipOnly",
        ];
        let names: Vec<String> = fs
            .list_prefix("weapons/mp/")
            .into_iter()
            .filter_map(|p| {
                p.rsplit('/')
                    .next()
                    .filter(|n| !n.is_empty())
                    .map(str::to_string)
            })
            .collect();
        assert!(names.len() >= 40, "{names:?}");
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let w = LevelWeapons::read(&fs, &cs_weapons(&refs.join(" ")));
        let mut named = 0;
        for (i, name) in names.iter().enumerate() {
            let text = fs.read(&format!("weapons/mp/{name}")).unwrap();
            let old = vcod_common::xmodel::parse_weapon(&vcod_common::text::latin1(&text));
            let def = &w.get(i as i32 + 1).unwrap_or_else(|| panic!("{name}")).def;
            for key in KEYS {
                let was = old.get(key).map(|v| v.trim()).filter(|v| !v.is_empty());
                if key == "clipOnly" {
                    assert_eq!(def.flag(key), was.is_some_and(|v| v != "0"), "{name}");
                    continue;
                }
                let now = Some(def.str(key).trim()).filter(|v| !v.is_empty());
                assert_eq!(now, was, "{name}: {key}");
                named += usize::from(now.is_some());
            }
        }
        assert!(named > 200, "{named}");
    }
}
