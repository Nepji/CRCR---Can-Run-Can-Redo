# CanRunCanRedo

A tool for Linux that turns a folder into a sandbox: programs started from it with `crcr run` are meant to run isolated.

**State: skeleton.** The commands exist, but none of them isolates or starts anything yet. Do not use it for protection.

`crcr open FILE` shows a copy of one file in your default viewer, in a sandbox without network and sound. The copy is
deleted afterwards, so changes made in the viewer are lost.

## Known limits
While a program with a window runs, it may be able to read and replace the clipboard, also without focus, and to draw over
the desktop, a false password prompt included. This depends on the desktop; the sandbox does not stop it.

## Build
Rust 1.101.0 with the target `x86_64-unknown-linux-musl`:
```
cargo build --release
cargo test
```
The graphical part is separate and optional. It needs CMake and Qt 6.5 or newer:
```
cmake -S gui -B build/gui
cmake --build build/gui
ctest --test-dir build/gui
```

## Systems
Support for Linux systems in general is planned; none is supported yet. A system is named here only after it was tested.

## Known limits
- Programs with internet cannot reach this computer or the networks it was in when their sandbox started. A network with public addresses that the computer joins later stays open to them until the sandbox ends.
- A point-to-point route without a gateway, as some VPNs set it, closes its whole range, also when these are public addresses.
- Started from a program that forbids new rights (`no_new_privs`, as some services and editors do), crcr refuses internet; folders with `no-net` still work.
- Programs that only use ALSA are silent unless the host has the ALSA plugin for PulseAudio.
