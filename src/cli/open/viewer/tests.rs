use super::*;
use crate::policy::forbidden::tests::{Tmp, chmod};

const GLOBS: &str = "# comment
50:application/pdf:*.pdf
50:application/gzip:*.gz
50:application/x-compressed-tar:*.tar.gz
50:text/x-literal:makefile
80:text/x-heavy:*.w
50:text/x-long:*.longer.w
50:text/markdown:*.md
50:text/x-python:*.py
50:application/x-shellscript:*.sh
50:application/x-msdownload:*.dll
50:application/x-desktop:*.desktop
50:image/x-skipped:*.anim[1-9j]
50:text/plain:*.txt
";

/// A `/usr`, `/etc/xdg` and config folder of its own, with the viewers `one` to `three`.
struct World(Tmp);

impl World {
    fn new(name: &str) -> World {
        let tmp = Tmp::new("cli-open", name);
        tmp.file("usr/share/mime/globs2", GLOBS);
        tmp.file(
            "usr/share/mime/subclasses",
            "text/markdown text/x-mid\ntext/x-mid text/markdown\ntext/x-python application/x-executable\n",
        );
        let world = World(tmp);
        for name in ["one", "two", "three"] {
            world.program(&format!("usr/bin/{name}"));
            world.entry(name, &format!("Exec={name} %f"));
        }
        world
    }

    fn program(&self, path: &str) -> PathBuf {
        let path = self.0.file(path, "");
        chmod(&path, 0o755);
        path
    }

    fn entry(&self, name: &str, lines: &str) {
        let path = format!("usr/share/applications/{name}.desktop");
        self.0.file(
            path,
            format!("[Desktop Entry]\nType=Application\n{lines}\n"),
        );
    }

    /// `[Default Applications]` in the list at `path`.
    fn defaults(&self, path: &str, lines: &str) {
        self.0
            .file(path, format!("[Default Applications]\n{lines}\n"));
    }

    fn places(&self) -> Places {
        Places {
            usr: self.0.at("usr"),
            etc: self.0.at("etc"),
            config: Some(self.0.at("config")),
        }
    }

    fn choose(&self, name: &OsStr) -> Result<Vec<OsString>> {
        let file = self.0.at("docs").join(name);
        std::fs::create_dir_all(self.0.at("docs")).unwrap();
        if !file.exists() {
            std::fs::write(&file, "x").unwrap();
        }
        choose_in(&self.places(), "KDE", &file)
    }

    /// The name of the chosen program.
    fn chosen(&self, name: &str) -> String {
        let argv = self.choose(name.as_ref()).unwrap();
        let program = Path::new(&argv[0]).file_name().unwrap();
        program.to_string_lossy().into_owned()
    }

    fn refused(&self, name: &str) -> (&'static str, String) {
        let error = self.choose(name.as_ref()).unwrap_err();
        (error.code, error.args[0].1.clone())
    }
}

#[test]
fn the_type_comes_from_the_name() {
    let kind = |name: &str| kind(GLOBS.as_bytes(), &name.to_ascii_lowercase().into_bytes());
    for (name, expected) in [
        ("a.pdf", "application/pdf"),
        ("A.PDF", "application/pdf"),
        ("a.gz", "application/gzip"),
        ("a.tar.gz", "application/x-compressed-tar"),
        ("Makefile", "text/x-literal"),
        ("a.longer.w", "text/x-heavy"),
    ] {
        assert_eq!(kind(name).as_deref(), Some(expected), "{name}");
    }
    assert_eq!(kind("a.anim1"), None);
    assert_eq!(kind("a.makefile"), None);

    let world = World::new("bytes");
    world.defaults("config/mimeapps.list", "application/pdf=one.desktop");
    let name = OsStr::from_bytes(b"\xff.pdf");
    let argv = world.choose(name).unwrap();
    assert_eq!(argv[1].as_bytes(), b"/sandbox/\xff.pdf");
}

#[test]
fn programs_are_for_run() {
    let world = World::new("programs");
    world.defaults(
        "config/mimeapps.list",
        "application/x-executable=one.desktop\ntext/x-python=two.desktop",
    );
    for name in [
        "x.EXE",
        "x.msi",
        "x.bat",
        "x.AppImage",
        "x.dll",
        "x.sh",
        "x.desktop",
    ] {
        assert_eq!(world.refused(name).0, "use_run", "{name}");
    }
    assert_eq!(world.refused("x.unknown").0, "no_viewer");
    chmod(&world.0.at("docs/x.unknown"), 0o755);
    assert_eq!(world.refused("x.unknown").0, "use_run");
    // A script of another kind is shown, by its own default only.
    assert_eq!(world.chosen("x.py"), "two");
    world.defaults(
        "config/mimeapps.list",
        "application/x-executable=one.desktop",
    );
    assert_eq!(world.refused("x.py").0, "no_viewer");
    std::fs::create_dir(world.0.at("docs/folder")).unwrap();
    assert_eq!(world.refused("folder").0, "not_a_file");
}

#[test]
fn the_document_is_never_opened() {
    let world = World::new("unread");
    world.defaults("config/mimeapps.list", "application/pdf=one.desktop");
    let readable = world.choose("a.pdf".as_ref()).unwrap();
    chmod(&world.0.at("docs/a.pdf"), 0);
    assert_eq!(world.choose("a.pdf".as_ref()).unwrap(), readable);
}

#[test]
fn the_first_list_wins() {
    let world = World::new("order");
    let line = |name| format!("application/pdf={name}.desktop;");
    let lists = [
        ("config/kde-mimeapps.list", "one"),
        ("config/mimeapps.list", "two"),
        ("etc/mimeapps.list", "three"),
        ("usr/share/applications/mimeapps.list", "one"),
    ];
    for (path, name) in lists.iter().rev() {
        world.defaults(path, &line(name));
        assert_eq!(world.chosen("a.pdf"), *name, "{path}");
    }
    // Nothing is taken without a default, whatever is installed.
    let world = World::new("none");
    world.0.file(
        "usr/share/applications/mimeinfo.cache",
        "[MIME Cache]\napplication/pdf=one.desktop;\n",
    );
    assert_eq!(world.refused("a.pdf").0, "no_viewer");
}

#[test]
fn parents_and_plain_text_have_a_say() {
    let world = World::new("parents");
    world.defaults("config/mimeapps.list", "text/plain=one.desktop");
    // The loop of `subclasses` ends.
    assert_eq!(world.chosen("a.md"), "one");
    world.defaults(
        "config/mimeapps.list",
        "text/plain=one.desktop\ntext/x-mid=two.desktop",
    );
    assert_eq!(world.chosen("a.md"), "two");
}

#[test]
fn a_default_is_never_replaced() {
    let world = World::new("kept");
    world.0.file(
        "home/.local/share/applications/own.desktop",
        "[Desktop Entry]\nType=Application\nExec=one %f\n",
    );
    world.defaults("config/mimeapps.list", "application/pdf=own.desktop;");
    world.defaults("etc/mimeapps.list", "application/pdf=one.desktop");
    let (code, reason) = world.refused("a.pdf");
    assert_eq!(
        (code, &*reason),
        ("no_viewer", "own.desktop is not in /usr/share/applications")
    );
    // The next name of the same entry.
    world.defaults(
        "config/mimeapps.list",
        "application/pdf=own.desktop;two.desktop;",
    );
    assert_eq!(world.chosen("a.pdf"), "two");
    world.entry("two", "Exec=two %f\nHidden=true");
    assert_eq!(world.refused("a.pdf").0, "no_viewer");
    // What the user removed is no default.
    world.0.file(
        "config/mimeapps.list",
        "[Removed Associations]\napplication/pdf=one.desktop;\n",
    );
    world.defaults("etc/mimeapps.list", "application/pdf=one.desktop");
    assert_eq!(world.refused("a.pdf").0, "no_viewer");
}

#[test]
fn only_plain_names_are_used() {
    let world = World::new("names");
    world.0.file(
        "usr/share/x.desktop",
        "[Desktop Entry]\nType=Application\nExec=one %f\n",
    );
    let absolute = world.0.at("usr/share/x.desktop");
    for name in [
        "../x.desktop",
        absolute.to_str().unwrap(),
        "one",
        ".desktop",
    ] {
        world.defaults("config/mimeapps.list", &format!("application/pdf={name}"));
        assert_eq!(world.refused("a.pdf").0, "no_viewer", "{name}");
    }
}

#[test]
fn the_command_takes_the_file_as_one_argument() {
    let world = World::new("exec");
    world.defaults("config/mimeapps.list", "application/pdf=one.desktop");
    let argv = |exec: &str, name: &str| {
        world.entry("one", &format!("Exec={exec}"));
        world.choose(name.as_ref()).map(|argv| argv[1..].to_vec())
    };
    let all = argv(r#"one "a b" "q\\"uo\\$te" %i %k 100%% "" %U -x"#, "a.pdf").unwrap();
    let expected = ["a b", "q\"uo$te", "100%", "", "/sandbox/a.pdf", "-x"];
    assert_eq!(all, expected);
    // The name is one argument, and its own `%` is no code.
    let titled = argv("one -title %c --t=%c %u\nName=My\\sViewer %f", "a.pdf").unwrap();
    let expected = [
        "-title",
        "My Viewer %f",
        "--t=My Viewer %f",
        "/sandbox/a.pdf",
    ];
    assert_eq!(titled, expected);
    // Without a name the word is gone.
    let untitled = argv("one -title %c %u", "a.pdf").unwrap();
    assert_eq!(untitled, ["-title", "/sandbox/a.pdf"]);
    for name in ["--help.pdf", "a b.pdf", "%f.pdf", "a\nb.pdf", "\"; x.pdf"] {
        let inside = format!("/sandbox/{name}");
        assert_eq!(argv("one %f", name).unwrap(), [inside.as_str()], "{name:?}");
    }
    for exec in [
        "one",
        "one --file=%f",
        "one %f --x=%u",
        "one \"%f",
        "one %z %f",
        "",
    ] {
        assert_eq!(argv(exec, "a.pdf").unwrap_err().code, "no_viewer", "{exec}");
    }
    // Installed and below `/usr`, and still no viewer.
    for shell in ["sh", "bash", "env"] {
        world.program(&format!("usr/bin/{shell}"));
        let error = argv(&format!("{shell} %f"), "a.pdf").unwrap_err();
        assert_eq!(error.args[0].1, "its command starts a shell", "{shell}");
    }
}

#[test]
fn the_program_must_run_from_usr() {
    use std::os::unix::fs::symlink;
    let world = World::new("usr");
    world.defaults("config/mimeapps.list", "application/pdf=one.desktop");
    let go = |lines: &str| {
        world.entry("one", lines);
        world.choose("a.pdf".as_ref())
    };
    let reason = |lines: &str| go(lines).unwrap_err().args[0].1.clone();
    assert!(reason("Exec=nothing %f").contains("does not run from /usr"));
    world.0.file("usr/bin/plain", "");
    assert!(reason("Exec=plain %f").contains("does not run from /usr"));
    let outside = world.program("opt/chrome");
    symlink(&outside, world.0.at("usr/bin/out")).unwrap();
    assert!(reason("Exec=out %f").contains("does not run from /usr"));
    assert!(reason(&format!("Exec={} %f", outside.display())).contains("/usr"));
    world.program("usr/lib/real");
    symlink("../lib/real", world.0.at("usr/bin/link")).unwrap();
    // Unresolved: the program may look at its own name.
    assert_eq!(go("Exec=link %f").unwrap()[0], world.0.at("usr/bin/link"));
    assert_eq!(reason("Exec=two %f\nTerminal=true"), "it needs a terminal");
    assert!(reason("").contains("cannot be read"));
}
