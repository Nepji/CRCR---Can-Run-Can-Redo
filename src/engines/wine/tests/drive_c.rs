//! Programs on the unit's drive C:: the string alone decides, and the host opens nothing from it.
use super::*;
use crate::engines::{choose_in, on_c};

fn path(bytes: &[u8]) -> PathBuf {
    OsString::from_vec(bytes.to_vec()).into()
}

/// The chosen engine, or the code and the engine of the refusal. Wine and the Proton `P` are there.
fn chosen(file: &[u8], asked: Option<&str>, folder: Option<&str>) -> String {
    let proton = Installed {
        engine: Engine::Proton("P".into()),
        folder: "/p".into(),
    };
    let all = || Ok(vec![engine("/usr"), proton]);
    match choose_in(&path(file), asked, folder, all) {
        Ok(one) => format!("{:?}", one.engine),
        Err(error) => format!("{} {}", error.code, error.args[0].1),
    }
}

#[test]
fn three_characters_name_the_drive() {
    for yes in [
        &br"C:\Program Files\A\a.exe"[..],
        br"c:\a.EXE",
        br"C:\",
        br"C:\a",
        b"C:\\\xff.exe",
        br"C:\..\..\home\ann\x.exe",
    ] {
        assert!(on_c(&path(yes)), "{yes:?}");
    }
    for no in [
        &b""[..],
        b"C",
        b"C:",
        b"C:/a.exe",
        b"C:a.exe",
        br"D:\a.exe",
        br"Z:\sandbox\a.exe",
        br"\\?\C:\a.exe",
        br"./C:\a.exe",
        br"/home/ann/Box/C:\a.exe",
    ] {
        assert!(!on_c(&path(no)), "{no:?}");
    }
}

/// True for any current folder: nothing of these names is looked up.
fn nothing_is_looked_up() {
    for file in [&br"C:\a.exe"[..], br"c:\b.MSI", br"C:\c.Bat"] {
        assert_eq!(chosen(file, None, None), "Wine");
        assert_eq!(chosen(file, Some("wine"), Some("proton")), "Wine");
        assert_eq!(chosen(file, None, Some("wine")), "Wine");
        // Proton takes programs only.
        let exe = file.ends_with(b"exe");
        let expected = if exe {
            "Proton(\"P\")"
        } else {
            "engine_wrong proton:P"
        };
        assert_eq!(chosen(file, Some("proton"), None), expected);
        assert_eq!(chosen(file, None, Some("proton")), expected);
        assert_eq!(
            chosen(file, Some("proton:Q"), None),
            "engine_missing proton:Q"
        );
    }
    for file in [
        &br"C:\a.lnk"[..],
        br"C:\a",
        br"C:\",
        br"C:\a.exe.",
        br"C:\a.exe/",
        br"C:\a.exe/.",
    ] {
        assert_eq!(chosen(file, None, None), "engine_wrong wine", "{file:?}");
        assert_eq!(chosen(file, Some("proton"), None), "engine_wrong proton");
    }
    let usr = engine("/usr");
    for (file, window) in [
        (&br"C:\a.exe"[..], true),
        (br"C:\none.exe", true),
        (br"c:\b.MSI", true),
        (br"C:\c.Bat", false),
    ] {
        assert_eq!(needs_window(&usr, &path(file)), window, "{file:?}");
    }
}

#[test]
fn a_file_that_does_not_exist() {
    nothing_is_looked_up();
}

/// The same test program once more, in a folder where every such name is a planted file.
#[test]
fn a_planted_file_changes_nothing() {
    const PLANTED: &str = "CRCR_TEST_PLANTED";
    if std::env::var_os(PLANTED).is_some() {
        // The files are really there: with `./` they count.
        assert!(!needs_window(&engine("/usr"), Path::new(r"./C:\a.exe")));
        assert_eq!(chosen(br"./C:\a.lnk", None, None), "Native");
        return nothing_is_looked_up();
    }
    let tmp = Tmp::new("wine-tests", "planted");
    for name in [r"C:\a.exe", r"c:\b.MSI", r"C:\c.Bat"] {
        tmp.file(name, header(0x20b, 3));
    }
    for name in [r"C:\a.lnk", r"C:\a", r"C:\", r"C:\a.exe."] {
        chmod(&tmp.file(name, "\x7fELF"), 0o755);
    }
    let name = "engines::wine::tests::drive_c::a_planted_file_changes_nothing";
    let again = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name])
        .env(PLANTED, "1")
        .current_dir(tmp.at(""))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&again.stdout);
    assert!(
        again.status.success() && said.contains("1 passed"),
        "{said}"
    );
}

#[test]
fn the_engine_gets_the_string_unchanged() {
    let args = [OsString::from("a \"b\"")];
    for (file, start) in [
        (&b"C:\\Program Files\\\xff\\a.exe"[..], &[][..]),
        (br"c:\x y\b.MSI", &["msiexec", "/i"]),
        (br#"C:\x" & y\c.bat"#, &["start", "/exec"]),
    ] {
        let mut expected: Vec<_> = start.iter().map(OsString::from).collect();
        expected.push(path(file).into());
        expected.extend(args.clone());
        let made = parts(&engine("/usr"), &path(file), &args, true).unwrap();
        assert_eq!(made.argv[4..], expected);
    }
}
