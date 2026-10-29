"""python -m dsh_codex"""

from __future__ import annotations

import sys

from .qt_boot import prefer_bundled_qt, reexec_venv

reexec_venv()
prefer_bundled_qt()


def main() -> int:
    try:
        from .app import run
    except ImportError as exc:
        print("缺少界面依赖。请双击 run.bat，它会安装本项目自己的运行环境。")
        print(exc)
        return 1
    return run(sys.argv[1:])


if __name__ == "__main__":
    raise SystemExit(main())
