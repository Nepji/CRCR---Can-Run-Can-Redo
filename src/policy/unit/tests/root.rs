use super::*;
use std::os::unix::fs::symlink;

#[test]
fn finds_the_root() {
    let tmp = Tmp::new("policy-tests", "find");
    let root = games(&tmp, &[(".", &[])]);
    tmp.file("home/Games/a/b/x", "");
    tmp.file("home/Games/x", "");
    tmp.file("home/Other/x", "");
    for path in ["", "x", "a", "a/b", "a/b/x"] {
        let found = find(&tmp, &root.join(path)).unwrap();
        assert_eq!(found.path, root);
        assert_eq!(Identity::read(found.dir.as_fd()).unwrap(), seen(&root));
    }
    assert_eq!(code(find(&tmp, &tmp.at("home/Other/x"))), "not_in_sandbox");
    tmp.link(tmp.at("home/Other/x"), "home/Games/out");
    tmp.link(root.join("a/b/x"), "home/Other/in");
    tmp.link("nowhere", "home/Games/dangling");
    assert_eq!(code(find(&tmp, &root.join("out"))), "not_in_sandbox");
    assert_eq!(find(&tmp, &tmp.at("home/Other/in")).unwrap().path, root);
    assert_eq!(code(find(&tmp, &root.join("dangling"))), "not_found");
    tmp.file("home/Games/.crcr/units/1/home/x", "");
    let hidden = root.join(".crcr/units/1/home/x");
    assert_eq!(code(find(&tmp, &hidden)), "not_in_sandbox");
}

#[test]
fn nested_marker_refuses() {
    let tmp = Tmp::new("policy-tests", "nested");
    let root = games(&tmp, &[(".", &["no-net"])]);
    let inner = tmp.folder("home/Games/in");
    let file = tmp.file("home/Games/in/deep/x", "");
    let beside = tmp.file("home/Games/beside/x", "");
    for at in ["home/Games/in", "home/Games/in/deep"] {
        let mark = tmp.at(at).join(".crcr");
        let plants: [&dyn Fn(); 6] = [
            &|| list(mark.parent().unwrap(), &[(".", &[])], &[]),
            &|| fs::create_dir(&mark).unwrap(),
            &|| fs::write(&mark, "").unwrap(),
            &|| symlink(root.join(".crcr"), &mark).unwrap(),
            &|| symlink("nowhere", &mark).unwrap(),
            &|| drop(tmp.node(&mark, FileType::Fifo)),
        ];
        for plant in plants {
            plant();
            let error = find(&tmp, &file).unwrap_err();
            assert_eq!(error.code, "nested_crcr");
            assert_eq!(arg(&error, "folder"), encode_path(&tmp.at(at)));
            assert_eq!(find(&tmp, &beside).unwrap().path, root);
            if fs::remove_file(&mark).is_err() {
                fs::remove_dir_all(&mark).unwrap();
            }
        }
    }
    assert_eq!(find(&tmp, &inner).unwrap().path, root);
}

#[test]
fn damaged_topmost_marker_refuses() {
    let tmp = Tmp::new("policy-tests", "damaged");
    let inner = games(&tmp, &[(".", &[])]);
    let real = tmp.folder("home/real");
    list(&real, &[(".", &[])], &[]);
    let alone = tmp.folder("home/alone");
    let empty = tmp.folder("home/empty");
    tmp.folder("home/empty/.crcr");
    chmod(&empty.join(".crcr"), 0o700);
    assert_eq!(code(find(&tmp, &empty)), "tags_missing");
    let mark = alone.join(".crcr");
    let plants: [&dyn Fn(); 3] = [
        &|| fs::write(&mark, "").unwrap(),
        &|| symlink(real.join(".crcr"), &mark).unwrap(),
        &|| symlink("nowhere", &mark).unwrap(),
    ];
    for plant in plants {
        plant();
        assert_eq!(code(find(&tmp, &alone)), "tags_invalid");
        fs::remove_file(&mark).unwrap();
        // With a valid sandbox below it: never the inner one.
        let above = tmp.folder("home/above");
        fs::rename(&inner, above.join("Games")).unwrap();
        fs::rename(&above, alone.join("above")).unwrap();
        plant();
        let error = find(&tmp, &alone.join("above/Games")).unwrap_err();
        assert_eq!(error.code, "nested_crcr");
        assert_eq!(code(find(&tmp, &alone.join("above"))), "tags_invalid");
        fs::remove_file(&mark).unwrap();
        fs::rename(alone.join("above/Games"), &inner).unwrap();
        fs::remove_dir(alone.join("above")).unwrap();
    }
}

#[test]
fn closed_folder_on_the_way() {
    let tmp = Tmp::new("policy-tests", "mode");
    let root = games(&tmp, &[(".", &[])]);
    let shut = tmp.folder("home/Games/shut");
    tmp.file("home/Games/shut/x", "");
    chmod(&shut, 0);
    let results = [&shut, &shut.join("x")].map(|path| find(&tmp, path).map(|found| found.path));
    chmod(&shut, 0o700);
    for result in results {
        assert_eq!(code(result), "io_failed");
    }
    assert!(find(&tmp, &root).is_ok());
}

#[test]
fn root_in_a_bad_place() {
    let tmp = Tmp::new("policy-tests", "place");
    let mut host = tmp.host();
    let home = tmp.folder("home");
    let work = tmp.folder("home/Desktop/Work");
    list(&work, &[(".", &[])], &[]);
    assert!(find_root_in(&work, &host, |_| {}).is_ok());
    host.path = Some(tmp.folder("home/Desktop/Work/bin").into());
    assert_eq!(code(find_root_in(&work, &host, |_| {})), "bad_place");
    fs::remove_dir_all(&work).unwrap();
    list(&home, &[(".", &[])], &[]);
    let file = tmp.file("home/Games/x", "");
    assert_eq!(code(find(&tmp, &file)), "bad_place");
}

#[test]
fn swapped_while_checked() {
    let tmp = Tmp::new("policy-tests", "swap");
    let root = games(&tmp, &[(".", &["no-net"])]);
    let file = tmp.file("home/Games/a/x", "");
    let other = tmp.folder("home/Other");
    list(&other, &[(".", &[])], &[]);
    tmp.file("home/Other/a/x", "");
    let moved = tmp.at("home/moved");
    let before = seen(&root);
    // After resolving: a link on the way.
    let result = find_root_in(&file, &tmp.host(), |step| {
        if step == 1 {
            fs::rename(&root, &moved).unwrap();
            symlink(&other, &root).unwrap();
        }
    });
    assert_eq!(code(result), "io_failed");
    fs::remove_file(&root).unwrap();
    fs::rename(&moved, &root).unwrap();
    // After opening: another folder with the same name.
    let found = find_root_in(&file, &tmp.host(), |step| {
        if step == 2 {
            fs::rename(&root, &moved).unwrap();
            fs::rename(&other, &root).unwrap();
        }
    })
    .unwrap();
    assert_eq!(Identity::read(found.dir.as_fd()).unwrap(), before);
    assert_eq!(found.tags.entries[0].tags, ["no-net"]);
    // The last name turns into a link.
    let file = tmp.file("home/Games/y", "");
    let result = find_root_in(&file, &tmp.host(), |step| {
        if step == 1 {
            fs::remove_file(&file).unwrap();
            symlink("a/x", &file).unwrap();
        }
    });
    assert_eq!(code(result), "io_failed");
}

#[test]
fn path_descriptor_has_the_same_identity() {
    let tmp = Tmp::new("policy-tests", "o-path");
    let folder = tmp.folder("home/a");
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let fd = rustix::fs::open(&folder, flags, Mode::empty()).unwrap();
    assert_eq!(Identity::read(fd.as_fd()).unwrap(), seen(&folder));
}
