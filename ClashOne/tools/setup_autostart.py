"""Enable/disable the current user's ClashOne logon task (one-time UAC)."""

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
import core
import startup


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--disable", action="store_true")
    args = parser.parse_args()
    result_path = Path(core.LOG_DIR) / "autostart-result.json"
    result_path.parent.mkdir(parents=True, exist_ok=True)

    def report(status, **extra):
        result_path.write_text(
            json.dumps({"status": status, **extra}, ensure_ascii=False, indent=2), encoding="utf-8"
        )

    if not core.is_admin():
        report("awaiting-elevation")
        if not core.elevate_and_run(
            str(Path(__file__).resolve()), "--disable" if args.disable else ""
        ):
            report("failed", error="Administrator permission was not granted")
            raise SystemExit(1)
        return
    try:
        enabled = startup.set_enabled(not args.disable)
        settings = core.load_settings()
        settings["autostart"] = enabled
        core.save_settings(settings)
        report("ok", enabled=enabled, task=startup.task_name(startup.user_sid()))
    except Exception as exc:
        report("failed", error=str(exc))
        raise


if __name__ == "__main__":
    main()
