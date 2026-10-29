"""钩子入口：python -m dsh_codex.hook <角色或宿主>

从 stdin 读一条 AI 事件，写成 CrossPet 同款状态文件，并追加一条 dsh Agent JSONL。
不读取对话正文。
"""

from __future__ import annotations

import json
import os
import sys
import time
from pathlib import Path

from .paths import agent_events_dir, state_dir
from .poses import BIG_JOB_TOOLS, pose_for_event
from .router import character_for_model, character_for_url

MULTI = {"workbuddy", "zcode", "hermes", "qwen", "cursor"}
SELF_HOSTS = {"claude", "gpt"}
RESET_EVENTS = {"UserPromptSubmit", "BeforeAgent", "Stop", "AfterAgent", "StopFailure", "Interrupt", "StopCancelled"}
BUMP_EVENTS = {"PreToolUse", "BeforeTool"}


def _load_event(raw: str) -> dict:
    raw = (raw or "").strip()
    if not raw:
        return {}
    try:
        data = json.loads(raw)
    except json.JSONDecodeError:
        return {}
    return data if isinstance(data, dict) else {}


def _tool_name(event: dict) -> str:
    call = event.get("toolCall") if isinstance(event.get("toolCall"), dict) else {}
    return str(event.get("tool_name") or call.get("name") or event.get("tool") or "")


def _failed(event: dict) -> bool:
    if event.get("error"):
        return True
    resp = event.get("tool_response")
    if isinstance(resp, dict) and (resp.get("is_error") is True or resp.get("success") is False or resp.get("error")):
        return True
    return False


def resolve_character(argv_character: str, event: dict) -> tuple[str, str]:
    model = str(event.get("model") or "")
    if argv_character == "claude" and not model:
        model = os.environ.get("ANTHROPIC_MODEL", "")
    mapped = character_for_model(model)
    if argv_character == "claude":
        mapped = mapped or character_for_url(os.environ.get("ANTHROPIC_BASE_URL", ""))
    if argv_character in SELF_HOSTS or argv_character in MULTI:
        return (mapped or argv_character), model
    return argv_character, model


def _counts(folder: Path, host: str) -> dict:
    path = folder / f"{host}-turn-tools.json"
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return {}
    return data if isinstance(data, dict) else {}


def _store_counts(folder: Path, host: str, known: dict) -> None:
    folder.mkdir(parents=True, exist_ok=True)
    if len(known) > 64:
        items = sorted(
            known.items(),
            key=lambda kv: float(kv[1].get("ts") or 0) if isinstance(kv[1], dict) else 0,
        )
        known = dict(items[-64:])
    (folder / f"{host}-turn-tools.json").write_text(json.dumps(known), encoding="utf-8")


def handle(
    argv_character: str,
    raw: str,
    *,
    state: Path | None = None,
    agents: Path | None = None,
    now: float | None = None,
) -> dict:
    event = _load_event(raw)
    name = str(event.get("hook_event_name") or event.get("event") or event.get("type") or "")
    tool = _tool_name(event)
    character, model = resolve_character(argv_character, event)
    host = argv_character
    sid = str(event.get("session_id") or event.get("sessionId") or "") or "default"
    folder = state or state_dir()
    known = _counts(folder, host)
    entry = known.get(sid) if isinstance(known.get(sid), dict) else {}
    count = int(entry.get("tools") or 0)
    used = count + 1 if name in BUMP_EVENTS else count
    failed = _failed(event)
    pose = pose_for_event(name, tool, failed=failed, tool_count=used)
    if name in ("Stop", "AfterAgent") and not failed:
        pose = "proud" if count >= BIG_JOB_TOOLS else "happy"
    if name in RESET_EVENTS:
        count = 0
    elif name in BUMP_EVENTS:
        count = used
    known[sid] = {"tools": count, "ts": time.time()}
    _store_counts(folder, host, known)

    ts = now if now is not None else time.time()
    written = {
        "pose": pose,
        "event": name,
        "tool": tool,
        "ts": ts,
        "host": host,
        "model": model,
        "session": "" if sid == "default" else sid,
    }
    if pose:
        folder.mkdir(parents=True, exist_ok=True)
        (folder / f"{character}-state.json").write_text(json.dumps(written, ensure_ascii=False), encoding="utf-8")
        if host in MULTI or host in SELF_HOSTS:
            (folder / f"{host}-host.json").write_text(
                json.dumps({"character": character, "model": model, "ts": ts}, ensure_ascii=False),
                encoding="utf-8",
            )
        if sid != "default":
            sessions_path = folder / f"{character}-sessions.json"
            try:
                sessions = json.loads(sessions_path.read_text(encoding="utf-8"))
            except (OSError, json.JSONDecodeError):
                sessions = {}
            if not isinstance(sessions, dict):
                sessions = {}
            if name == "SessionEnd":
                sessions.pop(sid, None)
            else:
                sessions[sid] = {"pose": pose, "event": name, "ts": ts}
            sessions_path.write_text(json.dumps(sessions, ensure_ascii=False), encoding="utf-8")

    if pose:
        agent_folder = agents or agent_events_dir()
        agent_folder.mkdir(parents=True, exist_ok=True)
        record = {
            "ts": ts,
            "agent": host,
            "event": name,
            "tool": tool,
            "model": model,
            "character": character,
            "pose": pose,
            "state": _agent_state(pose),
        }
        with (agent_folder / f"{host}.jsonl").open("a", encoding="utf-8") as handle_fp:
            handle_fp.write(json.dumps(record, ensure_ascii=False) + "\n")
    return written


def _agent_state(pose: str) -> str:
    if pose == "oops":
        return "error"
    if pose == "asking":
        return "attention"
    if pose == "sleeping":
        return "sleeping"
    if pose in ("idle", "happy", "proud"):
        return "idle"
    if pose in ("listening", "thinking"):
        return "thinking"
    return "working"


def main(argv: list[str] | None = None) -> int:
    args = list(sys.argv[1:] if argv is None else argv)
    character = args[0] if args else "claude"
    handle(character, sys.stdin.read())
    if character == "gemini" and len(args) > 1:
        print("{}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
