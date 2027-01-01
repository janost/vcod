//! Turning script paths into compiled functions.
//!
//! Scripts write `maps\mp\_load::main()` while the paks store
//! `maps/MP/_load.gsc`, so every path is canonicalized before lookup.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use crate::Dialect;
use crate::ast::Pos;
use crate::bytecode::Op;
use crate::compile::{CompileError, CompileOptions};
use crate::value::{FuncRef, Value};
use crate::vm::{Vm, game_path, write_position};

/// Lowercase, backslashes to forward slashes, `.gsc` suffix dropped.
pub fn canonical(path: &str) -> String {
    let p = path.replace('\\', "/").to_ascii_lowercase();
    p.strip_suffix(".gsc").unwrap_or(&p).to_string()
}

/// Reads script source by canonical path. A trait so this crate never
/// learns what a pk3 is; the host implements it over its own asset store.
pub trait ScriptSource {
    /// `canonical` is already normalized; the implementation appends `.gsc`
    /// and whatever case folding its own storage needs.
    fn read(&self, canonical: &str) -> Option<String>;
}

/// A script retail's compiler would refuse, or one that is not there.
#[derive(Debug)]
pub struct LoadError {
    /// The file that is at fault, or that names a missing one.
    pub path: String,
    pub at: Pos,
    pub msg: String,
    /// [`write_position`]'s text for `path` and `at`.
    pub position: String,
}

/// The body of retail's `script compile error` block (cod_lnxded 0x809bb04).
impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.msg, self.position.trim_end_matches('\n'))
    }
}

struct SourceFile {
    text: String,
    parsed: Parsed,
}

/// A file's parse, or once the file compiled, only its function names:
/// nothing reads its AST again, and an include reads only the names.
enum Parsed {
    Ast(Result<crate::ast::File, CompileError>),
    Names(Vec<String>),
}

impl SourceFile {
    /// The function names an include of this file sees; none for a file
    /// that did not parse.
    fn names(&self) -> Vec<String> {
        match &self.parsed {
            Parsed::Ast(Ok(f)) => f.funcs.iter().map(|f| f.name.clone()).collect(),
            Parsed::Ast(Err(_)) => Vec::new(),
            Parsed::Names(n) => n.clone(),
        }
    }
}

/// What a [`Loader`] has done so far, without its source or builtin table. A host keeps one
/// ([`Loader::state`]) beside the matching [`crate::Program`] to skip compiling a closure it
/// compiled before ([`Loader::resume`]).
#[derive(Clone, Default)]
pub struct LoaderState {
    loaded: HashSet<String>,
    animtrees: BTreeSet<String>,
    /// Every path the source was asked for, with what it answered.
    files: HashMap<String, Option<Rc<SourceFile>>>,
}

impl LoaderState {
    /// The text the source answered for `canonical`, if it was read and
    /// found: what `scriptUsage` prints a position's line from.
    pub fn text(&self, canonical: &str) -> Option<&str> {
        self.files
            .get(canonical)?
            .as_deref()
            .map(|f| f.text.as_str())
    }

    /// Whether `source` still answers every path this state read with the
    /// same text (a missing file still missing): if so, loading again from
    /// `source` repeats exactly what built this state. Reads every one.
    pub fn current(&self, source: &dyn ScriptSource) -> bool {
        // Sorted, so the reads (and whatever they touch in the source) go
        // in one order run to run.
        let mut paths: Vec<_> = self.files.iter().collect();
        paths.sort_by(|a, b| a.0.cmp(b.0));
        paths
            .into_iter()
            .all(|(path, file)| match (source.read(path), file) {
                (Some(text), Some(f)) => text == f.text,
                (None, None) => true,
                _ => false,
            })
    }
}

/// Reads, compiles and installs scripts on demand, following every
/// cross-file reference a loaded file names until the transitive closure
/// is installed.
pub struct Loader {
    source: Box<dyn ScriptSource>,
    /// Canonical paths already loaded (or in the middle of loading), so a
    /// reference cycle terminates and a file shared by two callers
    /// compiles once.
    loaded: HashSet<String>,
    /// Every `#using_animtree` name the loaded files declare, folded.
    animtrees: BTreeSet<String>,
    /// Each path read once and parsed once: a CoD2 file's includes are
    /// looked up by every file that includes them.
    files: RefCell<HashMap<String, Option<Rc<SourceFile>>>>,
    dialect: Dialect,
    /// The host's builtin names, which beat an included function (CoD2).
    is_builtin: Option<BuiltinTable>,
}

/// Answers whether a folded name is a builtin.
pub type BuiltinTable = Box<dyn Fn(&str) -> bool>;

impl Loader {
    /// A loader compiling CoD 1.1 script.
    pub fn new(source: Box<dyn ScriptSource>) -> Self {
        Self::with_dialect(source, Dialect::Cod1)
    }

    pub fn with_dialect(source: Box<dyn ScriptSource>, dialect: Dialect) -> Self {
        Self::resume(source, dialect, LoaderState::default())
    }

    /// A loader that carries on from `state`, taken under the same dialect, over a `source` that
    /// answers as the first one did ([`LoaderState::current`]). The builtin table is not part of
    /// the state: set it again.
    pub fn resume(source: Box<dyn ScriptSource>, dialect: Dialect, state: LoaderState) -> Self {
        Loader {
            source,
            loaded: state.loaded,
            animtrees: state.animtrees,
            files: RefCell::new(state.files),
            dialect,
            is_builtin: None,
        }
    }

    /// What this loader has loaded and read so far.
    pub fn state(&self) -> LoaderState {
        LoaderState {
            loaded: self.loaded.clone(),
            animtrees: self.animtrees.clone(),
            files: self.files.borrow().clone(),
        }
    }

    /// `path` read and parsed, once per loader.
    fn file(&self, path: &str) -> Option<Rc<SourceFile>> {
        if let Some(f) = self.files.borrow().get(path) {
            return f.clone();
        }
        let f = self.source.read(path).map(|text| {
            let parsed = Parsed::Ast(crate::parse::parse_file_dialect(&text, self.dialect));
            Rc::new(SourceFile { text, parsed })
        });
        self.files.borrow_mut().insert(path.to_string(), f.clone());
        f
    }

    /// Gives the compiler the host's builtin table, folded names: under
    /// CoD2 an unqualified call to a name both a builtin and an included
    /// function is the builtin's. Without one the included function wins.
    pub fn set_builtins(&mut self, is_builtin: BuiltinTable) {
        self.is_builtin = Some(is_builtin);
    }

    /// The animtrees the loaded files name in `#using_animtree`, lowercase
    /// and sorted: the engine reads each one's `animtrees/<name>.atr`.
    pub fn animtrees(&self) -> impl Iterator<Item = &str> {
        self.animtrees.iter().map(String::as_str)
    }

    /// Whether the source holds `path`, in any spelling.
    pub fn has(&self, path: &str) -> bool {
        self.file(&canonical(path)).is_some()
    }

    pub fn loaded_count(&self) -> usize {
        self.loaded.len()
    }

    /// Loads `path` (in any spelling) and every file it names in a call target or a bare `::name`,
    /// or nothing: a failure removes what this call installed and unmarks what it marked loaded, so
    /// a retry starts over.
    pub fn load(&mut self, vm: &mut Vm, path: &str) -> Result<(), LoadError> {
        let mut installed = Vec::new();
        let mut visited = Vec::new();
        let read_before: HashSet<String> = self.files.borrow().keys().cloned().collect();
        self.load_one(vm, &canonical(path), &mut installed, &mut visited)
            .inspect_err(|_| {
                vm.uninstall(&installed);
                for p in &visited {
                    self.loaded.remove(p);
                }
                // A retry reads again what this call read.
                self.files
                    .borrow_mut()
                    .retain(|p, _| read_before.contains(p));
            })?;
        // Kept only once the whole load stands: a rollback above may
        // compile these files again.
        let mut files = self.files.borrow_mut();
        for p in &visited {
            if let Some(Some(f)) = files.get_mut(p)
                && let Parsed::Ast(_) = f.parsed
            {
                *f = Rc::new(SourceFile {
                    text: f.text.clone(),
                    parsed: Parsed::Names(f.names()),
                });
            }
        }
        Ok(())
    }

    /// Depth first: a file installs before the files it names, which load in sorted order. A stack
    /// of open files stands in for recursion, so a long chain costs no native stack. `installed`
    /// and `visited` tell `load` what to undo.
    fn load_one(
        &mut self,
        vm: &mut Vm,
        path: &str,
        installed: &mut Vec<FuncRef>,
        visited: &mut Vec<String>,
    ) -> Result<(), LoadError> {
        let mut open = Vec::new();
        if let Some(refs) = self.load_file(vm, path, None, installed, visited)? {
            open.push((path.to_string(), refs.into_iter()));
        }
        while let Some((referrer, refs)) = open.last_mut() {
            let Some((r, at)) = refs.next() else {
                open.pop();
                continue;
            };
            let named = Some((referrer.clone(), at));
            if let Some(refs) = self.load_file(vm, &r, named, installed, visited)? {
                open.push((r, refs.into_iter()));
            }
        }
        Ok(())
    }

    fn refuse(&self, path: &str, at: Pos, msg: String) -> LoadError {
        let mut position = String::new();
        let file = self.file(path);
        let text = file.as_ref().map(|f| f.text.as_str());
        write_position(&mut position, path, at, text, self.dialect);
        position.retain(|c| c != '\r');
        LoadError {
            path: path.to_string(),
            at,
            msg,
            position,
        }
    }

    /// Compiles and installs one file; the files it references, each with where it first names it,
    /// or `None` when it was already loaded. `referrer` names `path` and where, `None` at the top.
    fn load_file(
        &mut self,
        vm: &mut Vm,
        path: &str,
        referrer: Option<(String, Pos)>,
        installed: &mut Vec<FuncRef>,
        visited: &mut Vec<String>,
    ) -> Result<Option<BTreeMap<String, Pos>>, LoadError> {
        // Marked before compiling: two scripts may reference each other.
        if !self.loaded.insert(path.to_string()) {
            return Ok(None);
        }
        visited.push(path.to_string());

        let Some(file) = self.file(path) else {
            let (referrer, at) = referrer.unwrap_or_else(|| (path.to_string(), Pos::default()));
            let path = game_path(path, self.dialect);
            return Err(self.refuse(&referrer, at, format!("Could not find script '{path}'")));
        };

        // A compiled file keeps only its names, and it is marked loaded.
        let Parsed::Ast(parsed) = &file.parsed else {
            let msg = "compiled once already, its parse dropped".to_string();
            return Err(self.refuse(path, Pos::default(), msg));
        };
        let ast = parsed
            .as_ref()
            .map_err(|e| self.refuse(path, e.at, e.msg.clone()))?;

        self.animtrees
            .extend(ast.animtrees.iter().map(|t| t.to_ascii_lowercase()));
        // An included file's function names, read off its parse; a file
        // that does not parse is reported when it loads below.
        let include_funcs = |p: &str| {
            let file = self.file(p)?;
            Some(file.names())
        };
        let opts = CompileOptions {
            dialect: self.dialect,
            include_funcs: &include_funcs,
            is_builtin: self.is_builtin.as_deref(),
        };
        let fns = crate::compile::compile_file_with(ast, path, vm.interner_mut(), &opts)
            .map_err(|e| self.refuse(path, e.at, e.msg))?;

        // Sorted, so load order and errors do not depend on hashing. An included file loads even
        // when nothing calls it, as on retail.
        let mut refs: BTreeMap<String, Pos> = ast
            .includes
            .iter()
            .map(|i| (i.path.clone(), i.at))
            .collect();
        for f in &fns {
            let mut name = |target: FuncRef, at: Pos| {
                let file = vm.interner().resolve_folded(target.file);
                refs.entry(file.to_string()).or_insert(at);
            };
            for (op, &at) in f.code.iter().zip(&f.at) {
                match op {
                    Op::Call { func, .. } => name(*func, at),
                    Op::Const(c) => {
                        if let Value::Function(target) = f.consts[*c as usize] {
                            name(target, at);
                        }
                    }
                    _ => {}
                }
            }
        }

        // Also computed before the move into `install`, but only recorded
        // as newly installed once `install` actually accepts them.
        let new_funcs: Vec<FuncRef> = fns
            .iter()
            .map(|f| FuncRef {
                file: f.file,
                name: f.name,
            })
            .collect();

        // No source line: this rejects the whole function set from one file
        // at once, not one statement.
        vm.install(fns).map_err(|e| {
            let msg = match e {
                crate::vm::InstallError::Duplicate(r) => format!(
                    "duplicate function {}::{}",
                    vm.interner().resolve(r.file),
                    vm.interner().resolve(r.name)
                ),
                e => e.to_string(),
            };
            self.refuse(path, Pos::default(), msg)
        })?;
        installed.extend(new_funcs);
        Ok(Some(refs))
    }

    /// Every builtin name an installed function calls that `known` refuses, sorted. `waittill`,
    /// `notify` and `endon` have their own ops and never appear.
    pub fn missing_builtins(&self, vm: &Vm, known: &dyn Fn(&str) -> bool) -> Vec<String> {
        let mut missing: BTreeSet<String> = BTreeSet::new();
        for f in vm.functions() {
            for op in &f.code {
                if let Op::CallBuiltin { name, .. } = op {
                    let n = vm.interner().resolve_folded(*name);
                    if !known(n) {
                        missing.insert(n.to_string());
                    }
                }
            }
        }
        missing.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vm::Vm;
    use crate::vm::tests::TestHost;
    use std::collections::HashMap;

    struct MapSource(HashMap<String, String>);

    impl ScriptSource for MapSource {
        fn read(&self, canonical: &str) -> Option<String> {
            self.0.get(canonical).cloned()
        }
    }

    fn source(files: &[(&str, &str)]) -> MapSource {
        MapSource(
            files
                .iter()
                .map(|(k, v)| (canonical(k), v.to_string()))
                .collect(),
        )
    }

    /// A source whose files a test changes between loads, counting reads.
    #[derive(Clone, Default)]
    struct Shared(Rc<RefCell<(HashMap<String, String>, usize)>>);

    impl Shared {
        fn set(&self, path: &str, text: &str) {
            self.0.borrow_mut().0.insert(canonical(path), text.into());
        }
        fn reads(&self) -> usize {
            self.0.borrow().1
        }
    }

    impl ScriptSource for Shared {
        fn read(&self, canonical: &str) -> Option<String> {
            let mut s = self.0.borrow_mut();
            s.1 += 1;
            s.0.get(canonical).cloned()
        }
    }

    #[test]
    fn a_long_reference_chain_loads() {
        let n = 5_000;
        let mut files: Vec<(String, String)> = (0..n)
            .map(|i| (format!("f{i}"), format!("main() {{ f{}::main(); }}", i + 1)))
            .collect();
        files.push((format!("f{n}"), "main() { }".into()));
        let refs: Vec<(&str, &str)> = files
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let mut l = Loader::new(Box::new(source(&refs)));
        l.load(&mut Vm::new(), "f0").unwrap();
        assert_eq!(l.loaded_count(), n + 1);

        let mut l = Loader::new(Box::new(source(&refs[..n])));
        let mut vm = Vm::new();
        let e = l.load(&mut vm, "f0").unwrap_err();
        assert_eq!(vm.functions().count(), 0);
        assert_eq!(e.path, format!("f{}", n - 1));
        assert_eq!(e.msg, format!("Could not find script 'f{n}'"));
        assert_eq!(l.loaded_count(), 0);
    }

    #[test]
    fn a_compiled_file_keeps_its_names_and_drops_its_ast() {
        let src = Shared::default();
        src.set("a", "#include c;\nmain() { one(); }");
        src.set("c", "one() { }");
        src.set("d", "#include c;\nmain() { one(); missing::x(); }");
        let mut vm = Vm::new();
        let mut l = Loader::with_dialect(Box::new(src.clone()), Dialect::Cod2);
        l.load(&mut vm, "a").unwrap();
        let asts = |l: &Loader| {
            l.files
                .borrow()
                .values()
                .flatten()
                .filter(|f| matches!(f.parsed, Parsed::Ast(_)))
                .count()
        };
        assert_eq!(asts(&l), 0);
        assert_eq!(l.state().text("c"), Some("one() { }"));
        assert!(l.load(&mut vm, "d").is_err());
        src.set("missing", "x() { }");
        l.load(&mut vm, "d").unwrap();
        assert_eq!(asts(&l), 0);
        assert_eq!(l.loaded_count(), 4);
    }

    #[test]
    fn a_cod2_include_is_read_once_however_many_files_include_it() {
        let src = Shared::default();
        src.set("a", "#include c;\nmain() { b::f(); one(); }");
        src.set("b", "#include c;\nf() { one(); }");
        src.set("c", "one() { }");
        let mut l = Loader::with_dialect(Box::new(src.clone()), Dialect::Cod2);
        l.load(&mut Vm::new(), "a").unwrap();
        assert_eq!(src.reads(), 3);
    }

    #[test]
    fn a_resumed_loader_carries_on_as_the_one_it_was_taken_from() {
        let src = source(&[
            (
                "gt",
                r#"#using_animtree("multiplayer"); main() { shared::f(); }"#,
            ),
            (
                "map",
                r#"#using_animtree("Flak88"); main() { shared::f(); own::g(); }"#,
            ),
            ("shared", "f() { x = \"s\"; }"),
            ("own", "g() { y = \"o\"; }"),
        ]);
        let mut vm = Vm::new();
        let mut l = Loader::new(Box::new(src));
        l.load(&mut vm, "gt").unwrap();
        let state = l.state();
        let program = vm.program();
        l.load(&mut vm, "map").unwrap();

        let src = source(&[
            (
                "gt",
                r#"#using_animtree("multiplayer"); main() { shared::f(); }"#,
            ),
            (
                "map",
                r#"#using_animtree("Flak88"); main() { shared::f(); own::g(); }"#,
            ),
            ("shared", "f() { x = \"s\"; }"),
            ("own", "g() { y = \"o\"; }"),
        ]);
        assert!(state.current(&src));
        let mut vm2 = Vm::from_program(&program);
        let mut l2 = Loader::resume(Box::new(src), Dialect::Cod1, state);
        l2.load(&mut vm2, "map").unwrap();

        assert_eq!(l2.loaded_count(), l.loaded_count());
        assert_eq!(
            l2.animtrees().collect::<Vec<_>>(),
            ["flak88", "multiplayer"]
        );
        let funcs = |vm: &Vm| {
            let mut v: Vec<_> = vm
                .functions()
                .map(|f| (f.file, f.name, format!("{:?}", f.code)))
                .collect();
            v.sort();
            v
        };
        assert_eq!(funcs(&vm2), funcs(&vm));
        // Every atom in the same place.
        assert!(vm2.interner().texts().eq(vm.interner().texts()));
    }

    #[test]
    fn a_state_is_stale_once_a_file_it_read_changes_or_appears() {
        let src = Shared::default();
        src.set("a", "#include b;\nmain() { }");
        src.set("b", "f() { }");
        let mut l = Loader::with_dialect(Box::new(src.clone()), Dialect::Cod2);
        l.load(&mut Vm::new(), "a").unwrap();
        let state = l.state();
        assert!(state.current(&src));
        src.set("b", "f() { wait 1; }");
        assert!(!state.current(&src));
        src.set("b", "f() { }");
        assert!(state.current(&src));

        // A path the load found missing is part of the state too.
        let mut l = Loader::new(Box::new(src.clone()));
        assert!(l.load(&mut Vm::new(), "gone").is_err());
        assert!(l.load(&mut Vm::new(), "a/b").is_err());
        src.set("a/b", "main() { }");
        l.load(&mut Vm::new(), "a/b").unwrap();
    }

    #[test]
    fn canonical_folds_case_and_separators() {
        assert_eq!(canonical(r"maps\MP\_Load"), "maps/mp/_load");
        assert_eq!(canonical("maps/MP/_load.gsc"), "maps/mp/_load");
    }

    #[test]
    fn loading_pulls_in_referenced_files() {
        let src = source(&[
            ("maps/mp/mp_pavlov", r#"main() { maps\mp\_load::main(); }"#),
            ("maps/mp/_load", "main() { loaded(); }"),
        ]);
        let mut vm = Vm::new();
        let mut l = Loader::new(Box::new(src));
        l.load(&mut vm, "maps/mp/mp_pavlov").unwrap();

        let mut host = TestHost::default();
        let f = vm.func_ref("maps/mp/mp_pavlov", "main");
        vm.call_now(&mut host, f, None, vec![]).unwrap();
        assert!(host.calls.iter().any(|(n, _)| n == "loaded"));
    }

    /// `x = file::fn;` lowers to a `Value::Function` constant, not an `Op::Call`: only the constant
    /// scan in `load_file` finds it.
    #[test]
    fn a_bare_function_pointer_pulls_in_its_file() {
        let src = source(&[
            ("a", r#"main() { x = maps\mp\b::cb; }"#),
            ("maps/mp/b", "cb() { }"),
        ]);
        let mut vm = Vm::new();
        let mut l = Loader::new(Box::new(src));
        l.load(&mut vm, "a").unwrap();

        let mut host = TestHost::default();
        let f = vm.func_ref("maps/mp/b", "cb");
        assert!(vm.call_now(&mut host, f, None, vec![]).is_ok());
    }

    #[test]
    fn a_reference_cycle_terminates() {
        let src = source(&[
            ("a", "main() { b::main(); }"),
            ("b", "main() { a::main(); }"),
        ]);
        let mut vm = Vm::new();
        let mut l = Loader::new(Box::new(src));
        l.load(&mut vm, "a").unwrap();
        assert_eq!(l.loaded_count(), 2);
    }

    #[test]
    fn several_broken_references_always_blame_the_alphabetically_first() {
        let src = source(&[(
            "a",
            r#"main() { z\gone::main(); a\gone::main(); m\gone::main(); }"#,
        )]);
        let mut vm = Vm::new();
        let mut l = Loader::new(Box::new(src));
        let e = l.load(&mut vm, "a").unwrap_err();
        assert_eq!(e.msg, r"Could not find script 'a\gone'");
    }

    /// The failing call never visits "a" again, as `load_one` returns early on a loaded path.
    #[test]
    fn a_failed_second_load_does_not_undo_an_earlier_successful_one() {
        let src = source(&[
            ("a", "main() { }"),
            ("c", r#"main() { a::main(); maps\mp\gone::main(); }"#),
        ]);
        let mut vm = Vm::new();
        let mut l = Loader::new(Box::new(src));
        l.load(&mut vm, "a").unwrap();
        assert!(l.load(&mut vm, "c").is_err());
        // "a" must still be marked loaded and still installed/callable.
        let f = vm.func_ref("a", "main");
        assert!(
            vm.call_now(&mut TestHost::default(), f, None, vec![])
                .is_ok()
        );
    }

    #[test]
    fn the_prescan_lists_builtins_the_host_lacks() {
        let src = source(&[(
            "a",
            r#"main() { iprintln("x"); radiusdamage(); helper(); } helper() { }"#,
        )]);
        let mut vm = Vm::new();
        let mut l = Loader::new(Box::new(src));
        l.load(&mut vm, "a").unwrap();

        let missing = l.missing_builtins(&vm, &|n| n == "iprintln");
        assert_eq!(missing, vec!["radiusdamage"]);
    }

    #[test]
    fn the_prescan_ignores_script_functions_and_the_suspending_forms() {
        let src = source(&[(
            "a",
            r#"main() { self endon("e"); self notify("f"); self waittill("g"); helper(); } helper() { }"#,
        )]);
        let mut vm = Vm::new();
        let mut l = Loader::new(Box::new(src));
        l.load(&mut vm, "a").unwrap();
        assert!(l.missing_builtins(&vm, &|_| false).is_empty());
    }

    /// `probe_c2b` and `probe_c2c`: an include imports its file's functions,
    /// the file's own includes work inside it, and they reach no further.
    #[test]
    fn a_cod2_include_is_not_transitive() {
        let src = source(&[
            ("a", "#include b;\nmain() { one(); two(); }"),
            ("b", "#include c;\none() { two(); }"),
            ("c", "two() { }"),
        ]);
        let mut vm = Vm::new();
        let mut l = Loader::with_dialect(Box::new(src), Dialect::Cod2);
        l.load(&mut vm, "a").unwrap();
        // `two` from `a` is left to the builtins; `one` and `b`'s `two`
        // are script calls.
        assert_eq!(l.missing_builtins(&vm, &|_| false), vec!["two"]);
        let mut host = TestHost::default();
        let f = vm.func_ref("b", "one");
        assert!(vm.call_now(&mut host, f, None, vec![]).is_ok());
    }

    #[test]
    fn a_cod2_include_loads_its_file_unreferenced_and_the_builtin_table_wins() {
        let src = source(&[
            ("a", "#include b;\nmain() { getcvar(); }"),
            ("b", "getcvar() { }"),
        ]);
        let mut vm = Vm::new();
        let mut l = Loader::with_dialect(Box::new(src), Dialect::Cod2);
        l.set_builtins(Box::new(|n| n == "getcvar"));
        l.load(&mut vm, "a").unwrap();
        assert_eq!(l.loaded_count(), 2);
        assert_eq!(l.missing_builtins(&vm, &|_| false), vec!["getcvar"]);
    }

    /// The position lines are retail's own, 1.1d on mp_pavlov (cod11-gsc-language.md 9.1.1).
    #[test]
    fn a_refused_script_names_its_file_line_source_and_column() {
        for (last, want) in [
            (
                "x = 1\n\ty = 2;",
                "expected '(', found '=': (file 'a\\b.gsc', line 5)\n y = 2;\n   *",
            ),
            (
                "maps\\mp\\nosuch::main();",
                "Could not find script 'maps\\mp\\nosuch': (file 'a\\b.gsc', line 4)\n \
                 b = 1; maps\\mp\\nosuch::main();\n        *",
            ),
            (
                "game.x = 1;",
                "not an object: (file 'a\\b.gsc', line 4)\n b = 1; game.x = 1;\n        *",
            ),
            (
                "switch (1) { case 1: break; case 1: break; }",
                "duplicate case expression: (file 'a\\b.gsc', line 4)\n \
                 b = 1; switch (1) { case 1: break; case 1: break; }\n\
                 \u{20}                                   *",
            ),
            (
                "x = \"\u{e9}\" @ 2;",
                "bad token '@': (file 'a\\b.gsc', line 4)\n \
                 b = 1; x = \"\u{e9}\" @ 2;\n                *",
            ),
        ] {
            let text = format!("main()\r\n{{\r\n\r\n\tb = 1; {last}\r\n}}\r\n");
            let e = Loader::new(Box::new(source(&[("a/b", &text)])))
                .load(&mut Vm::new(), "a/b")
                .unwrap_err();
            assert_eq!(e.to_string(), want);
        }
    }

    #[test]
    fn a_cod1_loader_refuses_an_include() {
        let src = source(&[("a", "#include b;\nmain() { }"), ("b", "")]);
        let e = Loader::new(Box::new(src))
            .load(&mut Vm::new(), "a")
            .unwrap_err();
        assert_eq!(e.msg, "unknown directive '#include'");
    }
}
