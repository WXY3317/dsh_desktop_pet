"""Asynchronously mirror Codex activity from running WSL distributions.

The Windows pet cannot receive hooks installed in WSL. This bridge discovers
Codex homes through the WSL UNC share and reuses the bounded session-log reader.
Only derived activity metadata leaves the worker thread.
"""
from __future__ import annotations

import logging
import json
import os
import subprocess
import threading
import time
from pathlib import Path

from .codex_activity import CodexActivity
from .paths import state_dir
from .poses import pose_for_agent_record

log = logging.getLogger("dsh-pet-standalone.wsl-codex")

DISCOVERY_SEC = 15.0
EMPTY_DISCOVERY_SEC = 5.0
POLL_SEC = 1.0


def decode_distro_list(raw: bytes) -> list[str]:
    """Decode ``wsl.exe --list`` output (UTF-16 on some Windows builds)."""
    if not raw:
        return []
    encodings = ("utf-16-le", "utf-8-sig", "gb18030") if b"\x00" in raw else ("utf-8-sig", "gb18030")
    text = ""
    for encoding in encodings:
        try:
            text = raw.decode(encoding)
            break
        except UnicodeDecodeError:
            continue
    found: list[str] = []
    for line in text.replace("\x00", "").splitlines():
        name = line.strip().lstrip("*").strip()
        if name and name not in found:
            found.append(name)
    return found


def running_distros() -> list[str]:
    if os.name != "nt":
        return []
    flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
    try:
        proc = subprocess.run(
            ["wsl.exe", "--list", "--running", "--quiet"],
            capture_output=True, timeout=3.0, check=False,
            creationflags=flags,
        )
    except (OSError, subprocess.TimeoutExpired):
        return []
    return decode_distro_list(proc.stdout) if proc.returncode == 0 else []


def codex_homes_under(root: Path) -> list[tuple[str, Path]]:
    """Return ``(linux user, .codex home)`` pairs below one distro root."""
    found: list[tuple[str, Path]] = []
    candidates: list[tuple[str, Path]] = [("root", root / "root" / ".codex")]
    try:
        candidates.extend((p.name, p / ".codex") for p in (root / "home").iterdir() if p.is_dir())
    except OSError:
        pass
    for user, home in candidates:
        try:
            if (home / "sessions").is_dir():
                found.append((user, home))
        except OSError:
            continue
    return found


class WslCodexBridge:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._latest: dict | None = None
        self._readers: dict[tuple[str, str], CodexActivity] = {}
        self._stop = threading.Event()
        self._thread: threading.Thread | None = None
        self._published_key: tuple | None = None
        if os.name == "nt" and os.environ.get("DSH_CODEX_DISABLE_WSL_BRIDGE") != "1":
            self._thread = threading.Thread(target=self._loop, name="wsl-codex-bridge", daemon=True)
            self._thread.start()

    def poll(self, now: float) -> dict | None:
        with self._lock:
            value = dict(self._latest) if self._latest else None
        if value and 0 <= now - float(value.get("ts") or 0) <= 180:
            return value
        return None

    def stop(self) -> None:
        self._stop.set()
        thread = self._thread
        if thread is not None and thread is not threading.current_thread():
            thread.join(timeout=2.0)

    def _discover(self) -> None:
        readers: dict[tuple[str, str], CodexActivity] = {}
        for distro in running_distros():
            roots = [Path(f"//wsl.localhost/{distro}"), Path(f"//wsl$/{distro}")]
            homes: list[tuple[str, Path]] = []
            for root in roots:
                homes = codex_homes_under(root)
                if homes:
                    break
            for user, home in homes:
                key = (distro, user)
                previous = self._readers.get(key)
                # A distro can be reinstalled or its Linux user home moved while
                # retaining the same distro/user labels. Do not keep polling the
                # stale UNC path in that case.
                readers[key] = (
                    previous
                    if previous is not None and Path(previous.home) == home
                    else CodexActivity(home)
                )
        if set(readers) != set(self._readers):
            labels = ", ".join(f"{d}/{u}" for d, u in readers) or "none"
            log.info("WSL Codex 同步目标: %s", labels)
        self._readers = readers

    def _loop(self) -> None:
        next_discovery = 0.0
        while not self._stop.is_set():
            now = time.time()
            if now >= next_discovery:
                self._discover()
                next_discovery = now + (DISCOVERY_SEC if self._readers else EMPTY_DISCOVERY_SEC)
            candidates: list[dict] = []
            rediscover = False
            for (distro, user), reader in list(self._readers.items()):
                try:
                    item = reader.poll(now)
                except Exception:
                    log.debug("读取 WSL Codex 会话失败: %s/%s", distro, user, exc_info=True)
                    rediscover = True
                    continue
                if item:
                    item = dict(item)
                    item.update({"_from": "codex-wsl", "wsl_distro": distro, "wsl_user": user})
                    candidates.append(item)
            latest = max(candidates, key=lambda item: float(item.get("ts") or 0), default=None)
            with self._lock:
                self._latest = latest
            if rediscover:
                # UNC shares disappear immediately when WSL restarts. Retry
                # discovery on the next loop instead of waiting the full period.
                next_discovery = 0.0
            if latest:
                self._publish(latest)
            self._stop.wait(POLL_SEC)

    def _publish(self, activity: dict) -> None:
        """Atomically hand WSL activity to the normal Windows state pipeline."""
        key = (
            float(activity.get("ts") or 0), str(activity.get("event") or ""),
            str(activity.get("tool") or ""), str(activity.get("wsl_distro") or ""),
            str(activity.get("wsl_user") or ""),
        )
        if key == self._published_key:
            return
        record = dict(activity)
        record["pose"] = pose_for_agent_record(record)
        target = state_dir() / "gpt-wsl-state.json"
        temp = target.with_name(".gpt-wsl-state.tmp")
        try:
            target.parent.mkdir(parents=True, exist_ok=True)
            temp.write_text(json.dumps(record, ensure_ascii=False), encoding="utf-8")
            temp.replace(target)
        except OSError:
            log.debug("写入 WSL Codex 同步状态失败", exc_info=True)
            return
        self._published_key = key
        log.info(
            "WSL Codex 同步 → %s/%s event=%s tool=%s pose=%s",
            record.get("wsl_distro"), record.get("wsl_user"),
            record.get("event"), record.get("tool"), record.get("pose"),
        )


_shared: WslCodexBridge | None = None
_shared_lock = threading.Lock()


def shared_wsl_codex_bridge() -> WslCodexBridge:
    global _shared
    with _shared_lock:
        if _shared is None:
            _shared = WslCodexBridge()
        return _shared
