import json
import os
from pathlib import Path
import runpy
import sys
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
sys.path.insert(0, str(ROOT / "tools"))
import core
import startup
from build_portable import export_settings


class PortableTests(unittest.TestCase):
    def test_frozen_app_root_is_executable_folder(self):
        with (
            patch.object(sys, "frozen", True, create=True),
            patch.object(sys, "executable", r"C:\New PC\ClashOne\ClashOne.exe"),
        ):
            module = runpy.run_path(str(ROOT / "src/core.py"))
        self.assertEqual(module["APP_DIR"], r"C:\New PC\ClashOne")

    def test_relative_subscription_ignores_current_directory_and_survives_save(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(core, "APP_DIR", folder):
            settings = {"sources": [{"type": "file", "path": "subscriptions/test.yaml"}]}
            sources = core.normalize_sources(settings)
            self.assertEqual(sources[0]["path"], os.path.join(folder, "subscriptions", "test.yaml"))
            settings["sources"] = sources
            path = Path(folder) / "settings.json"
            with patch.object(core, "SETTINGS_PATH", str(path)):
                core.save_settings(settings)
            self.assertEqual(
                json.loads(path.read_text())["sources"][0]["path"], "subscriptions/test.yaml"
            )

    def test_personal_export_copies_sources_not_machine_state(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            old = root / "old.yaml"
            old.write_text("proxies: []")
            dest = root / "new"
            dest.mkdir()
            saved = {
                "sources": [{"type": "file", "path": str(old)}],
                "country_priority": ["JP", "US"],
                "secret": "not-for-export",
                "autostart": True,
                "hidden_source_names": ["hidden-provider"],
                "orb_position_qt": {"x": -3000, "y": 100},
            }
            with patch.object(core, "load_settings", return_value=saved):
                export_settings(dest, True)
            data = json.loads((dest / "settings.json").read_text(encoding="utf-8"))
            self.assertFalse(data["autostart"])
            self.assertEqual(data["hidden_source_names"], ["hidden-provider"])
            self.assertNotIn("secret", data)
            self.assertNotIn("orb_position_qt", data)
            self.assertEqual(data["country_priority"], ["JP", "US"])
            self.assertTrue(data["discover_verge"])
            self.assertEqual((dest / data["sources"][0]["path"]).read_text(), "proxies: []")

            clean = root / "clean"
            clean.mkdir()
            with patch.object(core, "load_settings", return_value=saved):
                export_settings(clean, False)
            clean_data = json.loads((clean / "settings.json").read_text(encoding="utf-8"))
            self.assertEqual(clean_data["sources"], [])
            self.assertFalse(clean_data["discover_verge"])

    def test_standalone_startup_has_no_python_or_script(self):
        xml = startup.task_xml("S-1-5-21-123", r"C:\New PC\ClashOne.exe", None, r"C:\New PC")
        root = ET.fromstring(xml)
        ns = {"t": startup.NAMESPACE}
        self.assertEqual(
            root.findtext("t:Actions/t:Exec/t:Command", namespaces=ns), r"C:\New PC\ClashOne.exe"
        )
        self.assertEqual(root.findtext("t:Actions/t:Exec/t:Arguments", namespaces=ns), "--startup")
