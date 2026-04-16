"""`MODE EVENTS GATE COMMAND...`: the shell of a terminal, which changes no setting of it. It stays until it is killed,
as the end of a session leader resets the terminal. After a stop it goes on when GATE exists."""
import fcntl, os, signal, sys, termios, time

mode, events, gate, *command = sys.argv[1:]


def say(text):
    with open(events, "a") as file:
        file.write(text + "\n")


os.setsid()
fcntl.ioctl(0, termios.TIOCSCTTY, 0)
signal.signal(signal.SIGINT, lambda *_: None)
signal.signal(signal.SIGTTOU, signal.SIG_IGN)
pid = os.fork()
if pid == 0:
    if mode == "job":
        os.setpgid(0, 0)
        os.tcsetpgrp(0, os.getpid())
    elif mode == "background":
        # What a shell without job control does for `COMMAND &`.
        signal.signal(signal.SIGINT, signal.SIG_IGN)
        os.dup2(os.open("/dev/null", os.O_RDONLY), 0)
    signal.signal(signal.SIGTTOU, signal.SIG_DFL)
    os.execv(command[0], command)
while True:
    status = os.waitpid(pid, os.WUNTRACED)[1]
    if not os.WIFSTOPPED(status):
        break
    os.tcsetpgrp(0, os.getpgrp())
    say("stopped")
    while not os.path.exists(gate):
        time.sleep(0.01)
    os.tcsetpgrp(0, pid)
    os.killpg(pid, signal.SIGCONT)
if mode == "job":
    os.tcsetpgrp(0, os.getpgrp())
say(f"code {os.waitstatus_to_exitcode(status)}")
time.sleep(120)
