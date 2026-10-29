"""把 CrossPet 的状态文件转成 dsh 桌宠的 Agent 联动事件。

读 %LOCALAPPDATA%\\CrossPet\\state\\*-state.json（以及本机 dsh_codex 状态目录），
往桌宠数据目录的 agent-events/crosspet.jsonl 追加六态事件。
桌宠侧请用设置「接入 AI」装好钩子；本模块首次写入时会自动登记 CrossPet 通道。
"""

from __future__ import annotations

import json
import logging
import os
import threading
import time
from pathlib import Path

log = logging.getLogger("dsh-pet-standalone.crosspet")

POSE_TO_STATE = {
    "idle": "idle",
    "sleeping": "sleeping",
    "listening": "thinking",
    "thinking": "thinking",
    "reading": "working",
    "writing": "working",
    "running": "working",
    "searching": "working",
    "drawing": "working",
    "delegating": "working",
    "compact": "working",
    "busy": "working",
    "asking": "attention",
    "oops": "error",
    "surprised": "attention",
    "happy": "idle",
    "proud": "idle",
    "pat": "idle",
}


def _local_app() -> Path:
    base = os.environ.get("LOCALAPPDATA")
    if base:
        return Path(base)
    return Path.home() / "AppData" / "Local"


def crosspet_state_dirs() -> list[Path]:
    found = []
    override = os.environ.get("CROSSPET_STATE_DIR")
    if override:
        found.append(Path(override))
    if os.name == "nt":
        found.append(_local_app() / "CrossPet" / "state")
        found.append(_local_app() / "dsh_codex" / "state")
    else:
        found.append(Path("/tmp/crosspet"))
    return found


def ensure_custom_agent(config) -> None:
    """在 config.json 的 agent_link.custom_agents 里登记 CrossPet，并打开开关。

    AgentLinkManager / 右键菜单读的是扁平 ``agent_link.crosspet``，不只是
    ``enabled["crosspet"]``——两处都写，避免只登记却不开监视。
    """
    try:
        root = config.get("agent_link")
        if not isinstance(root, dict):
            root = {}
        agents = list(root.get("custom_agents") or [])
        if not any(isinstance(a, dict) and a.get("key") == "crosspet" for a in agents):
            events = Path(config.dir) / "agent-events" / "crosspet.jsonl"
            agents.append(
                {
                    "key": "crosspet",
                    "name": "CrossPet",
                    "path": str(events),
                }
            )
            root["custom_agents"] = agents
        enabled = dict(root.get("enabled") or {})
        enabled.setdefault("crosspet", True)
        root["enabled"] = enabled
        root.setdefault("enabled_master", True)
        root["crosspet"] = True
        config.set("agent_link", root)
        config.save()
    except Exception:
        log.debug("登记 CrossPet Agent 失败", exc_info=True)


class CrossPetBridge:
    def __init__(self, config) -> None:
        self.config = config
        self._stop = threading.Event()
        self._thread: threading.Thread | None = None
        self._last: dict[str, tuple[float, str]] = {}
        self._out = Path(config.dir) / "agent-events" / "crosspet.jsonl"

    def start(self) -> None:
        ensure_custom_agent(self.config)
        if self._thread and self._thread.is_alive():
            return
        self._stop.clear()
        self._thread = threading.Thread(target=self._loop, name="crosspet-bridge", daemon=True)
        self._thread.start()

    def stop(self) -> None:
        self._stop.set()

    def _loop(self) -> None:
        while not self._stop.wait(0.35):
            try:
                self._poll()
            except Exception:
                log.debug("CrossPet 桥接轮询失败", exc_info=True)

    def _poll(self) -> None:
        newest: dict[str, dict] = {}
        for folder in crosspet_state_dirs():
            if not folder.is_dir():
                continue
            for path in folder.glob("*-state.json"):
                char = path.name[: -len("-state.json")]
                if char.startswith("."):
                    continue
                try:
                    data = json.loads(path.read_text(encoding="utf-8"))
                except (OSError, json.JSONDecodeError, UnicodeError):
                    continue
                if not isinstance(data, dict):
                    continue
                ts = float(data.get("ts") or path.stat().st_mtime)
                prev = newest.get(char)
                if prev is None or ts >= float(prev.get("ts") or 0):
                    data = dict(data)
                    data["ts"] = ts
                    data["_character"] = char
                    newest[char] = data
        if not newest:
            return
        best = max(newest.values(), key=lambda d: float(d.get("ts") or 0))
        pose = str(best.get("pose") or "idle")
        state = POSE_TO_STATE.get(pose, "working" if pose else "idle")
        ts = float(best.get("ts") or time.time())
        char = str(best.get("_character") or "")
        key = (ts, state, char, str(best.get("tool") or ""))
        last = self._last.get("active")
        if last == key:
            return
        # 过旧的状态不演，避免开机把几小时前的干活动作又播一遍
        if time.time() - ts > 180 and state not in ("idle", "sleeping"):
            state = "idle"
        self._last["active"] = key
        record = {
            "ts": ts,
            "agent": "crosspet",
            "state": state,
            "event": str(best.get("event") or pose),
            "tool": str(best.get("tool") or ""),
            "character": char,
            "model": str(best.get("model") or ""),
        }
        self._out.parent.mkdir(parents=True, exist_ok=True)
        with self._out.open("a", encoding="utf-8") as handle:
            handle.write(json.dumps(record, ensure_ascii=False) + "\n")


_bridge: CrossPetBridge | None = None


def start_bridge(config) -> CrossPetBridge:
    global _bridge
    if _bridge is None:
        _bridge = CrossPetBridge(config)
    _bridge.start()
    return _bridge
