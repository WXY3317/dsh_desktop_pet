"""数据目录和素材位置。立绘、肥鱼动画都在本项目目录里，旁边的原仓库只作找不到时的后备。"""

from __future__ import annotations

import os
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parents[1]
WORKSPACE = PROJECT_ROOT.parent


def _local_app() -> Path:
    base = os.environ.get("LOCALAPPDATA")
    if base:
        return Path(base)
    return Path.home() / "AppData" / "Local"


def _roaming() -> Path:
    base = os.environ.get("APPDATA")
    if base:
        return Path(base)
    if os.name == "nt":
        return Path.home() / "AppData" / "Roaming"
    if os.name == "darwin":
        return Path.home() / "Library" / "Application Support"
    return Path.home() / ".config"


def data_dir() -> Path:
    override = os.environ.get("DSH_CODEX_DATA_DIR")
    if override:
        return Path(override)
    if os.name == "nt":
        return _local_app() / "dsh_codex"
    if os.name == "darwin":
        return Path.home() / "Library" / "Application Support" / "dsh_codex"
    return Path.home() / ".config" / "dsh_codex"


def state_dir() -> Path:
    override = os.environ.get("DSH_CODEX_STATE_DIR")
    if override:
        return Path(override)
    return data_dir() / "state"


def agent_events_dir() -> Path:
    override = os.environ.get("DSH_CODEX_AGENT_DIR")
    if override:
        return Path(override)
    return data_dir() / "agent-events"


def config_path() -> Path:
    return data_dir() / "config.json"


def crosspet_state_dirs() -> list[Path]:
    override = os.environ.get("CROSSPET_STATE_DIR")
    found: list[Path] = []
    if override:
        found.append(Path(override))
    if os.name == "nt":
        found.append(_local_app() / "CrossPet" / "state")
    else:
        found.append(Path("/tmp/crosspet"))
    own = state_dir()
    if own not in found:
        found.append(own)
    return found


def sibling_character_roots() -> list[Path]:
    override = os.environ.get("DSH_CODEX_CHARACTERS")
    roots = []
    if override:
        roots.append(Path(override))
    roots.append(PROJECT_ROOT / "characters")
    roots.append(WORKSPACE / "crosspet" / "characters")
    return roots


def shenshen_root() -> Path | None:
    override = os.environ.get("DSH_CODEX_CLIPS")
    candidates = []
    if override:
        candidates.append(Path(override))
    candidates.append(PROJECT_ROOT / "assets" / "characters" / "shenshen")
    candidates.append(WORKSPACE / "dsh-pet-indesktop" / "assets" / "characters" / "shenshen")
    for path in candidates:
        if (path / "videos").is_dir():
            return path
    return None


def dsh_agent_event_dirs() -> list[Path]:
    """原 dsh 桌宠写事件的目录，外加本项目自己的。"""
    found = [agent_events_dir()]
    if os.name == "nt":
        roaming = _roaming()
        if roaming.is_dir():
            for child in roaming.iterdir():
                if child.name.startswith("dsh-pet-standalone"):
                    events = child / "agent-events"
                    if events.is_dir():
                        found.append(events)
    return found
