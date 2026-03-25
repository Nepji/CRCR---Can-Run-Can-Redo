//! Every test works and deletes only below its own `target/take-out-tests/<name>-<pid>/`.

use super::*;
use crate::error::Kind;
use crate::names;
use crate::texts::{self, Lang};
use std::cell::RefCell;
use std::fs::{self, File, Permissions};
use std::io::{self, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::sync::mpsc;
use std::time::Duration;

mod checks;
mod copying;

const SECRET: &str = "the secret\n";

struct Tmp(PathBuf);

impl Tmp {
    fn new(test: &str) -> Tmp {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/take-out-tests");
        let tmp = Tmp(base.join(format!("{test}-{}", std::process::id())));
        tmp.delete();
        for folder in ["box", "dest", "outside"] {
            fs::create_dir_all(tmp.at(folder)).unwrap();
        }
        fs::write(tmp.at("outside/secret"), SECRET).unwrap();
        tmp
    }

    fn at(&self, path: impl AsRef<Path>) -> PathBuf {
        self.0.join(path)
    }

    fn file(&self, path: &str, text: &str) {
        let path = self.at("box").join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn items(&self, files: &[PathBuf]) -> Result<Vec<Item>> {
        let shown: Vec<_> = files.iter().map(|f| self.at("box").join(f)).collect();
        let folder = Rc::new(OwnedFd::from(File::open(self.at("box")).unwrap()));
        let names = names(files, &shown)?;
        Ok(files
            .iter()
            .zip(shown)
            .zip(names)
            .map(|((path, file), name)| Item {
                folder: folder.clone(),
                path: path.clone(),
                file,
                name,
            })
            .collect())
    }

    /// What `run` does after the policy calls; returns the result and what was printed.
    fn take_with(&self, files: &[&str], json: bool, step: impl FnMut(u8)) -> Taken {
        let files: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
        let (out, err) = (Kept::default(), Kept::default());
        let mut printer = Out::new(json, Lang::En, Box::new(out.clone()), Box::new(err.clone()));
        let to = self.at("dest");
        let done = self.items(&files).and_then(|items| {
            let dest = || Ok((to.clone(), open_dest(&to)?));
            transfer(&items, dest, step, &mut printer)
        });
        Taken {
            done,
            out: out.text(),
            err: err.text(),
        }
    }

    fn take(&self, files: &[&str]) -> Result<u8> {
        self.take_with(files, false, |_| {}).done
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
        fs::read_to_string(self.at("dest").join(name)).unwrap()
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
        for entry in fs::read_dir(self.at("dest")).unwrap() {
            let path = entry.unwrap().path();
            if fs::symlink_metadata(&path).unwrap().is_file() {
                let text = fs::read(&path).unwrap_or_default();
                let secret = SECRET.as_bytes();
                assert!(!text.windows(secret.len()).any(|w| w == secret));
            }
        }
        self.delete();
    }
}

struct Taken {
    done: Result<u8>,
    out: String,
    err: String,
}

#[derive(Clone, Default)]
struct Kept(Rc<RefCell<Vec<u8>>>);

impl Write for Kept {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Kept {
    fn text(&self) -> String {
        String::from_utf8(self.0.borrow().clone()).unwrap()
    }
}

fn arg<'a>(error: &'a Error, name: &str) -> &'a str {
    let found = error.args.iter().find(|(n, _)| *n == name);
    found.map_or("", |(_, value)| value)
}

#[track_caller]
fn refused(done: Result<u8>, reason: &str) -> Error {
    let error = done.unwrap_err();
    assert_eq!(
        (error.code, error.kind, arg(&error, "reason")),
        ("out_refused", Kind::Refused, reason)
    );
    assert_eq!(error.detail, None);
    error
}

/// Fails instead of hanging.
fn quickly<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || send.send(work()));
    receive
        .recv_timeout(Duration::from_secs(1))
        .expect("it hung")
}

fn chmod(path: PathBuf, mode: u32) {
    fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
}
