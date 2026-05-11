//! `on_c`: the unit is that of a folder, and its drive C: must be there.
use super::*;
use std::os::unix::fs::symlink;

const APP: &str = r"C:\Program Files\App\app.exe";
const ENTRIES: &[(&str, &[&str])] = &[(".", &["no-net"]), ("a", &["no-share"])];

/// The program `on_c` for `Games/<folder>`, which `run` gives as a relative path.
pub(in crate::launch) fn planned_on_c(tmp: &Tmp, folder: &str, on_c: &[u8]) -> Result<Plan> {
    planned_with(Engine::Wine, tmp, folder, on_c)
}

fn planned_with(used: Engine, tmp: &Tmp, folder: &str, on_c: &[u8]) -> Result<Plan> {
    let root = games(tmp, ENTRIES);
    let folder = tmp.folder(Path::new("Games").join(folder));
    let here = std::env::current_dir().unwrap();
    let request = Request {
        on_c: Some(OsString::from_vec(on_c.into())),
        ..request(folder.strip_prefix(here).unwrap())
    };
    let forbid = |path: &Path, _, _: Option<&Path>| Ok(path.into());
    let choose = |file: &Path, _: Option<&str>, _: Option<&str>| {
        assert_eq!(file.as_os_str().as_bytes(), on_c);
        Ok(engine(used.clone(), "/usr"))
    };
    decide(request, root, &[], forbid, choose)
}

/// Marks the drive C: of the listed folder `number`.
pub(in crate::launch) fn mark(tmp: &Tmp, number: usize) -> PathBuf {
    tmp.file(marker(number), "")
}

fn marker(number: usize) -> String {
    format!("Games/.crcr/units/{number:032x}/wine/.crcr-ready")
}

#[test]
fn the_folder_decides_the_unit() {
    let tmp = Tmp::new("launch-plan", "c-unit");
    for (number, folder, unit, limits, cwd) in [
        (1, "", ".", 1, "/sandbox"),
        (1, "b/c", ".", 1, "/sandbox/b/c"),
        (2, "a", "a", 2, "/sandbox/a"),
        (2, "a/d e", "a", 2, "/sandbox/a/d e"),
    ] {
        mark(&tmp, number);
        let plan = planned_on_c(&tmp, folder, APP.as_bytes()).unwrap();
        assert_eq!(plan.unit.folder, Path::new(unit), "{folder}");
        assert_eq!(plan.unit.limits.len(), limits, "{folder}");
        assert_eq!(plan.engine_path(), Path::new(APP));
        assert_eq!(encode_path(&plan.cwd()), cwd);
        assert_eq!(plan.inside(), Path::new(cwd));
        // The keeper works in `/`: a relative folder would mean another one there.
        let full: PathBuf = tmp.at("Games").join(folder).components().collect();
        assert_eq!(plan.request.file, full);
    }
}

#[test]
fn a_file_keeps_its_own_folder() {
    let tmp = Tmp::new("launch-plan", "c-file");
    let plan = planned(games(&tmp, ENTRIES), "a", &[], native());
    assert_eq!(plan.engine_path(), plan.inside());
    assert_eq!(plan.cwd(), Path::new("/sandbox/a"));
    assert_eq!(plan.request.program(), tmp.at("Games/a/run me"));
}

#[test]
fn no_complete_prefix_is_refused_and_nothing_is_made() {
    let tmp = Tmp::new("launch-plan", "c-none");
    // Another unit's drive does not count, and neither does one that is still being prepared.
    mark(&tmp, 1);
    for half in [false, true] {
        if half {
            tmp.folder(Path::new(&marker(2)).parent().unwrap());
        }
        games(&tmp, ENTRIES);
        let before = tree(&tmp.at(""));
        let error = planned_on_c(&tmp, "a", APP.as_bytes()).unwrap_err();
        assert_eq!(arg(&error, "folder"), encode_path(&tmp.at("Games/a")));
        assert_eq!(arg(&error, "engine"), "wine");
        assert_eq!(code(Err::<(), _>(error)), "no_drive_c");
        assert_eq!(tree(&tmp.at("")), before);
    }
}

#[test]
fn proton_has_a_drive_c_of_its_own() {
    let tmp = Tmp::new("launch-plan", "c-proton");
    let proton = || Engine::Proton("P 1".into());
    let made = |used| planned_with(used, &tmp, "a", APP.as_bytes());
    mark(&tmp, 2);
    let error = made(proton()).unwrap_err();
    assert_eq!(arg(&error, "engine"), "proton:P 1");
    assert_eq!(error.code, "no_drive_c");
    let own = marker(2).replace("/wine/", "/proton/");
    let own = tmp.file(own, "");
    assert_eq!(made(proton()).unwrap().engine_path(), Path::new(APP));
    fs::remove_file(tmp.at(marker(2))).unwrap();
    assert_eq!(code(made(Engine::Wine)), "no_drive_c");
    fs::remove_file(&own).unwrap();
    symlink(tmp.file("elsewhere", ""), &own).unwrap();
    assert_eq!(code(made(proton())), "io_failed");
}

#[test]
fn a_link_on_the_way_to_the_marker_is_refused() {
    let real = |tmp: &Tmp| tmp.file("out/.crcr-ready", "");
    for (name, at) in [("wine", 1), ("unit", 2), ("marker", 0)] {
        let tmp = Tmp::new("launch-plan", &format!("c-link-{name}"));
        let file = real(&tmp);
        let link = tmp.at(marker(2)).ancestors().nth(at).unwrap().to_path_buf();
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        let to = if name == "unit" {
            tmp.file("out/wine/.crcr-ready", "");
            tmp.at("out")
        } else {
            file.ancestors().nth(at).unwrap().to_path_buf()
        };
        symlink(to, &link).unwrap();
        assert!(tmp.at(marker(2)).exists());
        let result = planned_on_c(&tmp, "a", APP.as_bytes());
        assert_eq!(code(result), "io_failed", "{name}");
    }
}
