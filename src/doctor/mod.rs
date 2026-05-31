pub mod checks;
mod copy;
pub mod escape;
pub mod fixes;

use crate::cli::out::Out;
use crate::error::{Error, Kind, Result, Warning};
use crate::launch::tools;
use crate::names::show;
use crate::policy::{forbidden, unit};
use crate::store::{grants, known};
use crate::sys;
use crate::texts;
use checks::{Check, State};
use libc::{SIGHUP, SIGINT, SIGTERM};
use serde_json::{Value, json};
use std::fs;
use std::os::fd::AsFd;
use std::path::Path;

/// What the self-test does not cover.
const REACH: &str = "covers Linux programs without allowed folders";

pub fn run(folder: Option<&Path>, out: &mut Out) -> Result<u8> {
    // A broken file stops every launch, so there is nothing to test.
    let (mut roots, old) = copy::settings(grants::load().map(drop), known::load())?;
    if let Some(folder) = folder {
        // Refuses a folder outside every sandbox with `not_in_sandbox`.
        roots = vec![unit::find_root(folder)?.path];
    }
    let broken = |cause: std::io::Error| {
        let args = vec![("part", "self-test".to_string())];
        Error::new(Kind::Failed, "build_failed", args).because(cause)
    };
    let release = fs::read_to_string("/etc/os-release")
        .or_else(|_| fs::read_to_string("/usr/lib/os-release"))
        .unwrap_or_default();
    let distribution = fixes::distribution(&release);
    let signals = sys::signals(&[SIGINT, SIGTERM, SIGHUP]).map_err(broken)?;

    let mut all = checks::host(distribution);
    let refused = forbidden::own_place().err();
    let not_run = |cause| Err(Error::new(Kind::Failed, "build_failed", vec![]).because(cause));
    let tried = if all.iter().any(|check| check.state == State::Blocked) {
        not_run("not run")
    } else if refused.is_some() {
        // The test starts this copy, and this copy refuses to start anything.
        not_run("not run: this copy starts nothing")
    } else {
        escape::test(signals.as_fd())
    };
    let seen = tried.as_ref().ok();
    if let Some(tried) = seen {
        checks::ran(&mut all, tried);
    }
    let found = |name: &str| tools::find(name).is_some();
    all.extend(checks::launched(seen, distribution, found));
    all.extend(checks::desktop());
    all.extend(checks::engines());
    all.extend([checks::gpu(seen), checks::cve(), checks::previews(&roots)]);
    all.push(checks::handler());
    all.push(line(tried));
    all.insert(0, copy::check(old, refused));

    let signal = sys::next_signal(signals.as_fd()).map_err(broken)?;
    let system = fixes::system(&release);
    Ok(finish(&system, &all, signal, texts::lang(), out))
}

/// After a signal too the lines are said: what is left and what got out must not be lost.
fn finish(
    system: &Warning,
    checks: &[Check],
    signal: Option<i32>,
    lang: texts::Lang,
    out: &mut Out,
) -> u8 {
    // An interrupted self-test is no verdict.
    let exit = report(system, checks, signal.is_none(), lang, out);
    signal.map_or(exit, |signal| (128 + signal) as u8)
}

/// The line `escape`: no proof, no claim.
fn line(tried: Result<escape::Tried>) -> Check {
    let mut check = Check::new("escape", State::Blocked);
    let mut notes = vec![REACH.to_string()];
    match tried {
        Err(error) => {
            notes.push(format!("did not finish: {}", escape::cause(error)));
        }
        Ok(tried) => {
            let (online, closed) = (&tried.online, &tried.closed);
            let mut escaped = [&online.escaped[..], &closed.escaped[..]].concat();
            escaped.sort();
            escaped.dedup();
            // Without internet tools the run under `no-net` decides alone.
            let offline = online
                .refused
                .as_ref()
                .filter(|why| why.code == "net_failed");
            let mut unfinished = false;
            for (launch, name, needed) in [
                (online, "with internet", offline.is_none()),
                (closed, "under no-net", true),
            ] {
                if needed && !launch.finished {
                    unfinished = true;
                    let why = launch.refused.as_ref().map(escape::why).unwrap_or_default();
                    notes.push(format!("the run {name} did not finish{why}"));
                }
            }
            if let Some(refused) = offline {
                notes.push(format!("only without internet{}", escape::why(refused)));
            }
            if !escaped.is_empty() {
                let reason = vec![("reason", escaped.join(", "))];
                check.lost.push(Warning {
                    code: "escape_failed",
                    args: reason,
                });
            } else if !unfinished && !tried.left {
                check.state = State::Ok;
            }
            notes.extend(tried.notes);
        }
    }
    check.detail = Some(notes.join("; "));
    check
}

/// Prints the report and gives the exit code.
fn report(
    system: &Warning,
    checks: &[Check],
    verdict: bool,
    lang: texts::Lang,
    out: &mut Out,
) -> u8 {
    let text = |warning: &Warning| texts::text(lang, warning.code, &warning.args);
    let fixed = |code: &str| texts::text(lang, code, &vec![]);
    let joined = |all: &[Warning]| all.iter().map(text).collect::<Vec<_>>().join(" ");
    out.plain(&text(system));
    let mut lines: Vec<Value> = vec![];
    for check in checks {
        let state = match check.state {
            State::Ok => "ok",
            State::Warning => "warning",
            State::Blocked => "blocked",
        };
        let label = fixed(&format!("check_{}", check.name));
        let detail = check.detail.as_ref();
        let shown = detail.map_or_else(String::new, |d| format!(" ({})", show(d.as_bytes())));
        out.plain(&format!(
            "{}  {label}{shown}",
            fixed(&format!("state_{state}"))
        ));
        for warning in check.lost.iter().chain(&check.fix) {
            out.plain(&format!("    {}", text(warning)));
        }
        let lost = joined(&check.lost);
        let fix = (!check.fix.is_empty()).then(|| joined(&check.fix));
        lines.push(json!({
            "name": check.name,
            "state": state,
            "text": if lost.is_empty() { label } else { lost },
            "fix": fix,
            "cause": detail,
        }));
    }
    let blocked = checks.iter().any(|check| check.state == State::Blocked);
    if verdict {
        out.plain(&fixed(if blocked {
            "doctor_blocked"
        } else {
            "doctor_works"
        }));
    }
    out.plain(&fixed("honest"));
    let system = json!({ "code": system.code, "text": text(system) });
    out.result("doctor", json!({ "system": system, "checks": lines }));
    if blocked { 4 } else { 0 }
}

#[cfg(test)]
mod tests;
