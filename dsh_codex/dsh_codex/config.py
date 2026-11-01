"""本机配置。API Key 只写在用户数据目录，不进仓库。"""

from __future__ import annotations

import json
import os
import shutil
from dataclasses import asdict, dataclass

from .paths import config_path


@dataclass
class Settings:
    scale: float = 1.0
    opacity: float = 1.0
    character: str = "auto"
    follow_apps: bool = True
    follow_events: bool = True
    wander: bool = True
    animations: bool = True
    chat_api_url: str = "https://api.deepseek.com/chat/completions"
    chat_model: str = "deepseek-chat"
    chat_api_key: str = ""
    autostart: bool = False

    def clamped(self) -> Settings:
        self.scale = min(1.6, max(0.6, float(self.scale or 1)))
        self.opacity = min(1.0, max(0.35, float(self.opacity or 1)))
        return self


def load() -> Settings:
    path = config_path()
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError, UnicodeError):
        backup = path.with_suffix(path.suffix + ".bak")
        try:
            raw = json.loads(backup.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError, UnicodeError):
            return Settings()
    if not isinstance(raw, dict):
        return Settings()
    settings = Settings()
    for key in asdict(settings):
        if key in raw:
            setattr(settings, key, raw[key])
    return settings.clamped()


def save(settings: Settings) -> None:
    settings.clamped()
    path = config_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    temp = path.with_name(f"{path.name}.{os.getpid()}.tmp")
    backup = path.with_suffix(path.suffix + ".bak")
    backup_temp = backup.with_name(f"{backup.name}.{os.getpid()}.tmp")
    try:
        if path.is_file():
            shutil.copy2(path, backup_temp)
            os.replace(backup_temp, backup)
        temp.write_text(
            json.dumps(asdict(settings), ensure_ascii=False, indent=2), encoding="utf-8"
        )
        os.replace(temp, path)
    finally:
        temp.unlink(missing_ok=True)
        backup_temp.unlink(missing_ok=True)
