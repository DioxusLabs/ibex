//! `ibex3c --ibx --model <file> --faults`: break the imported modules in small ways, one at a time,
//! and list the breaks the model does not notice.
//!
//! @ref LLP 0020.031#33-results — verdicts, and why there is no score or threshold

use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ibex_ts::faults::{Fault, find_faults};
use ibex_ts::{LinkedSource, check_and_certify_linked};

use crate::ibx_model::{Compiled, Limits, run_search, search_model, shorten, unusable};

const MAX_FAULTS: usize = 400;
const MAX_THREADS: usize = 8;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Verdict {
    Caught,
    Rejected,
    Unfinished,
    Missed,
}

pub fn run_ibx_faults(path: &Path) -> ExitCode {
    let started = Instant::now();
    let base = match search_model(path) {
        Ok(s) => s,
        Err(e) => return unusable(path, "--model --faults", &e),
    };
    if base.code != 0 {
        print!("{}: {}", path.display(), base.report);
        println!("  --faults needs a model that holds");
        return ExitCode::from(base.code);
    }
    let limits = Limits { time: started.elapsed() * 5 + Duration::from_secs(2), state_mib: 256 };
    let all = find_faults(&base.linked, &base.ran);
    let found = all.len();
    let faults = spread(all);
    let verdicts = try_all(&base.linked, &faults, limits);
    let count = |v: Verdict| verdicts.iter().filter(|&&x| x == v).count();
    println!(
        "{}: {} breaks: {} caught, {} missed, {} rejected by the compiler, {} unfinished",
        path.display(),
        faults.len(),
        count(Verdict::Caught),
        count(Verdict::Missed),
        count(Verdict::Rejected),
        count(Verdict::Unfinished),
    );
    if found > faults.len() {
        println!("  {} more breaks were not tried", found - faults.len());
    }
    print_missed(&faults, &verdicts);
    ExitCode::SUCCESS
}

/// At most `MAX_FAULTS`, taking one from each function in turn.
fn spread(all: Vec<Fault>) -> Vec<Fault> {
    if all.len() <= MAX_FAULTS {
        return all;
    }
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut ranked: Vec<(usize, usize, Fault)> = all
        .into_iter()
        .enumerate()
        .map(|(i, f)| {
            let nth = seen.entry(f.function.clone()).or_default();
            *nth += 1;
            (*nth, i, f)
        })
        .collect();
    ranked.sort_by_key(|&(nth, i, _)| (nth, i));
    ranked.truncate(MAX_FAULTS);
    ranked.sort_by_key(|&(_, i, _)| i);
    ranked.into_iter().map(|(_, _, f)| f).collect()
}

fn try_all(linked: &LinkedSource, faults: &[Fault], limits: Limits) -> Vec<Verdict> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(MAX_THREADS);
    let next = AtomicUsize::new(0);
    let mut verdicts = vec![Verdict::Unfinished; faults.len()];
    let (tx, rx) = mpsc::channel();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            let (tx, next) = (tx.clone(), &next);
            scope.spawn(move || {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(fault) = faults.get(i) else {
                        break;
                    };
                    let _ = tx.send((i, try_one(&fault.apply(linked), limits)));
                }
            });
        }
        drop(tx);
        for (i, v) in rx {
            verdicts[i] = v;
        }
    });
    verdicts
}

fn try_one(broken: &LinkedSource, limits: Limits) -> Verdict {
    let Ok(checked) = check_and_certify_linked(broken, false) else {
        return Verdict::Rejected;
    };
    let Ok(model) = Compiled::new(&checked.module, 0) else {
        return Verdict::Rejected;
    };
    match run_search(&model.search_c(limits), limits) {
        Ok((_, 0)) => Verdict::Missed,
        Ok((_, 1)) => Verdict::Caught,
        _ => Verdict::Unfinished,
    }
}

/// Grouped by function, with all the missed breaks of one source line together. A function where
/// nothing was caught gets one line: which breaks were missed says nothing more.
fn print_missed(faults: &[Fault], verdicts: &[Verdict]) {
    let here = std::env::current_dir().unwrap_or_default();
    let mut counts: BTreeMap<(&str, &str), (usize, usize)> = BTreeMap::new();
    for (f, v) in faults.iter().zip(verdicts) {
        let (caught, missed) = counts.entry((&f.file, &f.function)).or_default();
        *caught += usize::from(*v == Verdict::Caught);
        *missed += usize::from(*v == Verdict::Missed);
    }
    let mut function = None;
    let mut line = None;
    for f in faults.iter().zip(verdicts).filter(|(_, v)| **v == Verdict::Missed).map(|(f, _)| f) {
        let (caught, missed) = counts[&(f.file.as_str(), f.function.as_str())];
        if function != Some((&f.file, &f.function)) {
            print!("{}  {} in {}", if line.is_some() { "\n" } else { "" }, f.function, shorten(&f.file, &here));
            println!("{}", if caught == 0 { format!(": all {missed} missed") } else { String::new() });
            function = Some((&f.file, &f.function));
            line = None;
        }
        if caught == 0 {
            continue;
        }
        if line == Some(f.line) {
            print!(", ");
        } else {
            print!("{}    line {}: ", if line.is_some() { "\n" } else { "" }, f.line);
            line = Some(f.line);
        }
        if f.to == ";" {
            print!("delete `{}`", f.from.split_whitespace().collect::<Vec<_>>().join(" "));
        } else {
            print!("`{}` to `{}` at column {}", f.from, f.to, f.column);
        }
    }
    if line.is_some() {
        println!();
    }
}
