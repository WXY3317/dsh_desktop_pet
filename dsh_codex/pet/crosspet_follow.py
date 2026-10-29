"""跟随 CrossPet：按当前 Agent / 前台宿主换装。

与薄壳 ``dsh_codex`` 的 StateBus + FollowPolicy 对齐：
- 前台 AI 窗口 / 干活事件决定角色 id（claude / gpt / grok …）
- ``deepseek``（及配置里的鱼角色）继续用肥鱼动画，不盖立绘
- 其它角色盖 CrossPet ``characters/<id>/<pose>.webp`` 立绘
"""

from __future__ import annotations

import logging
import random
import time
from pathlib import Path

from PySide6.QtCore import QObject, QTimer, Signal
from PySide6.QtGui import QImage

log = logging.getLogger("dsh-pet-standalone.crosspet-follow")

# CrossPet 里「仍演肥鱼」的默认角色（与 dsh_codex.clips.FISH_CHARACTERS 一致）
DEFAULT_FISH_IDS = frozenset({"deepseek"})


def _project_root() -> Path:
    return Path(__file__).resolve().parents[1]


def _character_roots() -> list[Path]:
    root = _project_root()
    workspace = root.parent
    return [
        root / "characters",
        workspace / "crosspet" / "characters",
    ]


def _import_follow_stack():
    """优先用项目内 dsh_codex 薄壳的跟随栈；失败则本模块不启动跟随。"""
    try:
        from dsh_codex.characters import discover
        from dsh_codex.follow import host_for_exe, resolve_character
        from dsh_codex.foreground import foreground_exe
        from dsh_codex.paths import crosspet_state_dirs, dsh_agent_event_dirs
        from dsh_codex.state_bus import StateBus
    except ImportError:
        # launch 只把项目根放进 path；再兜一次
        import sys

        root = str(_project_root())
        if root not in sys.path:
            sys.path.insert(0, root)
        from dsh_codex.characters import discover
        from dsh_codex.follow import host_for_exe, resolve_character
        from dsh_codex.foreground import foreground_exe
        from dsh_codex.paths import crosspet_state_dirs, dsh_agent_event_dirs
        from dsh_codex.state_bus import StateBus
    return discover, host_for_exe, resolve_character, foreground_exe, crosspet_state_dirs, dsh_agent_event_dirs, StateBus


def load_pose_image(char_root: Path | None, pose: str) -> QImage | None:
    if char_root is None or not char_root.is_dir():
        return None
    pose = (pose or "idle").strip() or "idle"
    for name in (f"{pose}.webp", f"{pose}.png", "idle.webp", "idle.png"):
        path = char_root / name
        if not path.is_file():
            continue
        img = QImage(str(path))
        if not img.isNull():
            return img
    return None


class CrossPetFollow(QObject):
    """轮询 CrossPet 状态，发出 (character_id, pose, QImage|None)。

    ``image`` 为 None 表示回到肥鱼（清掉立绘罩层）。
    姿态变化时另发 ``speech_changed(character_name, line)``，台词取自
    ``characters/<id>/character.json`` 的 lines（与 CrossPet 气泡同源）。
    """

    costume_changed = Signal(str, str, object)  # character, pose, QImage|None
    speech_changed = Signal(str, str)  # display_name, line

    def __init__(self, config, parent=None) -> None:
        super().__init__(parent)
        self.config = config
        self._bus = None
        self._characters = {}
        self._foreground_host: str | None = None
        self._last_key: tuple | None = None
        self._last_speech_key: tuple | None = None
        self._timer = QTimer(self)
        self._timer.setInterval(350)
        self._timer.timeout.connect(self._tick)
        self._front_timer = QTimer(self)
        self._front_timer.setInterval(1000)
        self._front_timer.timeout.connect(self._refresh_foreground)
        self._stack = None

    def start(self) -> None:
        try:
            self._stack = _import_follow_stack()
        except Exception:
            log.warning("CrossPet 跟随栈不可用，跳过按 Agent 换装", exc_info=True)
            return
        discover, *_rest = self._stack
        StateBus = self._stack[-1]
        self._characters = discover(_character_roots())
        self._bus = StateBus()
        if not self._timer.isActive():
            self._timer.start()
        if not self._front_timer.isActive():
            self._front_timer.start()
        self._refresh_foreground()
        self._tick()
        log.info("CrossPet 按 Agent 换装已启动（%d 个角色）", len(self._characters))

    def stop(self) -> None:
        self._timer.stop()
        self._front_timer.stop()

    def _agent_cfg(self) -> dict:
        raw = self.config.get("agent_link", {})
        return raw if isinstance(raw, dict) else {}

    def _enabled(self) -> bool:
        return bool(self._agent_cfg().get("crosspet_follow_character", True))

    def _fish_ids(self) -> set[str]:
        cfg = self._agent_cfg().get("crosspet_fish_ids")
        if isinstance(cfg, (list, tuple)) and cfg:
            return {str(x).strip() for x in cfg if str(x).strip()}
        return set(DEFAULT_FISH_IDS)

    def _refresh_foreground(self) -> None:
        if self._stack is None:
            return
        _discover, host_for_exe, _resolve, foreground_exe, *_ = self._stack
        try:
            self._foreground_host = host_for_exe(foreground_exe())
        except Exception:
            self._foreground_host = None

    def _tick(self) -> None:
        if self._stack is None or self._bus is None:
            return
        if not self._enabled():
            key = ("", "idle", "off")
            if self._last_key != key:
                self._last_key = key
                self.costume_changed.emit("", "idle", None)
            return
        (
            _discover,
            _host_for_exe,
            resolve_character,
            _foreground_exe,
            crosspet_state_dirs,
            dsh_agent_event_dirs,
            _StateBus,
        ) = self._stack
        cfg = self._agent_cfg()
        follow_apps = bool(cfg.get("crosspet_follow_apps", True))
        follow_events = bool(cfg.get("crosspet_follow_events", True))
        manual = str(cfg.get("crosspet_character") or "auto").strip()
        try:
            snap = self._bus.snapshot(
                state_dirs=crosspet_state_dirs(),
                agent_dirs=dsh_agent_event_dirs(),
                now=time.time(),
                manual=None if manual in ("", "auto") else manual,
                foreground_host=self._foreground_host,
                follow_apps=follow_apps,
                follow_events=follow_events,
                known=set(self._characters),
            )
        except Exception:
            log.debug("CrossPet 跟随快照失败", exc_info=True)
            return
        cid = str(snap.character or "")
        pose = str(snap.pose or "idle")
        fish = self._fish_ids()
        if not cid or cid in fish or cid == "current":
            image = None
            token = (cid or "fish", pose, "fish")
        else:
            char = self._characters.get(cid)
            root = char.root if char is not None else None
            image = load_pose_image(root, pose)
            token = (cid, pose, str(root) if root else "", bool(image))
        if token == self._last_key:
            return
        self._last_key = token
        self.costume_changed.emit(cid, pose, image)
        self._maybe_speak(cid, pose)

    def _maybe_speak(self, cid: str, pose: str) -> None:
        """姿态切换时冒一句 CrossPet 角色台词（idle/sleeping 少说）。"""
        if not cid or cid in self._fish_ids():
            return
        if pose in ("idle", "sleeping", ""):
            return
        speech_key = (cid, pose)
        if speech_key == self._last_speech_key:
            return
        self._last_speech_key = speech_key
        char = self._characters.get(cid)
        if char is None:
            return
        pool = []
        if getattr(char, "lines", None):
            pool = list(char.lines.get(pose) or [])
        if not pool:
            line = char.line(pose, salt=random.randint(0, 9999)) if hasattr(char, "line") else ""
        else:
            line = random.choice(pool)
        line = str(line or "").strip()
        if not line:
            return
        name = str(getattr(char, "name", None) or cid)
        self.speech_changed.emit(name, line)


_follow: CrossPetFollow | None = None


def start_follow(config, *, on_costume=None, on_speech=None) -> CrossPetFollow | None:
    """启动跟随；``on_costume(character, pose, image)`` / ``on_speech(name, line)`` 在 GUI 线程回调。"""
    global _follow
    from PySide6.QtWidgets import QApplication

    app = QApplication.instance()
    if _follow is None:
        _follow = CrossPetFollow(config, parent=app)
    else:
        _follow.config = config
    if on_costume is not None:
        try:
            _follow.costume_changed.disconnect(on_costume)
        except (TypeError, RuntimeError):
            pass
        _follow.costume_changed.connect(on_costume)
    if on_speech is not None:
        try:
            _follow.speech_changed.disconnect(on_speech)
        except (TypeError, RuntimeError):
            pass
        _follow.speech_changed.connect(on_speech)
    _follow.start()
    return _follow


def stop_follow() -> None:
    global _follow
    if _follow is not None:
        _follow.stop()
