"""前台程序和后台事件谁来决定当前角色。与 CrossPet 的 FollowPolicy 一致。"""

from __future__ import annotations

# 前台进程名 → 宿主 id。宿主再经 <宿主>-host.json 换成真正的角色。
APP_MAP = {
    "claude.exe": "claude",
    "claude": "claude",
    "codex.exe": "gpt",
    "codex": "gpt",
    "chatgpt.exe": "gpt",
    "chatgpt": "gpt",
    "cursor.exe": "cursor",
    "cursor": "cursor",
    "deepseek.exe": "deepseek",
    "deepseek": "deepseek",
    "gemini.exe": "gemini",
    "antigravity.exe": "gemini",
    "zcode.exe": "zcode",
    "workbuddy.exe": "workbuddy",
    "qwen.exe": "qwen",
    "grok.exe": "grok",
}

HOST_DEFAULTS = {"zcode": "glm", "qwen": "qwen"}


def host_for_exe(exe: str | None) -> str | None:
    if not exe:
        return None
    return APP_MAP.get(exe.strip().lower())


def event_target(event_id: str | None, foreground_id: str | None, follow_apps: bool, follow_events: bool, characters: set[str]) -> str | None:
    if not follow_events or not event_id or event_id not in characters:
        return None
    if follow_apps and foreground_id in characters:
        return None
    return event_id


def resolve_character(
    *,
    manual: str | None,
    foreground_host: str | None,
    host_characters: dict[str, str | None],
    event_character: str | None,
    follow_apps: bool,
    follow_events: bool,
    known: set[str],
    fallback: str = "deepseek",
) -> str:
    """manual 为具体角色 id 时固定不动。auto / 空则按前台和事件决定。"""
    if manual and manual not in ("auto", ""):
        return manual if manual in known or not known else manual

    fg_char = None
    if foreground_host:
        routed = host_characters.get(foreground_host)
        if routed in known:
            fg_char = routed
        elif foreground_host in known:
            fg_char = foreground_host
        elif HOST_DEFAULTS.get(foreground_host) in known:
            fg_char = HOST_DEFAULTS[foreground_host]

    driven = event_target(event_character, fg_char, follow_apps, follow_events, known)
    if driven:
        return driven
    if follow_apps and fg_char:
        return fg_char
    if event_character in known and not (follow_apps and fg_char):
        return event_character
    if fg_char:
        return fg_char
    return fallback if not known or fallback in known else sorted(known)[0]
