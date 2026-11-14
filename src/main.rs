mod error;
mod names;
mod safe_fs;
#[allow(unsafe_code)]
mod sys;
mod texts;
mod cli {
    pub mod allow;
    pub mod args;
    pub mod engine;
    pub mod handler;
    pub mod init;
    pub mod move_tags;
    pub mod open;
    pub mod out;
    pub mod run;
    pub mod status;
    pub mod stop;
    pub mod tag;
    pub mod take_out;
    pub mod untag;
}
mod store {
    pub mod atomic;
    pub mod grants;
    pub mod handler;
    pub mod identity;
    pub mod known;
    pub mod lock;
    pub mod tags;
}
mod policy {
    pub mod forbidden;
    pub mod unit;
}
mod launch {
    pub mod args;
    pub mod bpf;
    pub mod copies;
    pub mod etc;
    pub mod gpu;
    pub mod io;
    pub mod keeper;
    pub mod network;
    pub mod plan;
    pub mod protocol;
    pub mod seccomp;
    pub mod sound;
    pub mod stage;
    pub mod tools;
    pub mod view;
    pub mod wayland;
}
mod engines;
mod inside {
    pub mod checks;
    pub mod probe;
    pub mod renderer;
    pub mod supervisor;
    pub mod xwayland;
}
mod doctor;

use cli::args::{self, Command};
use cli::out::Out;
use error::{Error, Kind, Result};
use serde_json::json;
use std::ffi::OsString;
use std::io::{stderr, stdout};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let (json, launch) = args::mode(&args);
    let lang = texts::lang();
    let mut out = Out::new(json, lang, Box::new(stdout()), Box::new(stderr()));
    let euid = rustix::process::geteuid().as_raw();
    let done = args::parse(args).and_then(|cli| {
        not_root(euid, &cli.command)?;
        if changes_or_starts(&cli.command) {
            policy::forbidden::own_place()?;
        }
        dispatch(cli.command, lang, &mut out)
    });
    ExitCode::from(done.unwrap_or_else(|error| {
        let exit = error.exit(launch);
        out.refused(&error, exit);
        exit
    }))
}

/// ADR 2.2. Internal commands are exempt: inside `pasta`'s namespace the user appears as root.
fn not_root(euid: u32, command: &Command) -> Result<()> {
    let exempt = matches!(
        command,
        Command::Help(_)
            | Command::Version
            | Command::Keeper
            | Command::Stage { .. }
            | Command::Inside { .. }
            | Command::Probe
    );
    if euid == 0 && !exempt {
        return Err(Error::new(Kind::Refused, "as_root", vec![]));
    }
    Ok(())
}

/// ADR-0002 3.2: the commands that also work for a copy that programs of a sandbox can change.
fn changes_or_starts(command: &Command) -> bool {
    !matches!(
        command,
        Command::Help(_)
            | Command::Version
            | Command::Status { .. }
            | Command::Stop { .. }
            | Command::Doctor { .. }
            // Internal: the client was checked, and inside the path means nothing.
            | Command::Keeper
            | Command::Stage { .. }
            | Command::Inside { .. }
            | Command::Probe
    )
}

fn dispatch(command: Command, lang: texts::Lang, out: &mut Out) -> Result<u8> {
    match command {
        Command::Help(code) => {
            let more: &[&str] = match code {
                "help" => &["honest"],
                "help_run" => &["honest", "honest_windows", "engine_same"],
                _ => &[],
            };
            let mut text = texts::text(lang, code, &vec![]);
            for code in more {
                text = format!("{text}\n\n{}", texts::text(lang, code, &vec![]));
            }
            out.plain(&text);
            out.result("help", json!({ "text": text }));
            Ok(0)
        }
        Command::Version => {
            let version = include_str!("../VERSION").trim();
            out.plain(&format!("crcr {version}"));
            out.result("version", json!({ "version": version }));
            Ok(0)
        }
        Command::Init { folder } => cli::init::run(&folder, out),
        Command::Tag { folder, names } => cli::tag::add(&folder, &names, out),
        Command::Define {
            name,
            limits,
            sandbox,
        } => cli::tag::define(&name, &limits, sandbox.as_deref(), out),
        Command::Undefine { name, sandbox } => cli::tag::undefine(&name, sandbox.as_deref(), out),
        Command::Untag { folder, names } => cli::untag::run(&folder, &names, out),
        Command::Allow { folder, path, rw } => cli::allow::run(&folder, &path, rw, out),
        Command::Engine { folder, engine } => cli::engine::set(&folder, &engine, out),
        Command::EngineList => cli::engine::list(out),
        Command::Run {
            file,
            args,
            engine,
            once,
            plan,
            expect,
        } => {
            let request = launch::plan::Request {
                file,
                on_c: None,
                args,
                engine,
                once,
                viewer: false,
                expect,
            };
            cli::run::run(request, plan, out)
        }
        Command::FromHandler { file } => cli::handler::open(&file, out),
        Command::Open { file, plan } => cli::open::run(&file, plan, out),
        Command::TakeOut { files, to, from } => cli::take_out::run(&files, &to, &from, out),
        Command::Status { folder } => cli::status::run(folder.as_deref(), out),
        Command::Stop { folder, all, now } => cli::stop::run(&folder, all, now, out),
        Command::MoveTags { old, new } => cli::move_tags::one(&old, &new, out),
        Command::MoveCopied { root, yes } => cli::move_tags::copied(&root, yes, out),
        Command::Doctor { folder } => doctor::run(folder.as_deref(), out),
        Command::ExeHandler { on } => cli::handler::switch(on, out),
        Command::Keeper => launch::keeper::main(),
        Command::Stage { dir } => launch::stage::main(&dir),
        Command::Inside { control } => {
            let control = sys::take_fd(control).map_err(|cause| {
                Error::new(Kind::Usage, "usage_internal", vec![]).because(cause)
            })?;
            inside::supervisor::main(control)
        }
        Command::Probe => inside::probe::main(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_is_refused_for_typed_commands() {
        let typed = [
            Command::Init { folder: "f".into() },
            Command::EngineList,
            Command::Doctor { folder: None },
            Command::FromHandler { file: "f".into() },
        ];
        for command in &typed {
            let error = not_root(0, command).unwrap_err();
            assert_eq!((error.code, error.kind), ("as_root", Kind::Refused));
            assert_eq!((error.exit(false), error.exit(true)), (3, 125));
            assert_eq!(not_root(1000, command), Ok(()));
        }
        let exempt = [
            Command::Help("help_run"),
            Command::Version,
            Command::Keeper,
            Command::Stage { dir: "d".into() },
            Command::Inside { control: 3 },
            Command::Probe,
        ];
        for command in &exempt {
            assert_eq!(not_root(0, command), Ok(()), "{command:?}");
        }
    }

    #[test]
    fn own_place_is_asked_before_changes_and_launches() {
        let checked = [
            "init f",
            "tag f no-net",
            "tag --define n no-net",
            "tag --undefine n",
            "untag f no-net",
            "allow f p",
            "engine f wine",
            "engine --list",
            "run f",
            "run --plan f",
            "run --from-handler f",
            "open f",
            "take-out f --to t",
            "move-tags a b",
            "move-tags --copied r",
            "doctor --exe-handler on",
        ];
        let free = [
            "--help",
            "--version",
            "status",
            "stop f",
            "doctor",
            "doctor f",
            "__keeper",
        ];
        for (lines, expected) in [(&checked[..], true), (&free[..], false)] {
            for line in lines {
                let words = line.split(' ').map(OsString::from).collect();
                let command = args::parse(words).expect(line).command;
                assert_eq!(changes_or_starts(&command), expected, "{line}");
            }
        }
    }
}
