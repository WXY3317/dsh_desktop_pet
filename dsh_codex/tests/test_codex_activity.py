import json
import tempfile
import unittest
from datetime import datetime, timezone
from pathlib import Path

from dsh_codex.codex_activity import CodexActivity, activity_record
from dsh_codex.state_bus import CODEX_HOOK_FRESH_SEC, StateBus


class CodexActivityTest(unittest.TestCase):
    def test_metadata_only(self):
        record = activity_record({
            "timestamp": "2026-11-01T07:00:00Z", "type": "response_item",
            "payload": {"type": "function_call", "name": "exec_command",
                        "arguments": "private contents"},
        })
        self.assertEqual(record["event"], "PreToolUse")
        self.assertNotIn("private", json.dumps(record))

    def test_malformed_activity_is_ignored(self):
        self.assertIsNone(activity_record({
            "type": "event_msg", "payload": {"type": "task_started"},
        }))
        self.assertIsNone(activity_record({
            "timestamp": None, "type": "event_msg",
            "payload": {"type": "task_started"},
        }))
        self.assertIsNone(activity_record({
            "timestamp": "not-a-date", "type": "event_msg",
            "payload": {"type": "task_started"},
        }))

    def test_partial_append_stop_and_expiry(self):
        now = datetime(2026, 11, 1, 7, tzinfo=timezone.utc).timestamp()
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            folder = home / "sessions/2026/11/01"
            folder.mkdir(parents=True)
            path = folder / "rollout-test.jsonl"
            start = json.dumps({"timestamp": "2026-11-01T07:00:00Z", "type": "event_msg",
                                "payload": {"type": "task_started"}})
            path.write_text(start + "\n", encoding="utf8")
            bus = StateBus()
            bus._codex_activity = CodexActivity(home)
            def snapshot(at):
                return bus.snapshot(state_dirs=[], agent_dirs=[], now=at,
                                    manual=None, foreground_host=None, follow_apps=True,
                                    follow_events=True, known={"gpt", "deepseek"})
            self.assertEqual(snapshot(now).character, "gpt")
            self.assertEqual(snapshot(now).pose, "listening")
            end = json.dumps({"timestamp": "2026-11-01T07:00:02Z", "type": "event_msg",
                              "payload": {"type": "task_complete"}})
            with path.open("a", encoding="utf8") as fp:
                fp.write(end[:20])
            self.assertEqual(snapshot(now + 2).pose, "listening")
            with path.open("a", encoding="utf8") as fp:
                fp.write(end[20:] + "\n")
            self.assertEqual(snapshot(now + 4).pose, "happy")
            self.assertEqual(snapshot(now + 200).pose, "idle")

    def test_fresh_hook_wins_then_fallback_takes_over(self):
        now = datetime(2026, 11, 1, 7, tzinfo=timezone.utc).timestamp()
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            home = root / "codex"
            state = root / "state"
            folder = home / "sessions/2026/11/01"
            folder.mkdir(parents=True)
            state.mkdir()
            (folder / "rollout-test.jsonl").write_text(json.dumps({
                "timestamp": "2026-11-01T07:00:01Z", "type": "response_item",
                "payload": {"type": "custom_tool_call", "name": "exec"},
            }) + "\n", encoding="utf8")
            (state / "gpt-state.json").write_text(json.dumps({
                "ts": now, "pose": "reading", "event": "PreToolUse",
                "tool": "read_file", "model": "gpt-hook-model",
            }), encoding="utf8")
            bus = StateBus()
            bus._codex_activity = CodexActivity(home)

            def snapshot(at):
                return bus.snapshot(
                    state_dirs=[state], agent_dirs=[], now=at, manual=None,
                    foreground_host=None, follow_apps=True, follow_events=True,
                    known={"gpt", "deepseek"},
                )

            fresh = snapshot(now + 1)
            self.assertEqual(fresh.pose, "reading")
            self.assertEqual(fresh.model, "gpt-hook-model")
            fallback = snapshot(now + CODEX_HOOK_FRESH_SEC + 0.1)
            self.assertEqual(fallback.pose, "running")
            self.assertEqual(fallback.source, "codex-session")


if __name__ == "__main__":
    unittest.main()
