//! What depends on the distribution: the line about the system (ADR 3.11) and the fixes (ADR 3.10).
use crate::error::Warning;

fn of(code: &'static str, name: &'static str, value: impl Into<String>) -> Warning {
    let args = vec![(name, value.into())];
    Warning { code, args }
}

/// A value of `/etc/os-release`, without its quotes.
fn value<'a>(os_release: &'a str, key: &str) -> Option<&'a str> {
    let mut lines = os_release.lines().rev();
    let found = lines.find_map(|line| line.trim().strip_prefix(key)?.strip_prefix('='))?;
    let bare = |quote| found.strip_prefix(quote)?.strip_suffix(quote);
    Some(bare('"').or_else(|| bare('\'')).unwrap_or(found))
}

pub fn distribution(os_release: &str) -> &str {
    value(os_release, "ID").unwrap_or("linux")
}

/// It informs; it changes no state and no exit code.
pub fn system(os_release: &str) -> Warning {
    let id = distribution(os_release);
    let release = value(os_release, "VERSION_ID");
    let code = match (id, release) {
        ("fedora", Some("44")) => "system_supported",
        ("debian", Some("12")) => "system_partly",
        ("debian", Some("13")) | ("arch", _) => "system_untested",
        ("ubuntu", Some("22.04" | "24.04" | "26.04")) => "system_cve",
        ("nixos", _) => "system_unsupported",
        _ => "system_unknown",
    };
    let name = release.map_or_else(|| id.to_string(), |release| format!("{id} {release}"));
    let mut line = of(code, "system", name);
    if code == "system_cve" {
        line.args.push(("date", "2026-12-27".into()));
    }
    line
}

/// `key`: bwrap, bwrap-old, network or sound.
pub fn fix(key: &str, distribution: &str) -> Vec<Warning> {
    let command = match (key, distribution) {
        ("bwrap", "fedora") => "sudo dnf install bubblewrap",
        ("bwrap", "debian") => "sudo apt install bubblewrap",
        ("bwrap", "arch") => "sudo pacman -S bubblewrap",
        ("bwrap-old", "fedora") => "sudo dnf upgrade bubblewrap",
        ("bwrap-old", "debian") => "sudo apt update && sudo apt install bubblewrap",
        ("bwrap-old", "arch") => "sudo pacman -Syu",
        ("network", "fedora") => "sudo dnf install passt nftables",
        ("network", "debian") => "sudo apt install passt nftables",
        ("network", "arch") => "sudo pacman -S passt nftables",
        ("sound", "fedora") => "sudo dnf install pipewire wireplumber pulseaudio-utils",
        ("sound", "debian") => "sudo apt install pipewire wireplumber pulseaudio-utils",
        ("sound", "arch") => "sudo pacman -S pipewire wireplumber libpulse",
        ("bwrap-old", _) => return vec![newer("bubblewrap")],
        _ => {
            let names = match key {
                "bwrap" => "bubblewrap",
                "network" => "pasta (passt), nft (nftables)",
                _ => "pipewire, wireplumber, pactl, pacat",
            };
            return vec![missing(names)];
        }
    };
    let mut all = vec![of("fix_command", "command", command)];
    if (key, distribution) == ("bwrap-old", "debian") {
        all.push(Warning {
            code: "fix_security",
            args: vec![],
        });
    }
    all
}

pub fn missing(names: &str) -> Warning {
    of("fix_missing", "names", names)
}

pub fn newer(names: &str) -> Warning {
    of("fix_newer", "names", names)
}
