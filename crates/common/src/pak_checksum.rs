//! Pak checksums, the numbers `sv_paks` and `sv_referencedPaks` carry: an MD4
//! over the CRC-32s of a pk3's non-empty entries, folded to one word
//! (docs/research/cod11-server-handshake.md, "Pak checksums").

use crate::text::atoi;
use anyhow::{Context, Result, bail};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// One pak's two checksums. `checksum` is what the pak lists carry;
/// `pure` is the same MD4 with the map load's `checksumFeed` prepended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PakChecksums {
    pub checksum: i32,
    pub pure: i32,
}

/// The end-of-central-directory record's entry count, directories
/// included: `FS_LoadZipFile`'s `numfiles`, which `FS_Startup` prints
/// beside each pak.
pub fn entry_count(path: &Path) -> Result<usize> {
    let (buf, eocd, _) = end_record(&mut std::fs::File::open(path)?)?;
    Ok(u16::from_le_bytes([buf[eocd + 10], buf[eocd + 11]]) as usize)
}

/// The file's tail holding the end of central directory (22 bytes plus a
/// comment of at most 64 KiB), the record's offset in it, the file's length. `Err` on a zip64,
/// which the engines do not read and whose count of entries has no limit.
fn end_record(f: &mut (impl Read + Seek)) -> Result<(Vec<u8>, usize, u64)> {
    let len = f.seek(SeekFrom::End(0))?;
    let tail = len.min(2 << 16);
    f.seek(SeekFrom::Start(len - tail))?;
    let mut buf = vec![0u8; tail as usize];
    f.read_exact(&mut buf)?;
    let eocd = (0..buf.len().saturating_sub(21))
        .rev()
        .find(|&i| buf[i..i + 4] == *b"PK\x05\x06")
        .context("no end of central directory record")?;
    let ends = (20..=eocd).filter(|&i| buf[i..i + 4] == *b"PK\x05\x06");
    if ends
        .into_iter()
        .any(|i| buf[i - 20..i - 16] == *b"PK\x06\x07")
    {
        bail!("a zip64 archive");
    }
    Ok((buf, eocd, len))
}

/// The most bytes of a central directory: a reader holds it all, and its names again. CoD2's
/// `iw_13.iwd`, the largest, has 1.5 MB.
const MAX_DIRECTORY: usize = 16 << 20;

/// The central directory's CRC-32 of every entry whose uncompressed size is
/// not 0, in directory order: what `FS_LoadZipFile` feeds the checksum.
pub fn entry_crcs(mut f: impl Read + Seek) -> Result<Vec<u32>> {
    let (buf, eocd, len) = end_record(&mut f)?;
    let u16_at = |b: &[u8], o: usize| u16::from_le_bytes([b[o], b[o + 1]]) as usize;
    let u32_at = |b: &[u8], o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
    let count = u16_at(&buf, eocd + 10);
    let cd_size = u32_at(&buf, eocd + 12) as usize;
    let cd_off = u32_at(&buf, eocd + 16) as u64;
    if cd_size > MAX_DIRECTORY {
        bail!("its directory has {cd_size} bytes, over {MAX_DIRECTORY}");
    }
    if cd_off + cd_size as u64 > len {
        bail!("central directory past the end of the file");
    }
    f.seek(SeekFrom::Start(cd_off))?;
    let mut cd = vec![0u8; cd_size];
    f.read_exact(&mut cd)?;
    let mut crcs = Vec::with_capacity(count);
    let mut at = 0;
    for _ in 0..count {
        if at + 46 > cd.len() || cd[at..at + 4] != *b"PK\x01\x02" {
            bail!("bad central directory entry at {at}");
        }
        let crc = u32_at(&cd, at + 16);
        let size = u32_at(&cd, at + 24);
        if size > 0 {
            crcs.push(crc);
        }
        at += 46 + u16_at(&cd, at + 28) + u16_at(&cd, at + 30) + u16_at(&cd, at + 32);
    }
    Ok(crcs)
}

/// Both checksums of the pk3 at `path` for a map load's `checksum_feed`.
pub fn pak_checksums(path: &Path, checksum_feed: i32) -> Result<PakChecksums> {
    let f = std::fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let crcs = entry_crcs(std::io::BufReader::new(f))
        .with_context(|| format!("cannot read {}", path.display()))?;
    Ok(checksums_of(&crcs, checksum_feed))
}

/// `FS_LoadZipFile`'s two `Com_BlockChecksum`s over the header longs.
pub fn checksums_of(crcs: &[u32], checksum_feed: i32) -> PakChecksums {
    let mut longs = Vec::with_capacity(4 * (crcs.len() + 1));
    longs.extend_from_slice(&checksum_feed.to_le_bytes());
    for c in crcs {
        longs.extend_from_slice(&c.to_le_bytes());
    }
    PakChecksums {
        checksum: block_checksum(&longs[4..]),
        pure: block_checksum(&longs),
    }
}

/// `CL_SendPureChecksums` (CoDMP.exe 0x40fac0): `cp`, the pure checksums of the cgame's and the
/// ui's pak, `@`, those of every pak read from, then the key, `checksumFeed` XOR all of them XOR
/// their count. A non-zero `fs_fakeChkSum` follows each pass, outside the key (0x43c1ad..0x43c216).
pub fn pure_command(
    cgame: Option<i32>,
    ui: Option<i32>,
    general: &[i32],
    feed: i32,
    fake: i32,
) -> String {
    let mut s = String::from("cp ");
    let fake = |s: &mut String| {
        if fake != 0 {
            s.push_str(&format!("{fake} "));
        }
    };
    for c in [cgame, ui] {
        if let Some(c) = c {
            s.push_str(&format!("{c} "));
        }
        fake(&mut s);
    }
    s.push_str("@ ");
    let mut key = feed;
    for &g in general {
        s.push_str(&format!("{g} "));
        key ^= g;
    }
    fake(&mut s);
    s.push_str(&format!("{} ", key ^ general.len() as i32));
    s
}

/// `SV_VerifyPaks_f` (cod_lnxded 0x808674c); `args[0]` is `cp`. `cgame` and `ui` are the server's
/// pure checksums of the paks holding the two DLLs, `loaded` every one `sv_paks` lists. False is
/// retail's `pureAuthentic` 2.
pub fn verify_pure(
    args: &[&str],
    cgame: Option<i32>,
    ui: Option<i32>,
    loaded: &[i32],
    feed: i32,
) -> bool {
    let (Some(cgame), Some(ui)) = (cgame, ui) else {
        return false;
    };
    if args.len() <= 5
        || args[1].starts_with('@')
        || atoi(args[1]) != cgame
        || args[2].starts_with('@')
        || atoi(args[2]) != ui
        || !args[3].starts_with('@')
    {
        return false;
    }
    sums_match(&args[4..], loaded, feed)
}

/// The tail of a `cp`: distinct sums, each among `loaded`, then `feed` XOR all of them XOR their
/// count. `tail` holds at least the last number.
fn sums_match(tail: &[&str], loaded: &[i32], feed: i32) -> bool {
    let tail: Vec<i32> = tail.iter().map(|a| atoi(a)).collect();
    let (sums, key) = tail.split_at(tail.len() - 1);
    for (i, s) in sums.iter().enumerate() {
        if sums[..i].contains(s) || !loaded.contains(s) {
            return false;
        }
    }
    let k = sums.iter().fold(feed, |k, s| k ^ s);
    (k ^ sums.len() as i32) == key[0]
}

/// `Com_BlockChecksum`: the MD4 digest's four little-endian words XORed.
fn block_checksum(data: &[u8]) -> i32 {
    let [a, b, c, d] = md4(data);
    (a ^ b ^ c ^ d) as i32
}

/// RFC 1320 MD4, as four little-endian state words.
fn md4(data: &[u8]) -> [u32; 4] {
    let mut msg = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_le_bytes());
    let mut s = [0x6745_2301u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    for block in msg.as_chunks::<64>().0 {
        let x: Vec<u32> = block
            .as_chunks::<4>()
            .0
            .iter()
            .map(|w| u32::from_le_bytes(*w))
            .collect();
        let [mut a, mut b, mut c, mut d] = s;
        let f = |x: u32, y: u32, z: u32| (x & y) | (!x & z);
        let g = |x: u32, y: u32, z: u32| (x & y) | (x & z) | (y & z);
        let h = |x: u32, y: u32, z: u32| x ^ y ^ z;
        for i in 0..16 {
            let r = [3, 7, 11, 19][i % 4];
            let (v, w, y, z) = rot(i, a, b, c, d);
            let n = v.wrapping_add(f(w, y, z)).wrapping_add(x[i]).rotate_left(r);
            set(i, &mut a, &mut b, &mut c, &mut d, n);
        }
        for (i, k) in [0, 4, 8, 12, 1, 5, 9, 13, 2, 6, 10, 14, 3, 7, 11, 15]
            .into_iter()
            .enumerate()
        {
            let r = [3, 5, 9, 13][i % 4];
            let (v, w, y, z) = rot(i, a, b, c, d);
            let n = v
                .wrapping_add(g(w, y, z))
                .wrapping_add(x[k])
                .wrapping_add(0x5a82_7999)
                .rotate_left(r);
            set(i, &mut a, &mut b, &mut c, &mut d, n);
        }
        for (i, k) in [0, 8, 4, 12, 2, 10, 6, 14, 1, 9, 5, 13, 3, 11, 7, 15]
            .into_iter()
            .enumerate()
        {
            let r = [3, 9, 11, 15][i % 4];
            let (v, w, y, z) = rot(i, a, b, c, d);
            let n = v
                .wrapping_add(h(w, y, z))
                .wrapping_add(x[k])
                .wrapping_add(0x6ed9_eba1)
                .rotate_left(r);
            set(i, &mut a, &mut b, &mut c, &mut d, n);
        }
        s = [
            s[0].wrapping_add(a),
            s[1].wrapping_add(b),
            s[2].wrapping_add(c),
            s[3].wrapping_add(d),
        ];
    }
    s
}

/// Step `i`'s operands: the word it writes, then the three it mixes, cycling
/// a, d, c, b.
fn rot(i: usize, a: u32, b: u32, c: u32, d: u32) -> (u32, u32, u32, u32) {
    match i % 4 {
        0 => (a, b, c, d),
        1 => (d, a, b, c),
        2 => (c, d, a, b),
        _ => (b, c, d, a),
    }
}

fn set(i: usize, a: &mut u32, b: &mut u32, c: &mut u32, d: &mut u32, n: u32) {
    match i % 4 {
        0 => *a = n,
        1 => *d = n,
        2 => *c = n,
        _ => *b = n,
    }
}

/// CoD2's and CoD4's `cp` (cod2_lnxded 0x8065c36, iw3mp.exe 0x46a0f0): `@`, each pure checksum,
/// then `checksumFeed` XOR all of them XOR their count, every number `"%i "`. No module checksums,
/// unlike 1.1.
pub fn iwd_cp_command(sums: &[i32], checksum_feed: i32) -> String {
    let mut s = String::from("cp @ ");
    let mut key = checksum_feed;
    for &c in sums {
        s.push_str(&format!("{c} "));
        key ^= c;
    }
    s.push_str(&format!("{} ", key ^ sums.len() as i32));
    s
}

/// `SV_VerifyIwds_f` (cod2_lnxded 0x8090534, cod4_lnxded 0x817059c, 0x8170634); `args[0]` is `cp`.
/// The sums must be distinct and each among the server's `loaded` ones. True is retail's
/// `pureAuthentic` 1.
pub fn verify_iwd_cp(args: &[&str], loaded: &[i32], checksum_feed: i32) -> bool {
    if args.len() < 3 || !args[1].starts_with('@') {
        return false;
    }
    sums_match(&args[2..], loaded, checksum_feed)
}

/// `FS_iwIwd` (cod2_lnxded 0x8065324, cod4_lnxded 0x81286c2): `<base>/iw_00` .. `iw_24` compared
/// whole, case and slash folded, so a name with `.iwd` never matches, or `<base>/localized_` with
/// `_iw00` .. `_iw24` in the rest.
pub fn fs_iw_iwd(name: &str, base: &str) -> bool {
    let fold = |s: &str| s.to_ascii_lowercase().replace('\\', "/");
    let name = fold(name);
    let base = fold(base);
    if (0..25).any(|n| name == format!("{base}/iw_{n:02}")) {
        return true;
    }
    let Some(at) = name.find("localized_") else {
        return false;
    };
    let (head, rest) = name.split_at(at + "localized_".len());
    head == format!("{base}/localized_") && (0..25).any(|n| rest.contains(&format!("_iw{n:02}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The server reads a `cp`'s numbers through `atoi`: trailing junk
    /// after a sum still counts it (cod4_lnxded 0x8170634).
    #[test]
    fn a_cp_number_reads_as_atoi() {
        let feed = 0x1234;
        let key = feed ^ 77 ^ 1;
        assert!(verify_iwd_cp(
            &["cp", "@", "77x", &key.to_string()],
            &[77],
            feed
        ));
        // 1.1's `cp` too (cod_lnxded 0x808681e, a 32-bit strtol).
        let key = (feed ^ i32::MAX ^ 1).to_string();
        let args = ["cp", "11", "22", "@", "99999999999", &key];
        assert!(
            verify_pure(&args, Some(11), Some(22), &[i32::MAX], feed),
            "a sum past i32 reads as i32::MAX"
        );
        assert!(!verify_iwd_cp(
            &["cp", "@", "x77", &key.to_string()],
            &[77],
            feed
        ));
    }

    #[test]
    fn fs_iw_iwd_takes_the_stock_names_only() {
        assert!(fs_iw_iwd("main/iw_00", "main"));
        assert!(fs_iw_iwd("MAIN\\IW_24", "main"));
        assert!(!fs_iw_iwd("main/iw_25", "main"));
        // The whole-name compare: with `.iwd` it is not stock.
        assert!(!fs_iw_iwd("main/iw_00.iwd", "main"));
        assert!(fs_iw_iwd("main/localized_english_iw07", "main"));
        assert!(fs_iw_iwd("main/localized_english_iw07.iwd", "main"));
        assert!(!fs_iw_iwd("main/localized_english_x", "main"));
        assert!(!fs_iw_iwd("mod/iw_00", "main"));
        assert!(!fs_iw_iwd("main/zzz_test", "main"));
    }

    #[test]
    fn cp_round_trips_through_the_server_check() {
        let feed = 0x1234_5678;
        let cp = iwd_cp_command(&[-5, 77], feed);
        assert_eq!(cp, format!("cp @ -5 77 {} ", feed ^ -5 ^ 77 ^ 2));
        let args: Vec<&str> = cp.split_whitespace().collect();
        assert!(verify_iwd_cp(&args, &[77, -5, 9], feed));
        assert!(!verify_iwd_cp(&args, &[77], feed));
        assert!(!verify_iwd_cp(&args, &[77, -5], feed ^ 1));
        // Nothing referenced still passes: the key alone.
        let bare = iwd_cp_command(&[], feed);
        assert_eq!(bare, format!("cp @ {feed} "));
        let args: Vec<&str> = bare.split_whitespace().collect();
        assert!(verify_iwd_cp(&args, &[], feed));
        // A repeated sum fails.
        let dup = iwd_cp_command(&[77, 77], feed);
        let args: Vec<&str> = dup.split_whitespace().collect();
        assert!(!verify_iwd_cp(&args, &[77], feed));
    }

    fn hex(s: [u32; 4]) -> String {
        s.iter()
            .flat_map(|w| w.to_le_bytes())
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    #[test]
    fn md4_matches_rfc_1320() {
        assert_eq!(hex(md4(b"")), "31d6cfe0d16ae931b73c59d7e0c089c0");
        assert_eq!(hex(md4(b"abc")), "a448017aaf21d8525fc10ae87aa6729d");
        assert_eq!(
            hex(md4(
                b"12345678901234567890123456789012345678901234567890123456789012345678901234567890"
            )),
            "e33b4ddc9c38f2199c3e7b164fcc0536"
        );
    }

    #[test]
    fn entry_crcs_skip_empty_entries() {
        use std::io::Write;
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default();
        w.add_directory("maps/", opts).unwrap();
        w.start_file("maps/a.txt", opts).unwrap();
        w.write_all(b"hello").unwrap();
        w.start_file("empty.txt", opts).unwrap();
        w.set_comment("a trailing comment").unwrap();
        let mut buf = w.finish().unwrap();
        buf.set_position(0);
        assert_eq!(entry_crcs(buf).unwrap(), vec![0x3610_a686]);
    }

    #[test]
    fn a_pure_command_verifies_and_a_tampered_one_does_not() {
        let cmd = pure_command(Some(11), Some(22), &[5, -7, 9], 0x1234, 0);
        assert_eq!(
            cmd,
            format!("cp 11 22 @ 5 -7 9 {} ", 0x1234 ^ 5 ^ -7 ^ 9 ^ 3)
        );
        let args: Vec<&str> = cmd.split_whitespace().collect();
        let loaded = [9, 5, -7, 100];
        assert!(verify_pure(&args, Some(11), Some(22), &loaded, 0x1234));
        assert!(
            !verify_pure(&args, Some(11), Some(22), &loaded, 0x1235),
            "feed"
        );
        assert!(
            !verify_pure(&args, Some(11), Some(23), &loaded, 0x1234),
            "ui pak"
        );
        assert!(
            !verify_pure(&args, Some(11), None, &loaded, 0x1234),
            "no ui pak"
        );
        assert!(
            !verify_pure(&args, Some(11), Some(22), &[5, -7], 0x1234),
            "unknown pak"
        );
        let dup = pure_command(Some(11), Some(22), &[5, 5], 0x1234, 0);
        let dup: Vec<&str> = dup.split_whitespace().collect();
        assert!(
            !verify_pure(&dup, Some(11), Some(22), &loaded, 0x1234),
            "duplicate"
        );
        let none = pure_command(Some(11), Some(22), &[], 0x1234, 0);
        let none: Vec<&str> = none.split_whitespace().collect();
        assert!(
            !verify_pure(&none, Some(11), Some(22), &loaded, 0x1234),
            "argc 5"
        );
        // A loose read off the list: the fake after each pass fails the ui
        // token, as a pure server reads it.
        let faked = pure_command(Some(11), Some(22), &[5, -7, 9], 0x1234, 77);
        assert_eq!(
            faked,
            format!("cp 11 77 22 77 @ 5 -7 9 77 {} ", 0x1234 ^ 5 ^ -7 ^ 9 ^ 3)
        );
        let faked: Vec<&str> = faked.split_whitespace().collect();
        assert!(!verify_pure(&faked, Some(11), Some(22), &loaded, 0x1234));
    }

    /// The server's fixture configstrings/mp_carentan-dm.txt, when the install has the same paks.
    #[test]
    fn stock_paks_match_retail() {
        let dir = crate::testing::game_dir().join("main");
        if !dir.join("pak5.pk3").is_file() {
            return;
        }
        for (pak, want) in [
            ("pak1.pk3", 1_265_884_747),
            ("pak2.pk3", 616_334_813),
            ("pak3.pk3", 918_160_098),
            ("pak4.pk3", -1_825_805_837),
            ("pak5.pk3", 77_111_478),
        ] {
            let got = pak_checksums(&dir.join(pak), 0).unwrap();
            assert_eq!(got.checksum, want, "{pak}");
        }
    }
}
