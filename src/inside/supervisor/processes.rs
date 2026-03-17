//! What is left running: `/proc` and the reaping loop.
use super::xwayland_state::XEvent;
use super::{Supervisor, failed};
use crate::error::Result;
use crate::launch::protocol::FromSupervisor;
use rustix::io::Errno;
use rustix::process::{WaitOptions, wait};

/// From `/proc/<pid>/stat`.
struct Process {
    pid: u32,
    parent: u32,
    group: u32,
    session: u32,
}

fn processes() -> Result<Vec<Process>> {
    let unreadable = |error| failed("self-check", error);
    let mut all = Vec::new();
    for entry in std::fs::read_dir("/proc").map_err(unreadable)? {
        let file = entry.map_err(unreadable)?.file_name();
        let Some(pid) = file.to_str().and_then(|text| text.parse().ok()) else {
            continue;
        };
        // It may have ended meanwhile.
        let Ok(stat) = std::fs::read(format!("/proc/{pid}/stat")) else {
            continue;
        };
        // The name in brackets can hold anything; the numbers follow the last bracket.
        let rest = stat.rsplit(|&byte| byte == b')').next().unwrap_or_default();
        let rest = String::from_utf8_lossy(rest);
        let mut fields = rest.split_ascii_whitespace().skip(1);
        let mut next = || fields.next().and_then(|text| text.parse().ok());
        if let (Some(parent), Some(group), Some(session)) = (next(), next(), next()) {
            all.push(Process {
                pid,
                parent,
                group,
                session,
            });
        }
    }
    Ok(all)
}

impl Supervisor {
    /// Is anything left that is not a helper? Orphans become children of pid 1, so children tell.
    pub(super) fn busy(&mut self) -> Result<bool> {
        let all = processes()?;
        self.groups
            .retain(|group| all.iter().any(|p| p.group == *group));
        self.helpers
            .retain(|helper| all.iter().any(|p| p.pid == *helper || p.session == *helper));
        let own = std::process::id();
        Ok(all.iter().any(|p| {
            p.parent == own && !self.helpers.contains(&p.pid) && !self.helpers.contains(&p.session)
        }))
    }

    pub(super) fn reap(&mut self) -> Result<()> {
        // Signals merge: empty the descriptor, then wait until nothing is left.
        let mut record = [0u8; 128];
        while rustix::io::read(&self.signals, &mut record[..]).is_ok_and(|length| length > 0) {}
        loop {
            let (pid, status) = match wait(WaitOptions::NOHANG) {
                Ok(Some(ended)) => ended,
                Ok(None) | Err(Errno::CHILD) => break,
                Err(Errno::INTR) => continue,
                Err(error) => return Err(failed("self-check", error)),
            };
            // A ptrace stop is reported too, and ends nothing.
            if !status.exited() && !status.signaled() {
                continue;
            }
            let pid = pid.as_raw_nonzero().get() as u32;
            if let Some((job, helper)) = self.running.remove(&pid) {
                if !helper {
                    self.send(FromSupervisor::Exited {
                        job,
                        code: status.exit_status(),
                        signal: status.terminating_signal(),
                    })?;
                }
            } else if self.server.as_ref().is_some_and(|s| s.0.id() == pid) {
                // Reaped, so it must not be killed any more.
                self.server = None;
                self.xwayland(XEvent::Ended, "ended without a display number")?;
            }
        }
        if !self.idle && !self.busy()? {
            self.idle = true;
            self.send(FromSupervisor::Idle {})?;
        }
        Ok(())
    }
}
