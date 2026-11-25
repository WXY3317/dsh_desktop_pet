"""Windows source entry point. The production UI is Qt; legacy Tk is test-only."""

import os
import core


def main():
    from fluent_ui import main as run_fluent

    run_fluent()


if __name__ == "__main__":
    try:
        main()
    except Exception:
        import traceback

        os.makedirs(core.LOG_DIR, exist_ok=True)
        with open(os.path.join(core.LOG_DIR, "ui.log"), "a", encoding="utf-8") as log:
            traceback.print_exc(file=log)
        if os.name == "nt":
            import ctypes

            ctypes.windll.user32.MessageBoxW(
                None,
                "界面启动失败，详情见 logs/ui.log。\n首次部署请运行 python -m pip install -r requirements.txt。",
                "ClashOne",
                16,
            )
        raise
