use super::*;
use crate::engines::{Engine, Installed};
use crate::launch::plan::tests::{NO, engine, games, grant, planned, viewed};
use crate::names::{decode, encode_path};
use crate::policy::forbidden::tests::{Tmp, code};
use crate::store::grants::Mode;
use std::collections::BTreeSet;
use std::fs;
use std::os::fd::AsFd;

mod lists;
mod swaps;

const ALONE: &[&str] = &["no-share"];

/// Looks below `<tmp>/sys`; the user's numbers in lists are 1234 and 2345.
pub(in crate::launch) fn host(tmp: &Tmp) -> Host {
    tmp.folder("sys/etc");
    Host {
        uid: 1234,
        gid: 2345,
        base: tmp.at("sys"),
        lang: None,
        term: None,
        own: fs::File::open(tmp.file("own", "")).unwrap().into(),
        gpu: Gpu::default(),
    }
}

fn native() -> Installed {
    engine(Engine::Native, "")
}

/// How many values follow each option of ADR 3.7, and which of them is a host path.
fn shape(option: &str) -> (usize, Option<usize>) {
    match option {
        "--unshare-user"
        | "--disable-userns"
        | "--unshare-pid"
        | "--unshare-ipc"
        | "--unshare-uts"
        | "--unshare-cgroup-try"
        | "--unshare-net"
        | "--new-session"
        | "--die-with-parent"
        | "--as-pid-1"
        | "--clearenv" => (0, None),
        "--uid" | "--gid" | "--hostname" | "--cap-drop" | "--add-seccomp-fd" | "--tmpfs"
        | "--proc" | "--dev" | "--perms" | "--dir" | "--remount-ro" | "--chdir" => (1, None),
        "--overlay-src" | "--tmp-overlay" => (1, None),
        "--symlink" | "--setenv" | "--ro-bind-data" | "--bind-data" | "--bind-fd"
        | "--ro-bind-fd" => (2, None),
        "--ro-bind" | "--dev-bind-try" => (2, Some(0)),
        other => panic!("{other}"),
    }
}

/// The host paths in the options, read a second time and without the code that wrote them.
fn sources(args: &[String]) -> Vec<&str> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < args.len() {
        let (values, source) = shape(&args[at]);
        assert!(at + values < args.len());
        found.extend(source.map(|n| args[at + 1 + n].as_str()));
        at += values + 1;
    }
    found
}

/// Builds and checks what holds for every list.
fn built_as(plan: &Plan, given: &Given, host: &Host) -> Bwrap {
    let bwrap = build_with(plan, given, host).unwrap();
    let numbers: Vec<&str> = bwrap
        .args
        .iter()
        .filter_map(|arg| {
            arg.strip_prefix("/proc/self/fd/")
                .unwrap_or(arg)
                .strip_prefix('@')
        })
        .collect();
    let expected: Vec<String> = (0..bwrap.files.len()).map(|n| n.to_string()).collect();
    assert_eq!(numbers, expected);
    for file in &bwrap.files {
        let flags = rustix::io::fcntl_getfd(file).unwrap();
        assert!(flags.contains(rustix::io::FdFlags::CLOEXEC));
    }
    assert_eq!(bwrap.pins.len(), bwrap.identities.len());
    assert!(!bwrap.args.iter().any(|arg| arg.contains('\0')));

    let tops = ["bin", "sbin", "lib", "lib32", "lib64", "libx32", "usr"];
    let mut allowed: BTreeSet<String> = tops.iter().map(|name| format!("/{name}")).collect();
    allowed.extend(["/dev/ntsync", "/sys/devices/system/cpu"].map(String::from));
    allowed.extend(given.sound.map(encode_path));
    for source in sources(&bwrap.args) {
        assert!(allowed.contains(source), "{source}");
    }

    let words = bwrap.args.iter().enumerate();
    let set = words.filter(|(_, word)| *word == "--setenv");
    let set = set.map(|(n, _)| (bwrap.args[n + 1].clone(), bwrap.args[n + 2].clone()));
    assert_eq!(set.collect::<Vec<_>>(), bwrap.env);
    bwrap
}

fn built(tmp: &Tmp, plan: &Plan) -> Bwrap {
    built_as(
        plan,
        &Given {
            resolv_conf: Some(""),
            ..Given::default()
        },
        &host(tmp),
    )
}

/// The options between `--ro-bind-fd @self /run/crcr` and the last mounts, joined by spaces.
fn middle(bwrap: &Bwrap) -> String {
    let at = |word: &str| bwrap.args.iter().position(|arg| arg == word).unwrap();
    let end = bwrap
        .args
        .windows(2)
        .position(|two| two == ["--remount-ro", "/etc"])
        .unwrap();
    bwrap.args[at("/run/crcr") + 1..end].join(" ")
}

#[test]
fn environment() {
    let tmp = Tmp::new("launch-args", "environment");
    let plan = planned(games(&tmp, &[(".", NO)]), ".", &[], native());
    let long = "x".repeat(33);
    for (value, passes) in [
        ("uk_UA.UTF-8@x", true),
        (&long[1..], true),
        (&long, false),
        ("a b", false),
        ("a\n", false),
        ("@0", false),
        ("", false),
    ] {
        let mut host = host(&tmp);
        host.lang = Some(value.into());
        host.term = Some(value.into());
        let env = built_as(&plan, &Given::default(), &host).env;
        let mut expected = vec![
            ("HOME", "/home/user"),
            ("USER", "user"),
            ("LOGNAME", "user"),
            ("PATH", "/usr/bin:/usr/sbin"),
        ];
        if passes {
            expected.extend([("LANG", value), ("TERM", value)]);
        } else {
            expected.push(("LANG", "C.UTF-8"));
        }
        expected.push(("XDG_RUNTIME_DIR", "/run/user/1234"));
        let env: Vec<(&str, &str)> = env.iter().map(|(n, v)| (&**n, &**v)).collect();
        assert_eq!(env, expected, "{value:?}");
    }
}

#[test]
fn top_folders() {
    let tmp = Tmp::new("launch-args", "tops");
    let plan = planned(games(&tmp, &[(".", NO)]), ".", &[], native());
    tmp.link("usr/bin", "sys/bin");
    tmp.folder("sys/lib64");
    tmp.link("@3", "sys/lib32");
    tmp.file("sys/sbin", "");
    let has = |bwrap: &Bwrap, text: &str| bwrap.args.join(" ").contains(text);
    let bwrap = built(&tmp, &plan);
    let expected =
        "--ro-bind /usr /usr --symlink usr/bin /bin --ro-bind /lib64 /lib64 --tmpfs /etc";
    assert!(has(&bwrap, expected), "{:?}", bwrap.args);
    assert!(has(&bwrap, "--proc /proc --dev /dev"));
    tmp.folder("sys/proc/driver");
    assert!(has(
        &built(&tmp, &plan),
        "--proc /proc --tmpfs /proc/driver --dev /dev"
    ));
}

#[test]
fn names_survive() {
    let tmp = Tmp::new("launch-args", "names");
    let names = ["%0A", "%1B[2J", "100%25", "@7", "a b", "%FF"];
    let mut list = vec![(".", NO)];
    list.extend(names.map(|name| (name, NO)));
    let plan = planned(games(&tmp, &list), ".", &[], native());
    let bwrap = built(&tmp, &plan);
    let pins: Vec<String> = names
        .iter()
        .map(|name| format!("/sandbox/{name}"))
        .collect();
    assert_eq!(bwrap.pins[1..], pins);
    for pin in &pins {
        assert!(bwrap.args.contains(pin));
        assert!(decode(pin).is_some());
    }
}

#[test]
fn the_real_system_can_be_asked() {
    let tmp = Tmp::new("launch-args", "real");
    let plan = planned(games(&tmp, &[(".", NO)]), ".", &[], native());
    let bwrap = build(&plan, &Given::default()).unwrap();
    for source in sources(&bwrap.args) {
        let private = source.split('/').any(|part| part == "private");
        assert!(!private && !source.starts_with("/home"), "{source}");
    }
}

#[test]
fn viewer() {
    let tmp = Tmp::new("launch-args", "viewer");
    let id = "a".repeat(32);
    let copy = tmp.file(format!("data/crcr/open/{id}/file/x.pdf"), "");
    let plan = viewed(&tmp, &copy).unwrap();
    let socket = fs::File::open("/dev/null").unwrap();
    let given = Given {
        resolv_conf: Some("nameserver 1.1.1.1\n"),
        wayland: Some(socket.as_fd()),
        sound: Some(Path::new("/run/sound")),
    };
    let bwrap = built_as(&plan, &given, &host(&tmp));
    let places = "--bind-fd @10 /sandbox --perms 0700 --tmpfs /home/user \
                  --ro-bind-fd @11 /run/user/1234/wayland-0";
    assert_eq!(middle(&bwrap), places);
    assert_eq!((bwrap.pins, bwrap.masks), (vec!["/sandbox".into()], vec![]));
    assert!(bwrap.args.contains(&"--unshare-net".into()));
    assert_eq!(bwrap.env.len(), 8);
    let original = viewed(&tmp, &tmp.file("docs/x.pdf", "")).unwrap();
    let result = build_with(&original, &given, &host(&tmp));
    assert_eq!(code(result), "io_failed");
}

/// Every option a disposable run may have: none of them binds a file or folder for writing.
const ALLOWED: &str = "--unshare-user --disable-userns --uid --gid --unshare-pid --unshare-ipc \
    --unshare-uts --unshare-cgroup-try --unshare-net --hostname --cap-drop --new-session \
    --die-with-parent --as-pid-1 --clearenv --add-seccomp-fd --ro-bind --ro-bind-fd --ro-bind-data \
    --bind-data --symlink --tmpfs --remount-ro --proc --dev --dev-bind-try --perms --dir \
    --overlay-src --tmp-overlay --setenv --chdir";

const ENTRIES: [(&str, &[&str]); 5] = [
    (".", NO),
    ("u", NO),
    ("u/seen", NO),
    ("u/hid", ALONE),
    ("side", ALONE),
];

fn options(bwrap: &Bwrap) -> Vec<&str> {
    let (mut found, mut at) = (Vec::new(), 0);
    while at < bwrap.args.len() {
        found.push(bwrap.args[at].as_str());
        at += shape(&bwrap.args[at]).0 + 1;
    }
    found
}

/// The unit `u` with an `rw` grant, in this engine; `once` as asked.
fn plan(tmp: &Tmp, unit: &str, kind: &Engine, once: bool) -> Plan {
    let mut entries = ENTRIES;
    if unit == "side" {
        entries[0].1 = NO;
    }
    let root = games(tmp, &entries);
    let number = if unit == "." { 1 } else { 2 };
    let grants = [grant(&root, number, &tmp.folder("data"), Mode::Rw)];
    let folder = match kind {
        Engine::Native => "".into(),
        Engine::Wine => PathBuf::from("/usr"),
        Engine::Proton(_) => {
            tmp.file("proton/dist.lock", "");
            tmp.at("proton")
        }
    };
    let mut plan = planned(root, unit, &grants, engine(kind.clone(), folder));
    plan.request.once = once;
    plan
}

/// A finished prefix for every unit there may be.
fn prepare(tmp: &Tmp) {
    for number in [1, 2, 5] {
        for name in ["wine", "proton"] {
            let path = format!("Games/.crcr/units/{number:032x}/{name}/.crcr-ready");
            tmp.file(path, "");
        }
    }
}

fn warned(bwrap: &Bwrap) -> Vec<&str> {
    bwrap.warnings.iter().map(|one| one.code).collect()
}

#[test]
fn nothing_is_writable_in_any_kind_of_unit() {
    let proton = Engine::Proton("P".into());
    for (number, kind) in [Engine::Native, Engine::Wine, proton].iter().enumerate() {
        for (unit, ready) in [(".", false), ("u", true), ("side", true), ("u", false)] {
            let tmp = Tmp::new("launch-once", &format!("{number}-{unit}-{ready}"));
            if ready {
                prepare(&tmp);
            }
            let ordinary = built(&tmp, &plan(&tmp, unit, kind, false));
            if !ready {
                fs::remove_dir_all(tmp.at("Games/.crcr/units")).unwrap();
            }
            let bwrap = built(&tmp, &plan(&tmp, unit, kind, true));
            for option in options(&bwrap) {
                let known = ALLOWED.split_whitespace().any(|one| one == option);
                assert!(known, "{option}: {:?}", bwrap.args);
            }
            for (at, _) in bwrap
                .args
                .iter()
                .enumerate()
                .filter(|(_, a)| *a == "--overlay-src")
            {
                assert!(bwrap.args[at + 1].starts_with("/proc/self/fd/@"));
                assert_eq!(bwrap.args[at + 2], "--tmp-overlay");
            }
            assert!(bwrap.pins.is_empty() && bwrap.identities.is_empty());
            assert_eq!(bwrap.masks, ordinary.masks, "{unit}");
            assert!(warned(&bwrap).contains(&"once_starts"));
            assert!(!warned(&ordinary).contains(&"once_starts"));
            assert!(!warned(&bwrap).contains(&"wine_first_start"));
            let first = *kind != Engine::Native && !ready;
            assert_eq!(warned(&bwrap).contains(&"wine_first_once"), first);
            // Neither home, nor a prefix, nor Proton's lock file is made.
            assert_eq!(tmp.at("Games/.crcr/units").exists(), ready);
            let all = bwrap.args.join(" ");
            assert!(all.contains("--perms 0700 --tmpfs /home/user"), "{all}");
            assert_eq!(
                all.contains("--tmp-overlay /prefix"),
                *kind != Engine::Native && ready
            );
            assert_eq!(all.contains("--perms 0700 --tmpfs /prefix"), first);
            let locked = matches!(kind, Engine::Proton(_));
            assert_eq!(all.contains("--bind-data"), locked, "{all}");
        }
    }
}
