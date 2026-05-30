//! The lines of `doctor` besides the self-test (ADR 3.10): what this system offers.
use super::escape::{Launch, Tried, cause, why};
use super::fixes::{fix, newer};
use crate::error::{Error, Warning};
use crate::launch::tools::{self, BadBwrap};
use crate::names::encode_path;
use crate::store::identity::Identity;
use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, openat, openat2};
use rustix::net::{AddressFamily, SocketType, socket};
use rustix::process::{PidfdFlags, geteuid, getpid, pidfd_open};
use std::fs;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

mod desktop;
mod handler;
mod players;

pub use desktop::desktop;
pub use handler::handler;
pub use players::engines;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ok,
    Warning,
    Blocked,
}
/// `name` is a `check_...` key without its prefix; `lost` and `fix` are texts.
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub name: &'static str,
    pub state: State,
    pub lost: Vec<Warning>,
    pub fix: Vec<Warning>,
    /// The technical cause, not translated.
    pub detail: Option<String>,
}

fn text(code: &'static str) -> Warning {
    let args = vec![];
    Warning { code, args }
}

impl Check {
    pub fn new(name: &'static str, state: State) -> Check {
        Check {
            name,
            state,
            lost: vec![],
            fix: vec![],
            detail: None,
        }
    }

    fn ok(name: &'static str) -> Check {
        Check::new(name, State::Ok)
    }

    fn lost(name: &'static str, code: &'static str) -> Check {
        let mut check = Check::new(name, State::Warning);
        check.lost.push(text(code));
        check
    }

    /// No claim either way.
    fn untested(name: &'static str, why: impl Into<String>) -> Check {
        Check::new(name, State::Warning).detail(format!("not tested: {}", why.into()))
    }

    fn needed(name: &'static str, good: bool, detail: &str) -> Check {
        match good {
            true => Check::ok(name),
            false => Check::new(name, State::Blocked).detail(detail),
        }
    }

    fn detail(mut self, detail: impl Into<String>) -> Check {
        self.detail = Some(detail.into());
        self
    }

    fn fix(mut self, fix: Vec<Warning>) -> Check {
        self.fix = fix;
        self
    }
}

/// What must hold before anything can be started, and what `run --once` needs.
pub fn host(distribution: &str) -> Vec<Check> {
    let cpu = rustix::system::uname();
    let cpu = cpu.machine().to_string_lossy();
    let kernel = kernel();
    let mut all = vec![
        Check::needed("cpu", cpu == "x86_64", &cpu),
        Check::needed(
            "flatpak",
            !Path::new("/.flatpak-info").exists(),
            "inside Flatpak",
        ),
        Check::needed(
            "runtime",
            private(std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)),
            "XDG_RUNTIME_DIR is not a folder of this user with mode 0700",
        ),
        Check::needed("kernel", kernel.is_ok(), &kernel.err().unwrap_or_default()),
        Check::needed("shell", tools::find("sh").is_some(), "sh not found"),
    ];
    // A `bwrap` that no launch would use is not run here either.
    match tools::bwrap() {
        Ok(bwrap) => {
            all.push(namespaces(small(&bwrap, &[]), distribution, setting));
            let help = tools::ask(&bwrap, &["--help"], Duration::from_secs(2));
            let help = help.map(|help| [help.stdout, help.stderr].concat());
            all.push(options(&help.unwrap_or_default()));
            let overlay = ["--overlay-src", "/usr/share", "--tmp-overlay", "/usr/share"];
            all.push(once(small(&bwrap, &overlay)));
        }
        Err(bad) => {
            all.push(Check::untested("namespaces", "no usable bwrap"));
            all.push(unusable(&bad, distribution));
            all.push(Check::untested("once", "no usable bwrap"));
        }
    }
    all
}

/// As `lock::runtime` asks of it, without making anything.
fn private(folder: Option<PathBuf>) -> bool {
    let folder = folder.filter(|folder| folder.is_absolute());
    // From its parts: a trailing slash would follow a symlink.
    let folder = folder.map(|folder| folder.components().collect::<PathBuf>());
    folder.is_some_and(|folder| {
        fs::symlink_metadata(folder).is_ok_and(|found| {
            found.is_dir() && found.uid() == geteuid().as_raw() && found.mode() & 0o777 == 0o700
        })
    })
}

fn kernel() -> Result<(), String> {
    let flags = OFlags::PATH | OFlags::CLOEXEC;
    openat2(CWD, "/", flags, Mode::empty(), ResolveFlags::empty())
        .map_err(|error| format!("openat2: {error}"))?;
    pidfd_open(getpid(), PidfdFlags::empty()).map_err(|error| format!("pidfd_open: {error}"))?;
    // The home: sandboxes lie there, and their file system must keep a creation time.
    let home = std::env::home_dir().ok_or("no home folder")?;
    let home = folder(&home).map_err(|error| format!("home folder: {error}"))?;
    let read = Identity::read(home.as_fd()).map(drop);
    read.map_err(|error| unidentified(&error))
}

fn unidentified(error: &Error) -> String {
    let arg = |wanted| error.args.iter().find(|(name, _)| *name == wanted);
    match (arg("reason"), arg("type")) {
        (Some((_, reason)), _) => reason.clone(),
        (None, Some((_, kind))) => format!("no creation time on file system type 0x{kind}"),
        _ => error.code.into(),
    }
}

fn folder(path: &Path) -> rustix::io::Result<OwnedFd> {
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
    openat(CWD, path, flags, Mode::empty())
}

/// `true` in the smallest box, never with `/`. Err: what `bwrap` said.
fn small(bwrap: &Path, more: &[&str]) -> Result<(), String> {
    let base = "--unshare-user --die-with-parent --ro-bind /usr /usr --symlink usr/bin /bin \
                --symlink usr/lib /lib --symlink usr/lib64 /lib64";
    let mut args: Vec<&str> = base.split_whitespace().collect();
    args.extend(more);
    args.extend(["--", "/usr/bin/true"]);
    let done = tools::ask(bwrap, &args, Duration::from_secs(5)).map_err(cause)?;
    if done.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&done.stderr).trim().to_string())
}

/// A missing file counts as "not restricted".
fn setting(name: &str) -> Option<String> {
    let path = Path::new("/proc/sys").join(name);
    Some(fs::read_to_string(path).ok()?.trim().to_string())
}

fn namespaces(
    tried: Result<(), String>,
    distribution: &str,
    setting: impl Fn(&str) -> Option<String>,
) -> Check {
    let Err(why) = tried else {
        return Check::ok("namespaces");
    };
    let check = Check::new("namespaces", State::Blocked).detail(why);
    let release = setting("kernel/osrelease").unwrap_or_default();
    if distribution == "arch" && release.contains("hardened") {
        return check.fix(vec![text("fix_kernel")]);
    }
    let off = [
        ("user/max_user_namespaces", "0"),
        ("kernel/unprivileged_userns_clone", "0"),
        ("kernel/apparmor_restrict_unprivileged_userns", "1"),
    ];
    let found = off
        .into_iter()
        .find(|(name, value)| setting(name).as_deref() == Some(value));
    let fix = found.map(|(name, value)| {
        let args = vec![
            ("setting", name.replace('/', ".")),
            ("value", value.to_string()),
        ];
        Warning {
            code: "fix_setting",
            args,
        }
    });
    check.fix(fix.into_iter().collect())
}

fn unusable(bad: &BadBwrap, distribution: &str) -> Check {
    let check = Check::new("bwrap", State::Blocked).detail(bad.to_string());
    match bad {
        BadBwrap::Missing => check.fix(fix("bwrap", distribution)),
        BadBwrap::Old(_) => check.fix(fix("bwrap-old", distribution)),
        // An upgrade is not the answer to these.
        BadBwrap::Setuid | BadBwrap::Unknown => check,
    }
}

/// The options of every launch; the version has been asked already.
fn options(help: &[u8]) -> Check {
    let help = String::from_utf8_lossy(help);
    let wanted = [
        "--bind-fd",
        "--as-pid-1",
        "--disable-userns",
        "--add-seccomp-fd",
    ];
    let lacking = wanted
        .into_iter()
        .filter(|option| !help.split_whitespace().any(|word| word == *option));
    let lacking: Vec<_> = lacking.collect();
    let detail = format!("bwrap lacks {}", lacking.join(" "));
    Check::needed("bwrap", lacking.is_empty(), &detail)
}

fn once(overlay: Result<(), String>) -> Check {
    match overlay {
        Ok(()) => Check::ok("once"),
        Err(why) => Check::lost("once", "lost_once").detail(why),
    }
}

/// A refused launch speaks about `bwrap` too: it did not run.
pub fn ran(checks: &mut [Check], tried: &Tried) {
    let about_bwrap = |why: &&Warning| match why.code {
        "no_system" => true,
        "build_failed" => why.args.iter().any(|(_, part)| part == "bubblewrap"),
        _ => false,
    };
    let Some(refused) = tried.closed.refused.as_ref().filter(about_bwrap) else {
        return;
    };
    let found = checks
        .iter_mut()
        .find(|check| check.name == "bwrap" && check.state == State::Ok);
    if let Some(check) = found {
        check.state = State::Blocked;
        check.detail = Some(format!(
            "the run under no-net did not start{}",
            why(refused)
        ));
    }
}

/// A line that a launch decides: a warning with `code`, or ok if the launch ran through without it.
fn warned(name: &'static str, launch: Option<&Launch>, code: &str) -> Check {
    let Some(launch) = launch else {
        return Check::untested(name, "no launch");
    };
    if let Some(warning) = launch.warnings.iter().find(|w| w.code == code) {
        let mut check = Check::new(name, State::Warning);
        check.lost.push(warning.clone());
        return check;
    }
    match launch.finished {
        true => Check::ok(name),
        false => Check::untested(name, "the launch did not finish"),
    }
}

fn reason(warning: &Warning) -> &str {
    let found = warning.args.iter().find(|(name, _)| *name == "reason");
    found.map_or("", |(_, reason)| reason)
}

/// `network`, `names` and `sound`.
pub fn launched(
    tried: Option<&Tried>,
    distribution: &str,
    found: impl Fn(&str) -> bool,
) -> Vec<Check> {
    let online = tried.map(|tried| &tried.online);
    let refused = online.and_then(|online| online.refused.as_ref());
    let network = match refused.filter(|why| why.code == "net_failed") {
        // Not the text of `net_failed`: it names the test folder.
        Some(refused) => {
            let why = reason(refused);
            let fix = if !(found("pasta") && found("nft")) {
                fix("network", distribution)
            } else if why == "pasta is too old" {
                vec![newer("pasta (passt)")]
            } else {
                vec![]
            };
            Check::lost("network", "lost_network").detail(why).fix(fix)
        }
        None => warned("network", online, "net_failed"),
    };
    let mut sound = warned("sound", tried.map(|tried| &tried.closed), "silent");
    let tools = ["pipewire", "wireplumber", "pactl", "pacat"];
    if !sound.lost.is_empty() && !tools.into_iter().all(found) {
        sound.fix = fix("sound", distribution);
    }
    vec![network, warned("names", online, "no_names"), sound]
}

pub fn gpu(tried: Option<&Tried>) -> Check {
    warned("gpu", tried.map(|tried| &tried.closed), "gpu_software")
}

/// CVE-2026-31431. Opening AF_ALG would load its module, so only a loaded one is asked.
pub fn cve() -> Check {
    let loaded = Path::new("/sys/module/af_alg").exists();
    let open = loaded
        && socket(
            AddressFamily::from_raw(libc::AF_ALG as u16),
            SocketType::SEQPACKET,
            None,
        )
        .is_ok();
    unconfirmed(loaded, open)
}

fn unconfirmed(loaded: bool, open: bool) -> Check {
    if loaded && !open {
        return Check::ok("cve");
    }
    let check = Check::lost("cve", "kernel_unconfirmed");
    match loaded {
        true => check,
        false => check.detail("af_alg is not found as a module, so it was not tried"),
    }
}

/// Once for all sandboxes; `roots`: the known ones, or the one around FOLDER.
pub fn previews(roots: &[PathBuf]) -> Check {
    if roots.is_empty() {
        return Check::ok("previews");
    }
    // One per root: several in one pair of quotes read as one path.
    let fix = roots.iter().map(|root| Warning {
        code: "fix_previews",
        args: vec![("folder", encode_path(root))],
    });
    Check::lost("previews", "visible_folder").fix(fix.collect())
}

#[cfg(test)]
mod tests;
