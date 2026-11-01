"""Read local Codex activity when command hooks do not deliver events.

Only activity metadata is retained; prompts, reasoning and tool arguments are
never copied into pet events. Polling is bounded and runs at most once a second.
"""
from __future__ import annotations

import json
import os
from datetime import datetime, timedelta, timezone
from pathlib import Path


class CodexActivity:
    def __init__(self, home: Path | None = None) -> None:
        self.home = home or Path(os.environ.get("CODEX_HOME") or Path.home() / ".codex")
        self._next_poll = 0.0
        self._files: dict[Path, tuple[int, int, dict | None]] = {}

    def poll(self, now: float) -> dict | None:
        if now < self._next_poll:
            return self._latest(now)
        self._next_poll = now + 1.0
        paths: set[Path] = set()
        # Include yesterday for conversations crossing midnight (UTC or local).
        for day in (datetime.fromtimestamp(now), datetime.fromtimestamp(now, timezone.utc)):
            for delta in (0, 1):
                folder = self.home / "sessions" / (day - timedelta(days=delta)).strftime("%Y/%m/%d")
                paths.update(folder.glob("*.jsonl"))
        recent_paths: set[Path] = set()
        for path in paths:
            try:
                stat = path.stat()
                if now - stat.st_mtime > 180:
                    continue
                recent_paths.add(path)
                old = self._files.get(path)
                if old and old[:2] == (stat.st_mtime_ns, stat.st_size):
                    continue
                offset = old[1] if old and stat.st_size >= old[1] else max(0, stat.st_size - 262144)
                current = old[2] if old else None
                with path.open("rb") as stream:
                    stream.seek(offset)
                    if offset and not old:
                        stream.readline()  # A bounded initial tail may start mid-record.
                    while True:
                        start = stream.tell()
                        line = stream.readline()
                        if not line:
                            break
                        if not line.endswith(b"\n"):
                            stream.seek(start)
                            break
                        try:
                            record = json.loads(line)
                            activity = activity_record(record)
                        except (ValueError, TypeError, AttributeError, KeyError):
                            continue
                        if activity and (not current or activity["ts"] >= current["ts"]):
                            current = activity
                    offset = stream.tell()
                self._files[path] = (stat.st_mtime_ns, offset, current)
            except OSError:
                continue
        # Do not retain every session created today. Only recently modified files
        # can contribute an active state, so keeping older entries wastes memory.
        self._files = {p: entry for p, entry in self._files.items() if p in recent_paths}
        return self._latest(now)

    def _latest(self, now: float) -> dict | None:
        records = [v[2] for v in self._files.values() if v[2] and 0 <= now - v[2]["ts"] <= 180]
        return max(records, key=lambda r: r["ts"], default=None)


def activity_record(record: dict) -> dict | None:
    if not isinstance(record, dict):
        return None
    payload = record.get("payload") or {}
    if not isinstance(payload, dict):
        return None
    kind = record.get("type")
    subtype = payload.get("type")
    event = ""
    tool = ""
    if kind == "event_msg":
        event = {
            "task_started": "UserPromptSubmit", "user_message": "UserPromptSubmit",
            "task_complete": "Stop", "task_completed": "Stop",
            "turn_aborted": "Interrupt",
        }.get(subtype, "")
    elif kind == "response_item":
        if subtype in ("function_call", "custom_tool_call"):
            event, tool = "PreToolUse", str(payload.get("name") or "")
        elif subtype in ("function_call_output", "custom_tool_call_output"):
            event = "PostToolUse"
        elif subtype == "reasoning":
            event = "PostToolUse"
        elif subtype == "message" and payload.get("role") == "assistant":
            event = "Stop" if payload.get("phase") == "final_answer" else "PostToolUse"
    if not event:
        return None
    timestamp = record.get("timestamp")
    if not isinstance(timestamp, str) or not timestamp.strip():
        return None
    try:
        ts = datetime.fromisoformat(timestamp.replace("Z", "+00:00")).timestamp()
    except (ValueError, OverflowError, OSError):
        return None
    return {"character": "gpt", "event": event, "tool": tool, "ts": ts,
            "_from": "codex-session"}
