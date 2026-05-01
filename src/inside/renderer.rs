//! Is a picture drawn by the processor although there is a card? (ADR 2.6) Only a message, never a gate.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

/// Everything read here is made by programs that may be hostile, and pid 1 has one thread.
const TIME: Duration = Duration::from_millis(500);
/// Mesa names the threads of its software renderer so, for OpenGL and Vulkan. A loaded library
/// would say less: many programs load Mesa and never draw with it.
const THREAD: &[u8] = b"llvmpipe-";

/// The reason for `gpu_software`, or None. Called 5 s and 15 s after a start.
pub fn software() -> Option<String> {
    // Outside a sandbox, as in the supervisor's tests, these folders show the whole computer.
    if std::process::id() != 1 {
        return None;
    }
    software_in(Path::new("/proc"), Path::new("/sys/dev/char"))
}

/// `cards` holds the link to the one card shown; without it the launch has already told.
fn software_in(proc: &Path, cards: &Path) -> Option<String> {
    let until = Instant::now() + TIME;
    let late = || Instant::now() >= until;
    fs::read_dir(cards).ok()?.next()?.ok()?;
    for process in fs::read_dir(proc).ok()?.flatten() {
        let name = process.file_name();
        if !name.as_encoded_bytes().iter().all(u8::is_ascii_digit) {
            continue;
        }
        let path = process.path();
        // The helper is not the program.
        if fs::read(path.join("comm")).is_ok_and(|name| name == b"Xwayland\n") {
            continue;
        }
        for thread in fs::read_dir(path.join("task"))
            .into_iter()
            .flatten()
            .flatten()
        {
            if late() {
                return None;
            }
            if fs::read(thread.path().join("comm")).is_ok_and(|name| name.starts_with(THREAD)) {
                return Some("the program does not use the graphics card".into());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests;
