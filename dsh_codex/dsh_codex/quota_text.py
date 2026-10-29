"""把各家额度文件收成名牌下面的一行字。"""

from __future__ import annotations

import time


def _window_label(mins: int) -> str:
    if mins >= 7 * 24 * 60:
        return "本周"
    if mins >= 24 * 60:
        return "今日"
    return f"{max(1, mins // 60)}小时"


def codex_view(payload: dict, now: float | None = None) -> dict | None:
    limits = payload.get("rateLimits") if isinstance(payload, dict) else None
    if not isinstance(limits, dict):
        return None
    now = time.time() if now is None else now
    parts = []
    lows = []
    tightest = None
    for key in ("primary", "secondary"):
        win = limits.get(key)
        if not isinstance(win, dict) or not isinstance(win.get("usedPercent"), (int, float)):
            continue
        used = float(win["usedPercent"])
        mins = int(win.get("windowDurationMins") or 0)
        left = max(0, 100 - round(used))
        parts.append(f"{_window_label(mins)} 剩余 {left}%")
        lows.append(used)
        if tightest is None or left < tightest:
            tightest = left
    if not parts:
        return None
    text = " ｜ ".join(parts)
    if payload.get("source") == "stale":
        text += " · 上次的数据"
    return {"text": text, "low": max(lows) >= 90 if lows else False, "left": (tightest or 0) / 100}


def summarize_quota(payload: dict | None, now: float | None = None) -> dict | None:
    if not isinstance(payload, dict):
        return None
    if isinstance(payload.get("text"), str) and payload["text"].strip():
        left = payload.get("left")
        return {
            "text": payload["text"].strip(),
            "low": bool(payload.get("low")),
            "left": float(left) if isinstance(left, (int, float)) else None,
        }
    return codex_view(payload, now)


def quota_line(parts: list[tuple[str, dict]]) -> str:
    """parts: (角色或来源名, summarize 结果)。"""
    chunks = []
    for name, view in parts:
        if not view or not view.get("text"):
            continue
        chunks.append(f"{name} {view['text']}" if name else view["text"])
    return "  ·  ".join(chunks)
