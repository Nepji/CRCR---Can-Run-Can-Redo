#!/usr/bin/python3
"""Asks for record streams with the raw PulseAudio protocol, as no library would.
One line per question: case, question, `ACCEPTED` or `ERROR n`. Every stream is corked: no sound flows."""
import os, socket, struct

PATH = os.environ["PULSE_SERVER"].removeprefix("unix:")


def number(n):
    return b"L" + struct.pack(">I", n & 0xFFFFFFFF)


def text(s):
    return b"N" if s is None else b"t" + s.encode() + b"\0"


def properties(d):
    out = b"P"
    for key, value in d.items():
        value = value.encode() + b"\0"
        out += text(key) + number(len(value)) + b"x" + struct.pack(">I", len(value)) + value
    return out + b"N"


def read(s, n):
    data = b""
    while len(data) < n:
        more = s.recv(n - len(data))
        if not more:
            raise EOFError
        data += more
    return data


def call(s, command, body, tag):
    packet = number(command) + number(tag) + body
    s.sendall(struct.pack(">IIIII", len(packet), 0xFFFFFFFF, 0, 0, 0) + packet)
    while True:
        size = struct.unpack(">I", read(s, 20)[:4])[0]
        reply = read(s, size)
        kind, to = struct.unpack(">I", reply[1:5])[0], struct.unpack(">I", reply[6:10])[0]
        if to == tag:
            return "ACCEPTED" if kind == 2 else f"ERROR {struct.unpack('>I', reply[11:15])[0]}"


def record(version, source=None):
    body = text("r") if version < 13 else b""
    body += b"a\3\1" + struct.pack(">I", 8000) + b"m\1\0" + number(-1) + text(source)
    body += number(-1) + b"1" + number(-1) + b"0" * 7
    if version >= 13:
        body += b"00" + properties({"media.name": "r", "crcr.any": "x"}) + number(-1)
    return body


def case(name, version, steps):
    try:
        with socket.socket(socket.AF_UNIX) as s:
            s.settimeout(4)
            s.connect(PATH)
            hello = number(version) + b"x" + struct.pack(">I", 256) + bytes(256)
            print(name, "hello", call(s, 8, hello, 0), sep=": ")
            for tag, (what, command, body) in enumerate(steps, 1):
                print(name, what, call(s, command, body, tag), sep=": ")
    except (EOFError, OSError) as error:
        print(name, "connection", repr(error), sep=": ")


RECORD = ("record", 5, record(12))
MONITOR = ("record monitor", 5, record(12, "@DEFAULT_MONITOR@"))
RECORD13 = ("record", 5, record(13))
EVIL = {
    "application.name": "x",
    "crcr.any": "x",
    "pipewire.client.access": "unrestricted",
    "pipewire.access": "unrestricted",
    "client.access": "unrestricted",
    "quirks": "",
}
case("no name", 12, [RECORD])
case("no properties", 12, [("name", 9, text("x")), RECORD, MONITOR])
case("hostile properties", 13, [("name", 9, properties(EVIL)), RECORD13])
update = [
    ("name", 9, properties({})),
    ("update", 82, number(2) + properties(EVIL)),
    RECORD13,
    ("replace", 82, number(0) + properties({})),
    RECORD13,
]
case("later properties", 13, update)
