"""Tests for built-in CrossPet integration tools merged into dsh_codex."""

from __future__ import annotations

import os
import unittest
from unittest import mock

from pet import crosspet_integrate as ci


class CrossPetIntegrateBundledTest(unittest.TestCase):
    def test_crosspet_root_resolves_to_project_root(self):
        with mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("CROSSPET_ROOT", None)
            root = ci.crosspet_root()
        self.assertEqual(root, ci.project_root())
        self.assertTrue((root / "tools" / "integrate.py").is_file())

    def test_required_integration_assets_exist(self):
        root = ci.project_root()
        required = [
            "tools/integrate.py",
            "integrations/crosspet-hook.py",
            "integrations/antigravity/hooks.json",
            "integrations/claude-code/hooks.json",
            "integrations/claude-code/mod/.claude-plugin/plugin.json",
            "integrations/codex/hooks.json",
            "integrations/cursor/hooks.json",
            "integrations/cursor/crosspet-cursor-bridge.py",
            "integrations/deepseek/dsh-plugin-crosspet/lib/index.js",
            "integrations/gemini/hooks.json",
            "integrations/grok/hooks.json",
            "integrations/hermes/crosspet/__init__.py",
            "integrations/qwen/hooks.json",
            "integrations/workbuddy/hooks.json",
        ]
        for rel in required:
            self.assertTrue((root / rel).is_file(), f"missing bundled asset: {rel}")

    def test_run_integrate_installed_succeeds_without_sibling_crosspet(self):
        sibling = ci.project_root().parent / "crosspet"
        self.assertFalse(sibling.exists(), "sibling crosspet folder should be merged and removed")
        res = ci.run_integrate("installed", timeout=20.0)
        self.assertEqual(res.code, 0, res.output)
        self.assertTrue(res.ok, res.output)


if __name__ == "__main__":
    unittest.main()
