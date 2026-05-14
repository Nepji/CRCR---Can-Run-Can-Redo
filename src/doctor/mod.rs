pub mod checks;
pub mod escape;
pub mod fixes;

use crate::cli::out::Out;
use crate::error::{Error, Kind, Result, Warning};
use crate::names::show;
use crate::sys;
use crate::texts;
use checks::{Check, State};
use libc::{SIGHUP, SIGINT, SIGTERM};
use serde_json::{Value, json};
use std::os::fd::AsFd;
use std::path::Path;

/// What the self-test does not cover.
const REACH: &str = "covers Linux programs without allowed folders";

// FOLDER limits only the note about previews, which comes with the other checks (0027b).
pub fn run(_folder: Option<&Path>, out: &mut Out) -> Result<u8> {
    let broken = |cause: std::io::Error| {
        let args = vec![("part", "self-test".to_string())];
        Error::new(Kind::Failed, "build_failed", args).because(cause)
    };
    let signals = sys::signals(&[SIGINT, SIGTERM, SIGHUP]).map_err(broken)?;
    let tried = escape::test(signals.as_fd());
    let signal = sys::next_signal(signals.as_fd()).map_err(broken)?;
    Ok(finish(&line(tried), signal, texts::lang(), out))
}

/// After a signal too the line is said: what is left and what got out must not be lost.
fn finish(check: &Check, signal: Option<i32>, lang: texts::Lang, out: &mut Out) -> u8 {
    let exit = report(check, lang, out);
    signal.map_or(exit, |signal| (128 + signal) as u8)
}

/// The line `escape`: no proof, no claim.
fn line(tried: Result<escape::Tried>) -> Check {
    let mut check = Check {
        name: "escape",
        state: State::Blocked,
        lost: vec![],
        fix: vec![],
        detail: None,
    };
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
                    let why = launch.refused.as_ref().map(why).unwrap_or_default();
                    notes.push(format!("the run {name} did not finish{why}"));
                }
            }
            if let Some(refused) = offline {
                notes.push(format!("only without internet{}", why(refused)));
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

fn why(refused: &Warning) -> String {
    let reason = refused.args.iter().find(|(name, _)| *name == "reason");
    let reason = reason.map_or_else(String::new, |(_, reason)| format!(" {reason}"));
    format!(": {}{reason}", refused.code)
}

/// Prints the line and gives the exit code.
fn report(check: &Check, lang: texts::Lang, out: &mut Out) -> u8 {
    let text = |warning: &Warning| texts::text(lang, warning.code, &warning.args);
    let joined = |all: &[Warning]| all.iter().map(text).collect::<Vec<_>>().join(" ");
    let state = match check.state {
        State::Ok => "ok",
        State::Warning => "warning",
        State::Blocked => "blocked",
    };
    let label = texts::text(lang, &format!("check_{}", check.name), &vec![]);
    let detail = check.detail.as_ref();
    let shown = detail.map_or_else(String::new, |d| format!(" ({})", show(d.as_bytes())));
    let translated = texts::text(lang, &format!("state_{state}"), &vec![]);
    out.plain(&format!("{translated}  {label}{shown}"));
    for warning in check.lost.iter().chain(&check.fix) {
        out.plain(&format!("    {}", text(warning)));
    }
    let lost = joined(&check.lost);
    let fix = (!check.fix.is_empty()).then(|| joined(&check.fix));
    let line: Value = json!({
        "name": check.name,
        "state": state,
        "text": if lost.is_empty() { label } else { lost },
        "fix": fix,
        "cause": detail,
    });
    out.result("doctor", json!({ "checks": [line] }));
    if check.state == State::Blocked { 4 } else { 0 }
}

#[cfg(test)]
mod tests;
