//! Whether a launch gets a private Xwayland, and with which arguments.
use crate::launch::tools;
use std::time::Duration;

/// As long as the display has for its start.
const LIMIT: Duration = Duration::from_secs(2);

/// Sets `DISPLAY` if `wanted`; the arguments of the private Xwayland. `version`: what it says about
/// itself, only asked if wanted.
pub(super) fn prepare(
    wanted: bool,
    env: &mut Vec<(String, String)>,
    version: impl FnOnce() -> Vec<u8>,
) -> Option<Vec<String>> {
    if !wanted {
        return None;
    }
    env.push(("DISPLAY".into(), ":0".into()));
    Some(arguments(&version()))
}

/// The host's program is the one inside: `/usr` is shared. Nothing if it cannot be asked.
pub(super) fn version() -> Vec<u8> {
    let tool = tools::find("Xwayland");
    let said = tool.and_then(|tool| tools::ask(&tool, &["-version"], LIMIT).ok());
    said.map_or_else(Vec::new, |said| [said.stdout, said.stderr].concat())
}

/// `-decorate` and a delay for `-terminate` came with 23.1; an older or unknown version ends at an unknown option.
fn arguments(version: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(version);
    let number = text.split_once("Xwayland Version ").and_then(|(_, rest)| {
        let mut parts = rest.split(['.', ' ', '\n']).map(str::parse::<u32>);
        Some((parts.next()?.ok()?, parts.next()?.ok()?))
    });
    let all: &[&str] = if number.is_some_and(|number| number >= (23, 1)) {
        &["-geometry", "1024x768", "-decorate", "-terminate", "5"]
    } else {
        &["-terminate"]
    };
    all.iter().map(|argument| argument.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_by_version() {
        let said = |number: &str| format!("The X.Org Foundation Xwayland Version {number} (1)\n");
        for new in ["23.1.0", "24.1.6"] {
            let all = arguments(said(new).as_bytes()).join(" ");
            assert_eq!(all, "-geometry 1024x768 -decorate -terminate 5", "{new}");
        }
        for other in [&said("23.0.99"), &said("1.20.14"), &said("x.1"), ""] {
            let all = arguments(other.as_bytes()).join(" ");
            assert_eq!(all, "-terminate", "{other}");
        }
    }

    #[test]
    fn display_only_with_a_private_xwayland() {
        let mut env = vec![];
        assert_eq!(prepare(false, &mut env, || panic!("asked")), None);
        assert!(env.is_empty());
        assert!(prepare(true, &mut env, Vec::new).is_some());
        assert_eq!(env, [("DISPLAY".to_string(), ":0".to_string())]);
    }
}
