#!/usr/bin/python3 -I
"""Speaks enough X11 to say what a program gets; one line of output for each argument.

display: `$DISPLAY`. many: 20 connections at once. window: maps a window. hold: maps one, writes
`up` and waits at `gate`. fails: how four clients in a row are turned away. once: one of them.
reach=PATH, reach=abstract:NAME: whether a socket answers a connect.
"""
import os
import socket
import struct
import sys
import threading
import time

X0 = "/tmp/.X11-unix/X0"


def read(wire, size):
    data = b""
    while len(data) < size:
        part = wire.recv(size - len(data))
        if not part:
            raise EOFError
        data += part
    return data


def connect():
    """An accepted connection and what the server said about itself."""
    wire = socket.socket(socket.AF_UNIX)
    wire.settimeout(12)
    wire.connect(X0)
    wire.sendall(struct.pack("<BxHHHHxx", 0x6C, 11, 0, 0, 0))
    head = read(wire, 8)
    body = head + read(wire, 4 * struct.unpack_from("<H", head, 6)[0])
    assert head[0] == 1, body
    return wire, body


def window():
    wire, setup = connect()
    base = struct.unpack_from("<I", setup, 12)[0]
    vendor, formats = struct.unpack_from("<H", setup, 24)[0], setup[29]
    root = struct.unpack_from("<I", setup, 40 + (vendor + 3) // 4 * 4 + 8 * formats)[0]
    # CreateWindow, MapWindow, GetWindowAttributes
    wire.sendall(struct.pack("<BBHIIhhHHHHII", 1, 0, 8, base, root, 0, 0, 100, 100, 0, 0, 0, 0))
    wire.sendall(struct.pack("<BxHI", 8, 2, base))
    wire.sendall(struct.pack("<BxHI", 3, 2, base))
    # An event, 2 or more, may come at any time.
    while (answer := read(wire, 32))[0] > 1:
        pass
    assert answer[0] == 1 and answer[26] == 2, answer
    return wire


def many():
    good = []
    threads = [threading.Thread(target=lambda: good.append(connect())) for _ in range(20)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    return str(len(good))


def turned_away():
    # The listener is closed just after the clients of the third failure.
    time.sleep(0.2)
    try:
        connect()
    except ConnectionRefusedError:
        return "refused"
    except (EOFError, ConnectionResetError, BrokenPipeError):
        return "closed"
    return "served"


def reach(name):
    if name.startswith("abstract:"):
        name = "\0" + name.removeprefix("abstract:")
    try:
        socket.socket(socket.AF_UNIX).connect(name)
    except OSError:
        return "shut"
    return "open"


for op in sys.argv[1:]:
    if op == "display":
        said = os.environ.get("DISPLAY", "")
    elif op == "many":
        said = many()
    elif op == "window":
        window().close()
        said = "window"
    elif op == "hold":
        kept = window()
        with open("up", "w") as up:
            up.write(",".join(sorted(os.listdir("/tmp/.X11-unix"))))
        with open("gate") as gate:
            gate.readline()
        said = "held"
    elif op == "once":
        said = turned_away()
    elif op == "fails":
        said = " ".join(turned_away() for _ in range(4))
    else:
        said = reach(op.removeprefix("reach="))
    print(said, flush=True)
