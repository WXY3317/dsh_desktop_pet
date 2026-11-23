# -*- coding: utf-8 -*-
"""调用内置 ``tools/integrate.py``：接入 / 更新 / 撤销 / 状态。

直接复用已合并进本项目的 ``tools/integrate.py`` 与 ``integrations/`` 模板。
设置页「接入 AI」只做 UI 与结果展示。
"""
from __future__ import annotations

import json
import logging
import os
import shutil
import subprocess
import sys
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any

log = logging.getLogger("dsh-pet-standalone.crosspet-integrate")

# 与 CrossPet ``Pet.Integrations.cs`` IntegrationTargets / SeenKeys 对齐
INTEGRATION_TARGETS: tuple[tuple[str, str, str | None], ...] = (
    ("claude-hooks", "Claude Code（标准钩子）", "所有版本可用，不显示额度"),
    ("claude-mod", "Claude Code 增强版 mod", "能显示额度；终端里要 2.1.287 以上，桌面 App 2.1.286 以上"),
    ("codex", "Codex", "接入后要在 Codex 里用 /hooks 信任一次"),
    ("deepseek", "DeepSeek Harness", "工作状态 + 余额"),
    ("antigravity", "Antigravity", "桌面版和命令行都有效"),
    ("gemini", "Gemini CLI", None),
    ("workbuddy", "WorkBuddy", "按当前模型换角色，没有对应角色的模型由当前角色来演"),
    ("zcode", "ZCode（智谱）", "按会话的模型换角色，GLM 角色没装时由当前角色来演"),
    ("hermes", "Hermes Agent", "按当前模型换角色，没有对应角色的模型由当前角色来演；新开的会话生效"),
    ("cursor", "Cursor", "按当前模型换角色，认不出的模型由当前角色来演；新开的对话生效"),
    ("qwen", "Qwen Code（阿里）", "按当前模型换角色，没有对应角色的模型由当前角色来演；新开的会话生效"),
    ("grok", "Grok Build（xAI）", "新开的会话生效；新文件夹第一次用要在 Grok 里 /hooks-trust 信任一次"),
)

SEEN_KEYS: dict[str, str] = {
    "claude-hooks": "claude",
    "claude-mod": "claude-mod",
    "codex": "gpt",
    "deepseek": "deepseek",
    "gemini": "gemini",
    "antigravity": "antigravity",
    "workbuddy": "workbuddy",
    "zcode": "zcode",
    "hermes": "hermes",
    "qwen": "qwen",
    "cursor": "cursor",
    "grok": "grok",
}

NEVER_SEEN_TIPS: dict[str, str] = {
    "claude-hooks": "新开一个 Claude Code 会话、让它干点活试试",
    "claude-mod": "新开一个会话试试；终端里的 Claude Code 要 2.1.287 以上，公司账号可能禁了 mod，可以改用标准钩子",
    "codex": "在 Codex 里用 /hooks 把 CrossPet 的钩子「信任」一次；如果 Codex 在 WSL 里跑、或者改过 CODEX_HOME，暂时接不上",
    "deepseek": "完全退出 DeepSeek Harness（Windows 包括托盘图标）再打开",
    "gemini": "新开一个 Gemini CLI 会话试试",
    "antigravity": "重开 Antigravity 试试（需要 2.0 以上）",
    "workbuddy": "重开 WorkBuddy、开个新对话试试",
    "zcode": "新开一个 ZCode 会话试试",
    "hermes": "新开一个 Hermes 会话试试",
    "qwen": "新开一个 Qwen Code 会话试试",
    "cursor": "新开一个 Cursor 对话试试",
    "grok": "新开一个 Grok Build 会话试试；在新文件夹里要先用 /hooks-trust 信任这个文件夹（grok -p 不用）",
}

VALID_IDS = frozenset(t[0] for t in INTEGRATION_TARGETS)


@dataclass(frozen=True)
class IntegrateResult:
    ok: bool
    code: int
    output: str
    action: str
    target: str


def project_root() -> Path:
    return Path(__file__).resolve().parents[1]


def crosspet_root() -> Path | None:
    """接入工具根目录：优先环境变量 CROSSPET_ROOT，其次本项目内置目录。"""
    env = os.environ.get("CROSSPET_ROOT")
    if env:
        path = Path(env)
        if (path / "tools" / "integrate.py").is_file():
            return path
    candidates: list[Path] = [project_root()]
    meipass = getattr(sys, "_MEIPASS", None)
    if meipass:
        candidates.append(Path(meipass))
    candidates.append(project_root() / "crosspet")
    candidates.append(project_root().parent / "crosspet")
    for candidate in candidates:
        if (candidate / "tools" / "integrate.py").is_file():
            return candidate
    return None


def crosspet_data_dir() -> Path:
    override = os.environ.get("CROSSPET_DATA_DIR")
    if override:
        return Path(override)
    if sys.platform == "win32":
        base = os.environ.get("LOCALAPPDATA") or str(Path.home() / "AppData" / "Local")
        return Path(base) / "CrossPet"
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Application Support" / "CrossPet"
    xdg = os.environ.get("XDG_DATA_HOME")
    base = Path(xdg) if xdg else Path.home() / ".local" / "share"
    return base / "CrossPet"


def crosspet_state_dir() -> Path:
    override = os.environ.get("CROSSPET_STATE_DIR")
    if override:
        return Path(override)
    if os.name == "nt":
        return crosspet_data_dir() / "state"
    return Path("/tmp/crosspet")


def ai_autostart_enabled() -> bool:
    """与 CrossPet 同口径：存在 ``ai-autostart-off`` 即关闭。"""
    return not (crosspet_data_dir() / "ai-autostart-off").is_file()


def set_ai_autostart(enabled: bool) -> None:
    flag = crosspet_data_dir() / "ai-autostart-off"
    try:
        if enabled:
            if flag.is_file():
                flag.unlink()
        else:
            flag.parent.mkdir(parents=True, exist_ok=True)
            flag.write_text("", encoding="utf-8")
    except OSError:
        log.debug("写 AI 自动出现开关失败", exc_info=True)


def _env_for_integrate() -> dict[str, str]:
    env = dict(os.environ)
    env["PYTHONUTF8"] = "1"
    env["PYTHONIOENCODING"] = "utf-8"
    env.setdefault("CROSSPET_DATA_DIR", str(crosspet_data_dir()))
    env.setdefault("CROSSPET_STATE_DIR", str(crosspet_state_dir()))
    return env


def _python_for_integrate() -> str | None:
    if not getattr(sys, "frozen", False):
        return sys.executable
    for name in ("python", "python3", "py"):
        found = shutil.which(name)
        if found:
            return found
    return None


def run_integrate(*args: str, timeout: float = 45.0) -> IntegrateResult:
    """跑 ``python tools/integrate.py …``；找不到工具时返回失败结果。"""
    root = crosspet_root()
    action = args[0] if args else ""
    target = args[1] if len(args) > 1 else ""
    if root is None:
        return IntegrateResult(
            False,
            1,
            "找不到接入工具 tools/integrate.py。请检查项目文件完整性，"
            "或设置环境变量 CROSSPET_ROOT。",
            action,
            target,
        )
    python_exe = _python_for_integrate()
    if not python_exe:
        return IntegrateResult(
            False,
            1,
            "未找到可用的 Python 解释器，无法运行 tools/integrate.py。",
            action,
            target,
        )
    script = root / "tools" / "integrate.py"
    cmd = [python_exe, str(script), *args]
    try:
        proc = subprocess.run(
            cmd,
            cwd=str(root),
            env=_env_for_integrate(),
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=timeout,
            check=False,
        )
    except subprocess.TimeoutExpired:
        return IntegrateResult(False, 1, "接入超时，请稍后再试。", action, target)
    except OSError as exc:
        return IntegrateResult(False, 1, f"无法启动接入工具：{exc}", action, target)
    out = (proc.stdout or "").strip()
    err = (proc.stderr or "").strip()
    text = out if out else err
    if err and out and err not in out:
        text = f"{out}\n{err}".strip()
    ok = proc.returncode == 0 and "没找到" not in text
    return IntegrateResult(ok, int(proc.returncode), text or "(无输出)", action, target)


def installed_ids() -> list[str]:
    result = run_integrate("installed", timeout=30.0)
    if result.code != 0:
        return []
    line = (result.output or "").strip().splitlines()
    if not line:
        return []
    try:
        data = json.loads(line[-1].strip())
    except json.JSONDecodeError:
        return []
    if not isinstance(data, list):
        return []
    return [str(x) for x in data if str(x) in VALID_IDS]


def plugin_status() -> list[dict[str, Any]]:
    result = run_integrate("plugins", timeout=30.0)
    if result.code != 0:
        return []
    line = (result.output or "").strip().splitlines()
    if not line:
        return []
    try:
        data = json.loads(line[-1].strip())
    except json.JSONDecodeError:
        return []
    return data if isinstance(data, list) else []


def _read_seen_ts(seen_key: str) -> float | None:
    path = crosspet_state_dir() / f"seen-{seen_key}"
    try:
        text = path.read_text(encoding="utf-8").strip()
        return float(text)
    except (OSError, ValueError, TypeError):
        return None


def ago_text(seconds: float) -> str:
    if seconds < 60:
        return "刚刚"
    if seconds < 3600:
        return f"{int(seconds // 60)} 分钟前"
    if seconds < 86400:
        return f"{int(seconds // 3600)} 小时前"
    return f"{int(seconds // 86400)} 天前"


def _plugin_tip(plugins: list[dict[str, Any]], target_id: str) -> tuple[str, str] | None:
    """DeepSeek 插件提醒：返回 (kind, text)；kind 为 update / restart。"""
    for item in plugins:
        if not isinstance(item, dict) or str(item.get("id") or "") != target_id:
            continue
        bundled = str(item.get("bundled") or "")
        installed = str(item.get("installed") or "")
        running = str(item.get("running") or "")
        if bundled and installed and bundled != installed:
            return ("update", f"插件有新版本 {bundled}（已装 {installed}），点「更新」再重开 Harness")
        if installed and running and installed != running:
            return ("restart", f"插件已更新到 {installed}，请完全退出并重开 DeepSeek Harness")
        break
    return None


@dataclass
class IntegrationStatus:
    id: str
    label: str
    note: str | None
    installed: bool
    last_seen_age: float | None  # seconds ago; None = never
    status_tag: str
    detail: str
    tip_kind: str | None = None  # update / restart / never


def list_integration_status() -> list[IntegrationStatus]:
    installed = set(installed_ids())
    # DeepSeek 才有插件版本提醒；没接入时不必再跑一遍 integrate.py plugins
    plugins = plugin_status() if "deepseek" in installed else []
    now = time.time()
    rows: list[IntegrationStatus] = []
    for tid, label, note in INTEGRATION_TARGETS:
        is_on = tid in installed
        seen_key = SEEN_KEYS.get(tid, tid)
        ts = _read_seen_ts(seen_key) if is_on else None
        age = (now - ts) if ts is not None else None
        tip = _plugin_tip(plugins, tid) if is_on else None
        never = is_on and age is None
        if tip:
            tag = "有新版本" if tip[0] == "update" else "要重开"
            detail = tip[1]
            tip_kind = tip[0]
        elif never:
            tag = "已接入 · 没动静"
            detail = f"还没收到过它的消息：{NEVER_SEEN_TIPS.get(tid, '用一下它试试')}"
            tip_kind = "never"
        elif is_on and age is not None:
            tag = "已接入"
            base = f"{note}；" if note else ""
            detail = f"{base}上次收到消息：{ago_text(age)}"
            tip_kind = None
        else:
            tag = "未接入"
            detail = note or ""
            tip_kind = None
        rows.append(
            IntegrationStatus(
                id=tid,
                label=label,
                note=note,
                installed=is_on,
                last_seen_age=age,
                status_tag=tag,
                detail=detail,
                tip_kind=tip_kind,
            )
        )
    return rows


def install(target: str) -> IntegrateResult:
    if target not in VALID_IDS:
        return IntegrateResult(False, 1, f"未知接入目标：{target}", "install", target)
    return run_integrate("install", target)


def uninstall(target: str) -> IntegrateResult:
    if target not in VALID_IDS:
        return IntegrateResult(False, 1, f"未知接入目标：{target}", "uninstall", target)
    return run_integrate("uninstall", target)
