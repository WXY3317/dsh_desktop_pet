"""在导入 Qt 之前，改用本项目虚拟环境，并先载入 PySide6 自带的 Qt DLL。

Anaconda 启动时会把 Library\\bin 加进 DLL 搜索路径，那里有另一套 Qt6。
PySide6 的模块会先撞上那套 DLL，窗口插件就报「found but could not be loaded」。
这里用完整路径把本环境的 Qt6Core / Qt6Gui / Qt6Widgets 载入进程，之后同名加载会用这一份。
"""

from __future__ import annotations

import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# 只在这份 DLL 自己的目录和 System32 里找它的依赖，避开 Anaconda 的 Qt。
_LOAD_FLAGS = 0x00000100 | 0x00000800
_QT_DLLS = (
    "Qt6Core.dll",
    "Qt6Gui.dll",
    "Qt6Network.dll",
    "Qt6Svg.dll",
    "Qt6Widgets.dll",
)


def reexec_venv() -> None:
    """用 .venv 里的解释器替换当前进程。Anaconda 的 Qt 和 PySide6 不能混用。"""
    if os.name != "nt":
        return
    scripts = ROOT / ".venv" / "Scripts"
    # 已经是无控制台的 pythonw 时不要换成 python.exe，否则窗口模式会变，进程还会直接退出。
    launcher = "pythonw.exe" if Path(sys.executable).name.lower() == "pythonw.exe" else "python.exe"
    venv_py = scripts / launcher
    if not venv_py.is_file():
        venv_py = scripts / "python.exe"
    if not venv_py.is_file():
        return
    try:
        current = Path(sys.executable).resolve()
        target = venv_py.resolve()
    except OSError:
        return
    if current == target:
        return
    os.execv(str(target), [str(target), "-m", "dsh_codex", *sys.argv[1:]])


def prefer_bundled_qt() -> None:
    for key in ("QT_PLUGIN_PATH", "QT_QPA_PLATFORM_PLUGIN_PATH"):
        os.environ.pop(key, None)
    folder = Path(sys.prefix) / "Lib" / "site-packages" / "PySide6"
    shiboken = Path(sys.prefix) / "Lib" / "site-packages" / "shiboken6"
    if not folder.is_dir():
        return
    if os.name == "nt":
        import ctypes

        for name in _QT_DLLS:
            path = folder / name
            if path.is_file():
                ctypes.WinDLL(str(path), winmode=_LOAD_FLAGS)
    if hasattr(os, "add_dll_directory"):
        os.add_dll_directory(str(folder))
        if shiboken.is_dir():
            os.add_dll_directory(str(shiboken))
    os.environ["PATH"] = str(folder) + os.pathsep + str(shiboken) + os.pathsep + os.environ.get("PATH", "")
    os.environ["QT_QPA_PLATFORM_PLUGIN_PATH"] = str(folder / "plugins" / "platforms")
