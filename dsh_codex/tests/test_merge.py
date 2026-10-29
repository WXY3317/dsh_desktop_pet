import json
import tempfile
import unittest
from pathlib import Path

from dsh_codex.follow import event_target, resolve_character
from dsh_codex.hook import handle
from dsh_codex.poses import pose_for_agent_record, pose_for_event, pose_for_tool
from dsh_codex.quota_text import codex_view, summarize_quota
from dsh_codex.router import character_for_model, character_for_url
from dsh_codex.state_bus import StateBus


class RouterTest(unittest.TestCase):
    def test_models(self):
        self.assertEqual(character_for_model("claude-sonnet-4"), "claude")
        self.assertEqual(character_for_model("gpt-5"), "gpt")
        self.assertEqual(character_for_model("deepseek-chat"), "deepseek")
        self.assertEqual(character_for_model("grok-4"), "grok")
        self.assertEqual(character_for_model("coder-model"), "qwen")
        self.assertIsNone(character_for_model("composer-1"))

    def test_url(self):
        self.assertEqual(character_for_url("https://api.deepseek.com"), "deepseek")
        self.assertEqual(character_for_url("https://api.x.ai/v1"), "grok")


class FollowTest(unittest.TestCase):
    def test_foreground_blocks_other_events(self):
        known = {"claude", "gpt", "deepseek"}
        self.assertIsNone(event_target("deepseek", "claude", True, True, known))
        chosen = resolve_character(
            manual="auto",
            foreground_host="claude",
            host_characters={},
            event_character="deepseek",
            follow_apps=True,
            follow_events=True,
            known=known,
        )
        self.assertEqual(chosen, "claude")

    def test_shell_follows_event(self):
        known = {"claude", "gpt"}
        chosen = resolve_character(
            manual=None,
            foreground_host=None,
            host_characters={},
            event_character="gpt",
            follow_apps=True,
            follow_events=True,
            known=known,
        )
        self.assertEqual(chosen, "gpt")

    def test_manual_wins(self):
        chosen = resolve_character(
            manual="gemini",
            foreground_host="claude",
            host_characters={},
            event_character="gpt",
            follow_apps=True,
            follow_events=True,
            known={"claude", "gpt", "gemini"},
        )
        self.assertEqual(chosen, "gemini")


class PoseTest(unittest.TestCase):
    def test_tools(self):
        self.assertEqual(pose_for_tool("read_file"), "reading")
        self.assertEqual(pose_for_tool("bash"), "running")
        self.assertEqual(pose_for_event("Stop", tool_count=8), "proud")
        self.assertEqual(pose_for_event("PostToolUseFailure"), "oops")

    def test_agent_state_wins(self):
        self.assertEqual(pose_for_agent_record({"state": "attention", "event": "Stop"}), "asking")
        self.assertEqual(pose_for_agent_record({"event": "PreToolUse", "tool": "grep"}), "reading")


class QuotaTest(unittest.TestCase):
    def test_codex_windows(self):
        view = codex_view({"rateLimits": {"primary": {"usedPercent": 20, "windowDurationMins": 300}, "secondary": {"usedPercent": 95, "windowDurationMins": 10080}}})
        self.assertIn("剩余 80%", view["text"])
        self.assertTrue(view["low"])

    def test_text_passthrough(self):
        view = summarize_quota({"text": "余额 ¥12.00", "low": False})
        self.assertEqual(view["text"], "余额 ¥12.00")


class BusTest(unittest.TestCase):
    def test_hook_and_bus_roundtrip(self):
        with tempfile.TemporaryDirectory() as tmp:
            state = Path(tmp) / "state"
            agents = Path(tmp) / "agents"
            handle(
                "cursor",
                json.dumps({"hook_event_name": "PreToolUse", "tool_name": "edit_file", "model": "claude-sonnet", "session_id": "s1"}),
                state=state,
                agents=agents,
                now=1_700_000_000,
            )
            self.assertTrue((state / "claude-state.json").is_file())
            bus = StateBus()
            snap = bus.snapshot(
                state_dirs=[state],
                agent_dirs=[agents],
                now=1_700_000_000,
                manual=None,
                foreground_host=None,
                follow_apps=True,
                follow_events=True,
                known={"claude", "deepseek"},
            )
            self.assertEqual(snap.character, "claude")
            self.assertEqual(snap.pose, "writing")

    def test_foreground_keeps_its_pose(self):
        with tempfile.TemporaryDirectory() as tmp:
            state = Path(tmp)
            (state / "claude-state.json").write_text(json.dumps({"pose": "thinking", "ts": 50, "event": "PreToolUse"}), encoding="utf-8")
            (state / "deepseek-state.json").write_text(json.dumps({"pose": "running", "ts": 80, "event": "PreToolUse"}), encoding="utf-8")
            bus = StateBus()
            snap = bus.snapshot(
                state_dirs=[state],
                agent_dirs=[],
                now=80,
                manual=None,
                foreground_host="claude",
                follow_apps=True,
                follow_events=True,
                known={"claude", "deepseek"},
            )
            self.assertEqual(snap.character, "claude")
            self.assertEqual(snap.pose, "thinking")


if __name__ == "__main__":
    unittest.main()
