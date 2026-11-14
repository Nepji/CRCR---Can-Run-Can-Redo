use super::*;
use crate::names::encode;
use crate::policy::forbidden::tests::{Tmp, arg, chmod, code};
use crate::store::identity::Identity;
use crate::store::tags::{Definition, Entry};
use std::cell::RefCell;
use std::fs;
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::time::SystemTime;

pub(in crate::launch) mod drive_c;

pub(in crate::launch) const NO: &[&str] = &[];

pub(in crate::launch) fn seen(folder: &Path) -> Identity {
    Identity::read(fs::File::open(folder).unwrap().as_fd()).unwrap()
}

/// `<tmp>/Games` with these listed folders, given in `%XX`; ids are 1, 2, ...
pub(in crate::launch) fn games(tmp: &Tmp, entries: &[(&str, &[&str])]) -> Root {
    let path = tmp.folder("Games");
    chmod(&tmp.folder("Games/.crcr"), 0o700);
    let entry = |(number, (name, tags)): (usize, &(&str, &[&str]))| {
        let folder = path.join(OsString::from_vec(decode(name).unwrap()));
        fs::create_dir_all(&folder).unwrap();
        let now = seen(&folder);
        Entry {
            id: format!("{:032x}", number + 1),
            path: name.to_string(),
            ino: now.ino,
            btime: now.btime,
            fsid: now.fsid,
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            engine_windows: None,
        }
    };
    let limits = vec![Limit::NoNet];
    let tags = Tags {
        schema: 1,
        tags: [("quiet".to_string(), Definition { limits })].into(),
        entries: entries.iter().enumerate().map(entry).collect(),
    };
    Root {
        dir: fs::File::open(&path).unwrap().into(),
        path,
        tags,
    }
}

/// A grant for the entry `number` of `root`.
pub(in crate::launch) fn grant(root: &Root, number: usize, target: &Path, mode: Mode) -> Grant {
    let entry = &root.tags.entries[number - 1];
    let folder = root
        .path
        .join(&entry.path)
        .components()
        .collect::<PathBuf>();
    Grant {
        folder: encode_path(&folder),
        id: entry.id.clone(),
        ino: entry.ino.clone(),
        btime: entry.btime.clone(),
        fsid: entry.fsid.clone(),
        flag: "allow-path".into(),
        path: encode_path(target),
        mode,
    }
}

pub(in crate::launch) fn request(file: &Path) -> Request {
    Request {
        file: file.into(),
        on_c: None,
        args: vec![],
        engine: None,
        once: false,
        viewer: false,
        expect: None,
    }
}

pub(in crate::launch) fn engine(engine: Engine, folder: impl AsRef<Path>) -> Installed {
    Installed {
        engine,
        folder: folder.as_ref().into(),
    }
}

/// A plan for a new file in `folder`; every target is allowed.
pub(in crate::launch) fn planned(
    root: Root,
    folder: &str,
    grants: &[Grant],
    engine: Installed,
) -> Plan {
    let folder = OsString::from_vec(decode(folder).unwrap());
    let file = root.path.join(folder).join("run me");
    fs::write(&file, "#!/bin/sh\n").unwrap();
    let forbid = |path: &Path, _, _: Option<&Path>| Ok(path.into());
    decide(request(&file), root, grants, forbid, |_, _, _| {
        Ok(engine.clone())
    })
    .unwrap()
}

pub(in crate::launch) fn viewed(tmp: &Tmp, file: &Path) -> Result<Plan> {
    let request = Request {
        viewer: true,
        ..request(file)
    };
    viewer(request, Some(&tmp.at("data")))
}

/// Path, change time and size of everything below, links not followed.
fn tree(folder: &Path) -> Vec<(PathBuf, SystemTime, u64)> {
    let mut all = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let meta = path.symlink_metadata().unwrap();
        all.push((path.clone(), meta.modified().unwrap(), meta.len()));
        if meta.is_dir() {
            all.extend(tree(&path));
        }
    }
    all.sort();
    all
}

fn native() -> Installed {
    engine(Engine::Native, "")
}

fn refused(code: &'static str) -> Error {
    Error::new(Kind::Refused, code, vec![])
}

#[test]
fn refusals_come_in_order() {
    let tmp = Tmp::new("launch-plan", "order");
    let calls = RefCell::new(String::new());
    let go = |root: Root, grants: &[Grant]| {
        calls.take();
        let file = tmp.file("Games/a/x.exe", "");
        let forbid = |_: &Path, _, _: Option<&Path>| {
            *calls.borrow_mut() += "f";
            Err(Error::new(
                Kind::Refused,
                "target_forbidden",
                vec![("path", "p".into()), ("reason", "r".into())],
            ))
        };
        let choose = |_: &Path, _: Option<&str>, _: Option<&str>| {
            *calls.borrow_mut() += "c";
            Err(refused("engine_wrong").because("x"))
        };
        let error = decide(request(&file), root, grants, forbid, choose).unwrap_err();
        (error.code, calls.take())
    };
    let list = [(".", NO), ("a", NO)];
    let mut lost = games(&tmp, &list);
    let grants = [grant(&lost, 2, Path::new("/data"), Mode::Ro)];
    lost.tags.entries[1].ino = "1".into();
    assert_eq!(go(lost, &grants), ("tags_lost", "".into()));
    assert_eq!(
        go(games(&tmp, &list), &grants),
        ("target_forbidden", "f".into())
    );
    assert_eq!(go(games(&tmp, &list), &[]), ("engine_wrong", "c".into()));
}

#[test]
fn checks_the_stored_target() {
    let tmp = Tmp::new("launch-plan", "target");
    for (mode, once, purpose) in [
        (Mode::Ro, false, Purpose::Read),
        (Mode::Rw, false, Purpose::Write),
        (Mode::Rw, true, Purpose::Write),
    ] {
        for (now, expected) in [("/data/a%b", "ok"), ("/data/other", "access_moved")] {
            let root = games(&tmp, &[(".", NO)]);
            let grants = [grant(&root, 1, Path::new("/data/a%b"), mode)];
            let (path, file) = (root.path.clone(), tmp.file("Games/x", ""));
            let request = Request {
                once,
                ..request(&file)
            };
            let forbid = |target: &Path, asked, inside: Option<&Path>| {
                assert_eq!(target, Path::new("/data/a%b"));
                assert_eq!((asked, inside), (purpose, Some(path.as_path())));
                Ok(now.into())
            };
            let result = decide(request, root, &grants, forbid, |_, _, _| Ok(native()));
            if let Ok(plan) = &result {
                let access = plan.access().unwrap();
                let write = mode == Mode::Rw && !once;
                assert_eq!(access.mode, if write { "rw" } else { "ro" });
                assert_eq!(access.path, "/data/a%25b");
                assert_eq!(access.inside, "/access/a%25b");
                let codes: Vec<_> = plan.warnings.iter().map(|w| w.code).collect();
                let extra = once.then_some("once_read_only").into_iter();
                assert_eq!(codes, extra.chain(["clipboard"]).collect::<Vec<_>>());
            }
            if let Err(error) = &result {
                assert_eq!(arg(error, "path"), "/data/a%25b");
            }
            assert_eq!(code(result), expected);
        }
    }
}

#[test]
fn engine_choice_names_the_folder() {
    let tmp = Tmp::new("launch-plan", "engine");
    let mut root = games(&tmp, &[(".", NO), ("a%0Ab", NO)]);
    root.tags.entries[0].engine_windows = Some("proton".into());
    let file = tmp.file("Games/a\nb/deep/x.exe", "");
    let folder = encode_path(&tmp.at("Games/a\nb"));
    let request = Request {
        engine: Some("wine".into()),
        ..request(&file)
    };
    let choose = |path: &Path, asked: Option<&str>, set: Option<&str>| {
        assert_eq!((path, asked, set), (&*file, Some("wine"), Some("proton")));
        let args = vec![("names", "A, B".into())];
        Err(Error::new(Kind::Refused, "engine_choice", args))
    };
    let forbid = |path: &Path, _, _: Option<&Path>| Ok(path.into());
    let error = decide(request, root, &[], forbid, choose).unwrap_err();
    assert_eq!(arg(&error, "folder"), folder);
    assert_eq!(code(Err::<(), _>(error)), "engine_choice");
}

#[test]
fn too_many_folders_names_the_root() {
    let tmp = Tmp::new("launch-plan", "many");
    // One deep folder instead of many entries.
    let deep = ["d"; 501].join("/");
    let root = games(&tmp, &[(".", NO), (&deep, NO)]);
    let path = encode_path(&root.path);
    let error = make_in(request(&tmp.file("Games/x", "#!")), root, &[]).unwrap_err();
    assert_eq!(error.code, "not_executable");
    let root = games(&tmp, &[(".", NO), (&deep, NO)]);
    let file = tmp.at("Games/x");
    chmod(&file, 0o700);
    let error = make_in(request(&file), root, &[]).unwrap_err();
    assert_eq!(arg(&error, "root"), path);
    assert_eq!((arg(&error, "n"), arg(&error, "max")), ("501", "500"));
    assert_eq!(code(Err::<(), _>(error)), "too_many_folders");
}

#[test]
fn writes_nothing() {
    let tmp = Tmp::new("launch-plan", "nothing");
    let root = games(&tmp, &[(".", NO), ("a", &["no-share"])]);
    let file = tmp.file("Games/a/x", "#!/bin/sh\n");
    chmod(&file, 0o700);
    let before = tree(&tmp.at(""));
    let plan = make_in(request(&file), root, &[]).unwrap();
    assert_eq!(plan.inside(), Path::new("/sandbox/a/x"));
    assert_eq!(tree(&tmp.at("")), before);
}

#[test]
fn the_file_counts_by_its_target() {
    let tmp = Tmp::new("launch-plan", "file");
    let go = |file: &Path| make_in(request(file), games(&tmp, &[(".", NO), ("a", NO)]), &[]);
    let file = tmp.file("Games/a/x", "#!/bin/sh\n");
    chmod(&file, 0o700);
    let plan = go(&tmp.link("Games/a/x", "link")).unwrap();
    assert_eq!((plan.request.file, plan.unit.folder), (file, "a".into()));
    assert_eq!(code(go(&tmp.at("Games/a/none"))), "not_found");
    assert_eq!(code(go(&tmp.at("Games/a"))), "not_a_file");
    tmp.file("out", "#!");
    tmp.link("../../out", "Games/a/escape");
    assert_eq!(code(go(&tmp.at("Games/a/escape"))), "not_in_sandbox");
}

#[test]
fn viewer_folder() {
    let tmp = Tmp::new("launch-plan", "viewer");
    let id = "0123456789abcdef".repeat(2);
    let base = "data/crcr/open";
    let copy = tmp.file(format!("{base}/{id}/file/a.pdf"), "");
    let plan = viewed(&tmp, &copy).unwrap();
    assert_eq!(
        (plan.unit.id.as_str(), plan.unit.folder),
        (&*id, ".".into())
    );
    assert_eq!(plan.unit.limits.len(), 1);
    assert_eq!(plan.unit.limits[0].limit, Limit::NoNet);
    assert_eq!(plan.engine.engine, Engine::Native);
    assert_eq!(plan.warnings.len(), 1);
    for other in [
        format!("{base}/{id}/other/a.pdf"),
        format!("{base}/{id}/file/deep/a.pdf"),
        format!("{base}/{}/file/a.pdf", id.to_uppercase()),
        format!("{base}/{}/file/a.pdf", &id[1..]),
        format!("elsewhere/{id}/file/a.pdf"),
        "docs/a.pdf".into(),
    ] {
        let plan = viewed(&tmp, &tmp.file(&other, "")).unwrap();
        assert_eq!(plan.unit.id, "", "{other}");
    }
    assert_eq!(code(viewed(&tmp, &tmp.at("docs/none"))), "not_found");
}

#[test]
fn keeps_odd_bytes() {
    let tmp = Tmp::new("launch-plan", "bytes");
    let root = games(&tmp, &[(".", NO), ("%FF", NO)]);
    let plan = planned(root, "%FF", &[], native());
    let inside = plan.inside();
    assert_eq!(encode(inside.as_os_str().as_bytes()), "/sandbox/%FF/run me");
}

#[test]
fn viewer_ignores_a_foreign_root() {
    let tmp = Tmp::new("launch-plan", "foreign");
    let root = games(&tmp, &[(".", NO), ("a", NO)]);
    let file = tmp.file("Games/a/x", "#!/bin/sh\n");
    chmod(&file, 0o700);
    let request = Request {
        viewer: true,
        ..request(&file)
    };
    let plan = make_in(request, root, &[]).unwrap();
    assert_eq!(plan.unit.id, "");
    assert_eq!(plan.root.path, tmp.at("Games/a"));
    let result = crate::launch::args::build(&plan, &Default::default());
    assert_eq!(code(result), "io_failed");
}

#[test]
fn wine_in_a_reserved_place() {
    let tmp = Tmp::new("launch-plan", "reserved");
    let file = tmp.file("Games/x.exe", "");
    let go = |engine: Installed| {
        let forbid = |path: &Path, _, _: Option<&Path>| Ok(path.into());
        let root = games(&tmp, &[(".", NO)]);
        decide(request(&file), root, &[], forbid, |_, _, _| {
            Ok(engine.clone())
        })
    };
    for folder in [
        "/",
        "/home",
        "/sandbox",
        "/home/user",
        "/home/user/wine",
        "/prefix/x",
        "/proton",
        "/access",
        "/proc/1",
        "/dev",
        "/etc/wine",
        "/sys",
        "/run",
        "/run/crcr",
    ] {
        let error = go(engine(Engine::Wine, folder)).unwrap_err();
        let args = vec![("engine", "wine".into()), ("source", "default".into())];
        assert_eq!(
            (error.code, error.args),
            ("engine_missing", args),
            "{folder}"
        );
    }
    for folder in ["/usr", "/opt/wine", "/home/user2"] {
        assert!(go(engine(Engine::Wine, folder)).is_ok(), "{folder}");
    }
    let proton = engine(Engine::Proton("P".into()), "/home/user/p");
    assert!(go(proton).is_ok());
}

#[test]
fn a_viewer_is_what_args_say() {
    let tmp = Tmp::new("launch-plan", "parts");
    let file = tmp.file("Games/a/x", "#!/bin/sh\n");
    chmod(&file, 0o700);
    let mut plan = viewed(&tmp, &file).unwrap();
    plan.request.args = vec!["/usr/bin/view".into(), "/sandbox/x".into()];
    let parts = plan.parts(true).unwrap();
    assert_eq!(parts.argv, plan.request.args);
    assert!(parts.needs_display && !parts.needs_xwayland);
    assert!(parts.env.is_empty() && parts.stop.is_empty());
    assert_eq!(plan.cwd(), Path::new("/"));

    let root = games(&tmp, &[(".", NO), ("a", NO)]);
    let plan = make_in(request(&file), root, &[]).unwrap();
    let inside = plan.engine_path();
    let same = engines::parts(&plan.engine, &inside, &plan.request.file, &[], true).unwrap();
    assert_eq!(plan.parts(true).unwrap().argv, same.argv);
}

#[test]
fn only_the_plan_that_was_shown_is_made() {
    let tmp = Tmp::new("launch-plan", "expect");
    tmp.file("Games/run", "#!/bin/sh\n");
    chmod(&tmp.at("Games/run"), 0o755);
    let planned = |expect: Option<String>| {
        let mut request = request(&tmp.at("Games/run"));
        request.expect = expect;
        make_in(request, games(&tmp, &[(".", NO)]), &[])
    };
    let shown = planned(None).unwrap().expect();
    assert!(planned(Some(shown.clone())).is_ok());
    let other = planned(Some(shown + " ")).unwrap_err();
    assert_eq!(other, refused("plan_changed"));
}
