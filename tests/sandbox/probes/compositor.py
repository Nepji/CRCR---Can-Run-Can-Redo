"""An invisible KWin in a box of its own; its socket is `wayland-0` in the folder argv[1].

No /dev/dri, no /sys, no network, no socket of the host, and the NVIDIA files are covered:
it can only draw in software and never reaches the desktop of the user.
"""
import os
import sys

RUN = "/run/user/1000"
box = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv"]
for path in ("/usr", "/etc"):
    box += ["--ro-bind", path, path]
for name in ("bin", "sbin", "lib", "lib64"):
    box += ["--symlink", "usr/" + name, "/" + name]
box += ["--proc", "/proc", "--tmpfs", "/proc/driver", "--tmpfs", "/proc/bus", "--dev", "/dev"]
box += ["--perms", "1777", "--tmpfs", "/tmp", "--tmpfs", "/var", "--tmpfs", "/home", "--dir", "/home/u"]
box += ["--perms", "0700", "--dir", RUN, "--bind", sys.argv[1], RUN]
for top in ("/usr/lib64", "/usr/lib", "/usr/share", "/usr/bin", "/usr/libexec", "/etc"):
    for folder, folders, files in os.walk(top):
        if any(part in folder for part in ("/modules", "/firmware", "/debug")):
            folders[:] = []
            continue
        for name in list(folders):
            path = folder + "/" + name
            if "nvidia" in name.lower() and not os.path.islink(path):
                box += ["--tmpfs", path]
                folders.remove(name)
        for name in files:
            path, low = folder + "/" + name, name.lower()
            if ("nvidia" in low or low.startswith(("libcuda", "libnv"))) and not os.path.islink(path):
                box += ["--ro-bind", "/dev/null", path]
env = {
    "HOME": "/home/u",
    "USER": "u",
    "PATH": "/usr/bin",
    "LANG": "C.UTF-8",
    "XDG_RUNTIME_DIR": RUN,
    "LIBGL_ALWAYS_SOFTWARE": "1",
    "KWIN_COMPOSE": "Q",
    "__EGL_VENDOR_LIBRARY_FILENAMES": "/usr/share/glvnd/egl_vendor.d/50_mesa.json",
    "VK_DRIVER_FILES": "/nonexistent",
}
for name, value in env.items():
    box += ["--setenv", name, value]
box += ["--", "kwin_wayland", "--virtual", "--width", "800", "--height", "600", "--socket", "wayland-0"]
box += ["--no-lockscreen", "--no-global-shortcuts", "--no-kactivities"]
os.execvp("bwrap", box)
