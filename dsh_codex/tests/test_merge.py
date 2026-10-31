import json
import tempfile
import unittest
from pathlib import Path

from dsh_codex.follow import event_target, resolve_character
from dsh_codex.hook import handle
from dsh_codex.poses import (
    fish_act_keywords,
    pose_for_agent_record,
    pose_for_event,
    pose_for_tool,
    resolve_display_pose,
)
from dsh_codex.quota_text import codex_view, summarize_quota
from dsh_codex.router import character_for_model, character_for_url
from dsh_codex.state_bus import StateBus, load_character_quota, merge_current_onto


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
        self.assertEqual(pose_for_tool("WebSearch"), "searching")
        self.assertEqual(pose_for_event("Stop", tool_count=8), "proud")
        self.assertEqual(pose_for_event("PostToolUseFailure"), "oops")

    def test_agent_state_wins(self):
        self.assertEqual(pose_for_agent_record({"state": "attention", "event": "Stop"}), "asking")
        self.assertEqual(pose_for_agent_record({"event": "PreToolUse", "tool": "grep"}), "reading")

    def test_resolve_display_pose_prefers_tool(self):
        self.assertEqual(resolve_display_pose("thinking", tool="Read"), "reading")
        self.assertEqual(resolve_display_pose("thinking", tool="Bash"), "running")
        self.assertEqual(resolve_display_pose("listening", tool="WebFetch"), "searching")
        self.assertEqual(resolve_display_pose("writing", tool="Bash"), "writing")  # 已是细姿态不改

    def test_resolve_display_pose_post_tool_keeps_thinking(self):
        # Cursor/CrossPet：工具结束后 pose=thinking 但 tool/after 仍留着类别名
        self.assertEqual(
            resolve_display_pose("thinking", tool="reading", event="PostToolUse"),
            "thinking",
        )
        self.assertEqual(
            resolve_display_pose("thinking", tool="Write", event="AfterTool"),
            "thinking",
        )
        self.assertEqual(
            resolve_display_pose("thinking", tool="Bash", event="PreToolUse"),
            "running",
        )

    def test_fish_keywords_cover_work_poses(self):
        self.assertIn("清点", fish_act_keywords("reading"))
        self.assertIn("写代码", fish_act_keywords("writing"))
        self.assertTrue(any("忙" in k or "点" in k for k in fish_act_keywords("running")))


class QuotaTest(unittest.TestCase):
    def test_codex_windows(self):
        view = codex_view({"rateLimits": {"primary": {"usedPercent": 20, "windowDurationMins": 300}, "secondary": {"usedPercent": 95, "windowDurationMins": 10080}}})
        self.assertIn("剩余 80%", view["text"])
        self.assertTrue(view["low"])

    def test_text_passthrough(self):
        view = summarize_quota({"text": "余额 ¥12.00", "low": False})
        self.assertEqual(view["text"], "余额 ¥12.00")

    def test_character_quota_prefers_own_file(self):
        with tempfile.TemporaryDirectory() as tmp:
            state = Path(tmp)
            (state / "gpt-quota.json").write_text(
                json.dumps({"text": "5小时 剩余 90%", "low": False, "left": 0.9}),
                encoding="utf-8",
            )
            (state / "deepseek-quota.json").write_text(
                json.dumps({"text": "余额 ¥1.00", "low": True}),
                encoding="utf-8",
            )
            text, low, left = load_character_quota([state], "gpt", now=1.0)
            self.assertIn("90%", text)
            self.assertFalse(low)
            self.assertEqual(left, 0.9)
            text2, low2, _ = load_character_quota([state], "deepseek", now=1.0)
            self.assertIn("余额", text2)
            self.assertTrue(low2)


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

    def test_after_and_tool_become_fine_pose(self):
        with tempfile.TemporaryDirectory() as tmp:
            state = Path(tmp)
            (state / "gpt-state.json").write_text(
                json.dumps({
                    "pose": "thinking",
                    "after": "running",
                    "afterTs": 100,
                    "tool": "Bash",
                    "event": "PreToolUse",
                    "ts": 100,
                }),
                encoding="utf-8",
            )
            bus = StateBus()
            snap = bus.snapshot(
                state_dirs=[state],
                agent_dirs=[],
                now=100,
                manual=None,
                foreground_host=None,
                follow_apps=True,
                follow_events=True,
                known={"gpt", "claude"},
            )
            self.assertEqual(snap.character, "gpt")
            # after 留给 Follow 做 DWELL；快照里 pose 仍是思考
            self.assertEqual(snap.pose, "thinking")
            self.assertEqual(snap.after, "running")
            self.assertEqual(snap.tool, "Bash")

    def test_quota_on_snapshot(self):
        with tempfile.TemporaryDirectory() as tmp:
            state = Path(tmp)
            (state / "claude-state.json").write_text(
                json.dumps({"pose": "idle", "ts": 10}), encoding="utf-8"
            )
            (state / "claude-quota.json").write_text(
                json.dumps({"text": "5小时 剩余 70%", "low": False, "left": 0.7}),
                encoding="utf-8",
            )
            bus = StateBus()
            snap = bus.snapshot(
                state_dirs=[state],
                agent_dirs=[],
                now=10,
                manual="claude",
                foreground_host=None,
                follow_apps=True,
                follow_events=True,
                known={"claude"},
            )
            self.assertIn("70%", snap.quota)
            self.assertFalse(snap.low_quota)


class FollowMetaTest(unittest.TestCase):
    def test_fx_pose_survives_busy_rename(self):
        """多会话把立绘改成 busy_left 时，干活姿态仍应留给特效。"""
        work = resolve_display_pose("thinking", tool="Bash", event="PreToolUse")
        self.assertEqual(work, "running")
        # busy 改名是 Follow._tick 的事；这里钉死：fx 用改名前的 work pose
        fx_pose = work
        display = "busy_left"
        self.assertEqual(fx_pose, "running")
        self.assertNotEqual(display, fx_pose)


class CurrentOverlayTest(unittest.TestCase):
    """Cursor 认不出模型时只写 current-state.json；必须叠到当前角色。"""

    def test_merge_current_brings_after(self):
        now = 1_000.0
        chosen = {"pose": "idle", "ts": 10, "event": "Stop"}
        current = {
            "pose": "thinking",
            "event": "PostToolUse",
            "tool": "reading",
            "after": "reading",
            "afterTs": now,
            "ts": now,
        }
        merged = merge_current_onto(chosen, current, now)
        self.assertEqual(merged["after"], "reading")
        self.assertEqual(merged["tool"], "reading")
        self.assertEqual(merged["_from"], "current")

    def test_bus_reads_current_onto_sticky_character(self):
        with tempfile.TemporaryDirectory() as tmp:
            state = Path(tmp)
            (state / "claude-state.json").write_text(
                json.dumps({"pose": "idle", "ts": 10}), encoding="utf-8"
            )
            (state / "current-state.json").write_text(
                json.dumps({
                    "pose": "thinking",
                    "event": "PostToolUse",
                    "tool": "reading",
                    "after": "reading",
                    "afterTs": 100,
                    "ts": 100,
                }),
                encoding="utf-8",
            )
            (state / "cursor-host.json").write_text(
                json.dumps({"character": None, "model": "default", "ts": 100}),
                encoding="utf-8",
            )
            bus = StateBus()
            snap = bus.snapshot(
                state_dirs=[state],
                agent_dirs=[],
                now=100,
                manual=None,
                foreground_host="cursor",
                follow_apps=True,
                follow_events=True,
                known={"claude", "gpt", "deepseek"},
                previous="claude",
            )
            self.assertEqual(snap.character, "claude")
            self.assertEqual(snap.after, "reading")
            self.assertEqual(snap.pose, "thinking")
            self.assertEqual(snap.source, "current")

    def test_cursor_foreground_blocks_other_events(self):
        known = {"claude", "gpt", "deepseek"}
        chosen = resolve_character(
            manual=None,
            foreground_host="cursor",
            host_characters={"cursor": None},
            event_character="gpt",
            follow_apps=True,
            follow_events=True,
            known=known,
            previous="claude",
        )
        self.assertEqual(chosen, "claude")


if __name__ == "__main__":
    unittest.main()
