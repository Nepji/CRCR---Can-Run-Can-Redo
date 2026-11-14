//! `crcr open` (ADR 2.8): a private copy of one file, shown by the default viewer without network.
use crate::cli::out::Out;
use crate::cli::run;
use crate::error::Result;
use crate::launch::copies;
use crate::launch::plan::{self, Request};
use crate::policy::forbidden::{typed, unresolved};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
mod viewer;

/// `show`: `--plan`.
pub fn run(file: &Path, show: bool, out: &mut Out) -> Result<u8> {
    let path = typed(file);
    let file = std::fs::canonicalize(&path).map_err(|error| unresolved(&path, error))?;
    // Before anything is written.
    let args = viewer::choose(&file)?;
    if show {
        plan::make(request(file, args))?.show(out);
        return Ok(0);
    }
    copies::sweep();
    let done = start(&file, args, out);
    if done.is_err() {
        // For a failure before the keeper had the lock.
        copies::sweep();
    }
    done
}

fn start(file: &Path, args: Vec<OsString>, out: &mut Out) -> Result<u8> {
    let copy = copies::make(file)?;
    let plan = plan::make(request(copy.file, args))?;
    run::start(plan, copy.runtime, copy.lock, out)
}

fn request(file: PathBuf, args: Vec<OsString>) -> Request {
    Request {
        file,
        on_c: None,
        args,
        engine: None,
        once: false,
        viewer: true,
        expect: None,
    }
}
