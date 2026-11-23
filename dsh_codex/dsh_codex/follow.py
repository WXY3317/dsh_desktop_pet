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
    # DeepSeek 桌面版实际进程名是 "DeepSeek Harness.exe"（对齐 CrossPet windows-apps.json）
    "deepseek harness.exe": "deepseek",
    "deepseek harness": "deepseek",
    "deepseek-harness": "deepseek",
    "deepseek.exe": "deepseek",
    "deepseek": "deepseek",
    "gemini.exe": "gemini",
    "gemini": "gemini",
    "antigravity.exe": "gemini",
    "antigravity": "gemini",
    "zcode.exe": "zcode",
    "zcode": "zcode",
    "workbuddy ai.exe": "workbuddy",
    "workbuddy.exe": "workbuddy",
    "workbuddy": "workbuddy",
    "qwen.exe": "qwen",
    "qwen": "qwen",
    "grok.exe": "grok",
    "grok": "grok",
}

HOST_DEFAULTS = {"zcode": "glm", "qwen": "qwen"}

# 多模型宿主：host.json 的 character 常为 null（Cursor Composer/Auto、WorkBuddy 混元……）
# CrossPet 把活写到 current-state.json，由「当前角色」代演，不因别家事件跳角色。
NULL_CHAR_HOSTS = frozenset({"cursor", "workbuddy", "hermes", "qwen", "zcode"})


def host_for_exe(exe: str | None) -> str | None:
    if not exe:
        return None
    return APP_MAP.get(exe.strip().lower())


def event_target(
    event_id: str | None,
    foreground_id: str | None,
    follow_apps: bool,
    follow_events: bool,
    characters: set[str],
    *,
    foreground_blocks: bool = False,
) -> str | None:
    if not follow_events or not event_id or event_id not in characters:
        return None
    # 前台已是某角色，或 Cursor 这类「无角色宿主」占着前台：都别被别家事件抢走
    if follow_apps and (foreground_id in characters or foreground_blocks):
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
    previous: str | None = None,
) -> str:
    """manual 为具体角色 id 时固定不动。auto / 空则按前台和事件决定。"""
    if manual and manual not in ("auto", ""):
        return manual if manual in known or not known else manual

    fg_char = None
    null_host = False
    if foreground_host:
        routed = host_characters.get(foreground_host)
        if routed in known:
            fg_char = routed
        elif foreground_host in known:
            fg_char = foreground_host
        elif HOST_DEFAULTS.get(foreground_host) in known:
            fg_char = HOST_DEFAULTS[foreground_host]
        elif foreground_host in NULL_CHAR_HOSTS and routed is None:
            # Cursor 等：没认出模型 → 保持上一角色（对齐 CrossPet current 代演）
            null_host = True

    sticky = previous if previous and (not known or previous in known) else None
    driven = event_target(
        event_character,
        fg_char,
        follow_apps,
        follow_events,
        known,
        foreground_blocks=null_host,
    )
    if driven:
        return driven
    if follow_apps and fg_char:
        return fg_char
    if follow_apps and null_host and sticky:
        return sticky
    if event_character in known and not (follow_apps and (fg_char or null_host)):
        return event_character
    if fg_char:
        return fg_char
    if sticky:
        return sticky
    return fallback if not known or fallback in known else sorted(known)[0]
