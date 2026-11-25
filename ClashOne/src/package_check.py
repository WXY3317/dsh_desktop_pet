"""Offline frozen-bundle check: no TUN, live providers, tasks or user settings writes."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import traceback


def run(report_path):
    report = {"ok": False, "checks": []}
    try:
        import core
        import startup
        from fluent_ui import Controller, Settings, CountryPriority, LIGHT, DARK
        from PySide6.QtWidgets import QApplication
        from PySide6.QtGui import QIcon, QPixmap
        from PySide6.QtCore import QEvent

        for path in [
            core.CORE_EXE,
            core.ICON_PATH,
            os.path.join(core.DATA_DIR, "geosite.dat"),
            os.path.join(core.DATA_DIR, "geoip.dat"),
        ]:
            assert Path(path).is_file(), "Missing bundled resource: " + Path(path).name
        sources = core.normalize_sources(core.load_settings())
        for source in sources:
            if source["type"] == "file":
                assert Path(source["path"]).is_file(), "Missing bundled subscription"
        report["checks"].append("resources and portable subscriptions")
        app = QApplication([])
        assert not QIcon(core.ICON_PATH).isNull(), "Application icon failed to load"
        for theme in (LIGHT, DARK):
            owner = Controller(preview=True, theme=theme)
            settings = Settings(owner)
            priority = CountryPriority(owner)
            widgets = (owner.orb, owner.details, settings, priority)
            for widget in widgets:
                pixmap = QPixmap(widget.size())
                widget.render(pixmap)
                assert not pixmap.isNull()
            owner.shutdown_now()
            # Delete animated top-level widgets while QApplication is still alive.
            # Otherwise cyclic Python references can defer their destruction past Qt.
            for widget in widgets:
                widget.close()
                widget.deleteLater()
            owner.deleteLater()
            app.sendPostedEvents(None, QEvent.Type.DeferredDelete)
            app.processEvents()
        report["qt_platform"] = app.platformName()
        report["checks"].append("Qt runtime, platform plugin and UI rendering")
        xml = startup.task_xml(
            "S-1-5-21-123", str(Path(core.APP_DIR) / "ClashOne.exe"), None, core.APP_DIR
        )
        assert "python" not in xml.decode("utf-16").lower()
        report["checks"].append("standalone startup task command")
        with tempfile.TemporaryDirectory(prefix="clashone-check-") as folder:
            root = Path(folder)
            for name in ("geoip.dat", "geosite.dat"):
                shutil.copy2(Path(core.DATA_DIR) / name, root / name)
            source = root / "sample.yaml"
            source.write_text(
                "proxies:\n  - name: JP 01\n    type: socks5\n    server: 127.0.0.1\n    port: 9\n",
                encoding="utf-8",
            )
            original = core.DATA_DIR
            try:
                core.DATA_DIR = folder
                config = core.build_config(
                    [{"type": "file", "path": str(source)}], country_priority=["JP", "SG"]
                )
            finally:
                core.DATA_DIR = original
            target = root / "config.yaml"
            target.write_text(config, encoding="utf-8")
            result = subprocess.run(
                [core.CORE_EXE, "-t", "-d", folder, "-f", str(target)],
                capture_output=True,
                timeout=30,
                creationflags=0x08000000,
            )
            assert result.returncode == 0, "Bundled mihomo config check failed"
        report["checks"].append("bundled mihomo executable and offline config validation")
        report["ok"] = True
    except Exception:
        report["error"] = traceback.format_exc()
    Path(report_path).write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
    return 0 if report["ok"] else 1
