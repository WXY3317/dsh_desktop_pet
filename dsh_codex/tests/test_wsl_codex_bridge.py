import tempfile
import unittest
from unittest.mock import patch
from pathlib import Path

from dsh_codex.state_bus import load_states
from dsh_codex.wsl_codex_bridge import WslCodexBridge, codex_homes_under, decode_distro_list


class WslCodexBridgeTest(unittest.TestCase):
    def test_decode_utf16_distro_list(self):
        raw = "Ubuntu-22.04\r\nDocker Desktop\r\n".encode("utf-16-le")
        self.assertEqual(decode_distro_list(raw), ["Ubuntu-22.04", "Docker Desktop"])

    def test_discover_user_codex_home(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "home/wxy/.codex/sessions").mkdir(parents=True)
            (root / "home/no-codex").mkdir(parents=True)
            self.assertEqual(codex_homes_under(root), [
                ("wxy", root / "home/wxy/.codex"),
            ])

    def test_publish_uses_separate_gpt_state_and_loads_as_gpt(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            with patch("dsh_codex.wsl_codex_bridge.state_dir", return_value=folder), \
                    patch("dsh_codex.wsl_codex_bridge.os.name", "posix"):
                bridge = WslCodexBridge()
                bridge._publish({
                    "character": "gpt", "event": "PreToolUse", "tool": "exec",
                    "ts": 123.0, "_from": "codex-wsl",
                    "wsl_distro": "Ubuntu-22.04", "wsl_user": "wxy",
                })
            self.assertTrue((folder / "gpt-wsl-state.json").is_file())
            states = load_states([folder])
            self.assertEqual(set(states), {"gpt"})
            self.assertEqual(states["gpt"]["pose"], "running")
            self.assertEqual(states["gpt"]["_from"], "codex-wsl")


if __name__ == "__main__":
    unittest.main()
