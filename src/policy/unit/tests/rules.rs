use super::*;
use std::os::unix::fs::symlink;
use std::process::Command;

fn lost(root: &Root, number: usize) -> bool {
    open_entry(root, &root.tags.entries[number])
        .unwrap()
        .is_none()
}

#[test]
fn copied_and_moved() {
    let tmp = Tmp::new("policy-tests", "moved");
    let root = games(&tmp, &[(".", &[]), ("up/Old", &["no-net"]), ("fine", &[])]);
    let old = root.join("up/Old");
    let away = root.join("away");
    assert_eq!(check(&find(&tmp, &root).unwrap(), &[]), Ok(()));
    let blocked = || {
        // `find_root` still works, the healthy neighbour is blocked too.
        let found = find(&tmp, &root.join("fine")).unwrap();
        let error = check(&found, &[]).unwrap_err();
        assert_eq!(error.code, "tags_lost");
        assert_eq!(arg(&error, "folder"), encode_path(&old));
        assert_eq!(arg(&error, "root"), encode_path(&root));
        assert_eq!([0, 1, 2].map(|n| lost(&found, n)), [false, true, false]);
    };
    fs::rename(&old, &away).unwrap();
    blocked();
    fs::create_dir(&old).unwrap();
    blocked();
    fs::remove_dir(&old).unwrap();
    fs::write(&old, "").unwrap();
    blocked();
    fs::remove_file(&old).unwrap();
    symlink(&away, &old).unwrap();
    blocked();
    fs::remove_file(&old).unwrap();
    fs::rename(&away, &old).unwrap();
    fs::rename(root.join("up"), &away).unwrap();
    symlink(&away, root.join("up")).unwrap();
    blocked();
    fs::remove_file(root.join("up")).unwrap();
    fs::rename(&away, root.join("up")).unwrap();

    let copy = tmp.at("home/Copy");
    let copied = Command::new("cp").arg("-a").args([&root, &copy]).status();
    assert!(copied.unwrap().success());
    let error = check(&find(&tmp, &copy).unwrap(), &[]).unwrap_err();
    assert_eq!(
        (error.code, arg(&error, "folder")),
        ("tags_lost", &*encode_path(&copy))
    );
    let renamed = tmp.at("home/Renamed");
    fs::rename(&root, &renamed).unwrap();
    assert_eq!(check(&find(&tmp, &renamed).unwrap(), &[]), Ok(()));
}

#[test]
fn tag_names() {
    let tmp = Tmp::new("policy-tests", "names");
    let root = games(&tmp, &[(".", &[]), ("a", &[])]);
    for name in ["other", "allow-path", "no-mic", "NO-NET", ""] {
        list(
            &root,
            &[(".", &["label"]), ("a", &[name])],
            &[("label", &[])],
        );
        let found = find(&tmp, &root).unwrap();
        let error = check(&found, &[]).unwrap_err();
        assert_eq!(error.code, "unknown_tag");
        assert_eq!(arg(&error, "tag"), name);
        assert_eq!(arg(&error, "folder"), encode_path(&root.join("a")));
        assert_eq!(code(unit(&found, &root.join("a/x"), &[])), "unknown_tag");
        // Not on the way.
        assert!(unit(&found, &root, &[]).unwrap().limits.is_empty());
    }
    list(&root, &[(".", &["label"])], &[("label", &[])]);
    assert_eq!(check(&find(&tmp, &root).unwrap(), &[]), Ok(()));
    let file = root.join(".crcr/tags.toml");
    let text = fs::read_to_string(&file).unwrap();
    for tags in [
        "[tags.a]\nlimits=['b']\n[tags.b]\nlimits=['a']",
        "[tags.a]\nlimits=['a']",
    ] {
        let broken = text.replace("[tags.label]\nlimits = []", tags);
        assert_ne!(broken, text);
        fs::write(&file, broken).unwrap();
        assert_eq!(code(find(&tmp, &root)), "tags_invalid");
    }
}

#[test]
fn limits_are_inherited() {
    let tmp = Tmp::new("policy-tests", "limits");
    let root = games(&tmp, &[(".", &[]), ("a/b/c", &[])]);
    let of = |path: &str| unit(&find(&tmp, &root).unwrap(), &root.join(path), &[]).unwrap();
    let (net, share) = (Limit::NoNet, Limit::NoShare);
    list(
        &root,
        &[("a/b/c", &[]), ("a", &["no-share"]), (".", &["no-net"])],
        &[],
    );
    let both = [(net, ".", None), (share, "a", None)];
    assert_eq!(limits(&of("a/b/c/x")), both);
    assert_eq!(of("a/b/c/x").folder, Path::new("a/b/c"));
    assert_eq!(limits(&of("a/b")), both);
    assert_eq!(limits(&of("beside")), both[..1]);
    list(&root, &[(".", &["no-net"]), ("a", &["no-net"])], &[]);
    assert_eq!(limits(&of("a")), both[..1]);
    let custom: [(&str, &[Limit]); 2] = [("quiet", &[net, share]), ("still", &[net])];
    list(&root, &[(".", &["still", "quiet"])], &custom);
    let expected = [(net, ".", Some("still")), (share, ".", Some("quiet"))];
    assert_eq!(limits(&of("x")), expected);
    list(&root, &[(".", &["quiet", "no-net"])], &custom);
    let expected = [(net, ".", None), (share, ".", Some("quiet"))];
    assert_eq!(limits(&of("x")), expected);
}

#[test]
fn nearest_folder_by_whole_parts() {
    let tmp = Tmp::new("policy-tests", "nearest");
    let root = tmp.folder("home/Games");
    let odd = OsString::from_vec(b"100% \n\xff".to_vec());
    for folder in ["Old", "Older", "a/b"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    fs::create_dir(root.join(&odd)).unwrap();
    let entries = [".", "Old", "a", "a/b", "100%25 %0A%FF"].map(|path| (path, &[][..]));
    list(&root, &entries, &[]);
    let found = find(&tmp, &root).unwrap();
    for (path, folder) in [
        ("Old/x", "Old"),
        ("Old", "Old"),
        ("Older/x", "."),
        ("a/x", "a"),
        ("a/b/x", "a/b"),
        ("x", "."),
        ("", "."),
    ] {
        let of = unit(&found, &root.join(path), &[]).unwrap();
        assert_eq!(of.folder, Path::new(folder), "{path}");
    }
    let of = unit(&found, &root.join(&odd).join("x"), &[]).unwrap();
    assert_eq!(
        (of.folder.as_os_str(), &*of.id),
        (&*odd, &*format!("{:032x}", 5))
    );
    for path in [
        tmp.at("home"),
        tmp.at("home/Gamesx"),
        root.join("../x"),
        root.join(".crcr/x"),
    ] {
        assert_eq!(code(unit(&found, &path, &[])), "not_in_sandbox");
    }
}

#[test]
fn engine_setting() {
    let tmp = Tmp::new("policy-tests", "engine");
    let root = games(&tmp, &[(".", &[]), ("a", &[]), ("a/b", &[])]);
    let mut found = find(&tmp, &root).unwrap();
    let of = |found: &Root, path| unit(found, &root.join(path), &[]).unwrap().engine_windows;
    assert_eq!(of(&found, "a/b"), None);
    found.tags.entries[0].engine_windows = Some("wine".into());
    assert_eq!(of(&found, "a/b").as_deref(), Some("wine"));
    found.tags.entries[1].engine_windows = Some("proton".into());
    assert_eq!(of(&found, "a/b").as_deref(), Some("proton"));
    assert_eq!(of(&found, "x").as_deref(), Some("wine"));
}

#[test]
fn access_never_passes_on() {
    let tmp = Tmp::new("policy-tests", "access");
    let root = games(&tmp, &[(".", &[]), ("a", &[]), ("a/b", &[])]);
    let found = find(&tmp, &root).unwrap();
    let grants = |paths: &[(&str, usize)]| -> Vec<Grant> {
        let folder = |path: &str| root.join(path).components().collect::<PathBuf>();
        paths
            .iter()
            .map(|(path, id)| grant(&folder(path), *id))
            .collect()
    };
    let has = |path: &str, grants: &[Grant]| {
        let of = unit(&found, &root.join(path), grants).unwrap();
        assert_eq!(of.warnings, []);
        of.access.is_some()
    };
    let top = grants(&[("", 1)]);
    let got = ["x", "", "a", "a/b", "a/b/x"].map(|path| has(path, &top));
    assert_eq!(got, [true, true, false, false, false]);
    let child = grants(&[("a", 2)]);
    let got = ["", "a", "a/x", "a/b"].map(|path| has(path, &child));
    assert_eq!(got, [false, true, true, false]);
    // One id for two folders, each with its own grant.
    let mut two = grants(&[("a", 2), ("a/b", 2)]);
    two[1].path = "/data/b".into();
    for (path, target) in [("a", "/data/music"), ("a/b", "/data/b")] {
        let of = unit(&found, &root.join(path), &two).unwrap();
        assert_eq!(of.access.unwrap().path, target);
        assert_eq!(of.warnings, []);
    }
    assert_eq!(flagged(&found, &two), Ok(vec!["a".into(), "a/b".into()]));
    two[0].btime = "1.000000000".into();
    assert_eq!(flagged(&found, &two), Ok(vec!["a".into(), "a/b".into()]));
    assert_eq!(flagged(&found, &top), Ok(vec![".".into()]));
}

#[test]
fn dropped_access_warns() {
    let tmp = Tmp::new("policy-tests", "dropped");
    let root = games(&tmp, &[(".", &[]), ("a", &[])]);
    let a = root.join("a");
    let found = find(&tmp, &root).unwrap();
    let good = grant(&a, 2);
    let with = |folder: &str, path: &str, ino: &str| Grant {
        folder: folder.into(),
        path: path.into(),
        ino: ino.into(),
        ..good.clone()
    };
    let here = &*good.folder;
    let dropped = |found: &Root, grants: &[Grant]| -> String {
        let of = unit(found, &found.path.join("a"), grants).unwrap();
        assert_eq!((of.access, of.warnings.len()), (None, 1));
        let warning = of.warnings.into_iter().next().unwrap();
        assert_eq!(warning.code, "access_dropped");
        let folder = encode_path(&found.path.join("a"));
        assert_eq!(warning.args[0], ("folder", folder));
        warning.args[1].1.clone()
    };
    assert_eq!(dropped(&found, &[with(here, "/1", "1")]), "/1");
    assert_eq!(dropped(&found, &[with("/else", "/2", "1")]), "/2");
    let several = [
        with("/x", "/3", "1"),
        with("/y", "/4", "1"),
        with(here, "/5", "1"),
    ];
    assert_eq!(dropped(&found, &several[..2]), "/3");
    assert_eq!(dropped(&found, &several), "/5");
    // A match is never spoiled by another grant with its id.
    let of = unit(&found, &a, &[with("/x", "/3", "1"), good.clone()]).unwrap();
    assert_eq!((of.access, of.warnings), (Some(good.clone()), vec![]));
    // The root is renamed: the identity still fits, the path does not.
    let renamed = tmp.at("home/Renamed");
    fs::rename(&root, &renamed).unwrap();
    let moved = find(&tmp, &renamed).unwrap();
    assert_eq!(dropped(&moved, std::slice::from_ref(&good)), "/data/music");
    fs::rename(&renamed, &root).unwrap();
    // The folder is gone, then replaced; the grant of the new one is not that of the entry.
    fs::rename(&a, root.join("b")).unwrap();
    assert_eq!(dropped(&found, std::slice::from_ref(&good)), "/data/music");
    fs::create_dir(&a).unwrap();
    assert_eq!(dropped(&found, &[grant(&a, 2)]), "/data/music");
}

#[test]
fn unlisted_access_blocks() {
    let tmp = Tmp::new("policy-tests", "unlisted");
    let root = games(&tmp, &[(".", &[]), ("a", &[])]);
    let odd = tmp.folder("home/Games/odd");
    let beside = tmp.folder("home/Gamesx");
    let found = find(&tmp, &root).unwrap();
    let good = grant(&odd, 9);
    let error = check(&found, &[grant(&root, 1), good.clone()]).unwrap_err();
    assert_eq!(
        (error.code, arg(&error, "folder")),
        ("access_unlisted", &*good.folder)
    );
    let other = Grant {
        ino: "1".into(),
        ..good.clone()
    };
    let gone = Grant {
        folder: format!("{}/gone", encode_path(&root)),
        ..good
    };
    assert_eq!(
        check(
            &found,
            &[grant(&beside, 9), other, gone, grant(&root.join("a"), 2)]
        ),
        Ok(())
    );
}

#[test]
fn second_name_refuses() {
    let tmp = Tmp::new("policy-tests", "second");
    let root = games(&tmp, &[(".", &[]), ("Old", &["no-net"])]);
    fs::create_dir(root.join("Old/sub")).unwrap();
    let found = find(&tmp, &root).unwrap();
    fs::rename(root.join("Old"), root.join("o%ld")).unwrap();
    let error = unit(&found, &root.join("o%ld/sub/x"), &[]).unwrap_err();
    assert_eq!(error.code, "tags_invalid");
    let problem = "'o%25ld' is another name of the listed folder 'Old'";
    assert_eq!(arg(&error, "problem"), problem);
    assert_eq!(
        unit(&found, &root.join("new/x"), &[]).unwrap().folder,
        Path::new(".")
    );
}

#[test]
fn folder_without_identity_is_no_match() {
    let refused = |code| Err(Error::new(Kind::Refused, code, vec![]));
    assert_eq!(comparable(refused("bad_filesystem")), Ok(None));
    assert_eq!(code(comparable(refused("not_built"))), "not_built");
    let tmp = Tmp::new("policy-tests", "comparable");
    let now = seen(&tmp.folder("a"));
    assert_eq!(comparable(Ok(now.clone())), Ok(Some(now)));
}

#[test]
fn inside_name() {
    for name in ["Movies", "a b", "ä.b", ".x", "100% -", "a\u{a0}"] {
        assert_eq!(
            inside(&Path::new("/d").join(name)),
            format!("/access/{name}")
        );
    }
    let odd = r#"a\b a:b a*b a?b a"b a<b a>b a|b a."#.split(' ');
    for name in odd.chain(["a ", "a\nb", "a\u{7f}", "a\u{202e}b", "a\u{2066}"]) {
        assert_eq!(
            inside(&Path::new("/d").join(name)),
            "/access/shared",
            "{name:?}"
        );
    }
    let bytes = OsString::from_vec(b"/d/a\xff".into());
    assert_eq!(inside(Path::new(&bytes)), "/access/shared");
    assert_eq!(inside(Path::new("/d:/a")), "/access/a");
}
