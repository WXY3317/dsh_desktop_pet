# -*- coding: utf-8 -*-
"""PyInstaller 打包入口（onedir）。

不能直接用 launch.py / pet/__main__.py 的相对导入，冻结模式下解析失败。
本入口与 dsh-pet-indesktop 的 packaging/pet_entry.py 对齐，
并保留 dsh_codex 特有的 launch.py 启动前处理（路径消毒、Qt 预加载）。
"""
from __future__ import annotations

import os
import sys
from pathlib import Path


def _bundle_root() -> Path:
    """onedir 模式下 _MEIPASS 指向 _internal；源码模式指向项目根。"""
    return Path(getattr(sys, '_MEIPASS', Path(__file__).resolve().parent.parent))


_ROOT = _bundle_root()
if str(_ROOT) not in sys.path:
    sys.path.insert(0, str(_ROOT))

# Qt 插件路径消毒必须最早（issue #323）
from pet.qt_plugin_sanitizer import sanitize_plugin_path as _sanitize

_sanitize()

# 冻结模式下 DSH 运行时 exe 在 _internal/deepseek_harness_runtime/runtime/ 下，
# PyInstaller 收集的数据文件保持相对结构，__file__ 定位可用，无需额外处理。
# 若 validate_downloads 因打包后路径变化失败，用户可在设置里填 dsh_bin 绝对路径兜底。

from pet.runtime_cleanup import mark_frozen_runtime_dir

mark_frozen_runtime_dir()

if '--uninstall-cleanup' in sys.argv:
    from pet.uninstall_cleanup import main as uninstall_cleanup_main
    sys.exit(uninstall_cleanup_main())

if '--settings' in sys.argv:
    from pet.__main__ import _run_settings
    sys.exit(_run_settings())

if '--ocr-worker' in sys.argv:
    from pet.__main__ import _run_ocr_worker
    sys.exit(_run_ocr_worker())

# launch.py 的 Anaconda-safe Qt 预加载（冻结环境下也执行，无害）
try:
    from launch import prefer_bundled_qt
    prefer_bundled_qt()
except Exception:
    pass

from pet.app import main

if __name__ == '__main__':
    sys.exit(main())
