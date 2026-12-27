//! `ibex3c --ibx --model`: the shipped models hold, each one catches a planted fault, and models
//! that would prove nothing are rejected.
//!
//! @ref LLP 0020.029#35-models-in-this-repository — every checked-in model must catch a planted fault

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

fn std_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../std/ibex-ts")
}

fn fresh_dir(tag: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("ibx_model_{tag}_{}_{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir tmp");
    dir
}

/// Exit code and combined output of one `--model` run.
fn model(path: &Path) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ibex3c"))
        .args(["--ibx", "--model"])
        .arg(path)
        .output()
        .expect("run ibex3c");
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    (out.status.code().unwrap_or(-1), text.into_owned())
}

fn holds(name: &str, expected: &str) {
    let (code, out) = model(&std_dir().join(format!("{name}.model.ibx.ts")));
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(expected), "{out}");
}

/// Run a shipped model against a copy of its module with occurrence `nth` of `from` replaced.
fn catches(name: &str, module: &str, from: &str, nth: usize, to: &str) -> String {
    let dir = fresh_dir(&format!("{name}_{nth}"));
    let src = std::fs::read_to_string(std_dir().join(format!("{module}.ibx.ts"))).unwrap();
    let (at, _) = src.match_indices(from).nth(nth).expect("fault site not found");
    let broken = format!("{}{to}{}", &src[..at], &src[at + from.len()..]);
    std::fs::write(dir.join(format!("{module}.ibx.ts")), broken).unwrap();
    let import = format!("@ibex/std/{module}");
    let text = std::fs::read_to_string(std_dir().join(format!("{name}.model.ibx.ts"))).unwrap();
    assert!(text.contains(&import));
    let path = dir.join("m.model.ibx.ts");
    std::fs::write(&path, text.replace(&import, &format!("./{module}.ibx.ts"))).unwrap();
    let (code, out) = model(&path);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, 1, "{out}");
    out
}

#[test]
fn pool_model_holds() {
    holds("pool", "HOLDS WITHIN BOUND: 1630 states from 3 starts");
}

#[test]
fn map_model_holds() {
    holds("map", "HOLDS: 113960 states from 8 starts");
}

#[test]
fn pool_map_model_holds() {
    holds("pool-map", "HOLDS: 25488 states from 8 starts");
}

/// The bug that motivated the RFC: a worn-out slot on the free stack blocks every other slot.
#[test]
fn pool_model_finds_the_worn_out_slot() {
    let out = catches("pool", "pool", "if (curGen >= 2147483645) {", 0, "if (curGen >= 2147483646) {");
    assert!(out.contains("VIOLATED: alwaysWellFormed returned false"), "{out}");
    let calls: Vec<&str> = out.lines().filter(|l| l.ends_with(')')).map(str::trim).collect();
    assert_eq!(calls, ["modelInit(start=1)", "actionAlloc()", "actionFree(i=0, old=false)"], "{out}");
}

#[test]
fn map_model_finds_a_broken_delete() {
    catches("map", "map", "if (dHole < dCur) {", 0, "if (dHole > dCur) {");
}

#[test]
fn map_model_finds_a_broken_fast_delete() {
    catches("map", "map", "if (dHole < dCur) {", 1, "if (dHole > dCur) {");
}

/// Found by `--faults`: with other seeds, no delete in the fast map had to wrap around.
#[test]
fn map_model_finds_a_fast_delete_that_stops_at_the_end() {
    catches("map", "map", "            cur = 0;", 1, "            ;");
}

#[test]
fn pool_map_model_finds_a_broken_delete() {
    catches("pool-map", "map", "if (dHole < dCur) {", 2, "if (dHole > dCur) {");
}

/// Both copies of the benchmark merge give one answer whatever order records arrive in, and the
/// original time-only rule does not.
#[test]
fn crdt_merge_is_order_independent() {
    let bench = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench");
    let kernel = bench.join("v02-kernels/binary-crdt-merge.ibx.ts");
    let leaf = bench.join("real-embed-bench/src/leaves/binary_crdt_merge.ibx.ts");
    let text = std::fs::read_to_string(bench.join("v02-kernels/binary-crdt-merge.model.ibx.ts")).unwrap();
    let dir = fresh_dir("crdt");
    let path = dir.join("m.model.ibx.ts");
    std::fs::write(&path, text).unwrap();
    let rule = "opa === OP_ADD ? false : opb === OP_ADD ? true : ";
    for (file, fault, want) in [(&kernel, false, 0), (&leaf, false, 0), (&kernel, true, 1)] {
        let mut src = std::fs::read_to_string(file).unwrap();
        assert!(src.contains(rule));
        if fault {
            src = src.replace(rule, "");
        }
        std::fs::write(dir.join("binary-crdt-merge.ibx.ts"), src).unwrap();
        let (code, out) = model(&path);
        assert_eq!(code, want, "{}: {out}", file.display());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn leaf_packs_skip_models() {
    let dir = fresh_dir("pack");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    for name in ["pool.ibx.ts", "pool.model.ibx.ts"] {
        std::fs::copy(std_dir().join(name), dir.join("src").join(name)).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_ibex3c"))
        .arg("--emit-leaves")
        .arg(dir.join("out"))
        .arg(dir.join("src"))
        .output()
        .expect("run ibex3c");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(dir.join("out/pool.c").exists());
    assert!(!dir.join("out/pool_model.c").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A counter that steps 0..=3. Each case changes one piece of it.
#[test]
fn unusable_models_are_rejected_and_faults_are_reported() {
    const GOOD: &str = r#"import { fail, requires, type InOut, type Ranged, type i32 } from "@ibex/prelude";
export function modelInit(n: InOut<Int32Array>): void {
  requires(n.length === 1);
}
export function actionAdd(n: InOut<Int32Array>, by: Ranged<i32, 1, 2>): boolean {
  if (n[0] + by > 3) return false;
  n[0] = n[0] + by;
  return true;
}
export function alwaysSmall(n: InOut<Int32Array>): boolean {
  return n[0] <= 3;
}
"#;
    let cases: &[(&str, &str, i32, &str)] = &[
        ("", "", 0, "HOLDS: 4 states from 1 start, 8 calls"),
        ("requires(n.length === 1);", "n[0] = 0;", 2, "must fix the size of `n`"),
        ("by: Ranged<i32, 1, 2>", "by: i32", 2, "input `by` of `actionAdd` must be"),
        ("Ranged<i32, 1, 2>", "Ranged<i32, 0, 9999999>", 2, "input combinations"),
        ("alwaysSmall", "alwyasSmall", 2, "`alwyasSmall` is exported but is not"),
        ("  return n[0] <= 3;", "  n[0] = 0;\n  return true;", 2, "`alwaysSmall` must not write"),
        ("return n[0] <= 3;", "return n[0] < 3;", 1, "alwaysSmall returned false"),
        ("return n[0] <= 3;", "return n[5] === 0;", 1, "VIOLATED: alwaysSmall"),
        ("return true;", "return false;", 1, "returned false but changed the state"),
        ("> 3) return false", "> 0) return false", 3, "actionAdd never returned true"),
        ("> 3) return false", "> 3) fail(1, \"too big\")", 1, "VIOLATED: too big"),
    ];
    let dir = fresh_dir("cases");
    let failures: Vec<String> = std::thread::scope(|scope| {
        let runs: Vec<_> = cases
            .iter()
            .enumerate()
            .map(|(i, &(from, to, want, text))| {
                let path = dir.join(format!("c{i}.model.ibx.ts"));
                scope.spawn(move || {
                    assert!(GOOD.contains(from));
                    let src = if from.is_empty() { GOOD.to_owned() } else { GOOD.replacen(from, to, 1) };
                    std::fs::write(&path, src).unwrap();
                    let (code, out) = model(&path);
                    (code != want || !out.contains(text))
                        .then(|| format!("{from:?} -> {to:?}: wanted {want} {text:?}, got {code}:\n{out}"))
                })
            })
            .collect();
        runs.into_iter().filter_map(|r| r.join().unwrap()).collect()
    });
    let _ = std::fs::remove_dir_all(&dir);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
