//! Stock-pak census for the script parser. Needs `COD_DIR` at a 1.1 install,
//! `uo::` at a UO one (`vcod_common::testing`).

use vcod_common::asset_source::{AssetSource, RawFile};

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
    let Some(fs) = vcod_common::testing::stock_fs_11() else {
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
    let Some(fs) = vcod_common::testing::stock_fs_11() else {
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

mod uo {
    use super::*;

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
}
