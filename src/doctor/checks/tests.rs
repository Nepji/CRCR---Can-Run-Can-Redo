use super::*;
use crate::doctor::fixes;
use std::os::unix::fs::PermissionsExt;

fn codes(warnings: &[Warning]) -> Vec<&str> {
    warnings.iter().map(|warning| warning.code).collect()
}

fn of(code: &'static str, reason: &str) -> Warning {
    let args = vec![("reason", reason.to_string())];
    Warning { code, args }
}

fn done(warnings: Vec<Warning>) -> Launch {
    Launch {
        finished: true,
        warnings,
        ..Launch::default()
    }
}

fn command(all: &[Warning]) -> &str {
    &all[0].args[0].1
}

#[test]
fn every_fix_of_the_table() {
    let table = [
        (
            "bwrap",
            [
                "sudo dnf install bubblewrap",
                "sudo apt install bubblewrap",
                "sudo pacman -S bubblewrap",
            ],
        ),
        (
            "bwrap-old",
            [
                "sudo dnf upgrade bubblewrap",
                "sudo apt update && sudo apt install bubblewrap",
                "sudo pacman -Syu",
            ],
        ),
        (
            "network",
            [
                "sudo dnf install passt nftables",
                "sudo apt install passt nftables",
                "sudo pacman -S passt nftables",
            ],
        ),
        (
            "sound",
            [
                "sudo dnf install pipewire wireplumber pulseaudio-utils",
                "sudo apt install pipewire wireplumber pulseaudio-utils",
                "sudo pacman -S pipewire wireplumber libpulse",
            ],
        ),
    ];
    for (key, commands) in table {
        for (distribution, wanted) in ["fedora", "debian", "arch"].into_iter().zip(commands) {
            let found = fix(key, distribution);
            assert_eq!(command(&found), wanted, "{key} {distribution}");
            let more: &[&str] = match (key, distribution) {
                ("bwrap-old", "debian") => &["fix_command", "fix_security"],
                _ => &["fix_command"],
            };
            assert_eq!(codes(&found), more, "{key} {distribution}");
        }
        let other = if key == "bwrap-old" {
            "fix_newer"
        } else {
            "fix_missing"
        };
        for distribution in ["ubuntu", "linux", "Fedora"] {
            assert_eq!(
                codes(&fix(key, distribution)),
                [other],
                "{key} {distribution}"
            );
        }
    }
}

#[test]
fn the_system_line() {
    for (os_release, code, name) in [
        (
            "ID=fedora\nVERSION_ID=44\n",
            "system_supported",
            "fedora 44",
        ),
        (
            "# c\nID=\"debian\"\nVERSION_ID='12'\n",
            "system_partly",
            "debian 12",
        ),
        ("ID=debian\nVERSION_ID=13\n", "system_untested", "debian 13"),
        ("ID=arch\n", "system_untested", "arch"),
        (
            "ID=ubuntu\nVERSION_ID=\"24.04\"\n",
            "system_cve",
            "ubuntu 24.04",
        ),
        (
            "ID=nixos\nVERSION_ID=26.05\n",
            "system_unsupported",
            "nixos 26.05",
        ),
        ("ID=fedora\nVERSION_ID=45\n", "system_unknown", "fedora 45"),
        ("VERSION_ID=1\n", "system_unknown", "linux 1"),
        ("", "system_unknown", "linux"),
    ] {
        let line = fixes::system(os_release);
        assert_eq!(
            (line.code, &*line.args[0].1),
            (code, name),
            "{os_release:?}"
        );
    }
    let hostile = fixes::system("ID=a\x1b\n");
    let shown = crate::texts::text(crate::texts::Lang::En, hostile.code, &hostile.args);
    assert!(shown.starts_with("a\\x1b is not"), "{shown}");
}

#[test]
fn the_checked_list_is_empty() {
    let list = include_str!("../../../data/known-fixed.toml");
    let list: toml::Table = toml::from_str(list).unwrap();
    assert!(list.is_empty(), "an entry needs the lookup: {list:?}");
}

#[test]
fn bwrap_and_namespaces() {
    let help = b"  --bind-fd FD DEST\n --as-pid-1\n --disable-userns\n --add-seccomp-fd FD\n";
    assert_eq!(options(help).state, State::Ok);
    let lacking = options(b"--bind-fd --as-pid-1 --disable-userns-x --add-seccomp-fd");
    assert_eq!(lacking.state, State::Blocked);
    assert_eq!(lacking.detail.unwrap(), "bwrap lacks --disable-userns");

    let old = unusable(&BadBwrap::Old((0, 11, 0)), "fedora");
    assert_eq!(command(&old.fix), "sudo dnf upgrade bubblewrap");
    assert!(unusable(&BadBwrap::Setuid, "fedora").fix.is_empty());
    assert!(unusable(&BadBwrap::Unknown, "fedora").fix.is_empty());
    let gone = unusable(&BadBwrap::Missing, "fedora");
    assert_eq!(command(&gone.fix), "sudo dnf install bubblewrap");

    let failed = || Err("no".to_string());
    let none = |_: &str| None;
    assert_eq!(namespaces(Ok(()), "fedora", none).state, State::Ok);
    let unknown = namespaces(failed(), "fedora", none);
    assert_eq!((unknown.state, unknown.fix.len()), (State::Blocked, 0));
    let apparmor = |name: &str| {
        let value = match name {
            "user/max_user_namespaces" => "100",
            "kernel/apparmor_restrict_unprivileged_userns" => "1",
            _ => return None,
        };
        Some(value.to_string())
    };
    let fix = &namespaces(failed(), "ubuntu", apparmor).fix[0];
    assert_eq!(fix.code, "fix_setting");
    assert_eq!(
        fix.args[0].1,
        "kernel.apparmor_restrict_unprivileged_userns"
    );
    let hardened = |_: &str| Some("6.1-hardened".to_string());
    let arch = namespaces(failed(), "arch", hardened);
    assert_eq!(codes(&arch.fix), ["fix_kernel"]);
}

#[test]
fn once_needs_an_overlay() {
    assert_eq!(once(Ok(())).state, State::Ok);
    assert_eq!(codes(&once(Err("no".into())).lost), ["lost_once"]);
}

#[test]
fn what_the_launches_say() {
    let all = |_: &str| true;
    let good = Tried {
        online: done(vec![]),
        closed: done(vec![]),
        ..Tried::default()
    };
    let lines = launched(Some(&good), "fedora", all);
    assert!(
        lines.iter().all(|line| line.state == State::Ok),
        "{lines:?}"
    );
    assert_eq!(gpu(Some(&good)).state, State::Ok);

    let warned = Tried {
        online: done(vec![of("no_names", "n")]),
        closed: done(vec![of("silent", "s"), of("gpu_software", "g")]),
        ..Tried::default()
    };
    let lines = launched(Some(&warned), "fedora", all);
    assert_eq!(lines[0].state, State::Ok);
    assert_eq!(codes(&lines[1].lost), ["no_names"]);
    assert_eq!(codes(&lines[2].lost), ["silent"]);
    assert!(lines[2].fix.is_empty());
    assert_eq!(codes(&gpu(Some(&warned)).lost), ["gpu_software"]);
    let sound = &launched(Some(&warned), "fedora", |name| name != "pacat")[2];
    assert!(command(&sound.fix).contains("pulseaudio-utils"));

    let refused = |why| Tried {
        online: Launch {
            refused: Some(of("net_failed", why)),
            ..Launch::default()
        },
        closed: done(vec![]),
        ..Tried::default()
    };
    let old = &launched(Some(&refused("pasta is too old")), "fedora", all)[0];
    assert_eq!(codes(&old.lost), ["lost_network"]);
    assert_eq!(codes(&old.fix), ["fix_newer"]);
    let gone = &launched(Some(&refused("pasta not found")), "fedora", |_| false)[0];
    assert_eq!(command(&gone.fix), "sudo dnf install passt nftables");

    for tried in [None, Some(&Tried::default())] {
        for line in launched(tried, "fedora", all).iter().chain([&gpu(tried)]) {
            assert_eq!(line.state, State::Warning, "{line:?}");
            assert!(line.lost.is_empty(), "{line:?}");
        }
    }

    let mut checks = vec![Check::ok("bwrap")];
    ran(&mut checks, &good);
    assert_eq!(checks[0].state, State::Ok);
    let closed = Launch {
        refused: Some(of("no_system", "r")),
        ..Launch::default()
    };
    let tried = Tried {
        closed,
        ..Tried::default()
    };
    ran(&mut checks, &tried);
    assert_eq!(checks[0].state, State::Blocked);

    // A broken Wayland refuses the launch too, and says nothing about `bwrap`.
    let mut checks = vec![Check::ok("bwrap")];
    let mut wayland = Tried::default();
    wayland.closed.refused = Some(Warning {
        code: "build_failed",
        args: vec![("part", "Wayland".into())],
    });
    ran(&mut checks, &wayland);
    assert_eq!(checks[0].state, State::Ok);
}

#[test]
fn kernel_and_previews() {
    assert_eq!(unconfirmed(true, false).state, State::Ok);
    assert_eq!(codes(&unconfirmed(true, true).lost), ["kernel_unconfirmed"]);
    let unloaded = unconfirmed(false, false);
    assert_eq!(codes(&unloaded.lost), ["kernel_unconfirmed"]);
    assert!(unloaded.detail.unwrap().contains("not found as a module"));

    assert_eq!(previews(&[]).state, State::Ok);
    let known = previews(&["/a b".into(), "/c".into()]);
    assert_eq!(codes(&known.lost), ["visible_folder"]);
    let roots: Vec<_> = known.fix.iter().map(|fix| &*fix.args[0].1).collect();
    assert_eq!(roots, ["/a b", "/c"].map(|root| encode_path(root.as_ref())));
}

#[test]
fn a_home_without_creation_time_names_the_file_system() {
    let args = vec![("folder", "f".into()), ("type", "6969".into())];
    let error = Error::new(crate::error::Kind::Refused, "bad_filesystem", args);
    assert!(unidentified(&error).ends_with("type 0x6969"));
}

#[test]
fn the_runtime_folder_is_private() {
    assert!(!private(None));
    assert!(!private(Some("relative".into())));
    assert!(!private(Some("/usr".into())));
    let own = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "target/doctor-tests/private-{}",
        std::process::id()
    ));
    fs::create_dir_all(&own).unwrap();
    fs::set_permissions(&own, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(private(Some(own.clone())));
    fs::set_permissions(&own, fs::Permissions::from_mode(0o750)).unwrap();
    assert!(!private(Some(own.clone())));
    fs::remove_dir(&own).unwrap();
}

#[test]
fn the_double_click_line() {
    use crate::cli::handler::State as Found;
    for (found, state, code) in [
        (Found::Off, State::Ok, "handler_is_off"),
        (Found::On, State::Ok, "handler_is_on"),
        (Found::NotFirst("a/b"), State::Warning, "handler_not_first"),
        (Found::Gone("/g".into()), State::Warning, "handler_dead"),
        (Found::NoGui("/g".into()), State::Warning, "handler_no_gui"),
    ] {
        let check = super::handler::line(found);
        assert_eq!((check.name, check.state), ("handler", state));
        assert_eq!(check.lost[0].code, code);
        let said = crate::texts::text(crate::texts::Lang::Uk, code, &check.lost[0].args);
        assert!(!said.contains('{'), "{said}");
    }
}
