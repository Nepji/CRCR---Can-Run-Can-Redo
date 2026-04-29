#!/usr/bin/python3 -I
"""Says the globals of the display on one line and, on the next, whether it gets a window.

With an argument that is the socket, otherwise what a program would use.
"""
import os
import socket
import struct
import sys

path = os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ.get("WAYLAND_DISPLAY", "none"))
if len(sys.argv) > 1:
    path = sys.argv[1]
wire = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
wire.settimeout(10)
# The whole path may be too long for an address.
at = os.open(path, os.O_PATH)
wire.connect(f"/proc/self/fd/{at}")
stream = wire.makefile("rb")


def text(value):
    data = value.encode() + b"\0"
    return struct.pack("=I", len(data)) + data + b"\0" * (-len(data) % 4)


def ask(target, opcode, *body):
    data = b"".join(struct.pack("=I", part) if isinstance(part, int) else part for part in body)
    wire.sendall(struct.pack("=II", target, (8 + len(data)) << 16 | opcode) + data)


def event():
    target, word = struct.unpack("=II", stream.read(8))
    body = stream.read((word >> 16) - 8)
    if target == 1 and word & 0xFFFF == 0:
        sys.exit(f"refused: {body}")
    return target, word & 0xFFFF, body


ask(1, 1, 2)
ask(1, 0, 3)
found = {}
while True:
    target, opcode, body = event()
    if target == 3:
        break
    if (target, opcode) == (2, 0):
        number, length = struct.unpack_from("=II", body)
        found[body[8 : 7 + length].decode()] = number
print(" ".join(sorted(found)), flush=True)

COMPOSITOR, SHELL, SURFACE, SHELL_SURFACE, TOPLEVEL = 4, 5, 6, 7, 8
for new, name in ((COMPOSITOR, "wl_compositor"), (SHELL, "xdg_wm_base")):
    ask(2, 0, found[name], text(name), 1, new)
ask(COMPOSITOR, 0, SURFACE)
ask(SHELL, 2, SHELL_SURFACE, SURFACE)
ask(SHELL_SURFACE, 1, TOPLEVEL)
ask(SURFACE, 6)
while event()[:2] != (SHELL_SURFACE, 0):
    pass
print("window", flush=True)
