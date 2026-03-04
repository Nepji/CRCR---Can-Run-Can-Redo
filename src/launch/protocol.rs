use crate::error::{Error, Result};
use crate::store::identity::Identity;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::os::fd::{BorrowedFd, OwnedFd};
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
    pub nft: Option<String>,
    pub bwrap: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ToStage {
    Setup {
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
        code: Option<i32>,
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
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinSeen {
    pub path: String,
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
        access: Option<Access>,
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
        code: Option<i32>,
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
        unit: String,
        engine: String,
        once: bool,
        limits: Vec<String>,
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
/// Splits into packets.
pub fn send<T: Serialize>(_to: BorrowedFd<'_>, _msg: &T, _files: &[BorrowedFd<'_>]) -> Result<()> {
    Err(Error::not_built())
}
/// Joins packets; at most `max` bytes. None at end of file.
pub fn receive<T: DeserializeOwned>(
    _from: BorrowedFd<'_>,
    _max: usize,
) -> Result<Option<(T, Vec<OwnedFd>)>> {
    Err(Error::not_built())
}
