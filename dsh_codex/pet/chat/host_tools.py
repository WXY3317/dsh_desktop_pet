"""Constrained local-host tools used by the desktop-pet chat agent."""
from __future__ import annotations

import json
import os
import subprocess
from pathlib import Path

MAX_READ_BYTES = 512 * 1024
MAX_WRITE_CHARS = 1_000_000
COMMAND_TIMEOUT_SECONDS = 30


class HostToolError(RuntimeError):
    pass


def allowed_roots() -> tuple[Path, ...]:
    roots = [Path.cwd(), Path.home() / "Desktop", Path.home() / "Documents", Path.home() / "Downloads"]
    for key in ("USERPROFILE", "OneDrive", "OneDriveConsumer"):
        value = os.environ.get(key)
        if value:
            base = Path(value)
            roots.extend((base / "Desktop", base / "Documents", base / "Downloads"))
    unique: list[Path] = []
    for root in roots:
        resolved = root.resolve(strict=False)
        if resolved not in unique:
            unique.append(resolved)
    return tuple(unique)


def _path(value: object, *, must_exist: bool = False) -> Path:
    text = str(value or "").strip().strip('"')
    desktop_candidates = [Path(os.environ.get(key, "")) / "Desktop" for key in ("OneDrive", "OneDriveConsumer") if os.environ.get(key)]
    desktop_candidates.append(Path.home() / "Desktop")
    desktop = next((p for p in desktop_candidates if p.is_dir()), desktop_candidates[-1])
    aliases = {"桌面": desktop, "desktop": desktop, "文档": Path.home() / "Documents", "下载": Path.home() / "Downloads"}
    normalized = text.replace("\\", "/")
    head, separator, tail = normalized.partition("/")
    alias = aliases.get(head.lower(), aliases.get(head))
    candidate = alias / tail if alias is not None and separator else (alias or Path(text).expanduser())
    if not candidate.is_absolute():
        candidate = Path.home() / candidate
    resolved = candidate.resolve(strict=False)
    if not any(resolved == root or root in resolved.parents for root in allowed_roots()):
        raise HostToolError(f"路径不在允许范围内：{resolved}")
    if must_exist and not resolved.exists():
        raise HostToolError(f"路径不存在：{resolved}")
    return resolved


def list_directory(path: object = "桌面") -> str:
    target = _path(path, must_exist=True)
    if not target.is_dir():
        raise HostToolError(f"不是文件夹：{target}")
    rows = []
    for child in sorted(target.iterdir(), key=lambda p: (not p.is_dir(), p.name.lower()))[:200]:
        try:
            size = child.stat().st_size if child.is_file() else None
        except OSError:
            size = None
        rows.append({"name": child.name, "type": "dir" if child.is_dir() else "file", "size": size})
    return json.dumps({"path": str(target), "items": rows}, ensure_ascii=False)


def read_text(path: object) -> str:
    target = _path(path, must_exist=True)
    if not target.is_file():
        raise HostToolError(f"不是文件：{target}")
    if target.stat().st_size > MAX_READ_BYTES:
        raise HostToolError(f"文件超过读取上限 {MAX_READ_BYTES // 1024} KB")
    try:
        text = target.read_text(encoding="utf-8")
    except UnicodeDecodeError:
        try:
            text = target.read_text(encoding="gb18030")
        except UnicodeDecodeError as exc:
            raise HostToolError("目前只支持读取文本文件") from exc
    return f"文件：{target}\n\n{text}"


def write_text(path: object, content: object, *, overwrite: bool = False) -> str:
    target = _path(path)
    text = str(content or "")
    if len(text) > MAX_WRITE_CHARS:
        raise HostToolError("写入内容过大")
    if target.exists() and not overwrite:
        raise HostToolError("目标已存在；如需覆盖，请明确要求覆盖")
    target.parent.mkdir(parents=True, exist_ok=True)
    temp = target.with_name(f".{target.name}.{os.getpid()}.tmp")
    try:
        temp.write_text(text, encoding="utf-8")
        os.replace(temp, target)
    finally:
        temp.unlink(missing_ok=True)
    return f"已写入：{target}（{len(text)} 字符）"


def make_directory(path: object) -> str:
    target = _path(path)
    target.mkdir(parents=True, exist_ok=True)
    return f"已创建文件夹：{target}"


def run_powershell(command: object) -> str:
    text = str(command or "").strip()
    if not text:
        raise HostToolError("命令不能为空")
    lowered = text.lower()
    blocked = ("format-volume", "clear-disk", "remove-partition", "shutdown /s", "stop-computer")
    if any(token in lowered for token in blocked):
        raise HostToolError("该系统级危险命令已被禁止")
    flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
    try:
        proc = subprocess.run(
            ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
             "[Console]::OutputEncoding=[Text.UTF8Encoding]::new(); " + text],
            cwd=str(Path.home()), capture_output=True, text=True, encoding="utf-8",
            errors="replace", timeout=COMMAND_TIMEOUT_SECONDS, creationflags=flags,
        )
    except subprocess.TimeoutExpired as exc:
        raise HostToolError(f"命令执行超过 {COMMAND_TIMEOUT_SECONDS} 秒，已终止") from exc
    output = ((proc.stdout or "") + ("\n" + proc.stderr if proc.stderr else "")).strip()
    return f"退出码：{proc.returncode}\n{output[:12000]}".strip()
