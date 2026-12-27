//! `ibex3-verify sim` must not report a pass when it stopped with orders still untried.
//!
//! @ref LLP 0018.002#27-cli-surface-ibex3-verify-sim — exit codes

use std::process::Command;

/// Five tied timers have 120 orders; only the fully reversed one fails.
fn sim(name: &str, fails_when: &str, max: &str, json: bool) -> (Option<i32>, String) {
    let file = std::env::temp_dir().join(format!("ibex-sim-limit-{}-{name}.ts", std::process::id()));
    std::fs::write(
        &file,
        format!(
            r#"export async function check() {{
  const seen: number[] = [];
  await Promise.all([1, 2, 3, 4, 5].map((i) => new Promise<void>((done) => {{
    setTimeout(() => {{ seen.push(i); done(); }}, 5);
  }})));
  if (seen.join("") === "{fails_when}") throw new Error("reversed");
}}"#
        ),
    )
    .unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ibex3-verify"));
    cmd.arg("sim").arg(&file).args(["--entry", "check", "--max-schedules", max]);
    if json {
        cmd.arg("--json");
    }
    let out = cmd.output().unwrap();
    std::fs::remove_file(&file).unwrap();
    (out.status.code(), String::from_utf8(out.stdout).unwrap())
}

#[test]
fn a_search_cut_short_is_incomplete_not_a_pass() {
    let (code, out) = sim("cut", "54321", "64", false);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.starts_with("ibex3-verify: INCOMPLETE"), "{out}");
    assert!(out.contains("raise --max-schedules"), "{out}");

    let (code, out) = sim("cut-json", "54321", "64", true);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains(r#""passed":false"#) && out.contains(r#""complete":false"#), "{out}");
}

#[test]
fn a_finished_search_passes_or_fails_even_when_the_limit_is_exact() {
    let (code, out) = sim("fails", "54321", "120", false);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("reversed"), "{out}");

    let (code, out) = sim("passes", "never", "120", false);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.starts_with("ibex3-verify: PASS (trials=120"), "{out}");
}
