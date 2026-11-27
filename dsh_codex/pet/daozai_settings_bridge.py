"""JSON settings interface for Daozai's single DSH pet page."""
from __future__ import annotations

import json
import sys

KEYS = (
    "self_talk_enabled", "auto_hide_fullscreen", "idle_low_fps_enabled",
    "bubble_text_scale", "scale", "playback_speed", "character",
)


def read_settings(config):
    from . import catalog

    result = {key: config.get(key) for key in KEYS}
    result["_characters"] = [
        {"id": cid, "name": catalog.character_display_name(cid)}
        for cid in catalog.list_available_characters()
    ]
    return result


def save_settings(config, values):
    if not isinstance(values, dict) or set(values) - set(KEYS):
        raise ValueError("Unsupported desktop pet setting")
    if "character" in values:
        from . import catalog
        if values["character"] not in catalog.list_available_characters():
            raise ValueError("Unknown desktop pet character")
    for key, value in values.items():
        config.set(key, value)
    return config.save()


def main():
    from .config import Config
    from .settings_slot_config import route_settings_config

    config = route_settings_config(Config())
    if sys.argv[1:] == ["read"]:
        print(json.dumps(read_settings(config)))
        return 0
    if sys.argv[1:] == ["save"]:
        return 0 if save_settings(config, json.load(sys.stdin)) else 1
    raise ValueError("Expected read or save")


if __name__ == "__main__":
    raise SystemExit(main())
