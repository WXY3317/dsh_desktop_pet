"""Tests for Ubuntu 22 / Linux compatibility paths and behavior."""

from __future__ import annotations

import importlib.util
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import launch
from dsh_codex import follow, foreground
from pet import crosspet_integrate as ci
from pet import qt_plugin_sanitizer


def _load_integrate_module():
    root = ci.project_root()
    spec = importlib.util.spec_from_file_location("dsh_tools_integrate", root / "tools" / "integrate.py")
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class LinuxCompatTest(unittest.TestCase):
    def test_qt_plugin_sanitizer_preserves_qt_qpa_platform_on_linux(self):
        with mock.patch.dict(os.environ, {"QT_QPA_PLATFORM": "xcb", "QT_PLUGIN_PATH": "/bad"}, clear=False):
            os.environ.pop("QT_QPA_PLATFORM_PLUGIN_PATH", None)
            with mock.patch.object(qt_plugin_sanitizer.os, "name", "posix"):
                removed = qt_plugin_sanitizer.sanitize_plugin_path()
                self.assertEqual(removed, ("QT_PLUGIN_PATH",))
                self.assertEqual(os.environ.get("QT_QPA_PLATFORM"), "xcb")
                self.assertNotIn("QT_PLUGIN_PATH", os.environ)

    def test_launch_prefers_xcb_under_ubuntu_wayland_with_xwayland(self):
        env = {"WAYLAND_DISPLAY": "wayland-0", "DISPLAY": ":0"}
        with mock.patch.dict(os.environ, env, clear=False):
            os.environ.pop("QT_QPA_PLATFORM", None)
            with mock.patch.object(launch.sys, "platform", "linux"):
                launch.configure_linux_qt_platform()
                self.assertEqual(os.environ.get("QT_QPA_PLATFORM"), "xcb")

    def test_launch_respects_explicit_qt_qpa_platform_on_linux(self):
        env = {"WAYLAND_DISPLAY": "wayland-0", "DISPLAY": ":0", "QT_QPA_PLATFORM": "wayland"}
        with mock.patch.dict(os.environ, env, clear=False):
            with mock.patch.object(launch.sys, "platform", "linux"):
                launch.configure_linux_qt_platform()
                self.assertEqual(os.environ.get("QT_QPA_PLATFORM"), "wayland")

    def test_crosspet_data_dir_uses_xdg_on_linux(self):
        with tempfile.TemporaryDirectory() as tmp:
            with mock.patch.dict(os.environ, {"XDG_DATA_HOME": tmp}, clear=False):
                os.environ.pop("CROSSPET_DATA_DIR", None)
                with mock.patch.object(ci.sys, "platform", "linux"):
                    self.assertEqual(ci.crosspet_data_dir(), Path(tmp) / "CrossPet")

    def test_integrate_rewrites_hooks_for_linux(self):
        mod = _load_integrate_module()
        with tempfile.TemporaryDirectory() as tmp:
            support = Path(tmp) / "CrossPet"
            with mock.patch.object(mod, "SUPPORT", support), \
                 mock.patch.object(mod.os, "name", "posix"), \
                 mock.patch.object(mod.sys, "platform", "linux"):
                data = mod.load_template(mod.REPO / "integrations/codex/hooks.json")
                self.assertTrue((support / "crosspet-hook.py").is_file())
                cmds = [
                    h["command"]
                    for groups in data["hooks"].values()
                    for g in groups
                    for h in g.get("hooks", [])
                ]
                self.assertTrue(cmds)
                for cmd in cmds:
                    self.assertIn("crosspet-hook.py", cmd)
                    self.assertNotIn("Library/Application Support", cmd)

    def test_linux_process_names_mapped(self):
        self.assertEqual(follow.host_for_exe("antigravity"), "gemini")
        self.assertEqual(follow.host_for_exe("deepseek-harness"), "deepseek")
        self.assertEqual(follow.host_for_exe("cursor"), "cursor")

    def test_linux_foreground_handles_no_display_cleanly(self):
        with mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("DISPLAY", None)
            with mock.patch.object(foreground.sys, "platform", "linux"):
                self.assertEqual(foreground.foreground_exe(), "")

    def test_ubuntu_scripts_exist_with_lf_endings(self):
        root = ci.project_root()
        for name in ("run.sh", "setup_ubuntu22.sh"):
            path = root / name
            self.assertTrue(path.is_file(), f"missing {name}")
            raw = path.read_bytes()
            self.assertTrue(raw.startswith(b"#!/usr/bin/env bash\n"))
            self.assertNotIn(b"\r\n", raw, f"{name} must use LF line endings")


if __name__ == "__main__":
    unittest.main()
