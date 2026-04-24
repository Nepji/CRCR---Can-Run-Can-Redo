# CanRunCanRedo

A tool for Linux that turns a folder into a sandbox: programs started from it with `crcr run` are meant to run isolated.

**State: skeleton.** The commands exist, but none of them isolates or starts anything yet. Do not use it for protection.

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

Programs that only use ALSA are silent unless the host has the ALSA plugin for PulseAudio.
