"""`MODE COMMAND...`: runs COMMAND under a filter; `refuse`: no new user namespace, as on a system without them; `allow`: none."""
import ctypes, os, struct, sys

LD, JEQ, JSET, RET = 0x20, 0x15, 0x45, 0x06
ALLOW, EPERM, ENOSYS = 0x7FFF0000, 0x00050001, 0x00050026
rules = [(RET, 0, 0, ALLOW)]
if sys.argv[1] == "refuse":
    rules = [
        (LD, 0, 0, 0),
        (JEQ, 5, 0, 435),
        (JEQ, 1, 0, 272),
        (JEQ, 0, 2, 56),
        (LD, 0, 0, 16),
        (JSET, 2, 0, 0x10000000),
        (RET, 0, 0, ALLOW),
        (RET, 0, 0, ENOSYS),
        (RET, 0, 0, EPERM),
    ]
code = ctypes.create_string_buffer(b"".join(struct.pack("HBBI", *rule) for rule in rules))


class Program(ctypes.Structure):
    _fields_ = [("len", ctypes.c_ushort), ("filter", ctypes.c_void_p)]


libc = ctypes.CDLL(None, use_errno=True)
program = Program(len(rules), ctypes.addressof(code))
long = ctypes.c_long
if libc.prctl(38, long(1), long(0), long(0), long(0)) or libc.prctl(22, long(2), ctypes.byref(program)):
    sys.exit(f"no filter: {os.strerror(ctypes.get_errno())}")
os.execv(sys.argv[2], sys.argv[2:])
