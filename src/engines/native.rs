use super::{Installed, Parts};
use crate::error::Result;
use std::ffi::OsString;
use std::path::Path;
/// `file` is the inside path; `first` is false for a program that joins.
pub fn parts(_engine: &Installed, file: &Path, args: &[OsString], _first: bool) -> Result<Parts> {
    let argv = std::iter::once(file.into()).chain(args.iter().cloned());
    Ok(Parts {
        argv: argv.collect(),
        // It may be an X11 program.
        needs_xwayland: true,
        ..Parts::default()
    })
}
