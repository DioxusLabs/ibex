//! `ibex3c --ibx --model` on workflows, code a model never runs, `--faults` and `--prove`.
//!
//! @ref LLP 0020.030#4-what-was-built — the planted faults `--prove` must find
//! @ref LLP 0020.031#4-what-was-built — exact lists for a model with known gaps
//! @ref LLP 0020.032#4-what-was-built — workflow faults, one of which needs a crash

use std::path::{Path, PathBuf};
use std::process::Command;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fresh_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ibx_more_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir tmp");
    dir
}

/// Exit code and combined output, run from the model's own folder.
fn run(mode: &str, path: &Path, more: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ibex3c"))
        .args(["--ibx", mode])
        .arg(path.file_name().unwrap())
        .args(more)
        .current_dir(path.parent().unwrap())
        .output()
        .expect("run ibex3c");
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    (out.status.code().unwrap_or(-1), text.into_owned())
}

fn replace_once(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "{from}");
    text.replace(from, to)
}

#[test]
fn checkout_survives_lost_replies_and_crashes() {
    let read = |name: &str| std::fs::read_to_string(repo().join("examples").join(name)).unwrap();
    let (workflow, model) = (read("checkout.ibx.ts"), read("checkout.model.ibx.ts"));
    let unsaved = replace_once(&model, "  if (!isSaved(s)) return false;\n", "");
    let no_crash = replace_once(&unsaved, "export function actionCrash", "function actionCrash");
    let new_key = replace_once(&workflow, "op: 2, key: order }", "op: 2, key: (order + attempt) | 0 }");
    let repeats = replace_once(&model, "if (s.charges[i] === 0) s.charges[i] = 1;", "s.charges[i] = s.charges[i] + 1;");
    let cases = [
        ("as shipped", &workflow, &model, 0, "HOLDS: 37 states from 1 start"),
        ("a new key for each attempt", &new_key, &model, 1, "VIOLATED: alwaysChargedAtMostOnce"),
        ("a provider that charges repeats", &workflow, &repeats, 1, "VIOLATED: alwaysChargedAtMostOnce"),
        ("requests sent before saving", &workflow, &unsaved, 1, "VIOLATED: alwaysFinishesForAReason"),
        ("the same without crashes", &workflow, &no_crash, 0, "HOLDS"),
    ];
    let dir = fresh_dir("checkout");
    let path = dir.join("checkout.model.ibx.ts");
    for (what, workflow, model, want, text) in cases {
        std::fs::write(dir.join("checkout.ibx.ts"), workflow).unwrap();
        std::fs::write(&path, model).unwrap();
        let (code, out) = run("--model", &path, &[]);
        assert!(code == want && out.contains(text), "{what}: {code}\n{out}");
    }
    // The step functions are not in the source module, so nothing that runs in Node may import them.
    let user = dir.join("user.ibx.ts");
    let import = r#"import { checkout_FRAME_BYTES } from "./checkout.ibx.ts";
export function size(): i32 { return checkout_FRAME_BYTES; }
"#;
    std::fs::write(&user, import).unwrap();
    let (code, out) = run("--certify", &user, &[]);
    assert!(code != 0 && out.contains("exists only in compiled output"), "{code}\n{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

const STEP: &str = r#"import { type i32 } from "@ibex/prelude";
function big(): i32 {
  return 7;
}
function spare(n: i32): i32 {
  return n === 5 ? 1 : 2;
}
export function step(n: i32, by: i32): i32 {
  if (spare(n) === 0) return 0;
  if (n > 90) {
    return big();
  }
  if (by === 2) return n;
  return n >= 3 ? 0 : n + 1;
}
"#;
const STEP_MODEL: &str = r#"import { requires, type InOut, type Ranged, type i32 } from "@ibex/prelude";
import { step } from "./step.ibx.ts";
export function modelInit(n: InOut<Int32Array>): void {
  requires(n.length === 1);
}
export function actionStep(n: InOut<Int32Array>, by: Ranged<i32, 1, 2>): boolean {
  n[0] = step(n[0], by);
  return true;
}
export function alwaysSmall(n: InOut<Int32Array>): boolean {
  return n[0] >= 0 && n[0] <= 3;
}
"#;

#[test]
fn gaps_in_a_model_are_listed() {
    let dir = fresh_dir("gaps");
    let path = dir.join("step.model.ibx.ts");
    std::fs::write(dir.join("step.ibx.ts"), STEP).unwrap();
    std::fs::write(&path, STEP_MODEL).unwrap();
    let (code, out) = run("--model", &path, &[]);
    assert_eq!(
        (code, out.as_str()),
        (0, "step.model.ibx.ts: HOLDS: 4 states from 1 start, 8 calls\n  never ran: big in step.ibx.ts, line 3\n  never ran: step in step.ibx.ts, line 9, 11\n")
    );
    assert_eq!(run("--model", &path, &["--faults"]), (0, FAULTS.to_owned()));
    let _ = std::fs::remove_dir_all(&dir);
}

const FAULTS: &str = "\
step.model.ibx.ts: 15 breaks: 4 caught, 11 missed, 0 rejected by the compiler, 0 unfinished
  spare in step.ibx.ts: all 4 missed
  step in step.ibx.ts
    line 9: `===` to `!==` at column 16, `0` to `1` at column 20
    line 10: `>` to `>=` at column 9, `90` to `91` at column 11
    line 13: `===` to `!==` at column 10, `2` to `3` at column 14
    line 14: `0` to `1` at column 19
";

/// The shipped pool proves. Mistakes that need about a billion calls do not, though the search alone
/// cannot reach them.
#[test]
fn prove_covers_what_the_search_cannot_reach() {
    let cbmc = std::env::var("CBMC_BIN").unwrap_or_else(|_| "cbmc".into());
    if Command::new(cbmc).arg("--version").output().is_err() {
        eprintln!("skipped: CBMC is not installed");
        return;
    }
    let std_dir = repo().join("std/ibex-ts");
    let pool = std::fs::read_to_string(std_dir.join("pool.ibx.ts")).unwrap();
    let model = std::fs::read_to_string(std_dir.join("pool.model.ibx.ts")).unwrap();
    // Start from an empty pool only, so nothing hints at the limit.
    let model = replace_once(&model, "start: Ranged<i32, 0, 2>", "start: Ranged<i32, 0, 0>");
    let model = replace_once(&model, "@ibex/std/pool", "./pool.ibx.ts");
    let old_bug = replace_once(&pool, "if (curGen >= 2147483645) {", "if (curGen >= 2147483646) {");
    let freed = |stmt: &str| replace_once(&model, "  s.owned[i] = 0;\n", &format!("  s.owned[i] = 0;\n  if (s.gens[0] === 77778) {stmt}\n"));
    let refused = replace_once(&model, "  if (!r.ok) return false;\n  s.owned[i] = 0;", "  if (!r.ok) {\n    if (s.gens[0] === 77777) s.stale[2] = 7;\n    return false;\n  }\n  s.owned[i] = 0;");
    let requires = freed("low(s.gens[0]);") + "function low(x: i32): void {\n  requires(x < 10);\n}\n";
    let no_shape = replace_once(&model, "export function alwaysWellFormed", "function alwaysWellFormed");
    let cases = [
        (&pool, model.clone(), 0, "PROVED: the rules hold after any number of calls"),
        (&old_bug, model.clone(), 1, "NOT PROVED: actionFree can break alwaysWellFormed"),
        (&pool, refused, 1, "NOT PROVED: actionFree can return false after changing s.stale"),
        (&pool, freed("fail(9, \"no\");"), 1, "NOT PROVED: actionFree can stop with an error: no\n"),
        (&pool, freed("s.free[s.gens[0]] = 1;"), 1, "actionFree can stop with an error: index out of bounds"),
        (&pool, freed("s.stale[0] = s.gens[0] * s.gens[0];"), 1, "actionFree can stop with an error: i32 overflow"),
        (&pool, requires, 1, "actionFree can stop with an error: requires failed"),
        (&pool, no_shape, 1, "NOT PROVED: actionAlloc can stop with an error: "),
    ];
    let dir = fresh_dir("prove");
    std::thread::scope(|scope| {
        for (i, (pool, model, want, text)) in cases.iter().enumerate() {
            let dir = dir.join(i.to_string());
            scope.spawn(move || {
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("pool.ibx.ts"), pool).unwrap();
                let path = dir.join("m.model.ibx.ts");
                std::fs::write(&path, model).unwrap();
                let (code, out) = run("--prove", &path, &[]);
                assert!(out.contains("HOLDS WITHIN BOUND"), "case {i}: {out}");
                assert!(code == *want && out.contains(text), "case {i}: {code}\n{out}");
            });
        }
    });
    let (code, out) = run("--prove", &std_dir.join("map.model.ibx.ts"), &[]);
    assert!(code == 0 && out.contains("nothing left to prove"), "{code}\n{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prove_without_cbmc_says_how_to_get_it() {
    let out = Command::new(env!("CARGO_BIN_EXE_ibex3c"))
        .args(["--ibx", "--prove"])
        .arg(repo().join("std/ibex-ts/pool.model.ibx.ts"))
        .env("CBMC_BIN", "/nonexistent/cbmc")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("this needs CBMC"));
}
