//! The builtin census: every builtin the stock 1.7 zones' scripts call has a handler on vcod-server.

use std::collections::BTreeSet;
use std::sync::Arc;

use super::*;
use crate::game::builtins::set::BuiltinSet;

fn walk_zone(install: &vcod_cod4::install::Install, name: &str) -> Arc<vcod_cod4::assets::Assets> {
    let path = install.zone("english", name);
    vcod_cod4::walk::walk_file(&path, Default::default())
        .unwrap()
        .assets
}

/// Every script `src` carries, compiled, and their count.
fn compile(src: &Rc<vcod_cod4::source::Cod4Source>) -> (vcod_gsc::Vm, usize) {
    let scripts = src.list("", ".gsc");
    let mut vm = vcod_gsc::Vm::new();
    let mut loader = vcod_gsc::Loader::with_dialect(
        Box::new(Cod4Scripts::new(src.clone(), None)),
        vcod_gsc::Dialect::Cod4,
    );
    loader.set_builtins(BuiltinSet::cod4().table());
    for e in &scripts {
        let e = e.trim_end_matches(".gsc");
        loader
            .load(&mut vm, e)
            .unwrap_or_else(|err| panic!("{e}: {err:?}"));
    }
    drop(loader);
    (vm, scripts.len())
}

/// The scripts of the zones every map loads, compiled: the gametypes and
/// what they share. `None` without `COD4_DIR`.
pub(crate) fn base_scripts() -> Option<vcod_gsc::Vm> {
    let install = vcod_cod4::testing::cod4_install()?;
    let mut source = vcod_cod4::source::Cod4Source::open(&install).unwrap();
    for z in BASE_ZONES {
        source.add_zone(walk_zone(&install, z));
    }
    Some(compile(&Rc::new(source)).0)
}

#[test]
fn cod4_builtin_census() {
    let Some(install) = vcod_cod4::testing::cod4_install() else {
        return;
    };
    let maps = vcod_cod4::testing::stock_maps(&install);
    assert!(maps.len() >= 16, "{maps:?}");
    let set = BuiltinSet::cod4();
    let mut source = vcod_cod4::source::Cod4Source::open(&install).unwrap();
    for z in BASE_ZONES {
        source.add_zone(walk_zone(&install, z));
    }
    // Maps that share a script's name share its text.
    for map in &maps {
        source.add_zone(walk_zone(&install, map));
    }
    let (vm, scripts) = compile(&Rc::new(source));
    let unknown: BTreeSet<String> = set.unknown_calls(&vm).into_iter().map(|c| c.name).collect();
    assert!(unknown.is_empty(), "outside 1.7's tables: {unknown:?}");
    // A reached one fails its thread with `MissingBuiltin`.
    let missing: BTreeSet<String> = set
        .unimplemented_calls(&vm)
        .into_iter()
        .map(|c| c.name)
        .collect();
    eprintln!("census: {} maps, {scripts} scripts", maps.len());
    assert!(
        missing.is_empty(),
        "builtins without a handler: {missing:?}"
    );
    // 1.1's table is not 1.7's.
    let v11 = BuiltinSet::v11().unknown_calls(&vm);
    assert!(
        v11.iter().any(|c| c.name == "function 'tablelookup'"),
        "{v11:?}"
    );
}
