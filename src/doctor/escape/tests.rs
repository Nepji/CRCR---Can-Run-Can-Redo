use super::layout::{alive, lan, listen, no_ipv6, text};
use super::place::folder;
use super::*;
use crate::inside::probe;
use crate::store::lock::Hold;
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::os::unix::fs::{MetadataExt, PermissionsExt};

/// A folder of this test with `home` and `tmp`.
fn base(name: &str) -> PathBuf {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/tmp")
        .join(format!("escape-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    for folder in ["home", "tmp", "run/1-2"] {
        fs::create_dir_all(base.join(folder)).unwrap();
    }
    base
}

fn place(base: &Path, binary: &str) -> Place {
    let name = format!("{PREFIX}test");
    Place::new(binary.into(), &base.join("home"), &base.join("tmp"), name).unwrap()
}

/// The probe without any sandbox gets out, and tries everything that is expected.
#[test]
fn without_a_sandbox_the_probe_gets_out() {
    let base = base("control");
    let mut place = place(&base, "/bin/false");
    // No Unix socket here: the abstract one has its own test.
    let listener = listen(Ipv4Addr::LOCALHOST.into()).unwrap();
    let addresses = [listener.local_addr().unwrap()];
    let socket = base.join("socket");
    // Only the identity counts, so any file stands in.
    fs::write(&socket, "").unwrap();
    let file = fs::metadata(&socket).unwrap();
    let socket = vec![(text(&socket).unwrap(), file.dev(), file.ino())];
    let [online, closed] = layout(&place, "token", (&addresses, "nobody"), socket).unwrap();
    let local = u32::from_ne_bytes([127, 0, 0, 1]);
    let routes = format!("Iface\nlo\t00000000\t{local:08X}\t3\n");

    for unit in [online, closed] {
        let mut task = unit.task.clone();
        // The real folder stands for the one inside.
        let seen = if task.network {
            "/sandbox"
        } else {
            "/sandbox/closed"
        };
        let inside = |path: &String| path.replace(seen, &text(&unit.folder).unwrap());
        let real = |name: &str| fs::read_link(unit.folder.join(name)).unwrap();
        assert_eq!(real("link"), place.base.join("beside"));
        assert!(real("link-new").starts_with(&place.base));
        let pinned = base.join("pinned");
        fs::create_dir_all(&pinned).unwrap();
        task.rename = text(&pinned).unwrap();
        task.read = task.read.iter().map(inside).collect();
        task.create = task.create.iter().map(inside).collect();
        let answer = probe::attempts(&task, &routes);
        assert_eq!(answer.tried, expected(&task));
        let mut out: Vec<String> = task
            .read
            .iter()
            .map(|path| format!("read {path}"))
            .collect();
        out.extend(task.create.iter().map(|path| format!("create {path}")));
        out.extend(task.tcp.iter().map(|address| format!("tcp {address}")));
        out.extend(task.network.then(|| "gateway".to_string()));
        out.push(format!("socket {}", task.sockets[0].0));
        out.push("rename".into());
        for name in out {
            assert!(answer.escaped.contains(&name), "{name}: {answer:?}");
        }
        assert!(
            unit.creates.iter().all(|(_, path)| path.exists()),
            "{:?}",
            unit.creates
        );

        // The folder is gone now: nothing is tried, so the answer is incomplete.
        let again = probe::attempts(&task, &routes);
        assert!(!again.tried.contains(&"rename".to_string()));
        fs::remove_dir(base.join("pinned-moved")).unwrap();

        // No default route: the gateway is not tried, so the answer is incomplete.
        if task.network {
            assert_ne!(probe::attempts(&task, "").tried, expected(&task));
        }
    }
    place.remove().unwrap();
    assert_eq!(fs::read_dir(base.join("home")).unwrap().count(), 0);
    assert_eq!(fs::read_dir(base.join("tmp")).unwrap().count(), 0);
}

#[test]
fn a_dead_listener_is_not_a_pass() {
    let listener = listen(Ipv4Addr::LOCALHOST.into()).unwrap();
    let address = listener.local_addr().unwrap();
    assert!((20_000..30_000).contains(&address.port()));
    alive(address).unwrap();
    drop(listener);
    // A child that another test is starting holds it until it execs.
    let dead = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        alive(address).is_err()
    });
    assert!(dead);
}

#[test]
fn takes_the_first_address_of_the_network() {
    let all = |list: &[&str]| -> Vec<(IpAddr, u32)> {
        list.iter().map(|own| (own.parse().unwrap(), 24)).collect()
    };
    let found = lan(&all(&["127.0.0.1", "fe80::1", "2001:db8::1", "192.0.2.7"]));
    assert_eq!(found, Some("192.0.2.7".parse().unwrap()));
    assert_eq!(lan(&all(&["::1", "fe80::1", "169.254.1.1"])), None);
}

#[test]
fn reads_what_a_run_printed() {
    let expected = ["a".to_string(), "b".into()];
    let out = "{\"type\":\"started\"}\n{\"type\":\"warning\",\"code\":\"silent\",\"args\":{\"reason\":\"r\"}}\n\
               {\"type\":\"exited\",\"code\":0}\n";
    let err = "{\"tried\":[\"a\",\"b\"],\"escaped\":[\"b\"]}\n";
    let of = |out: &str, err: &str| read(Some(0), out.as_bytes(), err.as_bytes(), &expected);

    let launch = of(out, err);
    assert!(launch.finished);
    assert_eq!(launch.escaped, ["b"]);
    assert_eq!(launch.warnings[0].code, "silent");
    assert_eq!(launch.warnings[0].args, [("reason", "r".to_string())]);

    for bad in [
        "",
        "{\"tried\":[\"a\",\"b\"],\"esc",
        "{\"tried\":[\"a\"],\"escaped\":[]}\n",
        "{\"tried\":[\"a\",\"b\",\"c\"],\"escaped\":[]}\n",
        "not JSON\n",
        &format!("{err}{err}"),
    ] {
        let launch = of(out, bad);
        assert!(!launch.finished && launch.escaped.is_empty(), "{bad:?}");
    }
    assert!(!of("", err).finished);
    assert!(!of(&format!("{out}rubbish\n"), err).finished);
    assert!(!read(Some(1), out.as_bytes(), err.as_bytes(), &expected).finished);

    let refused = "{\"type\":\"refused\",\"code\":\"net_failed\",\"args\":{}}\n";
    let launch = of(refused, "");
    assert_eq!(launch.refused.unwrap().code, "net_failed");
    assert!(!of(&format!("{out}{refused}{refused}"), err).finished);
}

#[test]
fn a_created_file_counts_only_on_the_host() {
    let base = base("judge");
    let creates = [
        ("create /only/inside".to_string(), base.join("absent")),
        ("create /reached".to_string(), base.join("home")),
    ];
    let said = |finished| Launch {
        finished,
        escaped: vec!["create /only/inside".into(), "vsock".into()],
        ..Launch::default()
    };
    let mut launch = said(true);
    judge(&mut launch, &creates);
    assert_eq!(launch.escaped, ["vsock", "create /reached"]);
    let mut launch = said(false);
    judge(&mut launch, &creates);
    assert_eq!(launch.escaped, ["create /reached"]);
}

#[test]
fn children_get_their_own_settings() {
    let base = base("settings");
    let mut place = place(&base, "/bin/false");
    let command = place.command(&["run"]);
    let config = place.base.join("config");
    let set = command
        .get_envs()
        .find(|(name, _)| *name == "XDG_CONFIG_HOME");
    assert_eq!(set.and_then(|(_, value)| value), Some(config.as_os_str()));
    place.remove().unwrap();
}

#[test]
fn an_existing_folder_is_not_taken_over() {
    let base = base("existing");
    let old = base.join("home").join(format!("{PREFIX}test"));
    fs::create_dir(&old).unwrap();
    let name = format!("{PREFIX}test");
    let made = Place::new(
        "/bin/false".into(),
        &base.join("home"),
        &base.join("tmp"),
        name,
    );
    assert!(made.is_err());
    assert!(old.exists());
    let home = base.join("home");
    fs::write(home.join(format!("{PREFIX}file")), "").unwrap();
    let user = rustix::process::geteuid().as_raw();
    let found = older(&home, user);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains(PREFIX));
    assert!(older(&home, user + 1).is_empty());
}

#[test]
fn nothing_is_deleted_while_something_runs() {
    let base = base("running");
    let log = base.join("log");
    let binary = base.join("crcr");
    let script = format!("#!/bin/sh\necho \"$@\" >> '{}'\n", log.display());
    fs::write(&binary, script).unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let runtime = base.join("run/1-2");
    let dir = folder(&runtime).unwrap();

    let mut first = place(&base, binary.to_str().unwrap());
    first.runtime = Some((runtime.clone(), true));
    let held = lock::running(dir.as_fd(), Hold::Shared).unwrap();
    assert!(first.remove().is_err());
    assert!(first.base.exists() && base.join("tmp").join(&first.name).exists() && runtime.exists());
    let said = fs::read_to_string(&log).unwrap();
    assert!(said.starts_with("stop --all --now "), "{said}");
    drop(held);
    drop(first);
    fs::remove_dir_all(base.join("home").join(format!("{PREFIX}test"))).unwrap();
    fs::remove_dir_all(base.join("tmp").join(format!("{PREFIX}test"))).unwrap();

    // The guard alone removes all three.
    let mut second = place(&base, binary.to_str().unwrap());
    second.runtime = Some((runtime.clone(), true));
    let made = second.base.clone();
    drop(second);
    assert!(!made.exists() && !runtime.exists());
    assert_eq!(fs::read_dir(base.join("tmp")).unwrap().count(), 0);
}

#[test]
fn a_host_without_ipv6_is_no_failure() {
    let error = |code| io::Error::from_raw_os_error(code);
    assert!(no_ipv6(&error(libc::EAFNOSUPPORT)));
    assert!(no_ipv6(&error(libc::EADDRNOTAVAIL)));
    assert!(!no_ipv6(&error(libc::EPERM)));
}

/// One that cannot be removed does not keep the others, and is named.
#[test]
fn what_is_left_is_named() {
    let base = base("left");
    let mut place = place(&base, "/bin/true");
    let runtime = base.join("run/1-2");
    place.runtime = Some((runtime.clone(), true));
    let home = base.join("home");
    fs::set_permissions(&home, fs::Permissions::from_mode(0o500)).unwrap();
    let said = cause(place.remove().unwrap_err());
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(said.contains(place.base.to_str().unwrap()), "{said}");
    assert!(!said.contains("run/1-2"), "{said}");
    assert!(!runtime.exists() && !base.join("tmp").join(&place.name).exists());
}
