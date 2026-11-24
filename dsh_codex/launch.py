"""Hidden launcher: start the full dsh-pet desktop pet with Anaconda-safe Qt boot."""

from __future__ import annotations

import ctypes
import os
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent
MUTEX_NAME = "Local\\dsh_codex_pet_singleton"


def _reload_trigger_path() -> Path:
    if os.name == "nt":
        base = Path(os.environ.get("APPDATA") or (Path.home() / "AppData" / "Roaming"))
    else:
        base = Path(os.environ.get("XDG_CONFIG_HOME") or (Path.home() / ".config"))
    return base / "dsh-pet-standalone" / ".reload-trigger"


def _trigger_stamp(path: Path) -> int:
    try:
        st = path.stat()
        return int(getattr(st, "st_mtime_ns", int(st.st_mtime * 1e9)))
    except OSError:
        return 0


def _kill_worker_tree(proc: subprocess.Popen) -> None:
    if proc.poll() is not None:
        return
    if os.name == "nt":
        try:
            subprocess.run(
                ["taskkill", "/T", "/F", "/PID", str(proc.pid)],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=10,
                creationflags=subprocess.CREATE_NO_WINDOW,
            )
        except Exception:
            try:
                proc.kill()
            except Exception:
                pass
    else:
        try:
            proc.terminate()
            proc.wait(timeout=3)
        except Exception:
            try:
                proc.kill()
            except Exception:
                pass
    try:
        proc.wait(timeout=3)
    except Exception:
        pass


def _run_supervisor() -> int:
    """驻留守护：在用户真实桌面拉起 --worker；检测到 .reload-trigger 变更时自动重启。"""
    trigger = _reload_trigger_path()
    last_stamp = _trigger_stamp(trigger)
    worker_cmd = [sys.executable, str(Path(__file__).resolve()), "--worker", *sys.argv[1:]]
    while True:
        kwargs: dict = {"cwd": str(ROOT)}
        if os.name == "nt":
            kwargs["creationflags"] = subprocess.CREATE_NO_WINDOW
        proc = subprocess.Popen(worker_cmd, **kwargs)
        restarting = False
        try:
            while proc.poll() is None:
                time.sleep(0.5)
                stamp = _trigger_stamp(trigger)
                if stamp != last_stamp:
                    last_stamp = stamp
                    restarting = True
                    _kill_worker_tree(proc)
                    time.sleep(0.3)
                    break
        except KeyboardInterrupt:
            _kill_worker_tree(proc)
            return 0
        if not restarting:
            return int(proc.returncode or 0)


def hide_console() -> None:
    if os.name != "nt":
        return
    hwnd = ctypes.windll.kernel32.GetConsoleWindow()
    if hwnd:
        ctypes.windll.user32.ShowWindow(hwnd, 0)


def acquire_mutex() -> bool:
    """单例：已有实例则退出。先清 LastError，避免 ctypes 中间调用冲掉 ALREADY_EXISTS。"""
    if os.name != "nt":
        return True
    kernel32 = ctypes.windll.kernel32
    ERROR_ALREADY_EXISTS = 183
    kernel32.SetLastError(0)
    handle = kernel32.CreateMutexW(None, False, MUTEX_NAME)
    err = int(kernel32.GetLastError() or 0)
    if not handle:
        return True
    if err == ERROR_ALREADY_EXISTS:
        kernel32.CloseHandle(handle)
        return False
    globals()["_mutex_handle"] = handle
    return True


def prefer_bundled_qt() -> None:
    for key in ("QT_PLUGIN_PATH", "QT_QPA_PLATFORM_PLUGIN_PATH"):
        os.environ.pop(key, None)
    folder = Path(sys.prefix) / "Lib" / "site-packages" / "PySide6"
    shiboken = Path(sys.prefix) / "Lib" / "site-packages" / "shiboken6"
    if not folder.is_dir():
        return
    flags = 0x00000100 | 0x00000800
    if os.name == "nt":
        for name in ("Qt6Core.dll", "Qt6Gui.dll", "Qt6Network.dll", "Qt6Svg.dll", "Qt6Widgets.dll"):
            path = folder / name
            if path.is_file():
                ctypes.WinDLL(str(path), winmode=flags)
    if hasattr(os, "add_dll_directory"):
        os.add_dll_directory(str(folder))
        if shiboken.is_dir():
            os.add_dll_directory(str(shiboken))
    os.environ["PATH"] = str(folder) + os.pathsep + str(shiboken) + os.pathsep + os.environ.get("PATH", "")
    os.environ["QT_QPA_PLATFORM_PLUGIN_PATH"] = str(folder / "plugins" / "platforms")


def _run_worker() -> int:
    os.chdir(ROOT)
    os.environ.pop("QT_QPA_PLATFORM", None)
    hide_console()
    if str(ROOT) not in sys.path:
        sys.path.insert(0, str(ROOT))
    prefer_bundled_qt()
    from pet.qt_plugin_sanitizer import sanitize_plugin_path

    sanitize_plugin_path()
    from pet.__main__ import _main

    return int(_main() or 0)


def main() -> int:
    os.chdir(ROOT)
    os.environ.pop("QT_QPA_PLATFORM", None)
    hide_console()
    if "--worker" in sys.argv[1:]:
        sys.argv = [sys.argv[0], *[a for a in sys.argv[1:] if a != "--worker"]]
        return _run_worker()
    if not acquire_mutex():
        return 0
    return _run_supervisor()


if __name__ == "__main__":
    raise SystemExit(main())
