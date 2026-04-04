use super::*;

#[test]
fn hidden_entries_and_links() {
    let tmp = Tmp::new("policy-tests", "links");
    let host = tmp.host();
    tmp.folder("home/.ssh");
    tmp.folder("far/data/child");
    tmp.folder("far/near");
    tmp.link(tmp.at("far/data"), "home/.data");
    tmp.link(tmp.at("gone/deep"), "home/.dangling");
    tmp.folder("gone");
    tmp.link(tmp.at("home/.ssh"), "one");
    tmp.link("one", "two");
    tmp.folder("home/Music");
    tmp.link(tmp.at("home/.ssh"), "home/Music/keys");
    tmp.link(tmp.at("home"), "house");
    for (path, expected) in [
        ("home/.ssh", "3333"),
        ("one", "3333"),
        ("two", "3333"),
        ("home/Music/keys", "3333"),
        ("home/Music", "----"),
        ("far/data", "3333"),
        ("far/data/child", "3333"),
        ("far", "3333"),
        ("far/near", "----"),
        ("gone", "3333"),
        ("house", "1111"),
        ("house/.ssh", "3333"),
    ] {
        assert_eq!(signs(&tmp.at(path), &host), expected, "{path}");
    }
    // The home folder is given through a link.
    let linked = Host {
        home: Some(tmp.at("house")),
        ..Host::default()
    };
    assert_eq!(signs(&tmp.at("home/.ssh"), &linked), "3333");
    assert_eq!(signs(&tmp.at("home"), &linked), "1111");
    // A new hidden folder.
    let new = tmp.at("home/.new");
    assert_eq!(
        code(go(&new, Purpose::SandboxRoot, None, &host)),
        "bad_place"
    );
    tmp.link("loop", "loop");
    assert_eq!(
        code(go(&tmp.at("loop"), Purpose::Read, None, &host)),
        "io_failed"
    );
}

#[test]
fn places_programs_start_from() {
    let tmp = Tmp::new("policy-tests", "start");
    let mut host = tmp.host();
    tmp.folder("tools/bin");
    tmp.link("tools", "alias");
    host.path = Some(format!(":rel:{}:/missing/bin", tmp.at("alias/bin").display()).into());
    tmp.folder("home/bin/x");
    tmp.folder("home/Templates");
    tmp.folder("home/Desktop/Work");
    tmp.file("home/Desktop/a", "");
    for (path, expected) in [
        ("tools/bin", "-6-6"),
        ("tools", "-6-6"),
        ("home/bin/x", "-6-6"),
        ("home/Desktop", "-6-6"),
        ("home/Templates", "-6-6"),
        ("home/Desktop/Work", "----"),
        ("home/Desktop/a", "-6f6"),
    ] {
        assert_eq!(signs(&tmp.at(path), &host), expected, "{path}");
    }
}

#[test]
fn user_dirs_file() {
    let home = Path::new("/home/ann");
    let text = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Мій стіл\"\nXDG_TEMPLATES_DIR=\"/data/a\\\"b\"\n\
        XDG_MUSIC_DIR=\"$HOME/Music\"\nXDG_DESKTOP_DIR=\"$HOME/\"\nXDG_DESKTOP_DIR=\"$HOME/open\n\
        XDG_DESKTOP_DIR=\"$(touch x)\"\nXDG_DESKTOP_DIR=\"rel\"\nXDG_DESKTOP_DIR\nXDG_TEMPLATES_DIR=\"/last\"";
    let mut bytes = text.as_bytes().to_vec();
    bytes.extend(b"\n\xff\0\n");
    let expected = ["/home/ann/Мій стіл", "/data/a\"b", "/home/ann", "/last"];
    assert_eq!(user_dirs(&bytes, home), expected.map(PathBuf::from));

    let tmp = Tmp::new("policy-tests", "user-dirs");
    let mut host = tmp.host();
    let desk = tmp.folder("home/Мій стіл");
    let other = tmp.folder("home/other");
    let line = "XDG_DESKTOP_DIR=\"$HOME/Мій стіл\"\n";
    let file = tmp.file("home/.config/user-dirs.dirs", line);
    assert_eq!(signs(&desk, &host), "-6-6");
    // With `XDG_CONFIG_HOME` the file lies there.
    host.config = Some(tmp.folder("config"));
    assert_eq!(signs(&desk, &host), "----");
    host.config = None;
    fs::write(&file, vec![b'\n'; (1 << 20) + 1]).unwrap();
    assert_eq!(code(go(&other, Purpose::Write, None, &host)), "io_failed");
    fs::remove_file(&file).unwrap();
    assert_eq!(signs(&other, &host), "----");
    tmp.node("home/.config/user-dirs.dirs", FileType::Fifo);
    let done = quick(move || code(go(&other, Purpose::Write, None, &host)));
    assert_eq!(done, "io_failed");
}

#[test]
fn settings_folders() {
    let tmp = Tmp::new("policy-tests", "xdg");
    let mut host = tmp.host();
    let own = tmp.folder("conf/crcr/x");
    let usual = tmp.folder("home/.config/crcr");
    host.config = Some(tmp.at("conf"));
    host.data = Some(tmp.folder("data"));
    assert_eq!(signs(&own, &host), "1111");
    assert_eq!(signs(&usual, &host), "1111");
    assert_eq!(signs(&tmp.folder("conf/other"), &host), "3333");
    assert_eq!(signs(&tmp.folder("data/x"), &host), "3333");
    for unset in ["", "conf"] {
        host.config = Some(unset.into());
        host.data = Some(unset.into());
        assert_eq!(signs(&own, &host), "----");
        assert_eq!(signs(&usual, &host), "1111");
    }
    for home in [None, Some("home".into())] {
        host.home = home;
        let error = go(&own, Purpose::Read, None, &host).unwrap_err();
        assert_eq!(error.code, "target_forbidden");
        assert_eq!(arg(&error, "reason"), "your home folder is unknown");
    }
    host.home = Some(tmp.at("no-home"));
    assert_eq!(code(go(&own, Purpose::Read, None, &host)), "io_failed");
}

#[test]
fn sandboxes_are_closed() {
    let tmp = Tmp::new("policy-tests", "sandboxes");
    let mut host = tmp.host();
    tmp.folder("unknown/.crcr/units");
    tmp.folder("unknown/a/b");
    // A dangling link is a marker too.
    tmp.link("nowhere", "odd/.crcr");
    tmp.folder("known/box/a");
    tmp.folder("known/boxer");
    host.roots = vec![tmp.at("known/box")];
    for (path, expected) in [
        ("unknown", "222n"),
        ("unknown/a/b", "222n"),
        ("unknown/.crcr", "222n"),
        ("unknown/.crcr/units", "222n"),
        ("odd", "222n"),
        ("known", "222n"),
        ("known/box", "222n"),
        ("known/box/a", "222n"),
        ("known/boxer", "----"),
    ] {
        assert_eq!(signs(&tmp.at(path), &host), expected, "{path}");
    }
    let error = go(&tmp.at("known"), Purpose::Read, None, &host).unwrap_err();
    assert!(arg(&error, "reason").starts_with("it contains a sandbox"));
    // The current root, not in the list.
    host.roots.clear();
    let root = tmp.at("known/box");
    for path in ["known", "known/box", "known/box/a"] {
        for purpose in [Purpose::Read, Purpose::Write, Purpose::TakeOut] {
            let result = go(&tmp.at(path), purpose, Some(&root), &host);
            assert_eq!(code(result), "target_forbidden", "{path}");
        }
    }
}

#[test]
fn disk_not_mounted() {
    let tmp = Tmp::new("policy-tests", "unmounted");
    let mut host = tmp.host();
    let mount = tmp.folder("mnt/disk");
    let neighbour = tmp.folder("mnt/other");
    host.roots = vec![mount.join("Games")];
    assert_eq!(signs(&mount, &host), "222n");
    let made = tmp.folder("mnt/disk/Games/x");
    assert_eq!(signs(made.parent().unwrap(), &host), "222n");
    assert_eq!(signs(&made, &host), "222n");
    assert_eq!(signs(&neighbour, &host), "----");
}

#[test]
fn sandbox_root() {
    let tmp = Tmp::new("policy-tests", "root");
    let mut host = tmp.host();
    let root = tmp.folder("home/Games");
    tmp.folder("home/Games/a");
    tmp.folder("home/Games/.crcr");
    let init = |path: &Path, host: &Host| go(path, Purpose::SandboxRoot, None, host);
    host.roots = vec![root.clone()];
    for path in ["home/Games", "home/Games/a", "home/Games/new"] {
        let error = init(&tmp.at(path), &host).unwrap_err();
        assert_eq!(error.code, "nested_root", "{path}");
        assert_eq!(arg(&error, "root"), encode_path(&root));
        assert_eq!(arg(&error, "folder"), encode_path(&tmp.at(path)));
    }
    let launch = |path: &Path| go(path, Purpose::SandboxRoot, Some(&root), &host);
    assert_eq!(launch(&root), Ok(root.clone()));
    // Another folder than the one that was opened.
    let other = tmp.folder("home/Other");
    assert_eq!(code(launch(&other)), "io_failed");
    let new = tmp.at("home/New");
    assert_eq!(init(&new, &host), Ok(new.clone()));
    assert!(!new.exists());
    tmp.link("nowhere", "home/Dangling");
    tmp.file("home/file", "");
    for path in [
        "home/New/deep",
        "home/New/..",
        "home/Dangling",
        "home/file/x",
    ] {
        assert_eq!(code(init(&tmp.at(path), &host)), "not_found", "{path}");
    }
    assert_eq!(code(init(Path::new(""), &host)), "not_found");
    for purpose in [Purpose::Read, Purpose::Write, Purpose::TakeOut] {
        assert_eq!(code(go(&new, purpose, None, &host)), "not_found");
    }
}

#[test]
fn other_kinds() {
    let tmp = Tmp::new("policy-tests", "kinds");
    let host = tmp.host();
    let fifo = tmp.node("fifo", FileType::Fifo);
    let socket = tmp.node("socket", FileType::Socket);
    let file = tmp.file("file", "");
    let made = quick(move || {
        (
            signs(&fifo, &host),
            signs(&socket, &host),
            signs(&file, &host),
        )
    });
    assert_eq!(made, ("5555".into(), "5555".into(), "--ff".into()));
}

#[test]
fn target_swapped_while_checked() {
    let tmp = Tmp::new("policy-tests", "swap");
    let host = tmp.host();
    let keys = tmp.folder("home/.ssh");
    let target = tmp.folder("home/Music");
    let swap = || {
        fs::remove_dir(&target).unwrap();
        symlink(&keys, &target).unwrap();
    };
    let result = check_in(&target, Purpose::Read, None, &host, swap);
    assert!(
        result.is_err() || result == Ok(target.clone()),
        "{result:?}"
    );
}

/// Two `init` at once: the other one makes the folder right after it was found missing.
#[test]
fn a_new_folder_may_appear_meanwhile() {
    let tmp = Tmp::new("policy-tests", "appears");
    let at = |name: &str| tmp.at(name);
    tmp.folder("folder");
    tmp.file("file", "");
    tmp.link("folder", "link");
    tmp.link("nowhere", "dangling");
    let made = |name| resolve::new_folder(&at(name)).map_err(|error| error.code);
    assert_eq!(made("folder"), Ok(at("folder")));
    assert_eq!(made("missing"), Ok(at("missing")));
    for name in ["file", "link", "dangling", "file/below"] {
        assert_eq!(made(name), Err("not_found"), "{name}");
    }
}
