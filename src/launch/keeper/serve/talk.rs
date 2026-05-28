//! What clients and the supervisor say, and the answers.
use super::*;

impl Keeper {
    pub(super) fn hear(&mut self, mut client: Client) {
        let message = receive::<FromClient>(client.channel.as_fd(), MAX_PACKET);
        let Ok(Some((message, files))) = message else {
            return self.leave(client);
        };
        client.silent_until = None;
        match message {
            FromClient::Join {
                program,
                argv,
                cwd,
                engine,
                limits,
                access,
                window,
            } if client.job.is_none() && matches!(files.len(), 3 | 4) => {
                let unit = &self.unit;
                // Nobody joins a disposable run: what it does would be lost without a word.
                let same = !unit.once
                    && (&engine, &limits, &access) == (&unit.engine, &unit.limits, &unit.access);
                let program = Program {
                    name: program,
                    argv,
                    cwd,
                    files,
                };
                if !program.is_valid() {
                    return self.leave(client);
                }
                let error = if self.stuck.is_some() {
                    self.stop_failed()
                } else if self.stop.is_some() {
                    busy()
                } else if !same {
                    let args = vec![("program", program.name)];
                    Error::new(Kind::Refused, "differs", args)
                } else if let Some(error) = self.no_window.as_ref().filter(|_| window) {
                    error.clone()
                } else {
                    return self.start(client, program);
                };
                let _ = send(client.channel.as_fd(), &refused(&error), &[]);
            }
            FromClient::Signal { signal } if files.is_empty() && (1..=64).contains(&signal) => {
                // It may have ended meanwhile.
                if let Some(job) = client.job
                    && self.jobs.get(&job).is_some_and(|job| job.started)
                {
                    self.signal(job, signal);
                }
                self.clients.push(client);
            }
            FromClient::Stop { grace_ms } if files.is_empty() => {
                let grace = grace_ms.min(self.stop.unwrap_or(GRACE));
                self.stop = Some(grace);
                self.clients.push(client);
            }
            FromClient::Info {} if files.is_empty() => {
                let unit = &self.unit;
                let info = FromKeeper::Info {
                    version: VERSION.trim().into(),
                    unit: unit.id.clone(),
                    engine: unit.engine.clone(),
                    once: unit.once,
                    limits: unit.limits.clone(),
                    access: unit.access.clone(),
                    programs: self.jobs.values().map(|job| job.name.clone()).collect(),
                };
                if send(client.channel.as_fd(), &info, &[]).is_ok() {
                    self.clients.push(client);
                } else {
                    self.leave(client);
                }
            }
            _ => self.leave(client),
        }
    }

    pub(super) fn start(&mut self, mut client: Client, mut program: Program) {
        // Directly before `start`: a client that is gone wants no program.
        let mut fds = [PollFd::new(&client.channel, PollFlags::empty())];
        if poll_until(&mut fds, Instant::now()) != Ok(0) {
            return;
        }
        let job = self.last_job + 1;
        let message = ToSupervisor::Start {
            job,
            argv: program.argv,
            env: self.env.clone(),
            cwd: program.cwd,
            helper: false,
            xwayland: self.xwayland.clone(),
        };
        let terminal = program.files.drain(3..).next();
        let nonblocking = terminal.as_ref().map_or(Ok(()), |terminal| {
            fcntl_setfl(terminal, fcntl_getfl(terminal)? | OFlags::NONBLOCK)
        });
        let files: Vec<BorrowedFd> = program.files.iter().map(AsFd::as_fd).collect();
        let control = self.sandbox.control.as_ref();
        let sent = nonblocking
            .map_err(|error| build_failed("program start").because(error))
            .and_then(|()| {
                let control = control.ok_or_else(|| build_failed("control channel"))?;
                send(control.as_fd(), &message, &files)
            });
        if let Err(error) = sent {
            let _ = send(client.channel.as_fd(), &refused(&error), &[]);
            return;
        }
        self.last_job = job;
        let new = Job {
            name: program.name,
            started: false,
        };
        self.jobs.insert(job, new);
        client.job = Some(job);
        client.terminal = terminal;
        self.clients.push(client);
        if self.net_lost == Some(true) {
            self.tell_net_lost(|client| client.job == Some(job));
        }
    }

    /// At a normal end `bwrap` ends first and `pasta` follows it.
    pub(super) fn pasta_ended(&mut self) {
        let stage = self.sandbox.stage.as_ref();
        let lost = stage.is_some_and(|(_, stage)| finish::runs(stage));
        self.net_lost = Some(lost);
        if lost {
            self.tell_net_lost(|client| client.job.is_some());
        }
    }

    fn tell_net_lost(&mut self, to: impl Fn(&Client) -> bool) {
        let note = note("net_lost", &vec![("folder", self.unit.folder.clone())]);
        self.tell(to, &FromKeeper::Warning { note });
    }

    fn signal(&self, job: u32, signal: i32) {
        if let Some(control) = &self.sandbox.control {
            // A broken channel shows itself when it is read.
            let _ = send(control.as_fd(), &ToSupervisor::Signal { job, signal }, &[]);
        }
    }

    pub(super) fn leave(&mut self, client: Client) {
        if let Some(job) = client.job
            && self.jobs.get(&job).is_some_and(|job| !job.started)
        {
            self.signal(job, libc::SIGKILL);
        }
        self.abandoned.extend(client.terminal.map(Abandoned::new));
    }

    /// A client that does not take it is let go.
    pub(super) fn tell(&mut self, to: impl Fn(&Client) -> bool, message: &FromKeeper) {
        for client in take(&mut self.clients) {
            if to(&client) && send(client.channel.as_fd(), message, &[]).is_err() {
                self.leave(client);
            } else {
                self.clients.push(client);
            }
        }
    }

    /// The channel into the sandbox cannot be trusted any more.
    pub(super) fn broken(&mut self) {
        self.sandbox.control = None;
        if self.stuck.is_none() {
            self.stop = Some(0);
            self.failed
                .get_or_insert_with(|| build_failed("control channel"));
        }
    }

    pub(super) fn inside(&mut self) {
        let Some(control) = &self.sandbox.control else {
            return;
        };
        let message = receive::<FromSupervisor>(control.as_fd(), MAX_HOSTILE);
        let heard = match message {
            Ok(Some((_, files))) if !files.is_empty() => None,
            // Only the end of file still counts.
            Ok(Some(_)) if self.stuck.is_some() => Some(()),
            Ok(Some((message, _))) => self.heard(message),
            _ => None,
        };
        if heard.is_none() {
            self.broken();
        }
    }

    /// None: the supervisor never says this.
    pub(super) fn heard(&mut self, message: FromSupervisor) -> Option<()> {
        match message {
            FromSupervisor::Started { job } => {
                let known = self.jobs.get_mut(&job).filter(|job| !job.started)?;
                known.started = true;
                self.idle = false;
                for joined in [false, true] {
                    let to = |client: &Client| client.job == Some(job) && client.joined == joined;
                    self.tell(to, &FromKeeper::Started { joined });
                }
            }
            FromSupervisor::StartFailed { job, errno } => {
                self.jobs.get(&job).filter(|job| !job.started)?;
                self.jobs.remove(&job);
                let error = if self.stop.is_some() {
                    busy()
                } else {
                    build_failed("program start").because(Errno::from_raw_os_error(errno))
                };
                self.tell(|client| client.job == Some(job), &refused(&error));
            }
            FromSupervisor::Exited { job, code, signal } => {
                match (code, signal) {
                    (Some(0..=255), None) | (None, Some(1..=64)) => {}
                    _ => return None,
                }
                self.jobs.get(&job).filter(|job| job.started)?;
                self.jobs.remove(&job);
                let hints = if code.is_some_and(|code| code != 0) {
                    self.unit.hints.clone()
                } else {
                    vec![]
                };
                let message = FromKeeper::Exited {
                    code,
                    signal,
                    hints,
                };
                self.tell(|client| client.job == Some(job), &message);
            }
            FromSupervisor::Notice { notice, reason } => {
                if reason.chars().count() > 200 {
                    return None;
                }
                // Once each: a flood would drive every client away.
                if !self.noticed.contains(&notice) {
                    let code = match notice {
                        Notice::GpuSoftware => "gpu_software",
                        Notice::XwaylandFailed => "xwayland_failed",
                    };
                    let note = Note {
                        code: code.into(),
                        args: [("reason".into(), reason)].into(),
                    };
                    self.noticed.push(notice);
                    self.tell(|client| client.job.is_some(), &FromKeeper::Warning { note });
                }
            }
            FromSupervisor::Idle {} => self.idle = true,
            FromSupervisor::Ready { .. } => return None,
        }
        Some(())
    }
}

impl Program {
    /// The supervisor would end the whole sandbox over a message that it cannot read.
    fn is_valid(&self) -> bool {
        let good = |text: &String| decode(text).is_some_and(|bytes| !bytes.contains(&0));
        !self.argv.is_empty() && self.argv.iter().all(good) && good(&self.cwd)
    }
}
