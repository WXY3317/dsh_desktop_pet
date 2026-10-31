"""把各家额度文件收成名牌下面的一行字。"""

from __future__ import annotations

import time
from datetime import datetime


def _window_label(mins: int) -> str:
    if mins >= 7 * 24 * 60:
        return "本周"
    if mins >= 24 * 60:
        return "今日"
    return f"{max(1, mins // 60)}小时"


def _when(reset_sec: float, now: float) -> str:
    """对齐 CrossPet codex-quota.js when()：24h 内 HH:MM，否则 M/D。"""
    d = datetime.fromtimestamp(reset_sec)
    if reset_sec - now < 86400:
        return f"{d.hour:02d}:{d.minute:02d}"
    return f"{d.month}/{d.day}"


def codex_view(payload: dict, now: float | None = None) -> dict | None:
    """对齐 CrossPet ``codex-quota.js`` view()：双窗口 + 重置时间 + stale 标注。"""
    limits = payload.get("rateLimits") if isinstance(payload, dict) else None
    if not isinstance(limits, dict):
        return None
    now = time.time() if now is None else float(now)
    windows: list[dict] = []
    for key in ("primary", "secondary"):
        win = limits.get(key)
        if not isinstance(win, dict) or not isinstance(win.get("usedPercent"), (int, float)):
            continue
        used = float(win["usedPercent"])
        mins = int(win.get("windowDurationMins") or 0)
        reset = win.get("resetsAt")
        reset_sec = float(reset) if isinstance(reset, (int, float)) and float(reset) > 0 else 0.0
        windows.append(
            {
                "label": _window_label(mins),
                "used": used,
                "reset": reset_sec,
            }
        )
    if not windows:
        return None
    # 过了重置时间的窗口按满额算，不参与「快用完」
    live = [w for w in windows if not w["reset"] or w["reset"] > now]
    max_used = max((w["used"] for w in live), default=0.0)
    marked = False
    parts: list[str] = []
    for w in windows:
        if w["reset"] > 0 and w["reset"] <= now:
            parts.append(f"{w['label']} 剩余 100%")
            continue
        left = max(0, 100 - round(w["used"]))
        s = f"{w['label']} 剩余 {left}%"
        if not marked and w["used"] == max_used and w["reset"] > 0:
            marked = True
            s += f" · {_when(w['reset'], now)} 重置"
        parts.append(s)
    text = " ｜ ".join(parts)
    note = ""
    if payload.get("source") == "stale" and isinstance(payload.get("at"), (int, float)):
        d = datetime.fromtimestamp(float(payload["at"]))
        note = f"{d.hour:02d}:{d.minute:02d} 的数据"
        text += f" · {note}"
    bars = []
    for w in windows:
        bar = {
            "label": w["label"],
            "left": max(0, 100 - round(w["used"])) / 100.0,
        }
        if w["reset"] > 0:
            bar["reset"] = w["reset"]
        bars.append(bar)
    tightest = min((max(0, 100 - round(w["used"])) for w in windows), default=0)
    out = {
        "text": text,
        "low": max_used >= 90,
        "left": tightest / 100.0,
        "windows": windows,
        "bars": bars,
        "source": str(payload.get("source") or "live"),
    }
    if note:
        out["note"] = note
    return out


def summarize_quota(payload: dict | None, now: float | None = None) -> dict | None:
    if not isinstance(payload, dict):
        return None
    # 有 rateLimits 时一律按结构重排（避免旧 text「5小时 剩余 88%」盖住新数）
    view = codex_view(payload, now)
    if view:
        return view
    if isinstance(payload.get("text"), str) and payload["text"].strip():
        left = payload.get("left")
        return {
            "text": payload["text"].strip(),
            "low": bool(payload.get("low")),
            "left": float(left) if isinstance(left, (int, float)) else None,
        }
    return None


def quota_line(parts: list[tuple[str, dict]]) -> str:
    """parts: (角色或来源名, summarize 结果)。"""
    chunks = []
    for name, view in parts:
        if not view or not view.get("text"):
            continue
        chunks.append(f"{name} {view['text']}" if name else view["text"])
    return "  ·  ".join(chunks)
