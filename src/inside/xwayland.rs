use std::io;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::process::Child;
/// Creates `/tmp/.X11-unix/X0`. None: no private Xwayland.
pub fn listen() -> io::Result<Option<OwnedFd>> {
    Ok(None)
}
/// Called when the listener is readable. The descriptor becomes readable when the display is ready.
pub fn start(_listener: BorrowedFd<'_>, _args: &[String]) -> io::Result<Option<(Child, OwnedFd)>> {
    Ok(None)
}
/// After a failed start: accepts and closes the waiting clients, or they hang.
pub fn refuse(_listener: BorrowedFd<'_>) -> io::Result<()> {
    Ok(())
}
