use super::*;
use std::os::unix::fs::symlink;
use std::process::Command;

/// The entries that `grants` count for, and the same from `flagged`.
fn held(root: &Root, grants: &[Grant]) -> Vec<String> {
    let mut held = Vec::new();
    for entry in &root.tags.entries {
        let of = grants_of(root, entry, grants).unwrap();
        held.extend(of.iter().map(|_| entry.path.clone()));
    }
    let flagged = flagged(root, grants).unwrap();
    assert_eq!(flagged, held.iter().map(PathBuf::from).collect::<Vec<_>>());
    held
}

#[test]
fn grants_valid_and_dropped() {
    let tmp = Tmp::new("policy-tests", "held");
    let root = games(&tmp, &[(".", &[]), ("a", &[]), ("b", &[])]);
    let a = root.join("a");
    let found = find(&tmp, &root).unwrap();
    let good = [grant(&a, 2)];
    assert_eq!(held(&found, &good), ["a"]);
    assert_eq!(held(&found, &[]), Vec::<String>::new());
    // The path alone is enough.
    assert_eq!(held(&found, &[grant(&a, 9)]), ["a"]);
    // The folder is moved, then replaced.
    fs::rename(&a, root.join("c")).unwrap();
    assert_eq!(held(&found, &good), ["a"]);
    fs::create_dir(&a).unwrap();
    assert_eq!(held(&found, &good), ["a"]);
    // Its entry now names the new place; the old one holds another folder, then none.
    list(&root, &[(".", &[]), ("c", &[])], &[]);
    let found = find(&tmp, &root).unwrap();
    assert_eq!(held(&found, &good), ["c"]);
    fs::remove_dir(&a).unwrap();
    assert_eq!(held(&found, &good), ["c"]);
}

#[test]
fn grants_of_a_renamed_root() {
    let tmp = Tmp::new("policy-tests", "held-renamed");
    let root = games(&tmp, &[(".", &[]), ("a", &[])]);
    let good = [grant(&root.join("a"), 2)];
    let renamed = tmp.at("home/Renamed");
    fs::rename(&root, &renamed).unwrap();
    let found = find(&tmp, &renamed).unwrap();
    assert_eq!(held(&found, &good), ["a"]);
    // A link left at the old name leads to the same folder, not to an original.
    symlink(&renamed, &root).unwrap();
    assert_eq!(held(&found, &good), ["a"]);
}

#[test]
fn grants_through_a_second_mount() {
    let tmp = Tmp::new("policy-tests", "held-mount");
    let root = games(&tmp, &[(".", &[]), ("a", &[])]);
    let good = [grant(&root.join("a"), 2)];
    let mut found = find(&tmp, &root).unwrap();
    found.path = tmp.at("mount");
    assert_eq!(held(&found, &good), ["a"]);
    let of = unit(&found, &found.path.join("a"), &good).unwrap();
    assert_eq!((of.access, of.warnings.len()), (None, 1));
}

#[test]
fn grant_follows_the_moved_folder() {
    let tmp = Tmp::new("policy-tests", "held-moved");
    let root = games(&tmp, &[(".", &[]), ("a", &[])]);
    let good = [grant(&root.join("a"), 2)];
    fs::rename(root.join("a"), root.join("c")).unwrap();
    fs::create_dir(root.join("a")).unwrap();
    list(&root, &[(".", &[]), ("c", &[]), ("a", &[])], &[]);
    let found = find(&tmp, &root).unwrap();
    assert_eq!(held(&found, &good), ["c"]);
    let warnings = |path| {
        let of = unit(&found, &root.join(path), &good).unwrap();
        assert_eq!(of.access, None);
        of.warnings.len()
    };
    assert_eq!([warnings("a"), warnings("c")], [0, 1]);
}

#[test]
fn valid_grant_with_an_old_id() {
    let tmp = Tmp::new("policy-tests", "held-id");
    let root = games(&tmp, &[(".", &[]), ("b", &[]), ("a", &[])]);
    let found = find(&tmp, &root).unwrap();
    // Id 9 is not listed, id 2 is that of `b`.
    for id in [9, 2] {
        let good = [grant(&root.join("a"), id)];
        assert_eq!(held(&found, &good), ["a"]);
        let of = unit(&found, &root.join("a"), &good).unwrap();
        assert_eq!((of.access.as_ref(), of.warnings), (Some(&good[0]), vec![]));
    }
}

#[test]
fn grants_of_a_copy() {
    let tmp = Tmp::new("policy-tests", "held-copy");
    let entries: [(&str, &[&str]); 2] = [(".", &[]), ("a", &[])];
    let root = games(&tmp, &entries);
    let good = [grant(&root.join("a"), 2)];
    let copy = tmp.at("home/Copy");
    let copied = Command::new("cp").arg("-a").args([&root, &copy]).status();
    assert!(copied.unwrap().success());
    // Its entries still hold the identities of the original.
    let fresh = find(&tmp, &copy).unwrap();
    assert_eq!(held(&fresh, &good), Vec::<String>::new());
    assert_eq!(held(&find(&tmp, &root).unwrap(), &good), ["a"]);
    list(&copy, &entries, &[]);
    let found = find(&tmp, &copy).unwrap();
    assert_eq!(held(&found, &good), Vec::<String>::new());
    let of = unit(&found, &copy.join("a"), &good).unwrap();
    assert_eq!((of.access, of.warnings.len()), (None, 1));
    assert_eq!(held(&find(&tmp, &root).unwrap(), &good), ["a"]);
    chmod(&root, 0o000);
    let unreadable = held(&found, &good);
    chmod(&root, 0o700);
    assert_eq!(unreadable, ["a"]);
    fs::remove_dir_all(&root).unwrap();
    assert_eq!(held(&found, &good), ["a"]);
}

#[test]
fn folders_on_the_way() {
    let tmp = Tmp::new("policy-tests", "folders");
    let of = |entries: &[(&str, &[&str])]| -> Vec<OsString> {
        let root = tmp.folder("home/Games");
        for (path, _) in entries {
            let path = OsString::from_vec(decode(path).unwrap());
            fs::create_dir_all(root.join(path)).unwrap();
        }
        list(&root, entries, &[]);
        let tags = find(&tmp, &root).unwrap().tags;
        folders(&tags).into_iter().map(OsString::from).collect()
    };
    assert_eq!(of(&[(".", &[])]), Vec::<OsString>::new());
    let entries: [(&str, &[&str]); 6] = [
        ("a-b", &[]),
        (".", &[]),
        ("a/c/d", &[]),
        ("a/b", &[]),
        ("a/c/e", &[]),
        ("100%25/x", &[]),
    ];
    let expected = ["100%", "100%/x", "a", "a/b", "a/c", "a/c/d", "a/c/e", "a-b"];
    assert_eq!(of(&entries), expected);
}
