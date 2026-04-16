//! Every command runs as a child of the real binary with a home, config and runtime folder below
//! `target/cli-tests/<name>-<pid>/`.

use crate::policy::forbidden::tests::{Tmp, chmod};
use crate::store::lock::{self, Hold, Lock};
use crate::store::tags::{Entry, Tags};
use serde_json::Value;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

mod add;
mod define;

pub(in crate::cli) type Arg<'a> = &'a dyn AsRef<OsStr>;
/// Path to mode, inode and content (a link's target).
pub(in crate::cli) type Seen = BTreeMap<PathBuf, (u32, u64, Vec<u8>)>;

pub(in crate::cli) struct Cli {
    pub tmp: Tmp,
}

pub(in crate::cli) struct Ran {
    pub code: i32,
    pub out: String,
    pub err: String,
}

fn binary() -> PathBuf {
    let own = std::env::current_exe().unwrap();
    let mut found = own.ancestors().map(|folder| folder.join("crcr"));
    found.find(|path| path.is_file()).expect("run `cargo test`")
}

impl Cli {
    pub fn new(name: &str) -> Cli {
        let tmp = Tmp::new("cli-tests", name);
        tmp.folder("home/Music");
        chmod(&tmp.folder("run"), 0o700);
        Cli { tmp }
    }

    pub fn command(&self, args: &[Arg]) -> Command {
        let mut command = Command::new(binary());
        command
            .env_clear()
            .env("HOME", self.tmp.at("home"))
            .env("XDG_CONFIG_HOME", self.tmp.at("config"))
            .env("XDG_RUNTIME_DIR", self.tmp.at("run"))
            .env("PATH", "/usr/bin")
            .env("CRCR_LANG", "en")
            .current_dir(self.tmp.at("home"))
            .stdin(Stdio::null())
            .args(args);
        command
    }

    pub fn run(&self, args: &[Arg]) -> Ran {
        finish(self.command(args))
    }

    /// Exit 0.
    pub fn ok(&self, args: &[Arg]) -> Ran {
        let ran = self.run(args);
        assert_eq!(ran.code, 0, "{}{}", ran.out, ran.err);
        ran
    }

    pub fn json(&self, args: &[Arg]) -> (i32, Vec<Value>) {
        // Before a `--`, which would make it a name.
        let mut args = args.to_vec();
        args.insert(1, &"--json");
        let ran = finish(self.command(&args));
        assert_eq!(ran.err, "");
        let lines = ran.out.lines().map(|l| serde_json::from_str(l).unwrap());
        (ran.code, lines.collect())
    }

    /// Exit 3 with this code, and no file changed; returns the `args`.
    pub fn refused(&self, args: &[Arg], code: &str) -> Value {
        let before = self.seen();
        let (exit, lines) = self.json(args);
        let last = lines.last().unwrap();
        assert_eq!((last["code"].as_str(), exit), (Some(code), 3), "{last}");
        assert!(before == self.seen(), "a refusal changed something: {code}");
        last["args"].clone()
    }

    /// Exit 0 and no file changed.
    pub fn idle(&self, args: &[Arg]) -> Ran {
        let before = self.seen();
        let ran = self.ok(args);
        assert!(before == self.seen(), "a repeat changed something");
        ran
    }

    /// `home/<name>` with these folders in it, none of them listed.
    pub fn sandbox(&self, name: &str, folders: &[&str]) -> PathBuf {
        let root = self.tmp.at("home").join(name);
        fs::create_dir_all(root.parent().unwrap()).unwrap();
        self.ok(&[&"init", &root]);
        for folder in folders {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        root
    }

    pub fn access(&self) -> Vec<toml::Table> {
        let Ok(text) = fs::read_to_string(self.tmp.at("config/crcr/access.toml")) else {
            return vec![];
        };
        let table: toml::Table = toml::from_str(&text).unwrap();
        let grants = table.get("grant").and_then(|grants| grants.as_array());
        let grants = grants.into_iter().flatten();
        grants.map(|g| g.as_table().unwrap().clone()).collect()
    }

    /// Home and config folder.
    pub fn seen(&self) -> Seen {
        let mut seen = Seen::new();
        look(&self.tmp.at("home"), &mut seen);
        look(&self.tmp.at("config"), &mut seen);
        seen
    }

    fn runtime(&self, root: &Path) -> fs::File {
        let meta = fs::metadata(root).unwrap();
        let name = format!("run/crcr/{:x}-{:x}", meta.dev(), meta.ino());
        fs::File::open(self.tmp.at(name)).unwrap()
    }

    /// Holds `running` as a keeper does.
    pub fn play(&self, root: &Path) -> Lock {
        lock::running(self.runtime(root).as_fd(), Hold::Shared)
            .unwrap()
            .unwrap()
    }

    /// Runs `change` while the command waits for the root's `lock`: after its first look at the
    /// sandbox. Returns the exit code and the last line.
    pub fn meanwhile(&self, root: &Path, args: &[Arg], change: impl FnOnce()) -> (i32, Value) {
        let held = lock::lock(self.runtime(root).as_fd()).unwrap();
        let mut command = self.command(args);
        command.arg("--json").stdout(Stdio::piped());
        let child = command.spawn().unwrap();
        let open = format!("/proc/{}/fd", child.id());
        let waits = || {
            let files = fs::read_dir(&open).into_iter().flatten().flatten();
            let mut files = files.filter_map(|file| fs::read_link(file.path()).ok());
            files.any(|file| file.ends_with("lock"))
        };
        let start = Instant::now();
        while !waits() {
            assert!(start.elapsed() < Duration::from_secs(10), "never waits");
            std::thread::sleep(Duration::from_millis(5));
        }
        change();
        drop(held);
        let done = child.wait_with_output().unwrap();
        let text = String::from_utf8(done.stdout).unwrap();
        let last = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        (done.status.code().unwrap(), last)
    }
}

fn finish(mut command: Command) -> Ran {
    let done = command.output().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    let (out, err) = (text(done.stdout), text(done.stderr));
    let raw = |c: char| c != '\n' && crate::names::is_unsafe(c);
    assert!(!out.contains(raw) && !err.contains(raw), "{out:?} {err:?}");
    Ran {
        code: done.status.code().unwrap(),
        out,
        err,
    }
}

fn look(path: &Path, seen: &mut Seen) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    let mut content = Vec::new();
    if meta.is_symlink() {
        let to = fs::read_link(path).unwrap();
        content = to.into_os_string().into_encoded_bytes();
    } else if meta.is_dir() {
        for entry in fs::read_dir(path).into_iter().flatten() {
            look(&entry.unwrap().path(), seen);
        }
    } else if path.file_name() != Some(OsStr::new(".lock")) {
        content = fs::read(path).unwrap();
    }
    seen.insert(path.into(), (meta.mode(), meta.ino(), content));
}

pub(in crate::cli) fn tags(root: &Path) -> Tags {
    toml::from_str(&fs::read_to_string(root.join(".crcr/tags.toml")).unwrap()).unwrap()
}

/// Puts a changed `tags.toml` in place without any check.
pub(in crate::cli) fn plant(root: &Path, change: impl FnOnce(&mut Tags)) {
    let mut tags = tags(root);
    change(&mut tags);
    let text = toml::to_string(&tags).unwrap();
    fs::write(root.join(".crcr/tags.toml"), text).unwrap();
}

pub(in crate::cli) fn entry(root: &Path, path: &str) -> Option<Entry> {
    tags(root).entries.into_iter().find(|e| e.path == path)
}

/// The tags of a listed folder.
pub(in crate::cli) fn names(root: &Path, path: &str) -> Vec<String> {
    entry(root, path).expect(path).tags
}

/// The codes of the warnings.
pub(in crate::cli) fn warned(lines: &[Value]) -> Vec<&str> {
    let warnings = lines.iter().filter(|line| line["type"] == "warning");
    warnings.map(|l| l["code"].as_str().unwrap()).collect()
}

#[test]
fn the_frame_uses_no_folder_of_the_caller() {
    let cli = Cli::new("frame");
    let command = cli.command(&[]);
    let mut names = Vec::new();
    for (name, value) in command.get_envs() {
        names.push(name.to_str().unwrap());
        if name != "PATH" && name != "CRCR_LANG" {
            assert!(Path::new(value.unwrap()).starts_with(cli.tmp.at("")));
        }
    }
    let all = "CRCR_LANG HOME PATH XDG_CONFIG_HOME XDG_RUNTIME_DIR";
    assert_eq!(names.join(" "), all);
    assert!(format!("{command:?}").contains("env -i"));
}

/// Pid 1 of a killed keeper's sandbox still writes for some moments.
#[test]
fn a_change_waits_for_a_recorded_process() {
    let cli = Cli::new("record");
    let done = |args: &[Arg]| cli.command(args).output().unwrap();
    assert!(done(&[&"init", &"Box"]).status.success());
    let root = cli.tmp.at("home/Box").metadata().unwrap();
    let unit = format!("run/crcr/{:x}-{:x}/unit", root.dev(), root.ino());
    let unit = cli.tmp.folder(&unit);
    fs::create_dir(cli.tmp.at("home/Box/new")).unwrap();
    let mut alive = Command::new("/bin/sleep").arg("60").spawn().unwrap();
    let stat = fs::read_to_string(format!("/proc/{}/stat", alive.id())).unwrap();
    let start = stat.rsplit(')').next().unwrap().split_whitespace().nth(19);
    let record = format!("{} {}\n", alive.id(), start.unwrap());
    fs::write(unit.join("pid1"), record).unwrap();
    let tag: [Arg; 3] = [&"tag", &"Box/new", &"no-net"];
    let early = done(&tag);
    alive.kill().unwrap();
    alive.wait().unwrap();
    let late = done(&tag);
    assert_eq!(
        (early.status.code(), late.status.code()),
        (Some(3), Some(0))
    );
}
