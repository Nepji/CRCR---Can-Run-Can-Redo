//! Whole lists, one for each kind of unit.

use super::*;
use crate::launch::plan::tests::{grant, seen};
use crate::store::grants::Mode;
use std::fs;

const HEAD: &str = "--unshare-user --disable-userns --uid 1234 --gid 2345 --unshare-pid --unshare-ipc \
    --unshare-uts --unshare-cgroup-try [NET]--hostname crcr --cap-drop ALL --new-session --die-with-parent \
    --as-pid-1 --clearenv --add-seccomp-fd @0 --add-seccomp-fd @1 --ro-bind /usr /usr --tmpfs /etc \
    --perms 0444 --ro-bind-data @2 /etc/passwd --perms 0444 --ro-bind-data @3 /etc/group \
    --perms 0444 --ro-bind-data @4 /etc/nsswitch.conf --perms 0444 --ro-bind-data @5 /etc/hosts \
    --perms 0444 --ro-bind-data @6 /etc/host.conf --perms 0444 --ro-bind-data @7 /etc/machine-id \
    --perms 0444 --ro-bind-data @8 /etc/resolv.conf --proc /proc --dev /dev \
    --dev-bind-try /dev/ntsync /dev/ntsync --perms 1777 --tmpfs /tmp --tmpfs /var --perms 1777 --dir /var/tmp \
    --tmpfs /run --perms 0700 --dir /run/user/1234 [WINE]--ro-bind /sys/devices/system/cpu \
    /sys/devices/system/cpu --ro-bind-fd [SELF] /run/crcr ";
const TAIL: &str = " --remount-ro /etc --remount-ro / --setenv HOME /home/user --setenv USER user \
    --setenv LOGNAME user --setenv PATH /usr/bin:/usr/sbin --setenv LANG C.UTF-8 --setenv XDG_RUNTIME_DIR /run/user/1234 [ENV]--chdir /";

/// `net`: the unit is cut off. No value in these lists holds a space.
fn list(net: bool, middle: &str) -> Vec<String> {
    let head = HEAD
        .replace("[NET]", if net { "--unshare-net " } else { "" })
        .replace("[WINE]", "")
        .replace("[SELF]", "@9");
    let all = format!("{head}{middle}{}", TAIL.replace("[ENV]", ""));
    all.split(' ').map(String::from).collect()
}

const ROOT: &str = "--bind-fd @10 /sandbox --tmpfs /sandbox/.crcr --remount-ro /sandbox/.crcr";

fn identities(tmp: &Tmp, folders: &[&str]) -> Vec<Identity> {
    let path = |name: &&str| tmp.at("Games").join(name);
    folders.iter().map(|name| seen(&path(name))).collect()
}

#[test]
fn root_unit() {
    let tmp = Tmp::new("launch-lists", "root");
    let plan = planned(games(&tmp, &[(".", NO)]), ".", &[], native());
    let places = format!("{ROOT} --bind-fd @11 /home/user");
    let bwrap = built_as(&plan, &Given::default(), &host(&tmp));
    assert_eq!(bwrap.args, list(true, &places));
    assert_eq!(bwrap.pins, ["/sandbox"]);
    assert_eq!(bwrap.masks, ["/sandbox/.crcr"]);
    assert_eq!(bwrap.identities, identities(&tmp, &[""]));
    assert_eq!(built(&tmp, &plan).args, list(false, &places));
}

#[test]
fn listed_child() {
    let tmp = Tmp::new("launch-lists", "child");
    let entries = [(".", NO), ("a/b", &["quiet"][..]), ("c", ALONE), ("d", NO)];
    let plan = planned(games(&tmp, &entries), "a/b", &[], native());
    let bwrap = built(&tmp, &plan);
    let places = format!(
        "{ROOT} --bind-fd @11 /sandbox/a --bind-fd @12 /sandbox/a/b --tmpfs /sandbox/c \
         --remount-ro /sandbox/c --bind-fd @13 /sandbox/d --bind-fd @14 /home/user"
    );
    // Its limit counts although the network is there.
    assert_eq!(bwrap.args, list(true, &places));
    let pins = ["/sandbox", "/sandbox/a", "/sandbox/a/b", "/sandbox/d"];
    assert_eq!(bwrap.pins, pins);
    assert_eq!(bwrap.identities, identities(&tmp, &["", "a", "a/b", "d"]));
    assert_eq!(bwrap.masks, ["/sandbox/.crcr", "/sandbox/c"]);
    let units = tmp.at("Games/.crcr/units");
    let names: Vec<_> = fs::read_dir(units)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, [&*format!("{:032x}", 2)]);
}

#[test]
fn no_share_unit() {
    let tmp = Tmp::new("launch-lists", "alone");
    let entries = [(".", NO), ("a/b", ALONE), ("a/b/x/y", NO), ("d", NO)];
    let plan = planned(games(&tmp, &entries), "a/b", &[], native());
    let bwrap = built(&tmp, &plan);
    let places = "--tmpfs /sandbox --bind-fd @10 /sandbox/a/b --remount-ro /sandbox --bind-fd @11 /sandbox/a/b/x \
                  --tmpfs /sandbox/a/b/x/y --remount-ro /sandbox/a/b/x/y --bind-fd @12 /home/user";
    assert_eq!(bwrap.args, list(false, places));
    assert_eq!(bwrap.pins, ["/sandbox/a/b", "/sandbox/a/b/x"]);
    assert_eq!(bwrap.identities, identities(&tmp, &["a/b", "a/b/x"]));
    assert_eq!(bwrap.masks, ["/sandbox/a/b/x/y"]);
}

#[test]
fn unit_in_a_flagged_folder() {
    let tmp = Tmp::new("launch-lists", "flagged");
    let entries = [(".", NO), ("a", NO), ("a/b", NO), ("a/c", NO), ("d", NO)];
    let mut root = games(&tmp, &entries);
    let mut grants = vec![grant(&root, 2, &tmp.folder("data"), Mode::Ro)];
    let plan = planned(root, "a/b", &grants, native());
    let bwrap = built(&tmp, &plan);
    let places = format!(
        "{ROOT} --tmpfs /sandbox/a --bind-fd @11 /sandbox/a/b --remount-ro /sandbox/a \
         --bind-fd @12 /sandbox/d --bind-fd @13 /home/user"
    );
    assert_eq!(bwrap.args, list(false, &places));
    assert_eq!(bwrap.pins, ["/sandbox", "/sandbox/a/b", "/sandbox/d"]);
    assert_eq!(bwrap.identities, identities(&tmp, &["", "a/b", "d"]));
    assert_eq!(bwrap.masks, ["/sandbox/.crcr"]);

    // A flagged root shows a child nothing of itself.
    root = games(&tmp, &entries);
    grants[0] = grant(&root, 1, &tmp.at("data"), Mode::Ro);
    let bwrap = built(&tmp, &planned(root, "a/b", &grants, native()));
    let places = "--tmpfs /sandbox --bind-fd @10 /sandbox/a/b --remount-ro /sandbox --bind-fd @11 /home/user";
    assert_eq!(bwrap.args, list(false, places));
}

#[test]
fn access_flags() {
    let tmp = Tmp::new("launch-lists", "access");
    for (number, (name, inside)) in [
        ("music", "music"),
        ("my%20music".replace("%20", " ").as_str(), "my music"),
        ("100%25", "100%25"),
        ("a%0Ab", "shared"),
        ("%FF", "shared"),
        ("a:b", "shared"),
        ("dot.", "shared"),
    ]
    .into_iter()
    .enumerate()
    {
        let bytes = decode(name).unwrap();
        let name = <std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(bytes);
        let target = tmp.folder(Path::new("data").join(name));
        // A file works as well as a folder.
        if number == 0 {
            fs::remove_dir(&target).unwrap();
            fs::write(&target, "").unwrap();
        }
        for (mode, option) in [(Mode::Ro, "--ro-bind-fd"), (Mode::Rw, "--bind-fd")] {
            let root = games(&tmp, &[(".", NO)]);
            let grants = [grant(&root, 1, &target, mode)];
            let bwrap = built(&tmp, &planned(root, ".", &grants, native()));
            let places = format!("{ROOT} --bind-fd @11 /home/user {option} @12 /access/{inside}");
            assert_eq!(middle(&bwrap), places);
        }
    }
}

#[test]
fn display_and_sound() {
    let tmp = Tmp::new("launch-lists", "sockets");
    let plan = planned(games(&tmp, &[(".", NO)]), ".", &[], native());
    let mut host = host(&tmp);
    host.gpu.env = vec![("NAME".into(), "100%".into()), ("BAD".into(), "@1".into())];
    let socket = fs::File::open("/dev/null").unwrap();
    let given = Given {
        resolv_conf: Some(""),
        wayland: Some(socket.as_fd()),
        sound: Some(Path::new("/r/s")),
    };
    let bwrap = built_as(&plan, &given, &host);
    let mut expected = list(
        false,
        &format!(
            "{ROOT} --bind-fd @11 /home/user --ro-bind-fd @12 /run/user/1234/wayland-0 \
             --ro-bind /r/s /run/user/1234/pulse/native"
        ),
    );
    let env = "--setenv XDG_SESSION_TYPE wayland --setenv WAYLAND_DISPLAY wayland-0 \
               --setenv PULSE_SERVER unix:/run/user/1234/pulse/native --setenv NAME 100%25";
    let end = expected.len() - 2;
    expected.splice(end..end, env.split_whitespace().map(String::from));
    assert_eq!(bwrap.args, expected);
}

#[test]
fn engines() {
    let tmp = Tmp::new("launch-lists", "engines");
    let of = |engine| planned(games(&tmp, &[(".", NO)]), ".", &[], engine);
    let bwrap = built(&tmp, &of(engine(Engine::Wine, "/usr")));
    let places = format!("{ROOT} --bind-fd @11 /home/user --bind-fd @12 /prefix");
    assert_eq!(bwrap.args, list(false, &places));

    let wine = tmp.folder("wine 1");
    let bwrap = built(&tmp, &of(engine(Engine::Wine, &wine)));
    let folder = encode_path(&wine);
    let at = bwrap.args.iter().position(|arg| *arg == folder).unwrap();
    let around = &bwrap.args[at - 3..=at + 2];
    let expected = ["/run/user/1234", "--ro-bind-fd", "@9", &folder];
    assert_eq!(around[..4], expected);
    assert_eq!(around[4..], ["--ro-bind", "/sys/devices/system/cpu"]);
    assert!(middle(&bwrap).starts_with("--bind-fd @11 /sandbox "));

    let proton = tmp.folder("proton");
    let plan = of(engine(Engine::Proton("P".into()), &proton));
    let places = format!("{places} --ro-bind-fd @13 /proton");
    assert_eq!(built(&tmp, &plan).args, list(false, &places));
    tmp.file("proton/dist.lock", "");
    let places = format!("{places} --bind-fd @14 /proton/dist.lock");
    assert_eq!(built(&tmp, &plan).args, list(false, &places));
    for name in ["home", "wine", "proton"] {
        let folder = tmp.at(format!("Games/.crcr/units/{:032x}/{name}", 1));
        assert_eq!(mode(&folder), 0o700, "{name}");
    }
    // Said until the marker is there, for each engine alone.
    let first = || {
        let bwrap = built(&tmp, &plan);
        bwrap
            .warnings
            .iter()
            .any(|one| one.code == "wine_first_start")
    };
    let marker = |name: &str| format!("Games/.crcr/units/{:032x}/{name}/.crcr-ready", 1);
    tmp.file(marker("wine"), "");
    assert!(first());
    tmp.file(marker("proton"), "");
    assert!(!first());
    let lock = tmp.at(format!("Games/.crcr/units/{:032x}/dist.lock", 1));
    assert_eq!(mode(&lock), 0o600);
}

fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    path.symlink_metadata().unwrap().permissions().mode() & 0o7777
}

#[test]
fn engine_that_is_gone() {
    let tmp = Tmp::new("launch-lists", "gone");
    let wine = engine(Engine::Wine, tmp.at("none"));
    let mut plan = planned(games(&tmp, &[(".", NO)]), ".", &[], wine);
    for (asked, set, source) in [
        (Some("wine"), None, "--engine"),
        (None, Some("wine"), "tags.toml"),
        (None, None, "default"),
    ] {
        plan.request.engine = asked.map(String::from);
        plan.unit.engine_windows = set.map(String::from);
        let error = build_with(&plan, &Given::default(), &host(&tmp)).unwrap_err();
        let args = vec![("engine", "wine".into()), ("source", source.into())];
        assert_eq!((error.code, error.args), ("engine_missing", args));
    }
}

#[test]
fn the_layers_stand_where_the_folders_were() {
    let tmp = Tmp::new("launch-once", "place");
    prepare(&tmp);
    let bwrap = built(&tmp, &plan(&tmp, "u", &Engine::Wine, true));
    let places = "--overlay-src /proc/self/fd/@10 --tmp-overlay /sandbox \
        --tmpfs /sandbox/.crcr --remount-ro /sandbox/.crcr \
        --tmpfs /sandbox/side --remount-ro /sandbox/side \
        --tmpfs /sandbox/u/hid --remount-ro /sandbox/u/hid \
        --perms 0700 --tmpfs /home/user \
        --overlay-src /proc/self/fd/@11 --tmp-overlay /prefix \
        --ro-bind-fd @12 /access";
    let got = middle(&bwrap);
    let start = places.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(got.starts_with(&start), "{got}");

    let alone = built(&tmp, &plan(&tmp, "side", &Engine::Native, true));
    let places = "--tmpfs /sandbox --overlay-src /proc/self/fd/@10 --tmp-overlay /sandbox/side \
        --remount-ro /sandbox";
    assert!(middle(&alone).starts_with(places), "{}", middle(&alone));
}

#[test]
fn an_unfinished_prefix_is_left_alone() {
    let tmp = Tmp::new("launch-once", "half");
    let plan = plan(&tmp, ".", &Engine::Wine, true);
    let kept = tmp.file(
        format!("Games/.crcr/units/{:032x}/wine/system.reg", 1),
        "half",
    );
    let bwrap = built(&tmp, &plan);
    assert!(middle(&bwrap).contains("--tmpfs /prefix"));
    assert_eq!(warned(&bwrap), ["wine_first_once", "once_starts"]);
    assert_eq!(fs::read_to_string(kept).unwrap(), "half");
}

#[test]
fn a_swapped_parent_of_a_hidden_folder_stops_the_start() {
    for once in [false, true] {
        let tmp = Tmp::new("launch-once", &format!("swap-{once}"));
        let entries = [(".", NO), ("a", NO), ("a/hid", ALONE)];
        let mut plan = planned(games(&tmp, &entries), ".", &[], native());
        plan.request.once = once;
        let before = seen(&tmp.at("Games/a"));
        fs::rename(tmp.at("Games/a"), tmp.at("Games/old")).unwrap();
        tmp.folder("Games/a/hid");
        assert_ne!(seen(&tmp.at("Games/a")), before);
        let result = build_with(&plan, &Given::default(), &host(&tmp));
        assert_eq!(code(result), "tags_lost");
    }
}
