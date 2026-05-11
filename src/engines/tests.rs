use super::find::{Places, installed_in, libraries};
use super::*;
use crate::policy::forbidden::Host;
use crate::policy::forbidden::tests::{Tmp, arg, chmod, quick, told};
use crate::store::grants::{Grant, Mode};
use rustix::fs::FileType;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;

const STEAM: &str = "home/.local/share/Steam";

fn places(tmp: &Tmp) -> Places {
    tmp.folder("usr/bin");
    Places {
        wine: tmp.at("usr/bin/wine"),
        usr: tmp.at("usr"),
        tools: tmp.at("tools"),
        host: tmp.host(),
        grants: vec![],
    }
}

fn program(tmp: &Tmp, path: impl AsRef<Path>) -> PathBuf {
    let file = tmp.file(path, "\x7fELF");
    chmod(&file, 0o755);
    file
}

fn proton(tmp: &Tmp, path: impl AsRef<Path>) -> PathBuf {
    tmp.file(path.as_ref().join("proton"), "");
    tmp.file(path.as_ref().join("toolmanifest.vdf"), "");
    tmp.at(path)
}

/// Name and folder of everything found; Wine has the name "".
fn found(places: &Places) -> Vec<(String, PathBuf)> {
    let name = |engine| match engine {
        Engine::Proton(name) => name,
        Engine::Wine => String::new(),
        Engine::Native => panic!(),
    };
    let all = installed_in(places).into_iter();
    all.map(|one| (name(one.engine), one.folder)).collect()
}

fn grant(path: &Path, mode: Mode) -> Grant {
    Grant {
        folder: "/x".into(),
        id: "0".repeat(32),
        ino: "1".into(),
        btime: "1.000000000".into(),
        fsid: String::new(),
        flag: "allow-path".into(),
        path: encode_path(path),
        mode,
    }
}

#[test]
fn finds_wine() {
    let tmp = Tmp::new("engine-tests", "wine");
    let mut places = places(&tmp);
    let put = |to: &Path| {
        let _ = fs::remove_file(tmp.at("usr/bin/wine"));
        tmp.link(to, "usr/bin/wine");
    };
    let wine = |folder: PathBuf| vec![(String::new(), folder)];
    assert_eq!(found(&places), []);
    put(&program(&tmp, "usr/lib/wine"));
    assert_eq!(found(&places), wine(tmp.at("usr")));
    put(&program(&tmp, "opt/v/wine"));
    assert_eq!(found(&places), wine(tmp.at("opt/v")));
    let outside = program(&tmp, "opt/w/bin/wine");
    put(&outside);
    assert_eq!(found(&places), wine(tmp.at("opt/w")));
    // A sandbox or a writable grant in it, on it or around it.
    for path in ["opt", "opt/w", "opt/w/bin"] {
        places.grants = vec![grant(&tmp.at(path), Mode::Ro)];
        assert_eq!(found(&places).len(), 1, "{path}");
        places.grants = vec![grant(&tmp.at(path), Mode::Rw)];
        assert_eq!(found(&places), [], "{path}");
        places.grants.clear();
        places.host.roots = vec![tmp.at(path)];
        assert_eq!(found(&places), [], "{path}");
        places.host.roots.clear();
    }
    chmod(&outside, 0o644);
    assert_eq!(found(&places), []);
    for bad in [
        program(&tmp, "home/bin/wine"),
        tmp.at("nowhere"),
        tmp.at("opt"),
    ] {
        put(&bad);
        assert_eq!(found(&places), [], "{bad:?}");
    }
}

#[test]
fn finds_proton() {
    let tmp = Tmp::new("engine-tests", "proton");
    let places = places(&tmp);
    let steam = tmp.folder(STEAM);
    tmp.link(&steam, Path::new("home").join(".steam/root"));
    tmp.link(&steam, Path::new("home").join(".steam/steam"));
    let common = |name: &str| format!("{STEAM}/steamapps/common/{name}");
    let own = proton(&tmp, format!("{STEAM}/compatibilitytools.d/GE"));
    let system = proton(&tmp, "tools/Same");
    let last = proton(&tmp, common("Proton b"));
    let first = proton(&tmp, common("Proton B"));
    // Dropped: a second `Same`, a wrong name and folders without the two files.
    let real = proton(&tmp, "elsewhere/Real");
    tmp.link(&real, common("Proton link"));
    proton(&tmp, common("Other"));
    proton(&tmp, "library/steamapps/common/Proton b");
    let line = format!("\"path\" \"{}\"\n", tmp.at("library").display());
    tmp.file(format!("{STEAM}/steamapps/libraryfolders.vdf"), line);
    let extra = proton(&tmp, "library/steamapps/common/Proton z");
    tmp.file(common("Proton 9.0 Runtime/toolmanifest.vdf"), "");
    tmp.file(common("Steam Linux Runtime/toolmanifest.vdf"), "");
    tmp.file(common("Proton l/toolmanifest.vdf"), "");
    tmp.link(real.join("proton"), common("Proton l/proton"));
    tmp.file(common("Proton f/toolmanifest.vdf"), "");
    tmp.folder(common("Proton f/proton"));
    proton(
        &tmp,
        Path::new(&common("")).join(OsStr::from_bytes(b"Proton \xff")),
    );
    let expected = [
        ("GE", own),
        ("Same", system),
        ("Proton B", first),
        ("Proton b", last),
        ("Proton link", real),
        ("Proton z", extra),
    ];
    assert_eq!(
        found(&places),
        expected.map(|(name, folder)| (name.to_string(), folder))
    );
    proton(&tmp, format!("{STEAM}/compatibilitytools.d/Same"));
    assert_eq!(
        found(&places)[1].1,
        tmp.at(STEAM).join("compatibilitytools.d/Same")
    );
}

#[test]
fn proton_that_a_sandbox_could_change() {
    let tmp = Tmp::new("engine-tests", "changed");
    let mut places = places(&tmp);
    let tool = proton(&tmp, "tools/GE");
    tmp.folder("tools/GE/files");
    for path in ["tools", "tools/GE", "tools/GE/files"] {
        places.grants = vec![grant(&tmp.at(path), Mode::Ro)];
        assert_eq!(found(&places).len(), 1, "{path}");
        places.grants = vec![grant(&tmp.at(path), Mode::Rw)];
        assert_eq!(found(&places), [], "{path}");
        places.grants.clear();
        places.host.roots = vec![tmp.at(path)];
        assert_eq!(found(&places), [], "{path}");
        places.host.roots.clear();
    }
    assert_eq!(found(&places), [("GE".to_string(), tool)]);
    // A sandbox that is not in the list.
    tmp.folder("tools/.crcr");
    assert_eq!(found(&places), []);
}

#[test]
fn reads_library_folders() {
    let normal = b"\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"/a b\"\r\n\t\t\"label\" \"\"\n\t}\n\
        \t\"1\"\n\t{\n\t\t\"path\" \"/c\\\\d\\\"e\"\n\t}\n}";
    assert_eq!(libraries(normal), ["/a b", "/c\\d\"e"].map(PathBuf::from));
    let odd = b"\"path\"\n\"path\" \"/a\" \"/b\"\n\"path\" \"/open\n\"path\" \"/a\\n\"\n\"path\" \"rel\"\n\
        x \"path\" \"/x\"\n\"path\" \"/x\" }\n\"path\" \"/end\\\n\0\0\n\"path\" \"/last\"";
    assert_eq!(libraries(odd), [PathBuf::from("/last")]);
    assert_eq!(libraries(&[b'{'; 5000]), Vec::<PathBuf>::new());
    assert_eq!(libraries(&vec![b'"'; 1 << 20]), Vec::<PathBuf>::new());

    let tmp = Tmp::new("engine-tests", "library");
    proton(&tmp, format!("{STEAM}/steamapps/common/Proton main"));
    proton(&tmp, "library/steamapps/common/Proton more");
    let line = format!("\"path\" \"{}\"\n", tmp.at("library").display());
    let vdf = format!("{STEAM}/steamapps/libraryfolders.vdf");
    let count = |tmp: &Tmp| {
        let places = places(tmp);
        quick(move || found(&places).len())
    };
    let sized = |size: usize| line.clone() + &" ".repeat(size - line.len());
    let file = tmp.file(&vdf, sized(1 << 20));
    assert_eq!(count(&tmp), 2);
    tmp.file(&vdf, sized((1 << 20) + 1));
    assert_eq!(count(&tmp), 1);
    fs::remove_file(&file).unwrap();
    assert_eq!(count(&tmp), 1);
    tmp.node(&vdf, FileType::Fifo);
    assert_eq!(count(&tmp), 1);
    fs::remove_file(&file).unwrap();
    tmp.folder(&vdf);
    assert_eq!(count(&tmp), 1);
    fs::remove_dir(&file).unwrap();
    tmp.link(tmp.file("real.vdf", &line), &vdf);
    assert_eq!(count(&tmp), 2);
}

fn one(engine: Engine) -> Installed {
    Installed {
        engine,
        folder: "/e".into(),
    }
}

/// What `choose` says: the engine, or code and arguments of the refusal.
fn say(file: &Path, asked: Option<&str>, folder: Option<&str>, all: &[Installed]) -> String {
    match choose_in(file, asked, folder, || Ok(all.to_vec())) {
        Ok(one) => format!("{:?}", one.engine),
        Err(error) => {
            told(&error, "{folder}");
            let mut text = error.code.to_string();
            for name in ["engine", "source", "names"] {
                if error.args.iter().any(|(place, _)| *place == name) {
                    text += &format!(" {}", arg(&error, name));
                }
            }
            text
        }
    }
}

#[test]
fn chooses() {
    let tmp = Tmp::new("engine-tests", "choose");
    let exe = tmp.file("a.exe", "MZ");
    let (wine, a, b) = (
        one(Engine::Wine),
        one(Engine::Proton("A".into())),
        one(Engine::Proton("B".into())),
    );
    let only = [wine.clone()];
    let single = [a.clone()];
    let several = [a.clone(), b.clone()];
    let all = [wine, a, b];
    for (asked, folder, list, expected) in [
        (Some("wine"), None, &all[..], "Wine"),
        (Some("wine"), None, &several, "engine_missing wine --engine"),
        (None, Some("wine"), &single, "engine_missing wine tags.toml"),
        (
            Some("proton"),
            None,
            &only,
            "engine_missing proton --engine",
        ),
        (Some("proton"), None, &single, "Proton(\"A\")"),
        (None, Some("proton"), &all, "engine_choice A, B"),
        (None, Some("proton:B"), &all, "Proton(\"B\")"),
        (
            None,
            Some("proton:C"),
            &all,
            "engine_missing proton:C tags.toml",
        ),
        (Some("proton:B"), Some("wine"), &all, "Proton(\"B\")"),
        (
            Some("proton:C"),
            Some("wine"),
            &all,
            "engine_missing proton:C --engine",
        ),
        (None, None, &all, "Wine"),
        (None, None, &single, "Proton(\"A\")"),
        (None, None, &several, "engine_choice A, B"),
        (None, None, &[], "engine_missing Wine or Proton default"),
        (Some("native"), None, &all, "engine_missing native --engine"),
        (Some(""), None, &all, "engine_missing  --engine"),
    ] {
        assert_eq!(
            say(&exe, asked, folder, list),
            expected,
            "{asked:?} {folder:?}"
        );
    }
    for name in ["a.msi", "a.BAT"] {
        let file = tmp.file(name, "");
        assert_eq!(say(&file, None, None, &all), "Wine");
        assert_eq!(
            say(&file, None, Some("proton:A"), &all),
            "engine_wrong proton:A"
        );
        assert_eq!(say(&file, None, None, &single), "engine_wrong proton:A");
    }
}

#[test]
fn recognises_files() {
    let tmp = Tmp::new("engine-tests", "kind");
    let all = [one(Engine::Wine)];
    for name in ["A.EXE", "a.exe", ".exe"] {
        assert_eq!(say(&program(&tmp, name), None, None, &all), "Wine");
    }
    let elf = program(&tmp, "elf");
    let script = tmp.file("script", "#!");
    chmod(&script, 0o710);
    for file in [&elf, &script] {
        assert_eq!(say(file, None, Some("proton"), &all), "Native");
        assert_eq!(say(file, Some("wine"), None, &all), "engine_wrong wine");
    }
    let native = choose_in(&elf, None, None, || panic!("not needed")).unwrap();
    assert_eq!(native.folder, PathBuf::new());
    chmod(&elf, 0o644);
    assert_eq!(say(&elf, None, None, &all), "not_executable");
    for (name, text) in [("text", "hello"), ("empty", ""), ("short", "#")] {
        let file = tmp.file(name, text);
        chmod(&file, 0o755);
        assert_eq!(say(&file, None, None, &all), "engine_wrong native");
        assert_eq!(say(&file, Some("wine"), None, &all), "engine_wrong wine");
    }
    assert_eq!(
        say(&tmp.folder("folder.exe"), None, None, &all),
        "not_a_file"
    );
    assert_eq!(say(&tmp.at("none.exe"), None, None, &all), "not_found");
    for (name, kind) in [
        ("fifo.exe", FileType::Fifo),
        ("socket.exe", FileType::Socket),
    ] {
        let node = tmp.node(name, kind);
        let all = all.to_vec();
        assert_eq!(quick(move || say(&node, None, None, &all)), "not_a_file");
    }
    chmod(&elf, 0);
    assert_eq!(say(&elf, None, None, &all), "io_failed");
}

#[test]
fn unused_host_is_empty() {
    // Injected places never fall back to the real ones.
    let tmp = Tmp::new("engine-tests", "empty");
    let mut places = places(&tmp);
    places.host = Host::default();
    assert_eq!(found(&places), []);
}

#[test]
fn each_engine_gets_the_inside_path() {
    let of = |engine| {
        let engine = Installed {
            engine,
            folder: PathBuf::new(),
        };
        let file = Path::new("/sandbox/a b");
        parts(&engine, file, Path::new("/home/a b"), &["-x".into()], true)
    };
    let native = of(Engine::Native).unwrap();
    assert_eq!(native.argv, ["/sandbox/a b", "-x"]);
    assert!(native.env.is_empty() && native.stop.is_empty() && !native.needs_display);
    assert!(native.needs_xwayland);
    let proton = of(Engine::Proton("9".into())).unwrap();
    assert_eq!(
        proton.argv[3..],
        ["/proton/proton", "run", "/sandbox/a b", "-x"]
    );
}
