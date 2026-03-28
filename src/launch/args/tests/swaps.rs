//! Changes between the decision and the opening.

use super::*;
use crate::launch::plan::tests::{grant, seen};
use crate::policy::forbidden::tests::{arg, quick};
use crate::store::grants::Mode;
use rustix::fs::FileType;
use std::fs;
use std::os::fd::AsFd;

#[test]
fn access_target() {
    type Change = fn(&Tmp);
    let change: [(&str, Change); 7] = [
        ("ok", |_| {}),
        ("access_moved", |tmp| {
            fs::remove_dir(tmp.at("data/music")).unwrap();
            tmp.link(tmp.folder("secret"), "data/music");
        }),
        ("access_moved", |tmp| {
            fs::rename(tmp.at("data/music"), tmp.at("data/old")).unwrap();
            tmp.link("old", "data/music");
        }),
        ("access_moved", |tmp| {
            fs::rename(tmp.at("data"), tmp.at("moved")).unwrap();
            tmp.link("moved", "data");
        }),
        ("access_moved", |tmp| {
            fs::rename(tmp.at("data"), tmp.at("moved")).unwrap();
            tmp.file("data", "");
        }),
        ("not_found", |tmp| {
            fs::remove_dir(tmp.at("data/music")).unwrap()
        }),
        ("target_forbidden", |tmp| {
            fs::remove_dir(tmp.at("data/music")).unwrap();
            tmp.node("data/music", FileType::Fifo);
        }),
    ];
    for (number, (expected, change)) in change.into_iter().enumerate() {
        let tmp = Tmp::new("launch-swaps", &format!("access-{number}"));
        let target = tmp.folder("data/music");
        let root = games(&tmp, &[(".", NO)]);
        let grants = [grant(&root, 1, &target, Mode::Rw)];
        let plan = planned(root, ".", &grants, native());
        change(&tmp);
        let host = host(&tmp);
        let result = quick(move || build_with(&plan, &Given::default(), &host));
        if let Err(error) = &result {
            assert_eq!(arg(error, "path"), encode_path(&target));
        }
        assert_eq!(code(result), expected, "{number}");
    }
}

#[test]
fn sandbox_folders() {
    for (number, (name, link)) in [("a/b", false), ("a/b", true), ("a", false), ("a", true)]
        .into_iter()
        .enumerate()
    {
        let tmp = Tmp::new("launch-swaps", &format!("folder-{number}"));
        let plan = planned(games(&tmp, &[(".", NO), ("a/b", NO)]), ".", &[], native());
        let folder = tmp.at("Games").join(name);
        fs::rename(&folder, tmp.at("old")).unwrap();
        if link {
            tmp.link(tmp.at("old"), &folder);
        } else {
            fs::create_dir(&folder).unwrap();
        }
        let error = build_with(&plan, &Given::default(), &host(&tmp)).unwrap_err();
        assert_eq!(error.code, "tags_lost");
        assert_eq!(arg(&error, "folder"), encode_path(&tmp.at("Games/a/b")));
        assert_eq!(arg(&error, "root"), encode_path(&tmp.at("Games")));
    }
}

#[test]
fn descriptors_hold_what_was_read() {
    let tmp = Tmp::new("launch-swaps", "held");
    let plan = planned(games(&tmp, &[(".", NO), ("a/b", NO)]), ".", &[], native());
    let old = seen(&tmp.at("Games/a"));
    let bwrap = built(&tmp, &plan);
    fs::rename(tmp.at("Games/a"), tmp.at("away")).unwrap();
    tmp.folder("Games/a");
    let held = Identity::read(bwrap.files[11].as_fd()).unwrap();
    assert_eq!(bwrap.pins[1], "/sandbox/a");
    assert_eq!(bwrap.identities[1], old);
    assert_eq!(held, old);
}

#[test]
fn unit_places() {
    let id = format!("{:032x}", 1);
    let units = "Games/.crcr/units";
    for (number, place) in [
        units.to_string(),
        format!("{units}/{id}"),
        format!("{units}/{id}/home"),
        format!("{units}/{id}/proton"),
        format!("{units}/{id}/dist.lock"),
    ]
    .iter()
    .enumerate()
    {
        for kind in ["link", "dangling", "other"] {
            let tmp = Tmp::new("launch-swaps", &format!("places-{number}-{kind}"));
            tmp.file("proton/dist.lock", "");
            let installed = engine(Engine::Proton("P".into()), tmp.at("proton"));
            let plan = planned(games(&tmp, &[(".", NO)]), ".", &[], installed);
            tmp.folder("outside");
            let file = place.ends_with("lock");
            match kind {
                "link" if file => tmp.link(tmp.file("outside.lock", ""), place),
                "link" => tmp.link(tmp.at("outside"), place),
                "dangling" => tmp.link(tmp.at("gone"), place),
                _ if file => tmp.folder(place),
                _ => tmp.file(place, ""),
            };
            let result = build_with(&plan, &Given::default(), &host(&tmp));
            assert_eq!(code(result), "io_failed", "{place} {kind}");
            assert_eq!(fs::read_dir(tmp.at("outside")).unwrap().count(), 0);
            assert!(!tmp.at("gone").exists());
        }
    }
}
