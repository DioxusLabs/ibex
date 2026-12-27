//! `ibex3c --ibx --prove <file.model.ibx.ts>`: for a model whose search had to be cut off, ask CBMC
//! whether any single call can break a rule, starting from any state the rules allow.
//!
//! @ref LLP 0020.030#31-what-is-checked — the induction step, and why the search runs first

use std::fmt::Write as _;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use crate::ibx_model::{Compiled, search_model, unusable};
use crate::ibx_test::create_private_temp_dir;

const STEP_TIME: Duration = Duration::from_secs(60);

enum Step {
    Proved,
    /// What broke, then the state and call that broke it.
    Broken(String, String),
    Unknown(String),
    /// A loop can take more turns than CBMC was told to unroll.
    NeedsTurns,
}

pub fn run_ibx_prove(path: &Path) -> ExitCode {
    let searched = match search_model(path) {
        Ok(s) => s,
        Err(e) => return unusable(path, "--prove", &e),
    };
    print!("{}: {}", path.display(), searched.report);
    if searched.code != 0 {
        return ExitCode::from(searched.code);
    }
    if !searched.report.starts_with("HOLDS WITHIN BOUND") {
        println!("The search covered every sequence of calls, so there is nothing left to prove.");
        return ExitCode::SUCCESS;
    }
    match Compiled::new(&searched.module, 0).and_then(|m| prove(&m)) {
        Ok(code) => ExitCode::from(code),
        Err(e) => unusable(path, "--prove", &e),
    }
}

fn prove(model: &Compiled) -> Result<u8, String> {
    let cbmc = std::env::var("CBMC_BIN").unwrap_or_else(|_| "cbmc".into());
    let version = Command::new(&cbmc).arg("--version").output().map_err(|_| {
        "this needs CBMC. Install it with `brew install cbmc` or `apt install cbmc`, or set CBMC_BIN".to_owned()
    })?;
    let version = String::from_utf8_lossy(&version.stdout);
    let version = version.split_whitespace().next().unwrap_or("?").to_owned();
    // Version 6 turned on checks of the C itself; 5 has neither those checks nor this flag.
    let major: u32 = version.split('.').next().and_then(|v| v.parse().ok()).unwrap_or(0);
    let quiet: &[&str] = if major >= 6 { &["--no-standard-checks"] } else { &[] };
    // Extra turns can cost far more than they are worth, so start with just enough for one pass over
    // the longest buffer.
    let turns = model.state.iter().map(|b| b.len + 1).max().unwrap_or(1);

    let dir = create_private_temp_dir("ibx_prove")?;
    let file = dir.path().join("model.c");
    std::fs::write(&file, harness(model)).map_err(|e| e.to_string())?;
    let steps: Vec<usize> = std::iter::once(0).chain(model.first_action..model.first_always).collect();
    let started = Instant::now();
    let results: Vec<Result<Step, String>> = std::thread::scope(|scope| {
        let runs: Vec<_> = steps
            .iter()
            .map(|&k| {
                let (cbmc, file, out) = (&cbmc, &file, dir.path().join(format!("{k}.txt")));
                scope.spawn(move || {
                    let started = Instant::now();
                    let mut last = Step::Unknown(String::new());
                    for turns in [turns, turns * 2, turns * 4] {
                        let mut cmd = Command::new(cbmc);
                        cmd.arg(file)
                            .args(["--function", &format!("prove{k}"), "--unwind", &turns.to_string()])
                            .args(["--unwinding-assertions", "--object-bits", "14", "--stop-on-fail", "--trace"])
                            .args(quiet);
                        last = run_step(cmd, &out, model, k, started)?;
                        if !matches!(last, Step::NeedsTurns) {
                            return Ok(last);
                        }
                        last = Step::Unknown(format!("has a loop that can take more than {turns} turns"));
                    }
                    Ok(last)
                })
            })
            .collect();
        runs.into_iter().map(|r| r.join().map_err(|_| "a proof thread failed".to_owned())?).collect()
    });

    let (mut broken, mut unknown) = (false, false);
    for (&k, result) in steps.iter().zip(results) {
        let name = &model.fns[k].0;
        match result? {
            Step::Proved => {}
            Step::Broken(what, trace) => {
                broken = true;
                println!("NOT PROVED: {name} {what}\n{trace}");
            }
            Step::Unknown(why) => {
                unknown = true;
                println!("UNKNOWN: {name} {why}");
            }
            Step::NeedsTurns => unreachable!("replaced by `Unknown` after the last try"),
        }
    }
    if broken {
        println!(
            "Either these calls are a bug, or the state above them can never happen. If it cannot, add an\n`always*` rule that excludes it: the rule is checked too, so it cannot hide a bug."
        );
        return Ok(1);
    }
    if unknown {
        return Ok(3);
    }
    println!(
        "PROVED: the rules hold after any number of calls, for these buffer sizes and inputs ({:.1} s, CBMC {version})\nOther sizes can still fail, so try at least one more.",
        started.elapsed().as_secs_f64()
    );
    Ok(0)
}

/// The compiled model, then one entry point for `modelInit` and one for each action.
fn harness(model: &Compiled) -> String {
    let mut c = model.c.clone();
    c.push_str("\nState nondet_state(void);\nint64_t nondet_input(void);\n");
    let rules = model.first_always..model.fns.len();
    for (k, (_, inputs)) in model.fns.iter().enumerate().take(model.first_always) {
        if k != 0 && k < model.first_action {
            continue; // modelBound
        }
        let _ = writeln!(c, "void prove{k}(void) {{\n    uint8_t ok = 0;\n    uint32_t trap;\n    const char *msg = NULL;");
        if k == 0 {
            c.push_str("    State s = {0};\n");
        } else {
            c.push_str("    State s = nondet_state();\n");
            for r in rules.clone() {
                let _ = writeln!(c, "    ok = 0;\n    trap = call{r}(&s, NULL, &ok, &msg);\n    __CPROVER_assume(!trap && ok);");
            }
            show(&mut c, model, "before");
        }
        let _ = writeln!(c, "    int64_t in[{}] = {{0}};", inputs.len().max(1));
        for (i, x) in inputs.iter().enumerate() {
            let last = x.lo + i128::from(x.count) - 1;
            let _ = writeln!(c, "    in[{i}] = nondet_input();\n    __CPROVER_assume(in[{i}] >= {} && in[{i}] <= {last});\n    int64_t show_in_{i} = in[{i}];", x.lo);
        }
        let _ = writeln!(c, "    State old = s;\n    ok = 0;\n    trap = call{k}(&s, in, &ok, &msg);\n    __CPROVER_assert(!trap, \"ibx: can stop with an error\");\n    if (trap) return;");
        if k != 0 {
            c.push_str("    if (!ok) {\n");
            for (b, buf) in model.state.iter().enumerate() {
                for i in 0..buf.len {
                    let _ = writeln!(c, "        __CPROVER_assert(s.b{b}[{i}] == old.b{b}[{i}], \"ibx: can return false after changing {}\");", buf.name);
                }
            }
            c.push_str("        return;\n    }\n");
        }
        show(&mut c, model, "after");
        for r in rules.clone() {
            let _ = writeln!(c, "    ok = 0;\n    trap = call{r}(&s, NULL, &ok, &msg);\n    __CPROVER_assert(!trap && ok, \"ibx: can break {}\");", model.fns[r].0);
        }
        c.push_str("}\n");
    }
    c
}

/// Copy the state into plain variables, so CBMC's trace names every element.
fn show(c: &mut String, model: &Compiled, when: &str) {
    for (b, buf) in model.state.iter().enumerate() {
        for i in 0..buf.len {
            let _ = writeln!(c, "    int64_t show_{when}_{b}_{i} = s.b{b}[{i}];");
        }
    }
}

fn run_step(mut cmd: Command, out: &Path, model: &Compiled, k: usize, started: Instant) -> Result<Step, String> {
    let file = std::fs::File::create(out).map_err(|e| e.to_string())?;
    let mut child = cmd
        .stdout(file)
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to run CBMC: {e}"))?;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if started.elapsed() > STEP_TIME {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(Step::Unknown(format!("did not finish in {} s", STEP_TIME.as_secs())));
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let text = std::fs::read(out).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&text);
    // Only an explicit success counts: 0 and this line together.
    if status.code() == Some(0) && text.contains("VERIFICATION SUCCESSFUL") {
        return Ok(Step::Proved);
    }
    let violated = text.rsplit_once("Violated property:").map_or("", |(_, after)| after);
    if let Some(what) = violated.lines().find_map(|l| l.trim().strip_prefix("ibx: ")) {
        // The last `msg="..." (bits)` is the message of the `fail`, contract or check that stopped the call.
        let message = text.lines().rev().find_map(|l| l.trim().strip_prefix("msg=\"")?.split_once("\" ("));
        let what = match message {
            Some((m, _)) if what == "can stop with an error" => format!("can stop with an error: {m}"),
            _ => what.to_owned(),
        };
        return Ok(Step::Broken(what, describe(&text, model, k)));
    }
    if violated.contains("unwinding assertion") {
        return Ok(Step::NeedsTurns);
    }
    let tail: Vec<&str> = text.lines().rev().take(5).collect();
    Err(format!("CBMC stopped unexpectedly ({status}): {}", tail.into_iter().rev().collect::<Vec<_>>().join("\n")))
}

/// The state before the call, the call, and the buffers it changed.
fn describe(trace: &str, model: &Compiled, k: usize) -> String {
    let value = |name: &str| {
        let key = format!("{name}=");
        let raw = trace.lines().rev().find_map(|l| l.trim().strip_prefix(&key))?;
        let digits: String = raw.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
        digits.parse::<i64>().ok()
    };
    let buffer = |when: &str, b: usize| -> Vec<Option<i64>> {
        (0..model.state[b].len).map(|i| value(&format!("show_{when}_{b}_{i}"))).collect()
    };
    let line = |out: &mut String, b: usize, v: &[Option<i64>]| {
        let items: Vec<String> = v.iter().map(|x| x.map_or("?".into(), |n| n.to_string())).collect();
        let _ = writeln!(out, "      {} = [{}]", model.state[b].name, items.join(", "));
    };
    let mut out = String::new();
    let before: Vec<_> = (0..model.state.len()).map(|b| buffer("before", b)).collect();
    if k != 0 {
        for (b, v) in before.iter().enumerate() {
            line(&mut out, b, v);
        }
    }
    let (name, inputs) = &model.fns[k];
    let args: Vec<String> = inputs
        .iter()
        .enumerate()
        .map(|(i, x)| match value(&format!("show_in_{i}")) {
            Some(n) if x.is_bool => format!("{}={}", x.name, n != 0),
            Some(n) => format!("{}={n}", x.name),
            None => format!("{}=?", x.name),
        })
        .collect();
    let _ = write!(out, "  {name}({})", args.join(", "));
    let mut changed = String::new();
    for (b, old) in before.iter().enumerate() {
        let new = buffer("after", b);
        if new.iter().all(Option::is_some) && new != *old {
            line(&mut changed, b, &new);
        }
    }
    if !changed.is_empty() {
        let _ = write!(out, "\n{}", changed.trim_end());
    }
    out
}
