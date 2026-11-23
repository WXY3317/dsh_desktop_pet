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

# 联动气泡里的 {name}：不要写死 "CrossPet"（产品名会漏进「已完成本轮任务」）
CHAR_LABELS = {
    "deepseek": "DeepSeek",
    "claude": "Claude",
    "gpt": "GPT",
    "gemini": "Gemini",
    "glm": "GLM",
    "grok": "Grok",
    "qwen": "Qwen",
    "cursor": "Cursor",
    "current": "AI",
}

# 最近一次桥接角色展示名（agent_link 完成/开始气泡用）
_last_agent_label = "AI"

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
    # 庆祝姿态由换装跟随自己冒角色台词；这里若写成 idle 会再弹一条「xx 已完成本轮」
    "happy": None,
    "proud": None,
    "pat": None,
}


def current_agent_label() -> str:
    """Agent 联动气泡用的展示名（角色名，不是 CrossPet 产品名）。"""
    return str(_last_agent_label or "AI")


def label_for_character(character: str) -> str:
    cid = str(character or "").strip().lower()
    if not cid or cid.startswith("egg-"):
        return "AI"
    if cid in CHAR_LABELS:
        return CHAR_LABELS[cid]
    # gpt-onesie / deepseek-hoodie 等皮肤：取主名前缀
    for key, label in CHAR_LABELS.items():
        if cid.startswith(key):
            return label
    return cid[:1].upper() + cid[1:] if cid else "AI"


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
        cfg = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
        found.append(cfg / "dsh_codex" / "state")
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
        events = Path(config.dir) / "agent-events" / "crosspet.jsonl"
        found = False
        for item in agents:
            if not isinstance(item, dict) or item.get("key") != "crosspet":
                continue
            found = True
            # 旧配置写死了产品名「CrossPet」，改成中性名（运行时再换成角色名）
            if str(item.get("name") or "") in ("", "CrossPet", "crosspet"):
                item["name"] = "AI"
            item.setdefault("path", str(events))
        if not found:
            agents.append(
                {
                    "key": "crosspet",
                    "name": "AI",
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
        char = str(best.get("_character") or "")
        global _last_agent_label
        _last_agent_label = label_for_character(char)
        if pose in POSE_TO_STATE:
            state = POSE_TO_STATE[pose]
        else:
            state = "working" if pose else "idle"
        # happy/proud 等：不写联动态，避免再弹一条「CrossPet 已完成本轮」
        if state is None:
            return
        ts = float(best.get("ts") or time.time())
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
            "name": _last_agent_label,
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
