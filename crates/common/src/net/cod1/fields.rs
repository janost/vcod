//! The netfields by name, resolved at compile time. A descriptor keeps each
//! enum's slots in its own tables ([`Cod1Wire::entity_slots`],
//! `player_slots`, `client_slots`), so a read or a write is one table load.
//! A name no protocol has fails the build; one that this protocol lacks (UO
//! dropped `gunfx`, 1.1 has no sprint fields) reads 0 and is not written.

use super::{Cod1Wire, fields_v1, fields_v6, fields_v22};
use crate::net::codec::NetField;

/// The slot of a field the protocol lacks.
const ABSENT: u8 = 0xff;

const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut k = 0;
    while k < a.len() {
        if a[k] != b[k] {
            return false;
        }
        k += 1;
    }
    true
}

const fn position(table: &[NetField], name: &str) -> u8 {
    let mut i = 0;
    while i < table.len() {
        if same(table[i].name, name) {
            assert!(i < ABSENT as usize);
            return i as u8;
        }
        i += 1;
    }
    ABSENT
}

/// A name's slot. CoD2's table, which a CoD2 or CoD4 host's entities sit in,
/// spells 1.1's `_union.scale` plain `scale`.
const fn slot_of(table: &[NetField], name: &str) -> u8 {
    let i = position(table, name);
    if i == ABSENT && same(name, "_union.scale") {
        return position(table, "scale");
    }
    i
}

macro_rules! wire_fields {
    ($(#[$doc:meta])* $ty:ident in $slots:ident, [$($table:expr),*] { $($var:ident $name:literal,)* }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        pub enum $ty {
            $(#[doc = concat!("`", $name, "`")] $var,)*
        }

        impl $ty {
            pub const ALL: &'static [$ty] = &[$($ty::$var,)*];
            pub const COUNT: usize = Self::ALL.len();

            /// The netfield's name.
            pub const fn name(self) -> &'static str {
                match self {
                    $($ty::$var => $name,)*
                }
            }

            /// Each field's index into `table`, for a descriptor's slots.
            pub const fn slots(table: &[NetField]) -> [u8; Self::COUNT] {
                let mut out = [ABSENT; Self::COUNT];
                let mut i = 0;
                while i < Self::COUNT {
                    out[i] = slot_of(table, Self::ALL[i].name());
                    i += 1;
                }
                out
            }

            /// The field's index into `p`'s table, `None` if `p` lacks it.
            #[inline]
            pub fn slot(self, p: &Cod1Wire) -> Option<usize> {
                let i = p.$slots[self as usize];
                (i != ABSENT).then_some(usize::from(i))
            }
        }

        const _: () = {
            let mut i = 0;
            while i < $ty::COUNT {
                assert!(
                    $(slot_of($table, $ty::ALL[i].name()) != ABSENT)||*,
                    "no protocol has this netfield"
                );
                i += 1;
            }
        };
    };
}

wire_fields! {
    /// The words of an [`EntityState`](crate::net::msg::EntityState).
    EsField in entity_slots, [fields_v1::ENTITY_FIELDS, fields_v22::ENTITY_FIELDS] {
        PosTrTime "pos.trTime",
        PosTrBase0 "pos.trBase[0]",
        PosTrBase1 "pos.trBase[1]",
        PosTrBase2 "pos.trBase[2]",
        PosTrDelta0 "pos.trDelta[0]",
        PosTrDelta1 "pos.trDelta[1]",
        PosTrDelta2 "pos.trDelta[2]",
        Angles2_0 "angles2[0]",
        Angles2_1 "angles2[1]",
        Angles2_2 "angles2[2]",
        AposTrBase0 "apos.trBase[0]",
        AposTrBase1 "apos.trBase[1]",
        AposTrBase2 "apos.trBase[2]",
        EventSequence "eventSequence",
        EType "eType",
        EFlags "eFlags",
        GroundEntityNum "groundEntityNum",
        LegsAnim "legsAnim",
        ClientNum "clientNum",
        Events0 "events[0]",
        Events1 "events[1]",
        Events2 "events[2]",
        Events3 "events[3]",
        Index "index",
        EventParm "eventParm",
        TorsoAnim "torsoAnim",
        SurfType "surfType",
        Scale "_union.scale",
        OtherEntityNum "otherEntityNum",
        FWaistPitch "fWaistPitch",
        PosTrType "pos.trType",
        FTorsoHeight "fTorsoHeight",
        FTorsoPitch "fTorsoPitch",
        AposTrType "apos.trType",
        Solid "solid",
        Weapon "weapon",
        AposTrTime "apos.trTime",
        AposTrDelta0 "apos.trDelta[0]",
        AposTrDelta1 "apos.trDelta[1]",
        AposTrDelta2 "apos.trDelta[2]",
        EventParms0 "eventParms[0]",
        EventParms1 "eventParms[1]",
        EventParms2 "eventParms[2]",
        EventParms3 "eventParms[3]",
        PosTrDuration "pos.trDuration",
        AnimMovetype "animMovetype",
        Leanf "leanf",
        LoopSound "loopSound",
        AttackerEntityNum "attackerEntityNum",
        IHeadIcon "iHeadIcon",
        IHeadIconTeam "iHeadIconTeam",
        AposTrDuration "apos.trDuration",
        Time "time",
        Time2 "time2",
        Origin2_0 "origin2[0]",
        Origin2_1 "origin2[1]",
        Origin2_2 "origin2[2]",
        ConstantLight "constantLight",
        DmgFlags "dmgFlags",
        Xmodel "xmodel",
    }
}

wire_fields! {
    /// The words of a [`PlayerState`](crate::net::msg::PlayerState).
    PsField in player_slots, [fields_v1::PLAYER_FIELDS, fields_v6::PLAYER_FIELDS, fields_v22::PLAYER_FIELDS] {
        CommandTime "commandTime",
        Origin0 "origin[0]",
        Origin1 "origin[1]",
        Origin2 "origin[2]",
        Viewangles0 "viewangles[0]",
        Viewangles1 "viewangles[1]",
        Viewangles2 "viewangles[2]",
        ICompassFriendInfo "iCompassFriendInfo",
        EFlags "eFlags",
        BobCycle "bobCycle",
        ViewHeightCurrent "viewHeightCurrent",
        EventSequence "eventSequence",
        LegsAnim "legsAnim",
        PmFlags "pm_flags",
        DeltaAngles0 "delta_angles[0]",
        DeltaAngles1 "delta_angles[1]",
        DeltaAngles2 "delta_angles[2]",
        Velocity0 "velocity[0]",
        Velocity1 "velocity[1]",
        Velocity2 "velocity[2]",
        Speed "speed",
        Mins0 "mins[0]",
        Mins1 "mins[1]",
        Mins2 "mins[2]",
        Maxs0 "maxs[0]",
        Maxs1 "maxs[1]",
        Maxs2 "maxs[2]",
        ProneViewHeight "proneViewHeight",
        CrouchViewHeight "crouchViewHeight",
        StandViewHeight "standViewHeight",
        DeadViewHeight "deadViewHeight",
        WalkSpeedScale "walkSpeedScale",
        RunSpeedScale "runSpeedScale",
        ProneSpeedScale "proneSpeedScale",
        CrouchSpeedScale "crouchSpeedScale",
        StrafeSpeedScale "strafeSpeedScale",
        BackSpeedScale "backSpeedScale",
        LeanSpeedScale "leanSpeedScale",
        Friction "friction",
        GroundEntityNum "groundEntityNum",
        ViewHeightTarget "viewHeightTarget",
        Events0 "events[0]",
        Events1 "events[1]",
        Events2 "events[2]",
        Events3 "events[3]",
        Weapons0 "weapons[0]",
        Weapons1 "weapons[1]",
        Weapons2 "weapons[2]",
        Weapons3 "weapons[3]",
        Weaponslots0 "weaponslots[0]",
        Weaponslots4 "weaponslots[4]",
        Gravity "gravity",
        ServerCursorHintString "serverCursorHintString",
        ViewmodelIndex "viewmodelIndex",
        Weapon "weapon",
        MovementDir "movementDir",
        ViewHeightLerpTarget "viewHeightLerpTarget",
        ProneDirection "proneDirection",
        AimSpreadScale "aimSpreadScale",
        WeapAnim "weapAnim",
        JumpTime "jumpTime",
        WeaponTime "weaponTime",
        ProneTorsoPitch "proneTorsoPitch",
        ProneDirectionPitch "proneDirectionPitch",
        FTorsoPitch "fTorsoPitch",
        FWaistPitch "fWaistPitch",
        FTorsoHeight "fTorsoHeight",
        Weaponstate "weaponstate",
        TorsoTimer "torsoTimer",
        TorsoAnim "torsoAnim",
        EventParms0 "eventParms[0]",
        EventParms1 "eventParms[1]",
        EventParms2 "eventParms[2]",
        EventParms3 "eventParms[3]",
        VLadderVec0 "vLadderVec[0]",
        VLadderVec1 "vLadderVec[1]",
        VLadderVec2 "vLadderVec[2]",
        ViewHeightLerpDown "viewHeightLerpDown",
        WeaponDelay "weaponDelay",
        ViewHeightLerpTime "viewHeightLerpTime",
        FWeaponPosFrac "fWeaponPosFrac",
        PmType "pm_type",
        LegsTimer "legsTimer",
        FJumpPeak "fJumpPeak",
        Leanf "leanf",
        DamageEvent "damageEvent",
        DamageYaw "damageYaw",
        DamagePitch "damagePitch",
        DamageCount "damageCount",
        Weaponrechamber0 "weaponrechamber[0]",
        Weaponrechamber1 "weaponrechamber[1]",
        Weaponrechamber2 "weaponrechamber[2]",
        Weaponrechamber3 "weaponrechamber[3]",
        GrenadeTimeLeft "grenadeTimeLeft",
        PmTime "pm_time",
        IFoliageSoundTime "iFoliageSoundTime",
        DeltaTime "deltaTime",
        ServerCursorHint "serverCursorHint",
        ServerCursorHintVal "serverCursorHintVal",
        ShellshockIndex "shellshockIndex",
        ShellshockTime "shellshockTime",
        ShellshockDuration "shellshockDuration",
        ClientNum "clientNum",
        ViewHeightLerpPosAdj "viewHeightLerpPosAdj",
        Viewlocked "viewlocked",
        ViewlockedEntNum "viewlocked_entNum",
        Gunfx "gunfx",
        ICompassTankInfo "iCompassTankInfo",
        SprintSpeedScale "sprintSpeedScale",
        FatigueScale "fatigueScale",
        LastSprintTime "lastSprintTime",
        IFatigueSoundTime "iFatigueSoundTime",
        VehPos "vehPos",
        VehType "vehType",
        VehMotion "vehMotion",
    }
}

wire_fields! {
    /// The words of a [`ClientState`](crate::net::msg::ClientState).
    CsField in client_slots, [fields_v1::CLIENT_FIELDS] {
        Team "team",
        Name0 "name[0]",
        Name4 "name[4]",
        Name8 "name[8]",
        Name12 "name[12]",
        Name16 "name[16]",
        Name20 "name[20]",
        Name24 "name[24]",
        Name28 "name[28]",
        AttachModelIndex0 "attachModelIndex[0]",
        AttachModelIndex1 "attachModelIndex[1]",
        AttachModelIndex2 "attachModelIndex[2]",
        AttachModelIndex3 "attachModelIndex[3]",
        AttachModelIndex4 "attachModelIndex[4]",
        AttachModelIndex5 "attachModelIndex[5]",
        Modelindex "modelindex",
        AttachTagIndex0 "attachTagIndex[0]",
        AttachTagIndex1 "attachTagIndex[1]",
        AttachTagIndex2 "attachTagIndex[2]",
        AttachTagIndex3 "attachTagIndex[3]",
        AttachTagIndex4 "attachTagIndex[4]",
        AttachTagIndex5 "attachTagIndex[5]",
    }
}

/// The array fields, by element.
impl EsField {
    pub const POS_TR_BASE: [EsField; 3] = [Self::PosTrBase0, Self::PosTrBase1, Self::PosTrBase2];
    pub const POS_TR_DELTA: [EsField; 3] =
        [Self::PosTrDelta0, Self::PosTrDelta1, Self::PosTrDelta2];
    pub const APOS_TR_BASE: [EsField; 3] =
        [Self::AposTrBase0, Self::AposTrBase1, Self::AposTrBase2];
    pub const APOS_TR_DELTA: [EsField; 3] =
        [Self::AposTrDelta0, Self::AposTrDelta1, Self::AposTrDelta2];
    pub const ORIGIN2: [EsField; 3] = [Self::Origin2_0, Self::Origin2_1, Self::Origin2_2];
    pub const ANGLES2: [EsField; 3] = [Self::Angles2_0, Self::Angles2_1, Self::Angles2_2];
    pub const EVENTS: [EsField; 4] = [Self::Events0, Self::Events1, Self::Events2, Self::Events3];
    pub const EVENT_PARMS: [EsField; 4] = [
        Self::EventParms0,
        Self::EventParms1,
        Self::EventParms2,
        Self::EventParms3,
    ];
}

/// The array fields, by element.
impl PsField {
    pub const ORIGIN: [PsField; 3] = [Self::Origin0, Self::Origin1, Self::Origin2];
    pub const VELOCITY: [PsField; 3] = [Self::Velocity0, Self::Velocity1, Self::Velocity2];
    pub const VIEWANGLES: [PsField; 3] = [Self::Viewangles0, Self::Viewangles1, Self::Viewangles2];
    /// In usercmd angle order [pitch, yaw, roll].
    pub const DELTA_ANGLES: [PsField; 3] =
        [Self::DeltaAngles0, Self::DeltaAngles1, Self::DeltaAngles2];
    pub const V_LADDER_VEC: [PsField; 3] =
        [Self::VLadderVec0, Self::VLadderVec1, Self::VLadderVec2];
    pub const MINS: [PsField; 3] = [Self::Mins0, Self::Mins1, Self::Mins2];
    pub const MAXS: [PsField; 3] = [Self::Maxs0, Self::Maxs1, Self::Maxs2];
    pub const EVENTS: [PsField; 4] = [Self::Events0, Self::Events1, Self::Events2, Self::Events3];
    pub const EVENT_PARMS: [PsField; 4] = [
        Self::EventParms0,
        Self::EventParms1,
        Self::EventParms2,
        Self::EventParms3,
    ];
    pub const WEAPONS: [PsField; 4] = [
        Self::Weapons0,
        Self::Weapons1,
        Self::Weapons2,
        Self::Weapons3,
    ];
}

/// The array fields, by element.
impl CsField {
    /// The 32-byte name, a word at a time.
    pub const NAME: [CsField; 8] = [
        Self::Name0,
        Self::Name4,
        Self::Name8,
        Self::Name12,
        Self::Name16,
        Self::Name20,
        Self::Name24,
        Self::Name28,
    ];
    pub const ATTACH_MODEL_INDEX: [CsField; 6] = [
        Self::AttachModelIndex0,
        Self::AttachModelIndex1,
        Self::AttachModelIndex2,
        Self::AttachModelIndex3,
        Self::AttachModelIndex4,
        Self::AttachModelIndex5,
    ];
    pub const ATTACH_TAG_INDEX: [CsField; 6] = [
        Self::AttachTagIndex0,
        Self::AttachTagIndex1,
        Self::AttachTagIndex2,
        Self::AttachTagIndex3,
        Self::AttachTagIndex4,
        Self::AttachTagIndex5,
    ];
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::msg::{ClientState, EntityState, PlayerState};

    /// Every protocol's slots are its own tables', and the only fields one
    /// of them lacks are the ones named here: what reads 0 there and is
    /// never written.
    #[test]
    fn slots_match_the_tables() {
        for p in Cod1Wire::ALL {
            let mut absent = Vec::new();
            for &f in EsField::ALL {
                assert_eq!(f.slot(p), EntityState::field_index(p, f.name()));
                absent.extend(f.slot(p).is_none().then_some(f.name()));
            }
            for &f in PsField::ALL {
                assert_eq!(f.slot(p), PlayerState::field_index(p, f.name()));
                absent.extend(f.slot(p).is_none().then_some(f.name()));
            }
            for &f in CsField::ALL {
                assert_eq!(f.slot(p), ClientState::field_index(p, f.name()));
                absent.extend(f.slot(p).is_none().then_some(f.name()));
            }
            let expected: &[&str] = if p.is_uo() {
                &["gunfx"]
            } else {
                &[
                    "xmodel",
                    "weapons[2]",
                    "weapons[3]",
                    "weaponrechamber[2]",
                    "weaponrechamber[3]",
                    "iCompassTankInfo",
                    "sprintSpeedScale",
                    "fatigueScale",
                    "lastSprintTime",
                    "iFatigueSoundTime",
                    "vehPos",
                    "vehType",
                    "vehMotion",
                ]
            };
            assert_eq!(absent, expected, "protocol {}", p.transport.version);
        }
    }

    /// The enums name every word the tables hold.
    #[test]
    fn every_netfield_has_a_name() {
        for p in Cod1Wire::ALL {
            let named =
                |n: usize, slots: &[u8]| slots.iter().filter(|&&s| s != ABSENT).count() == n;
            assert!(named(p.entity_fields.len(), &p.entity_slots));
            assert!(named(p.player_fields.len(), &p.player_slots));
            assert!(named(p.client_fields.len(), &p.client_slots));
        }
    }
}
