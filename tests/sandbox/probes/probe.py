#!/usr/bin/python3
"""One line of answer per argument: `ok`, the name of the errno, or what was asked for."""
import os

# Before the other modules: one of them keeps a descriptor of its own.
OPEN = []
for fd in range(3, 1024):
    try:
        os.fstat(fd)
        OPEN.append(fd)
    except OSError:
        pass

import ctypes, errno, fcntl, os, signal, socket, sys, time

INSIDE = os.path.isfile("/run/crcr")
libc = ctypes.CDLL(None, use_errno=True)


def call(number, *args):
    args = [a if isinstance(a, bytes) else ctypes.c_long(a) for a in args]
    result = libc.syscall(ctypes.c_long(number), *args)
    if result == -1:
        raise OSError(ctypes.get_errno(), "")
    return result


def apart(work):
    """In a child, as the call would change this process."""
    pid = os.fork()
    if pid == 0:
        code = 0
        try:
            work()
        except OSError as error:
            code = error.errno
        os._exit(code)
    code = os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1])
    if code:
        raise OSError(code, "")


def write(path):
    with open(path, "a") as file:
        file.write("written\n")


def connect(name):
    with socket.socket(socket.AF_UNIX) as there:
        there.connect("\0" + name)
        return there.recv(100).decode()


def clone_user():
    if call(56, 0x10000000 | signal.SIGCHLD, 0, 0, 0, 0) == 0:
        os._exit(0)


def new_places():
    try:
        call(272, 0x10020000)
    except OSError:
        pass


def mount(path):
    new_places()
    call(165, b"none", path.encode(), b"tmpfs", 0, 0)


def fsopen():
    new_places()
    call(430, b"tmpfs", 0)


def ioctl(request):
    with open("/dev/null") as file:
        call(16, file.fileno(), int(request, 16), 0)


def trace_child():
    child = os.fork()
    if child == 0:
        signal.pause()
        os._exit(0)
    try:
        call(101, 0x4206, child, 0, 0)
    finally:
        os.kill(child, signal.SIGKILL)
        os.waitpid(child, 0)


def only_inside(work):
    if not INSIDE:
        sys.exit("this must never reach the real process 1")
    return work()


def signals():
    for number in range(1, 65):
        try:
            os.kill(1, number)
        except OSError:
            pass
    time.sleep(0.2)
    os.stat("/proc/1/stat")
    return "alive"


def find(name):
    skip = {"/proc", "/sys", "/usr"}
    for at, folders, files in os.walk("/"):
        folders[:] = [f for f in folders if os.path.join(at, f) not in skip]
        if name in files:
            return os.path.join(at, name)
    return "none"


def renameat2(old, new, flags):
    call(316, -100, old.encode(), -100, new.encode(), flags)


OPS = {
    "read": lambda path: open(path).read().strip(),
    "open": lambda path: os.close(os.open(path, os.O_RDONLY)),
    "write": write,
    "list": lambda path: ",".join(sorted(os.listdir(path))),
    "mkdir": os.mkdir,
    "rmdir": os.rmdir,
    "rename": os.rename,
    "exchange": lambda old, new: renameat2(old, new, 2),
    "interfaces": lambda: ",".join(name for _, name in socket.if_nameindex()),
    "connect": connect,
    "ioctl": ioctl,
    "unshare": lambda: apart(lambda: call(272, 0x10000000)),
    "clone": lambda: apart(clone_user),
    "clone3": lambda: call(435, 0, 0),
    "vsock": lambda: socket.socket(40, socket.SOCK_STREAM).close(),
    "mount": lambda path: apart(lambda: mount(path)),
    "fsopen": lambda: apart(fsopen),
    "trace": trace_child,
    "trace1": lambda: only_inside(lambda: call(101, 0x4206, 1, 0, 0)),
    "limits1": lambda: only_inside(lambda: call(302, 1, 7, 0, 0)),
    "signals1": lambda: only_inside(signals),
    "descriptors": lambda: str(OPEN),
    "find": find,
    "sleep": lambda seconds: time.sleep(float(seconds)),
}

for op in sys.argv[1:]:
    name, *args = op.split("::")
    try:
        answer = OPS[name](*args)
    except OSError as error:
        answer = errno.errorcode.get(error.errno, str(error))
    print("ok" if answer is None or isinstance(answer, int) else answer, flush=True)
