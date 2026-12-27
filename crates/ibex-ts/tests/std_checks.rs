//! Runs `std_checks.mjs`, which compares the standard library with simple versions of its functions.
//!
//! @ref LLP 0020.033#3-design — plain Node on the packages `--init` writes, with no compiler support

use std::path::Path;
use std::process::Command;

#[test]
fn std_matches_simple_versions() {
    let dir = std::env::temp_dir().join(format!("ibex_std_checks_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    ibex_ts::write_ibex_packages(&dir.join("node_modules")).unwrap();
    let checks = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/std_checks.mjs");
    std::fs::copy(checks, dir.join("std_checks.mjs")).unwrap();
    let run = Command::new("node").arg("std_checks.mjs").current_dir(&dir).output();
    std::fs::remove_dir_all(&dir).unwrap();
    let run = run.expect("this test needs Node");
    let (out, err) = (String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr));
    assert!(run.status.success() && out.contains(" checks, 0 failed"), "{out}{err}");
}
