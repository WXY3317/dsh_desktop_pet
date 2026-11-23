"""前台窗口属于哪个程序（支持 Windows 与 Linux X11/XWayland）。"""

from __future__ import annotations

import os
import re
import shlex
import shutil
import subprocess
import sys
from pathlib import Path

_XPROP_AVAILABLE: bool | None = None


def _linux_foreground_exe() -> str:
    """在 Linux X11 / XWayland 下读取当前前台窗口进程名。"""
    global _XPROP_AVAILABLE
    if not os.environ.get("DISPLAY"):
        return ""
    if _XPROP_AVAILABLE is None:
        _XPROP_AVAILABLE = shutil.which("xprop") is not None
    if not _XPROP_AVAILABLE:
        return ""
    try:
        root = subprocess.run(
            ["xprop", "-root", "_NET_ACTIVE_WINDOW"],
            capture_output=True,
            text=True,
            timeout=0.35,
            check=False,
        )
        if root.returncode != 0:
            return ""
        match = re.search(r"0x[0-9a-fA-F]+", root.stdout or "")
        if not match or int(match.group(0), 16) == 0:
            return ""
        wid = match.group(0)
        prop = subprocess.run(
            ["xprop", "-id", wid, "_NET_WM_PID", "WM_CLASS"],
            capture_output=True,
            text=True,
            timeout=0.35,
            check=False,
        )
        if prop.returncode != 0:
            return ""
        out = prop.stdout or ""
        pid_match = re.search(r"_NET_WM_PID\([^)]*\)\s*=\s*(\d+)", out)
        if pid_match:
            pid = pid_match.group(1)
            comm = Path(f"/proc/{pid}/comm")
            if comm.is_file():
                name = comm.read_text(encoding="utf-8", errors="replace").strip()
                if name:
                    return name
        cls_match = re.search(r'WM_CLASS\([^)]*\)\s*=\s*"([^"]+)"', out)
        if cls_match:
            return cls_match.group(1).strip()
    except (OSError, ValueError, subprocess.SubprocessError):
        return ""
    return ""


def foreground_exe() -> str:
    if sys.platform.startswith("linux"):
        return _linux_foreground_exe()
    if os.name != "nt":
        return ""
    try:
        import ctypes
        from ctypes import wintypes
    except ImportError:
        return ""
    user32 = ctypes.windll.user32
    kernel32 = ctypes.windll.kernel32
    hwnd = user32.GetForegroundWindow()
    if not hwnd:
        return ""
    pid = wintypes.DWORD()
    user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    handle = kernel32.OpenProcess(0x1000, False, pid.value)
    if not handle:
        return ""
    try:
        size = wintypes.DWORD(32768)
        buf = ctypes.create_unicode_buffer(size.value)
        if not kernel32.QueryFullProcessImageNameW(handle, 0, buf, ctypes.byref(size)):
            return ""
        return buf.value.rsplit("\\", 1)[-1]
    finally:
        kernel32.CloseHandle(handle)


def set_autostart(enabled: bool) -> None:
    if sys.platform.startswith("linux"):
        base = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
        desktop = base / "autostart" / "dsh-codex.desktop"
        if enabled:
            desktop.parent.mkdir(parents=True, exist_ok=True)
            root = Path(__file__).resolve().parents[1]
            cmd = f"cd {shlex.quote(str(root))} && exec {shlex.quote(sys.executable)} {shlex.quote(str(root / 'launch.py'))}"
            desktop.write_text(
                "[Desktop Entry]\n"
                "Type=Application\n"
                "Name=DSH Codex Desktop Pet\n"
                f"Exec=/bin/sh -c {shlex.quote(cmd)}\n"
                "Terminal=false\n"
                "X-GNOME-Autostart-enabled=true\n",
                encoding="utf-8",
            )
        elif desktop.is_file():
            desktop.unlink()
        return
    if os.name != "nt":
        return
    import winreg

    key = winreg.OpenKey(
        winreg.HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\Run",
        0,
        winreg.KEY_SET_VALUE,
    )
    try:
        if enabled:
            winreg.SetValueEx(key, "dsh_codex", 0, winreg.REG_SZ, f'"{sys.executable}" -m dsh_codex')
        else:
            try:
                winreg.DeleteValue(key, "dsh_codex")
            except FileNotFoundError:
                pass
    finally:
        winreg.CloseKey(key)
