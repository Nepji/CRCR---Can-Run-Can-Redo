//! Rule 7 and the start check; the places of the tool are set by hand.

use super::super::own::{check_new_in, own_place_in};
use super::*;
use crate::store::grants::{Grant, Mode as Access};

const PLACES: [&str; 4] = [
    "home/tool/crcr-1",
    "home/tool/crcr",
    "home/tool/crcr-gui",
    "home/tool/qt",
];

fn copy(tmp: &Tmp) -> Host {
    Host {
        own: PLACES.map(|path| tmp.at(path)).into(),
        ..tmp.host()
    }
}

#[test]
fn rule_seven_table() {
    let tmp = Tmp::new("policy-tests", "own-table");
    let host = copy(&tmp);
    tmp.folder("home/tool/qt/inner");
    tmp.folder("home/beside");
    for file in &PLACES[..3] {
        tmp.file(file, "");
    }
    for path in &PLACES[..3] {
        // A file is no sandbox and no destination, but rule 7 speaks first.
        assert_eq!(signs(&tmp.at(path), &host), "7777", "{path}");
    }
    for path in ["home/tool/qt", "home/tool/qt/inner"] {
        assert_eq!(signs(&tmp.at(path), &host), "7777", "{path}");
    }
    assert_eq!(signs(&tmp.at("home/tool"), &host), "-7-7");
    assert_eq!(signs(&tmp.at("home/beside"), &host), "----");
    // A launch: the sandbox was moved into the place or around it.
    for path in ["home/tool/qt/inner", "home/tool"] {
        let root = tmp.at(path);
        let result = go(&root, Purpose::SandboxRoot, Some(&root), &host);
        assert_eq!(code(result), "bad_place", "{path}");
    }
}

#[test]
fn linked_qt_closes_its_target() {
    let tmp = Tmp::new("policy-tests", "own-link");
    let host = copy(&tmp);
    let target = tmp.folder("home/elsewhere/qt");
    tmp.folder("home/tool");
    tmp.link(&target, "home/tool/qt");
    assert_eq!(signs(&target, &host), "7777");
    assert_eq!(signs(&tmp.at("home/elsewhere"), &host), "-7-7");
}

fn grant(tmp: &Tmp, mode: Access, path: &str) -> Grant {
    Grant {
        folder: encode_path(&tmp.at("home/Other/sub")),
        id: String::new(),
        ino: String::new(),
        btime: String::new(),
        fsid: String::new(),
        flag: "allow-path".into(),
        path: encode_path(&tmp.at(path)),
        mode,
    }
}

#[test]
fn start_check() {
    let tmp = Tmp::new("policy-tests", "own-start");
    let own = copy(&tmp).own;
    tmp.folder("home/tool/qt/Box/.crcr");
    tmp.folder("home/Beside/.crcr");
    tmp.folder("home/Other/.crcr");
    let asked = |roots: &[&str], grants: &[Grant]| {
        let roots: Vec<PathBuf> = roots.iter().map(|root| tmp.at(root)).collect();
        own_place_in(&own, &roots, grants)
    };
    let folder = |result: Result<()>| {
        let error = result.unwrap_err();
        told(&error, "\0");
        assert_eq!(error.code, "own_place");
        assert_eq!((error.exit(false), error.exit(true)), (3, 125));
        arg(&error, "folder").to_string()
    };
    // A known root that is gone, and a sandbox beside.
    assert_eq!(asked(&["home/tool", "home/Beside"], &[]), Ok(()));
    assert_eq!(
        folder(asked(&["home/tool/qt/Box"], &[])),
        encode_path(&tmp.at("home/tool/qt/Box"))
    );
    for path in [
        "home",
        "home/tool",
        "home/tool/qt",
        "home/tool/qt/x",
        "home/tool/crcr",
    ] {
        let other = encode_path(&tmp.at("home/Other/sub"));
        assert_eq!(
            folder(asked(&[], &[grant(&tmp, Access::Rw, path)])),
            other,
            "{path}"
        );
        assert_eq!(
            asked(&[], &[grant(&tmp, Access::Ro, path)]),
            Ok(()),
            "{path}"
        );
    }
    assert_eq!(asked(&[], &[grant(&tmp, Access::Rw, "home/Docs")]), Ok(()));
    // The grant of a sandbox that lost its `.crcr`.
    let mut gone = grant(&tmp, Access::Rw, "home/tool");
    gone.folder = encode_path(&tmp.at("home/Gone/sub"));
    assert_eq!(asked(&[], &[gone]), Ok(()));
    // Above, and not known: around the place and equal to its folder.
    for above in ["home", "home/tool"] {
        let marker = tmp.folder(format!("{above}/.crcr"));
        assert_eq!(folder(asked(&[], &[])), encode_path(&tmp.at(above)));
        std::fs::remove_dir(marker).unwrap();
    }
    assert_eq!(
        own_place_in(&[], &[], &[grant(&tmp, Access::Rw, "home")]),
        Ok(())
    );
}

/// `qt` is a link: what it leads to counts, and so does each link on the way.
#[test]
fn start_check_follows_a_linked_qt() {
    let tmp = Tmp::new("policy-tests", "own-follow");
    let own = copy(&tmp).own;
    tmp.folder("home/tool");
    tmp.folder("home/Sand/.crcr");
    tmp.folder("home/Other/.crcr");
    tmp.folder("home/Sand/qt");
    tmp.folder("home/Rw/qt");
    tmp.folder("home/outside");
    tmp.link(tmp.at("home/outside"), "home/Sand/link");
    tmp.link(tmp.at("home/outside"), "home/Rw/link");
    let grants = [grant(&tmp, Access::Rw, "home/Rw")];
    let sandbox = encode_path(&tmp.at("home/Sand"));
    let granted = encode_path(&tmp.at("home/Other/sub"));
    for (to, grants, folder) in [
        ("home/Sand/qt", &[][..], &sandbox),
        ("home/Sand/link", &[][..], &sandbox),
        ("home/Rw/qt", &grants[..], &granted),
        ("home/Rw/link", &grants[..], &granted),
    ] {
        let qt = tmp.link(tmp.at(to), "home/tool/qt");
        let error = own_place_in(&own, &[], grants).expect_err(to);
        assert_eq!(arg(&error, "folder"), folder, "{to}");
        std::fs::remove_file(qt).unwrap();
    }
}

#[test]
fn a_new_file_may_not_become_part_of_the_tool() {
    let tmp = Tmp::new("policy-tests", "own-new");
    let own = copy(&tmp).own;
    tmp.folder("home/tool");
    tmp.folder("home/elsewhere");
    tmp.link(tmp.at("home/elsewhere/dangling"), "home/tool/qt");
    let new = |path: &str| code(check_new_in(&own, &tmp.at(path), &tmp.at("home/Box")));
    for name in PLACES {
        assert_eq!(new(name), "own_place", "{name}");
    }
    assert_eq!(new("home/elsewhere/dangling"), "own_place");
    assert_eq!(new("home/tool/other"), "ok");
    assert_eq!(new("home/elsewhere/crcr"), "ok");
}
