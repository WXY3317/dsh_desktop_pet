"""CrossPet 额度探针：不依赖 CrossPet.exe，写入同款 ``*-quota.json``。

- DeepSeek：复用桌宠聊天配置的 API Key → ``deepseek-quota.json``
- Codex/GPT：起本机 ``codex app-server`` 问 ``account/rateLimits/read`` → ``gpt-quota.json``
- Claude / Antigravity：本模块不探，只消费已有文件（mod/插件写入）

失败一律静默；读路径仍走 ``StateBus.load_character_quota`` / ``quota_text``。
"""

from __future__ import annotations

import json
import logging
import os
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path
from typing import Any

log = logging.getLogger("dsh-pet-standalone.crosspet-quota")

PROBE_INTERVAL_SEC = 60.0
WORK_KICK_COOLDOWN_SEC = 20.0
CODEX_TIMEOUT_SEC = 15.0


def _own_state_dir() -> Path:
    """本项目自己的 state；GPT 额度只写这里，避免盖掉 CrossPet 的 live 文件。"""
    try:
        from dsh_codex.paths import state_dir

        return state_dir()
    except Exception:
        base = os.environ.get("LOCALAPPDATA")
        if base:
            return Path(base) / "dsh_codex" / "state"
        return Path.home() / ".dsh_codex" / "state"


def _state_write_dirs(*, for_gpt: bool = False) -> list[Path]:
    """写额度文件。GPT 只写本项目目录；DeepSeek 等仍可双写。"""
    if for_gpt:
        return [_own_state_dir()]
    dirs: list[Path] = []
    try:
        from dsh_codex.paths import crosspet_state_dirs, state_dir

        for folder in crosspet_state_dirs():
            dirs.append(folder)
        own = state_dir()
        if own not in dirs:
            dirs.append(own)
    except Exception:
        base = os.environ.get("LOCALAPPDATA")
        if base:
            dirs.append(Path(base) / "CrossPet" / "state")
            dirs.append(Path(base) / "dsh_codex" / "state")
    out: list[Path] = []
    for d in dirs:
        if d not in out:
            out.append(d)
    return out or [_own_state_dir()]


def _atomic_write(path: Path, payload: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(path.suffix + f".{os.getpid()}.tmp")
    raw = json.dumps(payload, ensure_ascii=False)
    tmp.write_text(raw, encoding="utf-8")
    tmp.replace(path)


def write_quota(name: str, payload: dict) -> None:
    """写额度；gpt 不写进 CrossPet/state，避免用过期 text 盖住那边。"""
    for folder in _state_write_dirs(for_gpt=(name == "gpt")):
        try:
            _atomic_write(folder / f"{name}-quota.json", payload)
        except OSError:
            log.debug("写 %s-quota 失败: %s", name, folder, exc_info=True)


# ---------------- DeepSeek ----------------


def _deepseek_credentials(config) -> tuple[str, str, bool]:
    """返回 (base_url, api_key, verify_ssl)；拿不到 key 则 ("", "", True)。"""
    try:
        settings = config.chat_settings()
        provider = settings.active_config
        key = config.resolve_api_key(provider) if hasattr(config, "resolve_api_key") else ""
        base = str(getattr(provider, "base_url", "") or "").strip()
        verify = bool(getattr(provider, "verify_ssl", True))
        # 非 DeepSeek 端点也能查 /user/balance（兼容网关）；没 key 就算了
        return base or "https://api.deepseek.com", str(key or ""), verify
    except Exception:
        return "", "", True


def probe_deepseek(config) -> dict | None:
    base, key, verify = _deepseek_credentials(config)
    if not key:
        return None
    try:
        from .island import balance as balance_mod

        info = balance_mod.fetch_balance(base, key, timeout=8.0, verify_ssl=verify)
        text = balance_mod.format_balance(info)
        try:
            total = float(info.get("total") or 0)
        except (TypeError, ValueError):
            total = 0.0
        low = total < 5.0
        payload = {
            "text": text,
            "low": low,
            "left": None if total <= 0 else min(1.0, total / 20.0),
            "balance": total,
            "source": "dsh_codex",
            "at": int(time.time()),
        }
        write_quota("deepseek", payload)
        return payload
    except Exception as exc:
        log.debug("DeepSeek 额度探针失败: %s", exc)
        return None


# ---------------- Codex / GPT ----------------


def _looks_like_codex_cli(exe: Path) -> bool:
    """对齐 CrossPet LooksLikeCli：旁边有 Electron 壳文件的是 GUI，不能起。"""
    parent = exe.resolve().parent
    for marker in ("resources.pak", "ffmpeg.dll", "icudtl.dat", "chrome_100_percent.pak"):
        if (parent / marker).is_file():
            return False
    return True


def _codex_bin_from_running() -> str | None:
    """对齐 CrossPet：Codex 桌面版开着时，用它自带的命令行 codex.exe。"""
    if os.name != "nt":
        return None
    try:
        import psutil  # type: ignore
    except ImportError:
        psutil = None
    if psutil is not None:
        try:
            for proc in psutil.process_iter(["name", "exe"]):
                try:
                    name = str(proc.info.get("name") or "").lower()
                    if name not in ("codex.exe", "codex"):
                        continue
                    exe = proc.info.get("exe")
                    if not exe:
                        continue
                    path = Path(exe)
                    if path.is_file() and _looks_like_codex_cli(path):
                        return str(path)
                except (psutil.Error, OSError, TypeError, ValueError):
                    continue
        except Exception:
            pass
    # 无 psutil：用 tasklist + wmic 兜底太慢；再扫 OpenAI 安装目录
    base = os.environ.get("LOCALAPPDATA")
    if not base:
        return None
    root = Path(base) / "OpenAI" / "Codex" / "bin"
    if not root.is_dir():
        return None
    try:
        candidates = sorted(root.glob("*/codex.exe"), key=lambda p: p.stat().st_mtime, reverse=True)
    except OSError:
        return None
    for path in candidates:
        if path.is_file() and _looks_like_codex_cli(path):
            return str(path)
    return None


def _codex_bin_from_crosspet_settings() -> str | None:
    if os.name == "nt":
        base = os.environ.get("LOCALAPPDATA")
        if not base:
            return None
        path = Path(base) / "CrossPet" / "settings.json"
    elif sys.platform == "darwin":
        path = Path.home() / "Library" / "Application Support" / "CrossPet" / "settings.json"
    else:
        xdg = os.environ.get("XDG_DATA_HOME")
        base_dir = Path(xdg) if xdg else Path.home() / ".local" / "share"
        path = base_dir / "CrossPet" / "settings.json"
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError, UnicodeError):
        return None
    if not isinstance(data, dict):
        return None
    saved = str(data.get("codexBin") or "").strip()
    if saved and Path(saved).is_file() and _looks_like_codex_cli(Path(saved)):
        return saved
    return None


def find_codex_binary() -> str | None:
    """对齐 CrossPet FindBinary：环境变量 → 运行中进程 → CrossPet 缓存 → PATH → npm。"""
    override = os.environ.get("CROSSPET_CODEX_BIN") or os.environ.get("DSH_CODEX_BIN")
    if override and Path(override).is_file() and _looks_like_codex_cli(Path(override)):
        return override
    running = _codex_bin_from_running()
    if running:
        return running
    saved = _codex_bin_from_crosspet_settings()
    if saved:
        return saved
    for name in ("codex.exe", "codex.cmd", "codex"):
        found = shutil.which(name)
        if found and _looks_like_codex_cli(Path(found)):
            return found
    npm = Path(os.environ.get("APPDATA") or "") / "npm" / "codex.cmd"
    if npm.is_file():
        return str(npm)
    return _codex_bin_from_running()  # 再扫一遍 OpenAI\\Codex\\bin


def _codex_rpc(binary: str, timeout: float = CODEX_TIMEOUT_SEC) -> dict | None:
    """起 ``codex app-server``，问 rateLimits；成功返回 rateLimits 字典。"""
    is_cmd = binary.lower().endswith(".cmd")
    if is_cmd:
        args = ["cmd.exe", "/d", "/s", "/c", f'""{binary}" app-server"']
    else:
        args = [binary, "app-server"]
    try:
        proc = subprocess.Popen(
            args,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
            encoding="utf-8",
            errors="replace",
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0) if os.name == "nt" else 0,
        )
    except OSError as exc:
        log.debug("起不来 Codex: %s", exc)
        return None
    try:
        assert proc.stdin is not None and proc.stdout is not None
        proc.stdin.write(
            json.dumps(
                {
                    "id": 1,
                    "method": "initialize",
                    "params": {"clientInfo": {"name": "dsh_codex", "version": "1"}},
                }
            )
            + "\n"
        )
        proc.stdin.write(json.dumps({"method": "initialized"}) + "\n")
        proc.stdin.write(json.dumps({"id": 2, "method": "account/rateLimits/read"}) + "\n")
        proc.stdin.flush()
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            line = proc.stdout.readline()
            if not line:
                if proc.poll() is not None:
                    break
                continue
            line = line.strip()
            if not line.startswith("{"):
                continue
            try:
                msg = json.loads(line)
            except json.JSONDecodeError:
                continue
            if str(msg.get("id")) != "2":
                continue
            if isinstance(msg.get("error"), dict):
                log.debug("Codex 额度错误: %s", msg["error"].get("message"))
                return None
            result = msg.get("result") if isinstance(msg.get("result"), dict) else {}
            by = result.get("rateLimitsByLimitId") if isinstance(result, dict) else None
            if isinstance(by, dict) and isinstance(by.get("codex"), dict):
                return by["codex"]
            rl = result.get("rateLimits") if isinstance(result, dict) else None
            if isinstance(rl, dict):
                return rl
            return None
        return None
    finally:
        try:
            if proc.poll() is None:
                proc.kill()
            proc.wait(timeout=2)
        except Exception:
            pass


def probe_codex() -> dict | None:
    binary = find_codex_binary()
    if not binary:
        return None
    t0 = time.monotonic()
    rate_limits = _codex_rpc(binary)
    ms = int((time.monotonic() - t0) * 1000)
    if not rate_limits:
        return None
    payload: dict[str, Any] = {
        "source": "live",
        "ms": ms,
        "at": int(time.time()),
        "rateLimits": rate_limits,
    }
    # 顺带塞一份 text，StateBus/quota_text 的 codex_view 也能吃 rateLimits
    try:
        from dsh_codex.quota_text import codex_view

        view = codex_view(payload)
        if view:
            payload["text"] = view["text"]
            payload["low"] = bool(view.get("low"))
            if isinstance(view.get("left"), (int, float)):
                payload["left"] = view["left"]
    except Exception:
        pass
    write_quota("gpt", payload)
    return payload


# ---------------- 调度 ----------------


class QuotaProber:
    """后台线程：定期 / 干活时踢一次额度探针。"""

    def __init__(self, config) -> None:
        self.config = config
        self._stop = threading.Event()
        self._kick = threading.Event()
        self._thread: threading.Thread | None = None
        self._last_work_kick = 0.0
        self.last_status: dict[str, Any] = {}

    def start(self) -> None:
        if self._thread and self._thread.is_alive():
            return
        self._stop.clear()
        self._thread = threading.Thread(target=self._loop, name="crosspet-quota", daemon=True)
        self._thread.start()
        log.info("CrossPet 额度探针已启动")

    def stop(self) -> None:
        self._stop.set()
        self._kick.set()

    def kick(self, *, reason: str = "work") -> None:
        """干活事件后提前查一次（带冷却）。"""
        now = time.monotonic()
        if now - self._last_work_kick < WORK_KICK_COOLDOWN_SEC:
            return
        self._last_work_kick = now
        self.last_status["kick_reason"] = reason
        self._kick.set()

    def _loop(self) -> None:
        # 启动后稍等再查，避开冷启动抢 CPU
        self._stop.wait(3.0)
        while not self._stop.is_set():
            try:
                self._run_once()
            except Exception:
                log.debug("额度探针一轮失败", exc_info=True)
            self._kick.clear()
            # 等间隔，或被 kick 提前唤醒
            self._kick.wait(PROBE_INTERVAL_SEC)

    def _run_once(self) -> None:
        ds = probe_deepseek(self.config)
        gpt = probe_codex()
        self.last_status = {
            "at": time.time(),
            "deepseek": bool(ds),
            "gpt": bool(gpt),
            "deepseek_text": (ds or {}).get("text", ""),
            "gpt_text": (gpt or {}).get("text", ""),
            "codex_bin": find_codex_binary() or "",
        }
        if ds or gpt:
            log.info(
                "额度探针 deepseek=%s gpt=%s",
                "ok" if ds else "-",
                "ok" if gpt else "-",
            )


_prober: QuotaProber | None = None


def start_prober(config) -> QuotaProber:
    global _prober
    if _prober is None:
        _prober = QuotaProber(config)
    else:
        _prober.config = config
    _prober.start()
    return _prober


def stop_prober() -> None:
    global _prober
    if _prober is not None:
        _prober.stop()


def kick_prober(*, reason: str = "work") -> None:
    if _prober is not None:
        _prober.kick(reason=reason)


def prober_status() -> dict:
    if _prober is None:
        return {}
    return dict(_prober.last_status)
