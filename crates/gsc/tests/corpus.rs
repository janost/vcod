//! Stock-pak census for the script parser. Needs `COD_DIR`; skips silently
//! otherwise, the same gate every game-data test in this workspace uses.

use vcod_common::asset_source::{AssetSource, RawFile};
use vcod_common::pk3::Pk3Fs;

/// A `Pk3Fs` over symlinks to only the stock `pak<N>.pk3` archives, so a
/// third-party pak downloaded into `main/` cannot move the census numbers.
/// The tempdir rides along because `Pk3Fs` resolves entries lazily.
///
/// `None` when there is no 1.1 install (`main/` missing, or 1.5's or UO's,
/// `testing::game_fs_11`): the counts below are 1.1's corpus, and CI stays
/// green without `COD_DIR`. Once a 1.1 `main/` is confirmed, every further step
/// is expected to succeed: a `main/` that exists but is missing its stock
/// paks, unreadable, or otherwise broken must fail the test loudly rather
/// than silently degrade to an empty corpus that still reports green.
#[cfg(unix)]
fn stock_paks() -> Option<(tempfile::TempDir, Pk3Fs)> {
    vcod_common::testing::game_fs_11()?;
    let main = vcod_common::testing::game_dir().join("main");
    let tmp = tempfile::tempdir().expect("create a tempdir for stock pak symlinks");
    for entry in std::fs::read_dir(&main).expect("read main/") {
        let path = entry.expect("read a main/ directory entry").path();
        let is_stock_pak = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|stem| stem.strip_prefix("pak"))
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("pk3"));
        if !is_stock_pak {
            continue;
        }
        let name = path.file_name().expect("a pak path has a file name");
        let link = tmp.path().join(name);
        std::os::unix::fs::symlink(&path, &link)
            .unwrap_or_else(|e| panic!("symlink {}: {e}", path.display()));
    }
    let fs =
        Pk3Fs::open(tmp.path()).unwrap_or_else(|e| panic!("open the stock-pak symlink dir: {e}"));
    Some((tmp, fs))
}

/// No unix-style symlinks off Windows; every census in this file goes
/// through this gate, so without it the whole test crate fails to *compile*
/// on Windows (not just "the census can't run"), even though `nightly.yml`
/// ships a Windows binary. Skips there, the same as an absent `COD_DIR`.
#[cfg(not(unix))]
fn stock_paks() -> Option<(tempfile::TempDir, Pk3Fs)> {
    None
}

/// Compiles each script on its own and walks its functions with
/// `bytecode::stack_depth`: how many functions there are, and every failure
/// with its file.
fn compile_all(names: &[String], fs: &dyn AssetSource) -> (usize, Vec<String>) {
    let mut interner = vcod_gsc::Interner::default();
    let mut failures = Vec::new();
    let mut functions = 0;
    for name in names {
        let src = fs.load::<RawFile>(name).expect("a listed script reads");
        let ast = match vcod_gsc::parse::parse_file(&src.text()) {
            Ok(ast) => ast,
            Err(e) => {
                failures.push(format!("{name}:{}: parse: {}", e.line, e.msg));
                continue;
            }
        };
        let path = vcod_gsc::canonical(name);
        match vcod_gsc::compile::compile_file(&ast, &path, &mut interner) {
            Ok(fns) => {
                functions += fns.len();
                for f in &fns {
                    if let Err(e) = vcod_gsc::bytecode::stack_depth(f) {
                        let func = interner.resolve(f.name);
                        failures.push(format!("{name}: stack_depth: {func}: {e}"));
                    }
                }
            }
            Err(e) => failures.push(format!("{name}:{}: compile: {}", e.line, e.msg)),
        }
    }
    (functions, failures)
}

/// The counts are cod11-gsc-language.md section 1's.
#[test]
fn every_stock_script_compiles() {
    let Some((_tmp, fs)) = stock_paks() else {
        return;
    };
    let names = fs.names_with_suffix(".gsc");
    assert_eq!(names.len(), 799);
    let (functions, failures) = compile_all(&names, &fs);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(functions, 4834);
}

/// The stock paks as `Loader` reads them.
struct StockSource(std::rc::Rc<dyn AssetSource>);

impl vcod_gsc::ScriptSource for StockSource {
    fn read(&self, canonical: &str) -> Option<String> {
        let raw = self.0.load::<RawFile>(&format!("{canonical}.gsc")).ok()?;
        Some(raw.text().into_owned())
    }
}

#[test]
fn loader_resolves_the_transitive_closure_of_real_gametype_and_map_scripts() {
    let Some((_tmp, fs)) = stock_paks() else {
        return;
    };
    let fs = std::rc::Rc::new(fs);
    // The files and functions each entry point pulls in.
    for (entry, files, functions) in [
        ("maps/mp/gametypes/dm", 79, 238),
        ("maps/mp/gametypes/tdm", 79, 238),
        ("maps/mp/gametypes/sd", 79, 246),
        ("maps/mp/mp_pavlov", 6, 34),
        ("maps/mp/_load", 4, 31),
    ] {
        let mut vm = vcod_gsc::Vm::new();
        let mut loader = vcod_gsc::Loader::new(Box::new(StockSource(fs.clone())));
        loader
            .load(&mut vm, entry)
            .unwrap_or_else(|e| panic!("{entry}: {e:?}"));
        let got = (loader.loaded_count(), vm.functions().count());
        assert_eq!(got, (files, functions), "{entry}");
    }
}

/// Every multiplayer script a United Offensive install mounts (`uo/` over
/// `main/`) compiles. UO's `dom.gsc` is what needed binary `^` (`#
/// probe_bitops`). Two single-player scripts (`bastogne1_anim`,
/// `credits_anim`) call `setanimknobrestart(,x)` and stay out of scope.
/// Needs `COD_DIR` at a UO install; skips otherwise.
#[test]
fn every_uo_script_compiles() {
    let Some(fs) = vcod_common::testing::uo_fs() else {
        return;
    };
    let names: Vec<String> = fs
        .names_with_suffix(".gsc")
        .into_iter()
        .filter(|n| n.starts_with("maps/mp/"))
        .collect();
    assert!(
        names.iter().any(|n| n.ends_with("gametypes/dom.gsc")),
        "no UO gametypes mounted"
    );
    let (_, failures) = compile_all(&names, &fs);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
