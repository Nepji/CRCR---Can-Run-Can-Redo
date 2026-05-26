//! `wine` and `proton`: what a launch would do with them. Nothing is started.
use super::{Check, State};
use crate::doctor::escape::cause;
use crate::doctor::fixes::missing;
use crate::engines::{self, Engine};
use crate::launch::tools;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

const FOUND: &str = "found, not started";

pub fn engines() -> Vec<Check> {
    match engines::installed() {
        Ok(installed) => {
            let wine = installed.iter().any(|found| found.engine == Engine::Wine);
            let protons = installed.iter().filter_map(|found| match &found.engine {
                Engine::Proton(name) => Some((name.clone(), prepared(&found.folder))),
                _ => None,
            });
            players(
                wine,
                &protons.collect::<Vec<_>>(),
                tools::find("python3").is_some(),
            )
        }
        Err(error) => {
            let why = cause(error);
            vec![
                Check::untested("wine", why.clone()),
                Check::untested("proton", why),
            ]
        }
    }
}

/// The two tests with which the script of `engines/proton.rs` refuses a launch.
fn prepared(proton: &Path) -> bool {
    if !proton.join("files/share/default_pfx").is_dir() {
        return false;
    }
    let Ok(fixups) = fs::metadata(proton.join("steampipe_fixups.json")) else {
        return true;
    };
    let kept = fs::read(proton.join("files/steampipe_fixups_mtime")).unwrap_or_default();
    let kept = String::from_utf8_lossy(&kept);
    let first = kept.lines().next().unwrap_or_default();
    first.split('.').next() == Some(&*fixups.mtime().to_string())
}

/// `protons`: each name, and whether Steam has prepared it.
fn players(wine: bool, protons: &[(String, bool)], python: bool) -> Vec<Check> {
    let usable = python && protons.iter().any(|(_, prepared)| *prepared);
    // With neither, "only with the other one" would be false.
    let lost = |name, only| {
        let code = if wine || usable { only } else { "lost_engines" };
        Check::lost(name, code)
    };
    let wine_line = match wine {
        true => Check::ok("wine").detail(FOUND),
        false => lost("wine", "lost_wine").fix(vec![missing("Wine")]),
    };
    let proton = if protons.is_empty() {
        lost("proton", "lost_proton")
    } else if !python {
        lost("proton", "lost_proton").fix(vec![missing("python3")])
    } else if !usable {
        lost("proton", "lost_proton")
            .detail("Steam has not prepared it: start a game with it in Steam once")
    } else if protons.len() == 1 {
        Check::ok("proton").detail(FOUND)
    } else {
        // `engine_choice`: a launch that names no version is refused.
        let names = protons.iter().map(|(name, prepared)| match prepared {
            true => name.clone(),
            false => format!("{name} (not prepared by Steam)"),
        });
        let names = names.collect::<Vec<_>>().join(", ");
        let detail = format!("several, a launch must name one (proton:NAME): {names}");
        Check::new("proton", State::Warning).detail(detail)
    };
    vec![wine_line, proton]
}

#[cfg(test)]
mod tests;
