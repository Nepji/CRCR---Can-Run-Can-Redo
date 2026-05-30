//! The line about the double click on Windows files; it only reads.
use super::{Check, State, text};
use crate::cli::handler;
use crate::error::Warning;
use crate::names::encode_path;

pub fn handler() -> Check {
    match handler::places() {
        Some(places) => line(handler::state(&places)),
        None => Check::untested("handler", "no home folder"),
    }
}

pub(super) fn line(found: handler::State) -> Check {
    use handler::State as Found;
    let (state, code, args) = match found {
        Found::Off => (State::Ok, "handler_is_off", None),
        Found::On => (State::Ok, "handler_is_on", None),
        Found::NotFirst(kind) => {
            let arg = ("type", kind.to_string());
            (State::Warning, "handler_not_first", Some(arg))
        }
        Found::Gone(path) => {
            let arg = ("path", encode_path(&path));
            (State::Warning, "handler_dead", Some(arg))
        }
        Found::NoGui(path) => {
            let arg = ("path", encode_path(&path));
            (State::Warning, "handler_no_gui", Some(arg))
        }
    };
    let mut check = Check::new("handler", state);
    check.lost.push(match args {
        Some(arg) => Warning {
            code,
            args: vec![arg],
        },
        None => text(code),
    });
    check
}
