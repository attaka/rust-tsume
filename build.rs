//! Stamp the tool version into the binary (REQ-008 stage 0-2).
//!
//! Analysis records must name the exact tool build that produced
//! them: the REQ-008 pilot found an old binary returning different
//! defence verdicts than the current one, so an unstamped record
//! cannot be trusted or reproduced. The commit is taken from the
//! `RT_TOOL_COMMIT` environment variable when set (the snapshot /
//! API-driven build flow sets it explicitly), else from
//! `git rev-parse HEAD` when building inside a checkout, else the
//! literal `unknown` -- never a guessed value.

use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=RT_TOOL_COMMIT");
    println!("cargo:rerun-if-changed=.git/HEAD");
    let commit = std::env::var("RT_TOOL_COMMIT")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            Command::new("git")
                .args(["rev-parse", "HEAD"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=RT_TOOL_COMMIT={commit}");
}
