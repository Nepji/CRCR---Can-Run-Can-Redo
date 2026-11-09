//! R1-R7: `doctor --exe-handler` and `run --from-handler` with fake `crcr-gui` and earlier handler.
//! Every folder of the user lies in the test folder; no sandbox, window or bus is started.
use crate::sandbox::world::{Run, World, until};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The folder of the copy under test: `Exec` must survive a space and `%`.
const COPY: &str = "pc %t";
const LIST: &str = "[Default Applications]\napplication/x-msdownload=old.desktop;\n";
/// Both fakes write their arguments, a NUL after each.
const RECORD: &str = r#"printf '%s\0' "$@" >>"$0.args""#;

struct Handler(World);

impl Handler {
    fn new(name: &str) -> Handler {
        let world = World::new(name);
        for folder in [
            COPY,
            "data",
            "system/applications",
            "xdg",
            "cache",
            "home/out",
        ] {
            fs::create_dir_all(world.at(folder)).unwrap();
        }
        world.shell("old", RECORD);
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=Old\nExec=\"{}\" %f\n",
            world.at("old").display()
        );
        world.write("system/applications/old.desktop", &entry);
        world.write("config/mimeapps.list", LIST);
        let handler = Handler(world);
        handler.copy(COPY);
        handler
    }

    fn copy(&self, folder: &str) {
        fs::create_dir_all(self.0.at(folder)).unwrap();
        let to = self.0.at(folder).join("crcr");
        fs::hard_link(&self.0.binary, to).unwrap();
        self.0.shell(&format!("{folder}/crcr-gui"), RECORD);
    }

    fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = self.0.command(program, &[]);
        for (name, folder) in [
            ("XDG_DATA_HOME", "data"),
            ("XDG_DATA_DIRS", "system"),
            ("XDG_CONFIG_DIRS", "xdg"),
            ("XDG_CACHE_HOME", "cache"),
        ] {
            command.env(name, self.0.at(folder));
        }
        // Nothing may reach the folders of whoever runs the tests.
        let folders = command.get_envs();
        let folders = folders.filter(|(name, _)| {
            let name = name.to_string_lossy();
            name == "HOME" || name.starts_with("XDG_")
        });
        let mut count = 0;
        for (name, value) in folders {
            let value = Path::new(value.unwrap());
            assert!(value.starts_with(&self.0.base), "{name:?} {value:?}");
            count += 1;
        }
        assert_eq!(count, 7);
        command
    }

    fn run(&self, command: Command) -> Run {
        self.0.start(command).finish()
    }

    fn switch_in(&self, folder: &str, to: &str, lang: &str) -> Run {
        let mut command = self.command(self.0.at(folder).join("crcr"));
        command.env("CRCR_LANG", lang);
        command.args(["doctor", "--exe-handler", to]);
        self.run(command)
    }

    fn switch(&self, to: &str) {
        let run = self.switch_in(COPY, to, "en");
        assert_eq!(run.code(), 0, "{}", run.err);
    }

    fn open_with(&self, file: &Path) -> Run {
        let mut command = self.command(self.0.at(COPY).join("crcr"));
        command.args(["run", "--from-handler"]).arg(file);
        self.run(command)
    }

    /// As the desktop does it: a real parser reads our `Exec` line.
    fn click(&self, file: &Path) {
        let mut command = self.command("/usr/bin/gio");
        command.arg("launch");
        command.arg(self.0.at("data/applications/crcr-exe.desktop"));
        command.arg(file);
        let run = self.run(command);
        assert_eq!(run.code(), 0, "{}", run.err);
    }

    fn said(&self, who: &str) -> Vec<OsString> {
        let bytes = fs::read(self.0.at(&format!("{who}.args"))).unwrap_or_default();
        let mut parts: Vec<&[u8]> = bytes.split(|byte| *byte == 0).collect();
        parts.pop();
        parts.iter().map(|p| OsStr::from_bytes(p).into()).collect()
    }

    fn gui(&self) -> String {
        format!("{COPY}/crcr-gui")
    }

    /// Clicks and waits until `who` was started with exactly this file, the other one not.
    #[track_caller]
    fn reaches(&self, who: &str, file: &Path) {
        let gui = self.gui();
        let other = if who == "old" { &gui } else { "old" };
        for name in ["old", &gui] {
            let _ = fs::remove_file(self.0.at(&format!("{name}.args")));
        }
        self.click(file);
        until(20, "a started program", || !self.said(who).is_empty());
        assert_eq!(self.said(who), [file.as_os_str()]);
        assert!(self.said(other).is_empty(), "{other}: {file:?}");
    }

    fn program(&self, path: impl AsRef<OsStr>) -> PathBuf {
        let path = self.0.base.join(path.as_ref());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "MZ").unwrap();
        path
    }

    /// Everything of the user but the folder of crcr's own settings.
    fn tree(&self) -> Vec<(PathBuf, u32, Vec<u8>)> {
        let mut left = vec![self.0.at("config"), self.0.at("data")];
        let mut found = vec![];
        while let Some(path) = left.pop() {
            if path == self.0.at("config/crcr") {
                continue;
            }
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                left.extend(fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
            }
            found.push((
                path.clone(),
                meta.mode(),
                fs::read(&path).unwrap_or_default(),
            ));
        }
        found.sort();
        found
    }
}

#[test]
#[ignore]
fn on_and_off() {
    let handler = Handler::new("handler-on-off");
    let before = handler.tree();
    handler.switch("on");
    for file in [
        "config/crcr/handler.toml",
        "data/applications/crcr-exe.desktop",
    ] {
        assert!(handler.0.exists(file), "{file}");
    }
    let kind = "application/x-msdownload";
    for (program, args) in [
        ("/usr/bin/gio", vec!["mime", kind]),
        ("/usr/bin/xdg-mime", vec!["query", "default", kind]),
    ] {
        let mut command = handler.command(program);
        command.args(args);
        let run = handler.run(command);
        assert!(
            run.out.contains("crcr-exe.desktop"),
            "{program}: {}",
            run.out
        );
    }
    handler.switch("off");
    assert_eq!(handler.tree(), before);
}

#[test]
#[ignore]
fn only_the_sandbox_opens_the_window() {
    let handler = Handler::new("handler-names");
    handler.switch("on");
    let names: [&[u8]; 13] = [
        b"a b.exe",
        b"'\".exe",
        b"$(touch x).exe",
        b";.exe",
        b"%f.exe",
        b"%U.exe",
        b"a\nb.exe",
        b"-x.exe",
        b"C:\\x.exe",
        b"\xff.exe",
        b"<b>x<b>.exe",
        b"file:%2e.exe",
        b"$HOME.exe",
    ];
    for name in names {
        let name = OsStr::from_bytes(name);
        let inside = handler.program(Path::new("home/Box").join(name));
        handler.reaches(&handler.gui(), &inside);
        let outside = handler.program(Path::new("home/out").join(name));
        handler.reaches("old", &outside);
    }
    assert!(!handler.0.exists("x"));
}

#[test]
#[ignore]
fn what_touches_a_sandbox_never_reaches_the_earlier_handler() {
    let handler = Handler::new("handler-planted");
    handler.switch("on");
    let outside = handler.program("home/out/b.exe");
    let planted = handler.0.at("home/Box/a.exe");
    symlink(&outside, &planted).unwrap();
    handler.reaches(&handler.gui(), &planted);
    let prefix = handler.program("home/Box/.crcr/prefix/p.exe");
    handler.reaches(&handler.gui(), &prefix);
    handler.0.write("home/Box/.crcr/tags.toml", "broken");
    let program = handler.program("home/Box/c.exe");
    handler.reaches(&handler.gui(), &program);
}

#[test]
#[ignore]
fn what_a_sandbox_may_write_never_reaches_the_earlier_handler() {
    let handler = Handler::new("handler-shared");
    handler.switch("on");
    let shared = handler.program("home/shared/a.exe");
    let outside = handler.program("home/out/b.exe");
    handler.reaches("old", &shared);
    handler
        .0
        .ok(&["allow", "@home/Box", "@home/shared", "--rw"]);
    handler.reaches(&handler.gui(), &shared);
    let planted = handler.0.at("home/shared/link.exe");
    symlink(&outside, &planted).unwrap();
    handler.reaches(&handler.gui(), &planted);
    handler.reaches("old", &outside);
    for bad in ["schema = 2\n", "broken"] {
        handler.0.write("config/crcr/access.toml", bad);
        handler.reaches(&handler.gui(), &outside);
    }
    fs::remove_file(handler.0.at("config/crcr/access.toml")).unwrap();
    handler.reaches("old", &shared);
}

#[test]
#[ignore]
fn without_a_usable_handler_the_window_opens() {
    let handler = Handler::new("handler-none");
    let file = handler.program("home/out/b.exe");
    handler.switch("on");
    // The mark of a loop.
    let mut command = handler.command(handler.0.at(COPY).join("crcr"));
    command.env("CRCR_FROM_HANDLER", "1");
    command.args(["run", "--from-handler"]).arg(&file);
    handler.run(command);
    assert_eq!(handler.said(&handler.gui()), [file.as_os_str()]);
    assert!(handler.said("old").is_empty());
    // The earlier program is gone, then its entry too.
    let program = handler.0.at("old");
    fs::rename(&program, handler.0.at("away")).unwrap();
    handler.reaches(&handler.gui(), &file);
    fs::rename(handler.0.at("away"), &program).unwrap();
    let entry = handler.0.at("system/applications/old.desktop");
    fs::remove_file(entry).unwrap();
    handler.reaches(&handler.gui(), &file);
    handler.0.write("config/crcr/handler.toml", "broken");
    handler.reaches(&handler.gui(), &file);

    fs::remove_file(handler.0.at(&handler.gui())).unwrap();
    let inside = handler.program("home/Box/a.exe");
    let run = handler.open_with(&inside);
    assert_eq!(run.code(), 125, "{}", run.err);
    assert!(handler.said("old").is_empty());
}

#[test]
#[ignore]
fn on_refuses_and_replaces() {
    let handler = Handler::new("handler-copies");
    fs::remove_file(handler.0.at(&handler.gui())).unwrap();
    let before = handler.tree();
    assert_eq!(handler.switch_in(COPY, "on", "en").code(), 3);
    assert_eq!(handler.tree(), before);
    handler.0.shell(&handler.gui(), RECORD);
    handler.switch("on");
    handler.copy("second");
    for (lang, word) in [("en", "another copy"), ("uk", "іншій копії")] {
        let run = handler.switch_in("second", "on", lang);
        assert_eq!(run.code(), 0, "{}", run.err);
        assert!(run.err.contains(word), "{}", run.err);
        handler.switch("on");
    }
}
