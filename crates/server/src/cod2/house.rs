//! CoD2 server housekeeping (docs/research/cod2-protocol.md 17): the
//! timeouts' defaults and the UDP download with its www redirect.

use super::Cod2Game;
use crate::engine::download::{DownloadFile, DownloadWire};

/// `sv_timeout`, `sv_zombietime` and `sv_reconnectlimit` defaults, seconds
/// (`SV_Init` 0x8093adc).
pub const TIMEOUT_S: &str = "240";
pub const ZOMBIETIME_S: &str = "2";
pub const RECONNECT_LIMIT_S: &str = "3";
pub use crate::engine::download::DownloadCvars;

/// CoD2's `svc_download` shapes (0x808fd64) and its `wwwdl` drops
/// (`SV_WWWDownload_f` 0x808f97c).
impl DownloadWire for Cod2Game {
    const UNEXPECTED: &'static str = "PC_PATCH_1_1_UNEXPECTEDDOWLOADMESSAGE";
    const DISCONNECTED: &'static str = "PC_PATCH_1_1_DOWNLOADDISCONNECTED";
    const REDIRECT_FIRST: bool = true;
    const OP: u8 = vcod_cod2::net::ops::Svc::Download as u8;
}

/// `FS_SV_FOpenFileRead` (0x8064558) for a download: under `<fs_homepath>`, then
/// `<fs_basepath>`, runs of `/` and `\` folded (0x809eab0). vcod's own (cod2-protocol.md
/// 17.5): only an `.iwd`, no `..`, colon or control character; retail serves any file.
pub fn open_download(homepath: &str, basepath: &str, name: &str) -> Option<DownloadFile> {
    DownloadFile::open(&download_path(homepath, basepath, name)?)
}

/// The file [`open_download`] opens.
fn download_path(homepath: &str, basepath: &str, name: &str) -> Option<std::path::PathBuf> {
    let parts: Vec<&str> = name
        .split(['/', '\\'])
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    let rel = vcod_common::game_dir::confined_rel_path(&parts.join("/"))?;
    if !rel
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("iwd"))
    {
        return None;
    }
    let base = (!basepath.eq_ignore_ascii_case(homepath)).then_some(basepath);
    [Some(homepath), base]
        .into_iter()
        .flatten()
        .filter(|root| !root.is_empty())
        .map(|root| vcod_common::game_dir::resolve_ci(std::path::Path::new(root), &rel))
        .find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// cod2-protocol.md 17.5: the home path, then the base path.
    #[test]
    fn download_names_open_as_retail_bar_vcod_s_refusals() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        let (home, base) = (dir.join("home"), dir.join("base"));
        std::fs::create_dir_all(home.join("main")).unwrap();
        std::fs::create_dir_all(base.join("main")).unwrap();
        std::fs::write(home.join("main/zz_ok.iwd"), b"inside main").unwrap();
        std::fs::write(base.join("main/only_base.IWD"), b"base").unwrap();
        std::fs::write(dir.join("secret.iwd"), b"outside").unwrap();
        for other in ["zz_ok.txt", "server.cfg", "games_mp.log"] {
            std::fs::write(home.join("main").join(other), b"not an iwd").unwrap();
        }
        let (h, b) = (home.to_string_lossy(), base.to_string_lossy());
        let read = |p: std::path::PathBuf| std::fs::read(p).unwrap();
        let open = |name: &str| download_path(&h, &b, name).map(read);
        let served = Some(b"inside main".to_vec());
        // Retail's folding (live on `main/zz_ok.txt` and `main\zz_ok.txt`).
        assert_eq!(open("main/zz_ok.iwd"), served);
        assert_eq!(open("main\\zz_ok.iwd"), served);
        assert_eq!(open("/main//zz_ok.iwd"), served);
        assert_eq!(open("main/./zz_ok.iwd"), served);
        assert_eq!(open("main/only_base.IWD"), Some(b"base".to_vec()));
        assert_eq!(open("main/nothere.iwd"), None);
        // An empty home path is no root: the base serves.
        assert_eq!(
            download_path("", &b, "main/only_base.IWD").map(read),
            Some(b"base".to_vec())
        );
        // vcod's: retail serves any file, `../secret.iwd` and, with the two
        // paths equal, any file from the filesystem root.
        assert_eq!(open("main/zz_ok.txt"), None);
        assert_eq!(open("main/server.cfg"), None);
        assert_eq!(open("main/games_mp.log"), None);
        assert_eq!(open("../secret.iwd"), None);
        assert_eq!(open("main/../../secret.iwd"), None);
        assert_eq!(open("..\\secret.iwd"), None);
        let abs = dir.join("secret.iwd").to_string_lossy().into_owned();
        assert_eq!(open(&abs), None);
        assert_eq!(download_path(&h, &h, &abs), None);
        // A drive prefix would replace the root on Windows.
        assert_eq!(open("C:main/zz_ok.iwd"), None);
        assert_eq!(open("D:\\Users\\x.iwd"), None);
        assert_eq!(open("main/zz_ok.iwd:s"), None);
        assert_eq!(open("main"), None);
        assert_eq!(open(""), None);
        assert_eq!(open("."), None);
    }
}
