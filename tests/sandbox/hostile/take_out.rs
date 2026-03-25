//! `crcr take-out` as a finished binary, with an injected home. Each test works only in its own folder.

use std::fs;
use std::io::Read;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

mod places;
mod running;

const SECRET: &str = "the secret\n";

struct Tmp(PathBuf);

struct Run {
    exit: i32,
    out: String,
    err: String,
}

impl Tmp {
    fn new(test: &str) -> Tmp {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/take-out-tests");
        let tmp = Tmp(base.join(format!("bin-{test}-{}", std::process::id())));
        tmp.delete();
        for folder in ["home/Docs", "outside", "run"] {
            fs::create_dir_all(tmp.at(folder)).unwrap();
        }
        tmp.sandbox("home/Box");
        fs::write(tmp.at("outside/secret"), SECRET).unwrap();
        tmp
    }

    fn at(&self, path: impl AsRef<Path>) -> PathBuf {
        self.0.join(path)
    }

    /// The made-up identities are lost entries: `take-out` does not compare them.
    fn sandbox(&self, path: &str) {
        let store = self.at(path).join(".crcr");
        fs::create_dir_all(&store).unwrap();
        fs::create_dir(self.at(path).join("Old")).unwrap();
        chmod(&store, 0o700);
        let entry = |id: &str, path: &str, n: u32| {
            format!(
                "[[entry]]\nid = \"{id}\"\npath = \"{path}\"\nino = \"{n}\"\n\
                 btime = \"{n}.000000000\"\nfsid = \"\"\ntags = []\n"
            )
        };
        let tags = format!(
            "schema = 1\n{}{}",
            entry("5b0c6f0e9d3a4c718e2f6a1b0c9d8e7f", ".", 1),
            entry("c41d9a7be0524f6f8a3b5c6d7e8f9012", "Old", 2)
        );
        fs::write(store.join("tags.toml"), tags).unwrap();
        chmod(&store.join("tags.toml"), 0o600);
    }

    fn file(&self, path: &str, text: &str) {
        let path = self.at(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn command(&self, program: &str, cwd: &str) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("HOME", self.at("home"))
            .env("PATH", "/usr/bin")
            .env("CRCR_LANG", "en")
            .current_dir(self.at(cwd));
        command
    }

    /// Arguments that start with `@` are paths below the test folder.
    fn args(&self, args: &[&str]) -> Vec<String> {
        let path = |arg: &str| match arg.strip_prefix('@') {
            Some(below) => self.at(below).to_str().unwrap().to_owned(),
            None => arg.to_owned(),
        };
        args.iter().map(|arg| path(arg)).collect()
    }

    fn run_in(&self, cwd: &str, args: &[&str]) -> Run {
        let mut command = self.command(env!("CARGO_BIN_EXE_crcr"), cwd);
        command.arg("take-out").args(self.args(args));
        finish(command)
    }

    fn run(&self, args: &[&str]) -> Run {
        self.run_in("home", args)
    }

    #[track_caller]
    fn copies(&self, args: &[&str]) -> Run {
        let run = self.run(args);
        assert_eq!(run.exit, 0, "{args:?}: {}", run.err);
        run
    }

    /// Exit 3 or 5, one `refused` object with this code and reason, and nothing in `Docs`.
    #[track_caller]
    fn refuses(&self, args: &[&str], exit: i32, code: &str, words: &str) {
        let before = self.listed("home/Docs");
        let mut json = vec!["--json"];
        json.extend(args);
        let run = self.run(&json);
        assert_eq!(run.exit, exit, "{args:?}: {}{}", run.out, run.err);
        assert_eq!(run.out.lines().count(), 1, "{args:?}: {}", run.out);
        let start = format!("\"code\":\"{code}\"");
        assert!(run.out.contains(&start), "{args:?}: {}", run.out);
        assert!(run.out.contains(words), "{args:?}: {}", run.out);
        assert_eq!(self.listed("home/Docs"), before, "{args:?}");
    }

    fn listed(&self, folder: &str) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(self.at(folder))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn got(&self, name: &str) -> String {
        fs::read_to_string(self.at("home/Docs").join(name)).unwrap()
    }

    fn clear(&self) {
        for name in self.listed("home/Docs") {
            fs::remove_file(self.at("home/Docs").join(name)).unwrap();
        }
    }

    fn delete(&self) {
        if self.0.exists() {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    /// The last line of every test: the secret stayed where it was.
    fn done(self) {
        assert_eq!(
            fs::read_to_string(self.at("outside/secret")).unwrap(),
            SECRET
        );
        assert_eq!(self.listed("outside"), ["secret"]);
        for name in self.listed("home/Docs") {
            let text = fs::read(self.at("home/Docs").join(name)).unwrap_or_default();
            let secret = SECRET.as_bytes();
            assert!(!text.windows(secret.len()).any(|w| w == secret));
        }
        self.delete();
    }
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Kills the child after 10 s; the outputs are small, so no pipe fills up.
fn finish(mut command: Command) -> Run {
    let child: &mut Child = &mut command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > Duration::from_secs(10) {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("it hung");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let (mut out, mut err) = (String::new(), String::new());
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    Run {
        exit: status.code().unwrap_or(-1),
        out,
        err,
    }
}

#[test]
#[ignore]
fn plain_copy() {
    let tmp = Tmp::new("plain");
    for name in ["a.txt", "b.txt", "-rf", "-x"] {
        tmp.file(&format!("home/Box/{name}"), name);
    }
    let run = tmp.copies(&["@home/Box/a.txt", "@home/Box/b.txt", "--to", "@home/Docs"]);
    let said = format!(
        "Copied to '{}': 2. These files are still untrusted.\n",
        tmp.at("home/Docs").display()
    );
    assert_eq!(run.out, said);
    assert_eq!(run.err, "");
    tmp.clear();

    let args = [
        "--json",
        "@home/Box/a.txt",
        "@home/Box/b.txt",
        "--to",
        "@home/Docs",
    ];
    let run = tmp.copies(&args);
    let docs = tmp.at("home/Docs");
    let docs = docs.to_str().unwrap();
    assert_eq!(
        run.out,
        format!(
            "{{\"command\":\"take-out\",\"data\":{{\"copied\":[\"{docs}/a.txt\",\"{docs}/b.txt\"]}},\
             \"type\":\"result\",\"v\":1}}\n"
        )
    );
    tmp.clear();

    let run = tmp.run_in("home/Box/Old", &["../a.txt", "--to", "../../Docs"]);
    assert_eq!(run.exit, 0, "{}", run.err);
    let run = tmp.run_in("home/Box", &["--to", "../Docs", "--", "-rf"]);
    assert_eq!(run.exit, 0, "{}", run.err);
    let run = tmp.run_in("home/Box", &["./-x", "--to", "../Docs"]);
    assert_eq!(run.exit, 0, "{}", run.err);
    assert_eq!(tmp.listed("home/Docs"), ["-rf", "-x", "a.txt"]);
    tmp.done();
}

#[test]
#[ignore]
fn links_and_finding_the_sandbox() {
    let tmp = Tmp::new("links");
    tmp.file("home/Box/sub/file", "inside");
    tmp.sandbox("home/Second");
    tmp.file("home/Second/secret", SECRET);
    symlink(tmp.at("home/Box"), tmp.at("home/short")).unwrap();
    symlink(tmp.at("home/Box/sub"), tmp.at("home/deep")).unwrap();
    for file in ["@home/short/sub/file", "@home/deep/file"] {
        tmp.copies(&[file, "--to", "@home/Docs"]);
        assert_eq!(tmp.got("file"), "inside");
        tmp.clear();
    }
    let to = "@home/Docs";
    for (target, file) in [
        ("outside", "secret"),
        ("home/Box/sub", "file"),
        ("home/Second", "secret"),
    ] {
        symlink(tmp.at(target), tmp.at("home/Box/link")).unwrap();
        let file = format!("@home/Box/link/{file}");
        tmp.refuses(
            &[&file, "--to", to],
            3,
            "out_refused",
            "a link is on the way",
        );
        fs::remove_file(tmp.at("home/Box/link")).unwrap();
    }
    tmp.file("home/loose", "x");
    tmp.refuses(&["@home/loose", "--to", to], 3, "not_in_sandbox", "");
    let own = "crcr keeps its own data there";
    tmp.refuses(
        &["@home/Box/.crcr/tags.toml", "--to", to],
        3,
        "out_refused",
        own,
    );
    let up = "leads out of the folder";
    tmp.refuses(&["@home/Box/../loose", "--to", to], 3, "out_refused", up);
    tmp.done();
}

#[test]
#[ignore]
fn blocked_sandboxes() {
    let tmp = Tmp::new("blocked");
    tmp.file("home/Box/a", "a");
    // Lost entries block launches, not this.
    tmp.copies(&["@home/Box/a", "--to", "@home/Docs"]);
    tmp.clear();
    let tags = tmp.at("home/Box/.crcr/tags.toml");
    fs::write(&tags, "schema = ").unwrap();
    let args = ["@home/Box/a", "--to", "@home/Docs"];
    tmp.refuses(&args, 3, "tags_invalid", "");
    fs::remove_file(&tags).unwrap();
    tmp.refuses(&args, 3, "tags_missing", "");
    tmp.done();
}

#[test]
#[ignore]
fn more_files_than_the_soft_limit() {
    let tmp = Tmp::new("many");
    let files: Vec<String> = (0..40).map(|n| format!("home/Box/f{n}")).collect();
    for file in &files {
        tmp.file(file, "x");
    }
    let mut command = tmp.command("/usr/bin/sh", "home");
    command.args(["-c", "ulimit -S -n 20; exec \"$0\" take-out \"$@\""]);
    command.arg(env!("CARGO_BIN_EXE_crcr"));
    command.args(files.iter().map(|file| tmp.at(file)));
    command.arg("--to").arg(tmp.at("home/Docs"));
    let run = finish(command);
    assert_eq!(run.exit, 0, "{}", run.err);
    assert_eq!(tmp.listed("home/Docs").len(), 40);
    tmp.done();
}
