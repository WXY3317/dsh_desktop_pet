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
# current-state 代演：只认近几分钟内的活（对齐 CrossPet 读 state 的新鲜度）
CURRENT_ACTIVE_SEC = 180
# A healthy command hook is richer than the session-log fallback (model,
# session, after pose, exact tool). Give it priority while it is still fresh.
CODEX_HOOK_FRESH_SEC = 3.0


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
    # CrossPet 钩子捎带的「先演工具再思考」
    after: str = ""
    after_ts: float = 0.0


class _Tail:
    def __init__(self) -> None:
        self.offset = 0


def _read_json(path: Path) -> dict | None:
    # utf-8-sig：兼容 Windows 记事本 / PowerShell Set-Content 带 BOM 的状态文件
    try:
        data = json.loads(path.read_text(encoding="utf-8-sig"))
    except (OSError, json.JSONDecodeError, UnicodeError):
        return None
    return data if isinstance(data, dict) else None


def load_states(dirs: list[Path]) -> dict[str, dict]:
    """每个角色留时间戳最新的一份 <角色>-state.json（含 current）。"""
    found: dict[str, dict] = {}
    for folder in dirs:
        if not folder.is_dir():
            continue
        for path in folder.glob("*-state.json"):
            char = path.name[: -len("-state.json")]
            if char.startswith("."):
                continue
            # The WSL bridge uses a separate file so it never races the native
            # Codex hook writer. Both sources still represent the GPT character.
            if char == "gpt-wsl":
                char = "gpt"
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


def load_character_quota(
    dirs: list[Path], character: str, now: float
) -> tuple[str, bool, float | None]:
    """名牌用：当前角色 ``*-quota.json``；多目录时取 ``at`` 最新的一份。"""
    cid = (character or "").strip()
    names: list[str] = []
    if cid:
        names.append(cid)
        if cid == "gpt":
            names.append("codex")
        elif cid == "codex":
            names.append("gpt")
    best: dict | None = None
    best_at = -1.0
    for folder in dirs:
        if not folder.is_dir():
            continue
        for name in names:
            data = _read_json(folder / f"{name}-quota.json")
            if not data:
                continue
            view = summarize_quota(data, now)
            if not view or not view.get("text"):
                continue
            at = float(data.get("at") or 0)
            # 同刻优先带 rateLimits 的（完整）；否则按 at
            score = at + (0.5 if isinstance(data.get("rateLimits"), dict) else 0.0)
            if score >= best_at:
                best_at = score
                best = view
    if not best:
        return "", False, None
    left = best.get("left")
    return (
        str(best["text"]),
        bool(best.get("low")),
        float(left) if isinstance(left, (int, float)) else None,
    )


def newest_state(states: dict[str, dict]) -> tuple[str | None, dict | None]:
    """换角色用：跳过 current（它只代演姿态，不单独成角色）。"""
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


def _pose_active(data: dict | None, now: float) -> bool:
    if not data:
        return False
    ts = float(data.get("ts") or 0)
    if now - ts > CURRENT_ACTIVE_SEC:
        return False
    pose = str(data.get("pose") or "")
    after = str(data.get("after") or "")
    if after and after not in ("", "idle"):
        return True
    return pose not in ("", "idle", "sleeping")


def merge_current_onto(chosen: dict | None, current: dict | None, now: float) -> dict | None:
    """对齐 CrossPet ``applyCharState('current', s)``：current 叠到当前角色上。

    Cursor Composer/Auto 等认不出的模型只写 current-state.json；若不合并，
    桌宠永远看不到工具 after 姿态。
    """
    if not _pose_active(current, now):
        return chosen
    assert current is not None
    if chosen is None:
        out = dict(current)
        out["_from"] = "current"
        return out
    cur_ts = float(current.get("ts") or 0)
    own_ts = float(chosen.get("ts") or 0)
    own_pose = str(chosen.get("pose") or "idle")
    # current 更新，或本角色已闲着：用 current 的活
    if cur_ts >= own_ts or own_pose in ("idle", "sleeping", "happy", "proud"):
        out = dict(chosen)
        for key in ("pose", "event", "tool", "ts", "after", "afterTs", "model", "host", "session"):
            if key in current:
                out[key] = current[key]
        out["_from"] = "current"
        return out
    return chosen


def refine_pose_fields(chosen: dict) -> tuple[str, str, str, str, float]:
    """从状态字典抽出 pose/tool/event/after/after_ts（不做 after→pose 永久替换）。"""
    pose = str(chosen.get("pose") or "idle")
    tool = str(chosen.get("tool") or "")
    event = str(chosen.get("event") or "")
    after = str(chosen.get("after") or "")
    after_ts = float(chosen.get("afterTs") or chosen.get("after_ts") or 0)
    generic = ("thinking", "listening", "busy", "working", "")
    # 钩子把工具类别写进 tool（Cursor bridge: tool=reading）时，也能收成细姿态
    if tool and pose in (*generic, "idle"):
        # tool 本身已是姿态名
        if tool in (
            "reading", "writing", "running", "searching", "drawing",
            "delegating", "asking", "compact",
        ):
            mapped = tool
        else:
            mapped = pose_for_agent_record({"event": "PreToolUse", "tool": tool})
        if mapped and mapped not in ("thinking", "idle"):
            ev = event.lower()
            active = pose != "idle" or any(
                k in ev for k in ("pretool", "beforetool", "tool", "agent", "posttool")
            )
            if active and not after:
                pose = mapped
    return pose, tool, event, after, after_ts


class StateBus:
    def __init__(self) -> None:
        from .codex_activity import CodexActivity
        from .wsl_codex_bridge import shared_wsl_codex_bridge

        self._codex_activity = CodexActivity()
        self._wsl_codex_activity = shared_wsl_codex_bridge()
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
        previous: str | None = None,
    ) -> Snapshot:
        self.poll_files(agent_dirs)
        states = load_states(state_dirs)
        activities = [
            item for item in (
                self._codex_activity.poll(now),
                self._wsl_codex_activity.poll(now),
            ) if item
        ]
        activity = max(activities, key=lambda item: float(item.get("ts") or 0), default=None)
        if activity:
            activity = dict(activity)
            activity["pose"] = pose_for_agent_record(activity)
            existing = states.get("gpt")
            existing_ts = float(existing.get("ts") or 0) if existing else 0.0
            hook_fresh = bool(
                existing
                and existing.get("_from") != "codex-session"
                and 0 <= now - existing_ts <= CODEX_HOOK_FRESH_SEC
            )
            if not hook_fresh and (existing is None or activity["ts"] > existing_ts):
                states["gpt"] = activity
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
            previous=previous,
        )
        chosen = merge_current_onto(states.get(character), states.get("current"), now)
        pose = "idle"
        tool = ""
        event = ""
        after = ""
        after_ts = 0.0
        ts = 0.0
        model = ""
        source = ""
        if chosen:
            pose, tool, event, after, after_ts = refine_pose_fields(chosen)
            ts = float(chosen.get("ts") or 0)
            model = str(chosen.get("model") or "")
            source = str(chosen.get("_from") or "state")
            # happy/proud 也必须过期：否则 Stop 留下的庆祝态会在其它状态文件一刷新时
            # 再次弹出清单框（用户已无任务仍看见勾选小窗）。
            if pose not in ("idle", "sleeping") and now - ts > STALE_POSE_SEC:
                pose = "idle"
                tool = ""
                after = ""
                after_ts = 0.0
        quota, low, left = load_character_quota(state_dirs, character, now)
        sessions = load_sessions(state_dirs, character, now)
        # current 会话卡也算进多会话忙碌
        if character != "current":
            sessions = max(sessions, load_sessions(state_dirs, "current", now))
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
            after=after,
            after_ts=after_ts,
        )
