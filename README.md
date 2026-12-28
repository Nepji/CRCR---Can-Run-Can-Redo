<p align="center">
  <img src="design/banner/banner.svg" alt="CanRunCanRedo — Stray Awake. Built while stray dogs were awake" width="800">
</p>

<p align="center">
  A tool for Linux that turns a folder into a sandbox. Programs started from that folder with <code>crcr run</code>
  (Linux programs, and Windows programs through Wine or Proton) run isolated from the rest of your system.
</p>

---

**State: pre-release.** It works on the one tested machine. There is no
package yet and no other distribution is tested.

CRCR greatly reduces the risk from untrusted programs and files. For known malware use a separate virtual machine.

## Quick start
Build `crcr` (see "Build") and put it in your `PATH`. Run it as an ordinary user, not as root.

```
crcr init ~/Box                        # make a folder a sandbox (created if missing)

crcr run ~/Box/tool                    # a Linux program; it must be executable
crcr run ~/Box/tool -- --verbose       # arguments for the program go after --
crcr run --engine wine ~/Box/app.exe   # a Windows program with Wine
crcr engine --list                     # the Wine and Proton versions found
crcr run --engine proton ~/Box/app.exe # with Steam's Proton (proton:NAME if there are several)
crcr engine ~/Box proton               # remember the engine for a folder
crcr run --plan ~/Box/app.exe          # start nothing, show what would happen
```
Copy the program into the sandbox folder first. Installed Windows programs are started from their folder by their path on
drive C:, in single quotes: `crcr run 'C:\Program Files\App\app.exe'`. The first Wine start prepares Windows and takes a
while.

### Limits and access
```
crcr tag ~/Box/game no-net             # no internet for this folder and all below it
crcr tag ~/Box/game no-share           # does not share folders with the rest of the sandbox
crcr untag ~/Box/game no-net
crcr allow ~/Box/game ~/Music          # one path outside, read only; add --rw to allow changes
crcr status                            # sandboxes, limits, access, engine, running programs
crcr stop ~/Box                        # --all: the whole sandbox; --now: do not wait for saving
```
A subfolder that gets its own tags, access or engine also gets its own Windows prefix and home, so programs installed in
the folder above are not there. Such a folder cannot be renamed or replaced from inside the sandbox.

`crcr tag --define NAME [LIMIT...]` makes your own tag. `crcr move-tags` repairs tags after you move or copy folders.
`crcr take-out FILE... --to FOLDER` copies files out of a sandbox without overwriting; they are still untrusted.

### Foreign files and disposable runs
```
crcr open ~/Downloads/letter.pdf       # look at one file from anywhere
crcr run --once ~/Box/tool             # every change is thrown away when the program closes
```
`open` shows a **copy** of the file in your default viewer (a system one), in a sandbox without internet and sound. The
copy is deleted afterwards, so **changes made in the viewer are lost**. It does not start programs or scripts.

`run --once` works only while nothing else runs in that sandbox, and nothing else starts there until it ends. Its limits:
- Changes are held in memory, not on disk. Large writes can fill more than half of the memory, slow the computer or stop
  other programs, and the data may reach the swap area.
- Folders given with `allow` are read only, also those set with `--rw`. `take-out` cannot save the results.
- A disk mounted inside the sandbox folder appears as an empty folder.
- It undoes changes. It does not hide that a program ran, and it is no stronger protection than an ordinary run.

The internet works as usual in a `--once` run, so a program can still send data out.

### Check the system
`crcr doctor` checks each part of the system that a launch needs, says how to fix what is missing, and then tries to get out
of a throwaway test sandbox. It changes nothing on the system. Its limits: Wine, Proton and Xwayland are found but not started,
the self-test covers Linux programs without allowed folders, and it does not show that the internet or sound really work.

`crcr doctor --exe-handler on` sends a double click on a Windows file (`.exe`, `.msi`, `.bat`, `.lnk`, `.url`) in a
sandbox through `crcr`. A file in a path given with `allow --rw` does not start, because a sandboxed program may have
written it: `crcr` opens its window, which says that the file is not in a sandbox, and starts nothing. While such a path
exists, the same happens to a file with a second name (a hard link). `crcr` also opens its window for every Windows file
while the disk of such a path gives an error or the list of access cannot be read. All other files open with the program
chosen before, and `off` takes the change back (run it before you remove `crcr`). Starting such a file from a terminal,
a menu, "Open with" or another program still bypasses the sandbox, and a real double click has not been tested.

Messages are in English or Ukrainian (`CRCR_LANG=en` or `uk`). Help for one command: `crcr COMMAND --help`.

## What is protected
The protection is the same sandbox for every engine; Wine and Proton only run the program and add none.

A sandboxed program cannot read or change your files outside the sandbox folder (except a path you allow), see other
processes, or use the session bus, the host X11 server, the camera or the microphone. It cannot reach services on this
computer or your private networks, or change its own limits.

- **Linux programs** can read the host's `/usr`, so they see which software and versions are installed.
- **Wine and Proton**: programs that share a Windows prefix can attack each other, and 32-bit code reaches more of the
  kernel. Proton's own folder is read only.

## What is not protected
- Flaws in the kernel, graphics driver, display server, sound servers or bubblewrap.
- **Clipboard and screen:** while a program with a window runs, it may be able to read and replace the clipboard, also
  without focus, and to draw over the desktop, a false password prompt included. This depends on the desktop; the sandbox
  does not stop it. Check what you paste into a terminal.
- A program can send out everything it can read, also by DNS, unless `no-net` is set. It can contact public addresses.
- It can damage shared folders of the same sandbox, or leave a program in a folder with weaker limits for you to start
  later (`no-share` closes this). It can fill memory or disk.
- It can learn the real path of the sandbox and your user name.
- Only starts through `crcr` are protected. A double click, a file preview, search indexing or plain `wine` use the same
  files without the sandbox.
- **Sound:** every launch with sound connects to the host's sound server, and `crcr doctor` does so too. Programs talk to a
  private server, not to that one.

## Known limits
- Programs with internet cannot reach this computer or the networks it was in when their sandbox started. A network with
  public addresses that the computer joins later stays open to them until the sandbox ends.
- A point-to-point route without a gateway, as some VPNs set it, closes its whole range, also when these are public
  addresses.
- **Files written through `allow --rw`:** after you take the access away, or rename or move the folder, crcr no longer
  recognises these files and a double click starts them without the sandbox. A `.lnk` or `.url` elsewhere that points
  into such a folder, and a second mount of it, are not caught either, nor is a file elsewhere that had a second name in
  such a folder when a sandbox changed it and then deleted that name. To run one, copy it into a sandbox first.
- Started from a program that forbids new rights (`no_new_privs`, as some services and editors do), crcr refuses internet;
  folders with `no-net` still work.
- Programs that only use ALSA are silent unless the host has the ALSA plugin for PulseAudio.
- Windows programs that replace a file across the edge of a folder with tags, or from drive C:, may lose the old version of
  that file. Keep a copy of important files.
- Gamepads do not work. Browsers, Electron programs, tray icons, file-chooser dialogs of the desktop and Steam programs may
  not work.
- Not tried: real games, anti-cheat, video, Direct3D 12, sound through Proton, `--once` with Proton, NVIDIA graphics.

## Requirements
Needed:
- x86_64, Linux 5.11 or newer with user namespaces, and a normal login session (`XDG_RUNTIME_DIR`).
- **bubblewrap 0.12.0 or newer, not setuid.** Older or setuid versions are refused.

Optional. Tools are looked for in `/usr/bin`, `/usr/sbin`, `/bin` and `/sbin`, not in your `PATH`:

| For | Needs | Without it |
|---|---|---|
| Internet | `pasta` (package `passt`, recent enough for `--dns-host`), `nft` | only `no-net` folders and `open` start |
| Sound | PipeWire 1.3.81 or newer, `wireplumber`, `pactl`, `pacat` | programs run silent |
| Program windows | a Wayland desktop; `Xwayland` for Proton and X11 programs | no windows |
| Windows programs | Wine, or Proton installed by Steam (not Flatpak or Snap) plus `python3` | `.exe` files do not start |
| Fast graphics | an AMD or Intel card | drawn by the processor |

## Build
Rust 1.101.0 with the target `x86_64-unknown-linux-musl`:
```
cargo build --release
cargo test
```
The program is then `target/x86_64-unknown-linux-musl/release/crcr`.

The graphical part is separate and optional. It needs CMake and Qt 6.5 or newer:
```
cmake -S gui -B build/gui
cmake --build build/gui
ctest --test-dir build/gui
```

## Window and Dolphin menu
`crcr-gui FILE` shows the limits before a program starts, lets you choose the engine and a disposable run, and offers to
open a file that is not in a sandbox. It looks for `crcr` in its own folder. It was tested only without a real screen and
with a stand-in for `crcr`; it has not been tried on a real desktop or with a screen reader.

`data/dolphin/crcr.desktop` adds "Open with CRCR" to the file menu of Dolphin. It runs `crcr-gui` from your `PATH`. A real
click in Dolphin has not been tested.

There is no supported way to install either of them yet.

## License
Copyright (C) 2026 Nepji.

CanRunCanRedo (the whole repository, including `src/`, `gui/`, `data/`, `texts/`, `packaging/`, and `design/banner/`) is
free software: you can redistribute it and/or modify it under the terms of the GNU General Public License as published
by the Free Software Foundation, either version 3 of the License, or (at your option) any later version
(`GPL-3.0-or-later`). See [LICENSE](LICENSE) for the full text.

When distributed with Qt 6, Qt itself remains under `LGPL-3.0-only` (see `packaging/portable/README`).
