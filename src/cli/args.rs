use crate::error::Result;
use crate::names;
use lexopt::Arg;
use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

mod help;
use help::{COMMANDS, FLAGS, Line, Spec, VALUES, shown, usage};
#[derive(Debug, Clone, PartialEq)]
pub struct Cli {
    pub json: bool,
    pub command: Command,
}
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Key of the help text, such as `help` or `help_run`.
    Help(&'static str),
    Version,
    Init {
        folder: PathBuf,
    },
    Tag {
        folder: PathBuf,
        names: Vec<String>,
    },
    Define {
        name: String,
        limits: Vec<String>,
        sandbox: Option<PathBuf>,
    },
    Undefine {
        name: String,
        sandbox: Option<PathBuf>,
    },
    Untag {
        folder: PathBuf,
        names: Vec<String>,
    },
    Allow {
        folder: PathBuf,
        path: PathBuf,
        rw: bool,
    },
    Engine {
        folder: PathBuf,
        engine: String,
    },
    EngineList,
    Run {
        file: PathBuf,
        args: Vec<OsString>,
        engine: Option<String>,
        once: bool,
        plan: bool,
        expect: Option<String>,
    },
    FromHandler {
        file: PathBuf,
    },
    Open {
        file: PathBuf,
        plan: bool,
    },
    TakeOut {
        files: Vec<PathBuf>,
        to: PathBuf,
        from: Source,
    },
    Status {
        folder: Option<PathBuf>,
    },
    Stop {
        folder: PathBuf,
        all: bool,
        now: bool,
    },
    MoveTags {
        old: PathBuf,
        new: PathBuf,
    },
    MoveCopied {
        root: PathBuf,
        yes: bool,
    },
    Doctor {
        folder: Option<PathBuf>,
    },
    ExeHandler {
        on: bool,
    },
    Keeper,
    Stage {
        dir: PathBuf,
    },
    Inside {
        control: i32,
    },
    Probe,
}
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    Sandbox,
    Home(PathBuf),
    ProtonHome(PathBuf),
}
impl Line {
    fn command(&mut self) -> Result<Command> {
        let command = match self.command {
            "init" => Command::Init {
                folder: self.file("FOLDER")?,
            },
            "tag" if self.has("define") && self.has("undefine") => {
                return Err(self.conflict("--define", "--undefine"));
            }
            "tag" => {
                let sandbox = self.path("in")?;
                if let Some(name) = self.option("define")? {
                    Command::Define {
                        name: self.text(name, "NAME")?,
                        limits: self.texts("LIMIT")?,
                        sandbox,
                    }
                } else if let Some(name) = self.option("undefine")? {
                    Command::Undefine {
                        name: self.text(name, "NAME")?,
                        sandbox,
                    }
                } else if sandbox.is_some() {
                    let args = vec![("name", "--in".into()), ("command", "tag".into())];
                    return Err(usage("usage_option", args));
                } else {
                    let folder = self.file("FOLDER")?;
                    let names = self.texts("NAME")?;
                    if names.is_empty() {
                        return Err(self.missing("NAME"));
                    }
                    Command::Tag { folder, names }
                }
            }
            "untag" => Command::Untag {
                folder: self.file("FOLDER")?,
                names: self.texts("NAME")?,
            },
            "allow" => Command::Allow {
                folder: self.file("FOLDER")?,
                path: self.file("PATH")?,
                rw: self.has("rw"),
            },
            "engine" if self.has("list") => Command::EngineList,
            "engine" => {
                let folder = self.file("FOLDER")?;
                let engine = self.next("ENGINE")?;
                Command::Engine {
                    folder,
                    engine: self.engine(engine, "ENGINE")?,
                }
            }
            "run" => {
                if let Some(file) = self.path("from-handler")? {
                    let other = ["engine", "once", "plan", "expect"]
                        .into_iter()
                        .find(|n| self.has(n));
                    if let Some(other) = other {
                        return Err(self.conflict("--from-handler", &format!("--{other}")));
                    }
                    Command::FromHandler { file }
                } else {
                    let engine = match self.option("engine")? {
                        Some(engine) => Some(self.engine(engine, "--engine")?),
                        None => None,
                    };
                    let expect = self.option("expect")?;
                    let expect = expect.map(|text| self.text(text, "--expect")).transpose()?;
                    Command::Run {
                        file: self.file("FILE")?,
                        args: self.values.drain(..).collect(),
                        engine,
                        once: self.has("once"),
                        plan: self.has("plan"),
                        expect,
                    }
                }
            }
            "open" => Command::Open {
                file: self.file("FILE")?,
                plan: self.has("plan"),
            },
            "take-out" => {
                if self.has("home") && self.has("proton-home") {
                    return Err(self.conflict("--home", "--proton-home"));
                }
                let from = match (self.path("home")?, self.path("proton-home")?) {
                    (Some(folder), _) => Source::Home(folder),
                    (_, Some(folder)) => Source::ProtonHome(folder),
                    _ => Source::Sandbox,
                };
                let mut files = vec![self.file("FILE")?];
                while !self.values.is_empty() {
                    files.push(self.file("FILE")?);
                }
                let to = self.path("to")?;
                let to = to.ok_or_else(|| self.missing("--to FOLDER"))?;
                Command::TakeOut { files, to, from }
            }
            "status" => Command::Status {
                folder: self.optional("FOLDER")?,
            },
            "stop" => Command::Stop {
                folder: self.file("FOLDER")?,
                all: self.has("all"),
                now: self.has("now"),
            },
            "move-tags" => {
                if let Some(root) = self.path("copied")? {
                    Command::MoveCopied {
                        root,
                        yes: self.has("yes"),
                    }
                } else if self.has("yes") {
                    let args = vec![("name", "--yes".into()), ("command", "move-tags".into())];
                    return Err(usage("usage_option", args));
                } else {
                    Command::MoveTags {
                        old: self.file("OLD")?,
                        new: self.file("NEW")?,
                    }
                }
            }
            "doctor" => match self.option("exe-handler")? {
                Some(value) if value == "on" => Command::ExeHandler { on: true },
                Some(value) if value == "off" => Command::ExeHandler { on: false },
                Some(value) => return Err(self.bad(&value, "--exe-handler")),
                None => Command::Doctor {
                    folder: self.optional("FOLDER")?,
                },
            },
            "__keeper" => Command::Keeper,
            "__stage" => Command::Stage {
                dir: self.file("DIR")?,
            },
            "__inside" if self.has("probe") => Command::Probe,
            // The last of `COMMANDS`: `__inside FD`.
            _ => {
                let value = self.next("FD")?;
                let control = value.to_str().and_then(|v| v.parse().ok());
                Command::Inside {
                    control: control.ok_or_else(|| self.bad(&value, "FD"))?,
                }
            }
        };
        if let Some(extra) = self.values.front() {
            let args = vec![("name", shown(extra)), ("command", self.command.into())];
            return Err(usage("usage_extra", args));
        }
        Ok(command)
    }
}

/// `args` without the program name.
pub fn parse(args: Vec<OsString>) -> Result<Cli> {
    let mut parser = lexopt::Parser::from_args(args);
    let mut spec: Option<Spec> = None;
    let parsed = read(&mut parser, &mut spec);
    match spec {
        // ADR 3.4: whatever is wrong with an internal command, the answer is the same.
        Some((name, ..)) if name.starts_with("__") => {
            parsed.map_err(|_| usage("usage_internal", vec![]))
        }
        _ => parsed,
    }
}

fn read(parser: &mut lexopt::Parser, spec: &mut Option<Spec>) -> Result<Cli> {
    let mut line = Line {
        command: "",
        options: Vec::new(),
        values: VecDeque::new(),
    };
    loop {
        // lexopt drops the first `--`; the one after FILE starts the program's arguments.
        if line.command == "run"
            && !line.values.is_empty()
            && let Some(mut raw) = parser.try_raw_args()
            && raw.next_if(|a| a == "--").is_some()
        {
            line.values.extend(raw);
            break;
        }
        // lexopt drops a `--` and decodes option names lossily, so look at the raw word first.
        let raw = parser
            .try_raw_args()
            .and_then(|r| r.peek().map(OsStr::to_owned));
        if spec.is_none() && raw.as_deref() == Some(OsStr::new("--")) {
            return Err(usage("usage_command", vec![("name", "--".into())]));
        }
        let next = parser.next();
        let arg = next.map_err(|cause| usage("usage_no_command", vec![]).because(cause))?;
        let option = match arg {
            None => break,
            Some(Arg::Value(value)) => {
                if spec.is_some() {
                    // Program arguments without `--` are refused by the extra-value check.
                    if line.command == "run" && !line.values.is_empty() {
                        let args = vec![("name", shown(&value)), ("command", "run".into())];
                        return Err(usage("usage_extra", args));
                    }
                    line.values.push_back(value);
                } else {
                    let found = COMMANDS.iter().find(|c| value == c.0);
                    let args = || vec![("name", shown(&value))];
                    let found = *found.ok_or_else(|| usage("usage_command", args()))?;
                    line.command = found.0;
                    *spec = Some(found);
                }
                continue;
            }
            Some(Arg::Long(name)) => name.to_string(),
            Some(Arg::Short(short)) => format!("-{short}"),
        };
        let known = FLAGS
            .iter()
            .chain(VALUES.iter().map(|v| &v.0))
            .find(|n| **n == option);
        let Some(&name) = known else {
            // A short option already has its dash.
            let dashes = if option.starts_with('-') { "" } else { "--" };
            let shown_name = match &raw {
                Some(raw) if option.contains(char::REPLACEMENT_CHARACTER) => {
                    let bytes = raw.as_bytes();
                    let end = bytes.iter().position(|b| *b == b'=');
                    names::show(&bytes[..end.unwrap_or(bytes.len())])
                }
                _ => format!("{dashes}{option}"),
            };
            let mut args = vec![("name", shown_name)];
            if spec.is_none() {
                return Err(usage("usage_command", args));
            }
            args.push(("command", line.command.into()));
            return Err(usage("usage_option", args));
        };
        let value = if FLAGS.contains(&name) {
            parser.optional_value()
        } else {
            parser.value().ok()
        };
        if value.is_none() && (name == "help" || name == "version") {
            let command = match (name, *spec) {
                ("version", _) => Command::Version,
                (_, None) => Command::Help("help"),
                (_, Some((_, "", _))) => return Err(usage("usage_internal", vec![])),
                (_, Some((_, help, _))) => Command::Help(help),
            };
            let json = line.has("json");
            return Ok(Cli { json, command });
        }
        line.options.push((name, value));
    }
    let Some((_, _, allowed)) = *spec else {
        return Err(usage("usage_no_command", vec![]));
    };
    line.check_options(allowed)?;
    let command = line.command()?;
    let json = line.has("json");
    Ok(Cli { json, command })
}
/// For errors of `parse` itself: does the line ask for `--json`, does it name `run` or `open`?
pub fn mode(args: &[OsString]) -> (bool, bool) {
    let (mut json, mut first) = (false, None);
    let mut rest = args.iter();
    while let Some(arg) = rest.next().filter(|a| *a != "--") {
        let long = arg.as_bytes().strip_prefix(b"--");
        if arg == "--json" {
            json = true;
        } else if VALUES.iter().any(|v| long == Some(v.0.as_bytes())) {
            rest.next(); // the value of the option, as `parse` takes it
        } else if !arg.as_bytes().starts_with(b"-") {
            first.get_or_insert(arg);
        }
    }
    (json, first.is_some_and(|a| a == "run" || a == "open"))
}

#[cfg(test)]
mod tests;
