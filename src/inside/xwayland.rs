//! The private Xwayland: its listener, its start and the clients of a failed one. Arguments are from outside.
use rustix::fs::{OFlags, fcntl_setfl};
use std::fs::{self, Permissions};
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};

const SERVER: &str = "/usr/bin/Xwayland";
const FOLDER: &str = "/tmp/.X11-unix";

/// Creates `/tmp/.X11-unix/X0`.
pub fn listen() -> io::Result<OwnedFd> {
    listen_in(Path::new(FOLDER))
}

/// An existing folder is an error: it is not ours.
fn listen_in(folder: &Path) -> io::Result<OwnedFd> {
    fs::create_dir(folder)?;
    fs::set_permissions(folder, Permissions::from_mode(0o1777))?;
    Ok(UnixListener::bind(folder.join("X0"))?.into())
}

/// Called when the listener is readable. The descriptor becomes readable when the display is ready.
pub fn start(listener: BorrowedFd<'_>, args: &[String]) -> io::Result<(Child, OwnedFd)> {
    start_of(Path::new(SERVER), listener, args)
}

fn start_of(
    program: &Path,
    listener: BorrowedFd<'_>,
    args: &[String],
) -> io::Result<(Child, OwnedFd)> {
    let (number, ready) = io::pipe()?;
    // A program can take the number out of the pipe between our poll and our read.
    fcntl_setfl(&number, OFlags::NONBLOCK)?;
    let ready = OwnedFd::from(ready);
    let mut command = Command::new(program);
    command
        .arg(":0")
        .args(["-listenfd", &listener.as_raw_fd().to_string()])
        .args(["-displayfd", &ready.as_raw_fd().to_string()])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let keep = [listener, std::os::fd::AsFd::as_fd(&ready)];
    let child = crate::sys::spawn(&mut command, &keep)?;
    Ok((child, number.into()))
}

/// After a failed start. The waiting clients are closed with the old listener, or they hang. Never accepts:
/// an Xwayland shares the listener's flags with us, so it could make that wait for ever.
pub fn listen_again(old: OwnedFd) -> io::Result<OwnedFd> {
    again_in(Path::new(FOLDER), old)
}

fn again_in(folder: &Path, old: OwnedFd) -> io::Result<OwnedFd> {
    drop(old);
    let socket = folder.join("X0");
    fs::remove_file(&socket)?;
    Ok(UnixListener::bind(socket)?.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::io::Errno;
    use std::io::Read;
    use std::os::fd::AsFd;
    use std::os::unix::net::UnixStream;

    /// Never the real `/tmp/.X11-unix`; short, as an address has room for 108 bytes.
    #[test]
    fn a_listener_of_its_own() {
        let folder = std::env::temp_dir().join(format!("crcr-x11-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let listener = listen_in(&folder).unwrap();
        let mode = fs::metadata(&folder).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o1777);
        let again = listen_in(&folder).unwrap_err();
        assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);

        let missing = start_of(&folder.join("none"), listener.as_fd(), &[]).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);

        let mut clients = [(); 3].map(|_| UnixStream::connect(folder.join("X0")).unwrap());
        let listener = again_in(&folder, listener).unwrap();
        for client in &mut clients {
            client.set_nonblocking(true).unwrap();
            // The kernel resets a client that nobody has accepted.
            let error = client.read(&mut [0; 1]).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
        }
        UnixStream::connect(folder.join("X0")).unwrap();

        // Its reader never waits, also while the other end is open.
        let program = folder.join("server");
        fs::write(&program, "#!/bin/sh\nexec sleep 20\n").unwrap();
        fs::set_permissions(&program, Permissions::from_mode(0o700)).unwrap();
        let (mut child, number) = start_of(&program, listener.as_fd(), &[]).unwrap();
        assert_eq!(rustix::io::read(&number, &mut [0; 1]), Err(Errno::AGAIN));
        child.kill().unwrap();
        child.wait().unwrap();
        fs::remove_dir_all(&folder).unwrap();
    }
}
