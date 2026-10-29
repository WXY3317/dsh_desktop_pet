"""读取 CrossPet 角色目录里的 character.json 和立绘。没有素材时用内置占位。"""

from __future__ import annotations

import json
from dataclasses import dataclass, field
from pathlib import Path

POSE_FILES = ("{pose}.webp", "{pose}.png", "idle.webp", "idle.png")


@dataclass
class Character:
    id: str
    name: str
    accent: str = "#7eb6ff"
    lines: dict[str, list[str]] = field(default_factory=dict)
    root: Path | None = None

    def sprite(self, pose: str) -> Path | None:
        if self.root is None:
            return None
        for pattern in POSE_FILES:
            path = self.root / pattern.format(pose=pose)
            if path.is_file():
                return path
        return None

    def line(self, pose: str, salt: int = 0) -> str:
        pool = self.lines.get(pose) or self.lines.get("idle") or []
        if not pool:
            return self.name
        return pool[salt % len(pool)]


def _load_one(folder: Path) -> Character | None:
    meta = folder / "character.json"
    if not meta.is_file():
        return None
    try:
        data = json.loads(meta.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError, UnicodeError):
        return None
    if not isinstance(data, dict):
        return None
    lines = data.get("lines") if isinstance(data.get("lines"), dict) else {}
    clean: dict[str, list[str]] = {}
    for key, value in lines.items():
        if isinstance(value, list):
            clean[str(key)] = [str(item) for item in value if str(item).strip()]
        elif isinstance(value, str) and value.strip():
            clean[str(key)] = [value.strip()]
    return Character(
        id=folder.name,
        name=str(data.get("name") or folder.name),
        accent=str(data.get("accent") or "#7eb6ff"),
        lines=clean,
        root=folder,
    )


def discover(roots: list[Path]) -> dict[str, Character]:
    found: dict[str, Character] = {}
    for root in roots:
        if not root.is_dir():
            continue
        for folder in sorted(root.iterdir()):
            if not folder.is_dir() or folder.name.startswith("egg-"):
                continue
            char = _load_one(folder)
            if char and char.id not in found:
                found[char.id] = char
    if "deepseek" not in found:
        found["deepseek"] = Character(
            id="deepseek",
            name="DeepSeek",
            accent="#4c8dff",
            lines={"idle": ["在呢", "今天吃什么"]},
        )
    return found
