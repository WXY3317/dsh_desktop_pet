"""合并 CrossPet 状态文件和 dsh Agent JSONL，得到当前该演谁、什么姿态。"""

from __future__ import annotations

import json
from dataclasses import dataclass
from pathlib import Path

from .follow import resolve_character
from .poses import pose_for_agent_record
from .quota_text import quota_line, summarize_quota
from .router import character_for_model

STALE_POSE_SEC = 180
SESSION_KEEP_SEC = 10 * 60


@dataclass
class Snapshot:
    character: str = "deepseek"
    pose: str = "idle"
    tool: str = ""
    event: str = ""
    source: str = ""
    ts: float = 0
    model: str = ""
    sessions: int = 0
    quota: str = ""
    low_quota: bool = False
    quota_left: float | None = None
    line_pose: str = "idle"


class _Tail:
    def __init__(self) -> None:
        self.offset = 0


def _read_json(path: Path) -> dict | None:
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError, UnicodeError):
        return None
    return data if isinstance(data, dict) else None


def load_states(dirs: list[Path]) -> dict[str, dict]:
    """每个角色留时间戳最新的一份 <角色>-state.json。"""
    found: dict[str, dict] = {}
    for folder in dirs:
        if not folder.is_dir():
            continue
        for path in folder.glob("*-state.json"):
            char = path.name[: -len("-state.json")]
            if char.startswith("."):
                continue
            data = _read_json(path)
            if not data:
                continue
            data = dict(data)
            data["_character"] = char
            prev = found.get(char)
            if prev is None or float(data.get("ts") or 0) >= float(prev.get("ts") or 0):
                found[char] = data
    return found


def load_host_characters(dirs: list[Path], now: float) -> dict[str, str | None]:
    hosts: dict[str, str | None] = {}
    for folder in dirs:
        if not folder.is_dir():
            continue
        for path in folder.glob("*-host.json"):
            host = path.name[: -len("-host.json")]
            if host.startswith("."):
                continue
            try:
                age = now - path.stat().st_mtime
            except OSError:
                continue
            if age > 24 * 3600:
                continue
            data = _read_json(path)
            if not data:
                continue
            raw = data.get("character")
            hosts[host] = raw if isinstance(raw, str) and raw else None
    return hosts


def load_sessions(dirs: list[Path], character: str, now: float) -> int:
    count = 0
    for folder in dirs:
        path = folder / f"{character}-sessions.json"
        data = _read_json(path)
        if not data:
            continue
        alive = 0
        for entry in data.values():
            if not isinstance(entry, dict):
                continue
            ts = float(entry.get("ts") or 0)
            if now - ts > SESSION_KEEP_SEC:
                continue
            pose = str(entry.get("pose") or "")
            if pose in ("", "idle", "sleeping"):
                continue
            alive += 1
        count = max(count, alive)
    return count


def load_quotas(dirs: list[Path], now: float) -> tuple[str, bool, float | None]:
    views: list[tuple[str, dict]] = []
    for folder in dirs:
        if not folder.is_dir():
            continue
        for path in folder.glob("*-quota.json"):
            name = path.name[: -len("-quota.json")]
            view = summarize_quota(_read_json(path), now)
            if view:
                views.append((name, view))
    if not views:
        return "", False, None
    low = any(v.get("low") for _, v in views)
    lefts = [v["left"] for _, v in views if isinstance(v.get("left"), float)]
    left = min(lefts) if lefts else None
    return quota_line(views), low, left


def newest_state(states: dict[str, dict]) -> tuple[str | None, dict | None]:
    best_id = None
    best = None
    best_ts = -1.0
    for cid, data in states.items():
        if cid == "current":
            continue
        ts = float(data.get("ts") or 0)
        if ts >= best_ts:
            best_ts = ts
            best_id = cid
            best = data
    return best_id, best


class StateBus:
    def __init__(self) -> None:
        self._tails: dict[Path, _Tail] = {}
        self.agent: dict | None = None

    def poll_files(self, dirs: list[Path]) -> None:
        for folder in dirs:
            if not folder.is_dir():
                continue
            for path in sorted(folder.glob("*.jsonl")):
                self._read_new(path)

    def _read_new(self, path: Path) -> None:
        tail = self._tails.setdefault(path, _Tail())
        try:
            size = path.stat().st_size
        except OSError:
            return
        if size < tail.offset:
            tail.offset = 0
        if size == tail.offset:
            return
        try:
            with path.open("r", encoding="utf-8-sig") as handle:
                handle.seek(tail.offset)
                chunk = handle.read()
                tail.offset = handle.tell()
        except OSError:
            return
        for line in chunk.splitlines():
            line = line.strip()
            if not line:
                continue
            try:
                record = json.loads(line)
            except json.JSONDecodeError:
                continue
            if isinstance(record, dict):
                self._take_agent(record)

    def _take_agent(self, record: dict) -> None:
        pose = pose_for_agent_record(record)
        if not pose:
            return
        model = str(record.get("model") or "")
        mapped = character_for_model(model)
        self.agent = {
            "pose": pose,
            "event": str(record.get("event") or record.get("state") or ""),
            "tool": str(record.get("tool") or ""),
            "ts": float(record.get("ts") or 0),
            "model": model,
            "character": mapped or str(record.get("character") or ""),
            "_from": "agent",
        }

    def snapshot(
        self,
        *,
        state_dirs: list[Path],
        agent_dirs: list[Path],
        now: float,
        manual: str | None,
        foreground_host: str | None,
        follow_apps: bool,
        follow_events: bool,
        known: set[str],
    ) -> Snapshot:
        self.poll_files(agent_dirs)
        states = load_states(state_dirs)
        if self.agent and self.agent.get("character") not in ("", "current", None):
            cid = self.agent["character"]
            prev = states.get(cid)
            if prev is None or float(self.agent.get("ts") or 0) >= float(prev.get("ts") or 0):
                states[cid] = dict(self.agent)
        event_id, _event_state = newest_state(states)
        hosts = load_host_characters(state_dirs, now)
        character = resolve_character(
            manual=manual,
            foreground_host=foreground_host,
            host_characters=hosts,
            event_character=event_id if (not known or event_id in known) else None,
            follow_apps=follow_apps,
            follow_events=follow_events,
            known=known,
        )
        chosen = states.get(character)
        pose = "idle"
        tool = ""
        event = ""
        ts = 0.0
        model = ""
        source = ""
        if chosen:
            pose = str(chosen.get("pose") or "idle")
            tool = str(chosen.get("tool") or "")
            event = str(chosen.get("event") or "")
            # CrossPet 常把下一拍姿态写在 after（工具进行中 pose 还停在 thinking）
            after = str(chosen.get("after") or "")
            if after and after not in ("", "idle") and pose in ("thinking", "listening", "busy"):
                pose = after
            ts = float(chosen.get("ts") or 0)
            model = str(chosen.get("model") or "")
            source = str(chosen.get("_from") or "state")
            if pose not in ("idle", "sleeping", "happy", "proud") and now - ts > STALE_POSE_SEC:
                pose = "idle"
        quota, low, left = load_quotas(state_dirs, now)
        sessions = load_sessions(state_dirs, character, now)
        line_pose = "busy" if sessions >= 2 and pose not in ("idle", "sleeping") else pose
        return Snapshot(
            character=character,
            pose=pose,
            tool=tool,
            event=event,
            source=source,
            ts=ts,
            model=model,
            sessions=sessions,
            quota=quota,
            low_quota=low,
            quota_left=left,
            line_pose=line_pose,
        )
