//! The private Xwayland: its states as a pure function, and the supervisor's side of them.
use super::Supervisor;
use crate::error::Result;
use crate::inside::xwayland;
use crate::launch::protocol::Notice;
use rustix::io::Errno;
use std::os::fd::AsFd;
use std::time::{Duration, Instant};

pub(super) const XWAYLAND_TIME: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) enum XState {
    /// Waiting for a client.
    #[default]
    Listening,
    /// Until when the display number must be there.
    Starting(Instant),
    Running,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum XEvent {
    /// There is no Xwayland to start.
    Unavailable,
    Spawned,
    Number,
    Failed,
    Ended,
    Tick,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum XAction {
    Nothing,
    /// Refuse the waiting clients.
    Refuse,
    /// Refuse them and close the listener.
    Close,
}

#[derive(Default)]
pub(super) struct XStatus {
    pub(super) state: XState,
    failures: u8,
}

impl XStatus {
    pub(super) fn step(&mut self, event: XEvent, now: Instant) -> XAction {
        use {XEvent as E, XState as S};
        let failed = match (self.state, event) {
            (S::Listening, E::Failed) | (S::Starting(_), E::Failed | E::Ended) => true,
            (S::Starting(until), E::Tick) => now >= until,
            _ => false,
        };
        if failed {
            self.failures += 1;
            if self.failures >= 3 {
                self.state = S::Off;
                return XAction::Close;
            }
            self.state = S::Listening;
            return XAction::Refuse;
        }
        match (self.state, event) {
            (S::Listening, E::Unavailable) => self.state = S::Off,
            (S::Listening, E::Spawned) => self.state = S::Starting(now + XWAYLAND_TIME),
            (S::Starting(_), E::Number) => {
                self.state = S::Running;
                self.failures = 0;
            }
            (S::Running, E::Ended) => self.state = S::Listening,
            _ => {}
        }
        XAction::Nothing
    }
}

impl Supervisor {
    pub(super) fn listen(&mut self) -> Result<()> {
        if std::mem::replace(&mut self.listened, true) {
            return Ok(());
        }
        match xwayland::listen() {
            Ok(listener) => self.listener = listener,
            Err(error) => self.notice(Notice::XwaylandFailed, &error.to_string())?,
        }
        Ok(())
    }

    pub(super) fn connect(&mut self) -> Result<()> {
        let Some(listener) = &self.listener else {
            return Ok(());
        };
        let (event, reason) = match xwayland::start(listener.as_fd(), &self.server_args) {
            Ok(Some(server)) => {
                self.helpers.insert(server.0.id());
                self.server = Some(server);
                (XEvent::Spawned, String::new())
            }
            Ok(None) => (XEvent::Unavailable, String::new()),
            Err(error) => (XEvent::Failed, error.to_string()),
        };
        self.xwayland(event, &reason)
    }

    pub(super) fn number(&mut self) -> Result<()> {
        let Some((_, number)) = &self.server else {
            return Ok(());
        };
        let mut text = [0u8; 32];
        match rustix::io::read(number, &mut text[..]) {
            Ok(length) if text[..length].iter().any(u8::is_ascii_digit) => {
                self.xwayland(XEvent::Number, "")
            }
            Ok(0) => self.xwayland(XEvent::Failed, "ended without a display number"),
            Ok(_) | Err(Errno::INTR | Errno::AGAIN) => Ok(()),
            Err(error) => self.xwayland(XEvent::Failed, &error.to_string()),
        }
    }

    pub(super) fn xwayland(&mut self, event: XEvent, reason: &str) -> Result<()> {
        let action = self.x.step(event, Instant::now());
        if action != XAction::Nothing {
            if let Some((mut child, _)) = self.server.take() {
                let _ = child.kill();
            }
            self.notice(Notice::XwaylandFailed, reason)?;
            if let Some(listener) = &self.listener {
                let _ = xwayland::refuse(listener.as_fd());
            }
            if action == XAction::Close {
                self.listener = None;
            }
        }
        Ok(())
    }
}
