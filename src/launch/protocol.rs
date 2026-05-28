use crate::error::{Error, Kind, Result};
use crate::store::identity::Identity;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::{Errno, retry_on_intr};
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags, recvmsg, sendmsg,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{IoSlice, IoSliceMut};
use std::mem::MaybeUninit;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::time::{Duration, Instant};
pub const MAX_PACKET: usize = 65_536; // flag byte included
pub const MAX_MESSAGE: usize = 4 << 20;
pub const MAX_FDS: usize = 200; // in one packet
pub const MAX_HOSTILE: usize = 16_384; // one message from the supervisor after the first `start`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope<T> {
    pub v: u32,
    pub msg: T,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tools {
    #[serde(deserialize_with = "Option::deserialize")]
    pub nft: Option<String>,
    pub bwrap: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ToStage {
    Setup {
        #[serde(deserialize_with = "Option::deserialize")]
        nft: Option<String>,
        tools: Tools,
        args: Vec<String>,
    },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FromStage {
    StageReady {},
    StageFailed {
        part: StagePart,
        errno: i32,
        stderr: String,
    },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StagePart {
    Nft,
    Exec,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ToSupervisor {
    Check {
        pins: Vec<String>,
        masks: Vec<String>,
    }, // absolute inside paths, in the order of the walk
    Start {
        job: u32,
        argv: Vec<String>,
        env: Vec<(String, String)>,
        cwd: String,
        helper: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        xwayland: Option<Vec<String>>,
    }, // null: no DISPLAY; else the further arguments of 2.6
    Signal {
        job: u32,
        signal: i32,
    },
    Stop {
        grace_ms: u32,
        argv: Vec<String>,
    }, // argv empty: the engine has no clean stop
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FromSupervisor {
    Ready {
        checks: Checks,
    },
    Started {
        job: u32,
    },
    StartFailed {
        job: u32,
        errno: i32,
    },
    Exited {
        job: u32,
        #[serde(deserialize_with = "Option::deserialize")]
        code: Option<i32>,
        #[serde(deserialize_with = "Option::deserialize")]
        signal: Option<i32>,
    }, // exactly one of both
    Notice {
        notice: Notice,
        reason: String,
    },
    Idle {},
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Notice {
    GpuSoftware,
    XwaylandFailed,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checks {
    pub pid: u32,
    pub no_new_privs: u32,
    pub seccomp: u32,
    pub cap_eff: u64,
    pub cap_prm: u64,
    pub cap_bnd: u64,
    pub root_read_only: bool,
    pub etc_read_only: bool,
    pub vsock_refused: bool,
    pub userns_refused: bool,
    pub pins: Vec<PinSeen>,
    pub masks: Vec<MaskSeen>,
    pub interfaces: Vec<String>,
    /// The answers to a packet to each closed address, 0: it was sent. Empty without a network.
    pub closed_errnos: Vec<i32>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinSeen {
    pub path: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub identity: Option<Identity>,
} // null: could not be read
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaskSeen {
    pub path: String,
    pub empty: bool,
    pub read_only: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FromClient {
    Join {
        program: String,
        argv: Vec<String>,
        cwd: String,
        engine: String,
        limits: Vec<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        access: Option<Access>,
        /// Needs a window and comes from a desktop.
        window: bool,
    },
    Signal {
        signal: i32,
    },
    Stop {
        grace_ms: u32,
    },
    Info {},
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Access {
    pub path: String,
    pub mode: String,
    pub inside: String,
} // mode "ro" or "rw"
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FromKeeper {
    Started {
        joined: bool,
    },
    Exited {
        #[serde(deserialize_with = "Option::deserialize")]
        code: Option<i32>,
        #[serde(deserialize_with = "Option::deserialize")]
        signal: Option<i32>,
        hints: Vec<Note>,
    },
    Warning {
        note: Note,
    },
    Refused {
        note: Note,
        exit: u8,
    },
    Stopped {},
    Info {
        version: String,
        unit: String,
        engine: String,
        once: bool,
        limits: Vec<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        access: Option<Access>,
        programs: Vec<String>,
    },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub code: String,
    pub args: BTreeMap<String, String>,
}
const STALL: Duration = Duration::from_secs(1);

fn broken(cause: impl ToString) -> Error {
    // The cause can quote the peer.
    let shown = crate::names::show(cause.to_string().as_bytes());
    let args = vec![("part", "control channel".to_string())];
    Error::new(Kind::Failed, "build_failed", args)
        .because(shown.chars().take(200).collect::<String>())
}

fn wait(on: BorrowedFd<'_>, to: PollFlags, until: Instant) -> Result<()> {
    let left = until.saturating_duration_since(Instant::now());
    let left = Timespec::try_from(left).map_err(broken)?;
    let mut fds = [PollFd::from_borrowed_fd(on, to)];
    match retry_on_intr(|| poll(&mut fds, Some(&left))) {
        Ok(0) => Err(broken("the peer stalled")),
        Ok(_) => Ok(()),
        Err(error) => Err(broken(error)),
    }
}

/// Splits into packets.
pub fn send<T: Serialize>(to: BorrowedFd<'_>, msg: &T, files: &[BorrowedFd<'_>]) -> Result<()> {
    let text = serde_json::to_vec(&Envelope { v: 1, msg }).map_err(broken)?;
    if text.len() > MAX_MESSAGE {
        return Err(broken("message too long"));
    }
    let size = MAX_PACKET - 1;
    let packets = text
        .len()
        .div_ceil(size)
        .max(files.len().div_ceil(MAX_FDS))
        .max(1);
    let may_split = [r#""setup""#, r#""check""#, r#""ready""#, r#""info""#]
        .iter()
        .any(|name| {
            text.strip_prefix(br#"{"v":1,"msg":{"type":"#)
                .is_some_and(|rest| rest.starts_with(name.as_bytes()))
        });
    if packets > 1 && !may_split {
        return Err(broken("message needs more than one packet"));
    }
    let mut pieces = text.chunks(size);
    let mut lent = files.chunks(MAX_FDS);
    for left in (0..packets).rev() {
        let flag: &[u8] = if left > 0 { b"+" } else { b"." };
        let data = [
            IoSlice::new(flag),
            IoSlice::new(pieces.next().unwrap_or_default()),
        ];
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(MAX_FDS))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        if let Some(files) = lent.next()
            && !control.push(SendAncillaryMessage::ScmRights(files))
        {
            return Err(broken("no room for the descriptors"));
        }
        let until = Instant::now() + STALL;
        let flags = SendFlags::NOSIGNAL | SendFlags::DONTWAIT;
        loop {
            match sendmsg(to, &data, &mut control, flags) {
                Ok(_) => break,
                Err(Errno::INTR) => {}
                Err(Errno::AGAIN) if Instant::now() < until => wait(to, PollFlags::OUT, until)?,
                Err(error) => return Err(broken(error)),
            }
        }
    }
    Ok(())
}

/// Joins packets; at most `max` bytes. None at end of file.
pub fn receive<T: DeserializeOwned>(
    from: BorrowedFd<'_>,
    max: usize,
) -> Result<Option<(T, Vec<OwnedFd>)>> {
    let mut text = Vec::new();
    let mut files: Vec<OwnedFd> = Vec::new();
    let mut packet = vec![0u8; MAX_PACKET];
    for index in 0usize.. {
        if index > 0 {
            wait(from, PollFlags::IN, Instant::now() + STALL)?;
        }
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(MAX_FDS))];
        let mut control = RecvAncillaryBuffer::new(&mut space);
        let got = retry_on_intr(|| {
            let mut into = [IoSliceMut::new(&mut packet)];
            recvmsg(from, &mut into, &mut control, RecvFlags::CMSG_CLOEXEC)
        })
        .map_err(broken)?;
        // Owned before any check, so that every error path closes them.
        let before = files.len();
        for message in control.drain() {
            if let RecvAncillaryMessage::ScmRights(received) = message {
                files.extend(received);
            }
        }
        let new = files.len() - before;
        if got
            .flags
            .intersects(ReturnFlags::TRUNC | ReturnFlags::CTRUNC)
            || new > MAX_FDS
        {
            return Err(broken("packet cut off"));
        }
        let Some((&flag, piece)) = packet[..got.bytes].split_first() else {
            return match (index, new) {
                (0, 0) => Ok(None),
                (_, 0) => Err(broken("end of file in mid-message")),
                _ => Err(broken("descriptors without a byte")),
            };
        };
        let more = match flag {
            b'+' => true,
            b'.' => false,
            _ => return Err(broken("bad first byte")),
        };
        if more && (max <= MAX_PACKET || (piece.is_empty() && new == 0)) {
            return Err(broken("message split where it may not be"));
        }
        if piece.len() > max - text.len() {
            return Err(broken("message too long"));
        }
        text.extend_from_slice(piece);
        if !more {
            break;
        }
    }
    let envelope: Envelope<T> = serde_json::from_slice(&text).map_err(broken)?;
    // serde also reads a struct or a message from an array.
    let shape: serde_json::Value = serde_json::from_slice(&text).map_err(broken)?;
    if !shape.is_object() || !shape["msg"].is_object() || envelope.v != 1 {
        return Err(broken("wrong envelope"));
    }
    Ok(Some((envelope.msg, files)))
}

#[cfg(test)]
mod tests;
