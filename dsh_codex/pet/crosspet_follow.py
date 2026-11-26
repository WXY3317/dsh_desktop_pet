"""跟随 CrossPet：按当前 Agent / 前台宿主换装。

与薄壳 ``dsh_codex`` 的 StateBus + FollowPolicy 对齐：
- **空闲**（无 AI 调用 / idle）：不盖立绘，显示 dsh-pet-indesktop 小肥鱼
- **有 AI 活动**时：按角色换 CrossPet 立绘，并跟随工具姿态切换
- ``deepseek``（及配置里的鱼角色）始终肥鱼，只用 acts 跟姿态
- 多会话（≥2）时切 busy_left/busy_right，并带上侧边会话卡姿态
- meta 带额度 / 诊断字段，供名牌与「接入 AI」自检
"""

from __future__ import annotations

import logging
import random
import time
from pathlib import Path

from PySide6.QtCore import QObject, Qt, QTimer, Signal
from PySide6.QtGui import QImage

log = logging.getLogger("dsh-pet-standalone.crosspet-follow")

# CrossPet 里「仍演肥鱼」的默认角色（与 dsh_codex.clips.FISH_CHARACTERS 一致）
DEFAULT_FISH_IDS = frozenset({"deepseek"})

# 多会话左右帧翻转间隔（对齐 CrossPet SESSION_FLIP = 1500ms）
SESSION_FLIP_SEC = 1.5
# 对齐 CrossPet index.html：最短停留；工具 after 用 urgent 立刻切，再排队回思考
DWELL_SEC = 2.5
BACK_TO_THINKING_SEC = 1.5
# 状态轮询：活跃时 350ms 跟工具事件，无 AI 会话空闲时退避到 1200ms 省电
POLL_MS = 350
IDLE_POLL_MS = 1200
# 对齐 CrossPet TRANSIENT：庆祝/出错姿态演完回到 idle（否则清单框会一直挂着）
TRANSIENT_SEC = {
    "happy": 5.0,
    "proud": 6.0,
    "oops": 4.0,
    "surprised": 3.0,
    "pat": 4.0,
    "hum": 4.0,
    "stretch": 3.2,
    "yawn": 3.0,
}
# 对齐 CrossPet 换角时 busy 判定：状态超过 60s 未刷新则当闲着
BUSY_FRESH_SEC = 60.0
WORK_POSES = frozenset({
    "thinking", "listening", "asking", "reading", "writing", "running",
    "searching", "delegating", "drawing", "hum", "update", "compact",
    "busy", "busy_left", "busy_right", "swamped", "swamped_left", "swamped_right",
})

# 最近一次跟随快照（设置页自检只读）
_last_diag: dict = {}
# 立绘缓存：避免每次工具切姿态都重新解 webp（原版网页侧会预加载）
_pose_image_cache: dict[tuple[str, str], QImage] = {}


def follow_diagnostics() -> dict:
    """返回最近一次跟随 tick 的只读诊断（character/pose/tool/quota/…）。"""
    return dict(_last_diag)


def _project_root() -> Path:
    return Path(__file__).resolve().parents[1]


def _character_roots() -> list[Path]:
    root = _project_root()
    return [root / "characters"]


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


def _pose_fallback_chain(pose: str) -> list[str]:
    """缺图回退：busy_* → thinking → idle；细姿态 → thinking → idle。"""
    p = (pose or "idle").strip() or "idle"
    chain = [p]
    if p.startswith("swamped_"):
        side = p.split("_", 1)[-1]
        chain.append(f"busy_{side}")
        chain.append("thinking")
    elif p.startswith("busy_"):
        chain.append("thinking")
    elif p not in ("idle", "sleeping", "thinking"):
        chain.append("thinking")
    if "idle" not in chain:
        chain.append("idle")
    # 去重保序
    out: list[str] = []
    for item in chain:
        if item not in out:
            out.append(item)
    return out


def load_pose_image(char_root: Path | None, pose: str) -> QImage | None:
    """按回退链加载立绘；缺目标图时打 info，避免静默停在上一张错觉。"""
    if char_root is None or not char_root.is_dir():
        return None
    wanted = (pose or "idle").strip() or "idle"
    cache_key = (str(char_root), wanted)
    hit = _pose_image_cache.get(cache_key)
    if hit is not None and not hit.isNull():
        return hit
    for name in _pose_fallback_chain(wanted):
        for ext in (".webp", ".png"):
            path = char_root / f"{name}{ext}"
            if not path.is_file():
                continue
            img = QImage(str(path))
            if img.isNull():
                continue
            if name != wanted:
                log.info("CrossPet 立绘缺 %s，回退到 %s（%s）", wanted, name, char_root.name)
            _pose_image_cache[cache_key] = img
            return img
    log.info("CrossPet 立绘无可用图：%s/%s", char_root.name, wanted)
    return None


def resolve_display_pose(pose: str, tool: str = "", event: str = "") -> str:
    """委托薄壳；保留本模块导出，方便现有调用方。"""
    from dsh_codex.poses import resolve_display_pose as _resolve

    return _resolve(pose, tool=tool, event=event)


def _idle_shows_fish(pose: str) -> bool:
    """空闲姿态：不盖 CrossPet 立绘，回到 dsh 小肥鱼（aaa.txt）。"""
    p = (pose or "idle").strip().lower() or "idle"
    if p in ("idle", "sleeping", "tired", ""):
        return True
    if p.startswith(("greet_", "fest_", "edge_")):
        # 问候/节日仍属 CrossPet 演出；空闲待机才回鱼
        return False
    return False


def fish_act_keywords(pose: str) -> tuple[str, ...]:
    from dsh_codex.poses import fish_act_keywords as _kw

    return _kw(pose)


def load_session_poses(state_dirs: list[Path], character: str, now: float) -> list[str]:
    """读 <character>-sessions.json 里仍活着的会话姿态（最多 4 个，时间新的优先）。"""
    from dsh_codex.state_bus import SESSION_KEEP_SEC

    best: list[tuple[float, str]] = []
    for folder in state_dirs:
        path = folder / f"{character}-sessions.json"
        try:
            import json

            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError, UnicodeError, ValueError):
            continue
        if not isinstance(data, dict):
            continue
        for entry in data.values():
            if not isinstance(entry, dict):
                continue
            ts = float(entry.get("ts") or 0)
            if now - ts > SESSION_KEEP_SEC:
                continue
            pose = str(entry.get("pose") or "").strip()
            if pose in ("", "idle", "sleeping"):
                continue
            best.append((ts, pose))
    best.sort(key=lambda item: item[0], reverse=True)
    out: list[str] = []
    for _ts, pose in best:
        if pose not in out:
            out.append(pose)
        if len(out) >= 4:
            break
    return out


class CrossPetFollow(QObject):
    """轮询 CrossPet 状态，发出 (character_id, pose, QImage|None, meta)。

    ``image`` 为 None 表示回到肥鱼（清掉立绘罩层）。
    ``meta`` 含 name / sessions / session_poses / quota / low_quota / fx_pose 等。
    姿态变化时另发 ``speech_changed(character_name, line)``，台词取自
    ``characters/<id>/character.json`` 的 lines（与 CrossPet 气泡同源）。
    """

    costume_changed = Signal(str, str, object, object)  # character, pose, QImage|None, meta
    speech_changed = Signal(str, str)  # display_name, line

    def __init__(self, config, parent=None) -> None:
        super().__init__(parent)
        self.config = config
        self._bus = None
        self._characters = {}
        self._foreground_host: str | None = None
        self._last_key: tuple | None = None
        self._last_speech_key: tuple | None = None
        self._busy_side = "left"
        self._busy_flip_at = 0.0
        self._last_character: str = ""
        self._seen_after_ts: float = 0.0
        # 对齐 CrossPet show()：最短停留 + pending 合并成最后一个
        self._shown_pose: str = ""
        self._shown_at: float = 0.0
        self._pending_pose: str | None = None
        self._pending_due: float = 0.0
        self._state_stamps: dict[str, str] = {}
        self._last_sessions: int = 0
        self._transient_pose: str = ""
        self._transient_until: float = 0.0
        # 已演完的短暂姿态 (pose, ts)：同一条 Stop/happy 不再反复弹出清单框
        self._consumed_transient: tuple[str, float] | None = None
        self._timer = QTimer(self)
        self._timer.setTimerType(Qt.TimerType.CoarseTimer)
        self._timer.setInterval(IDLE_POLL_MS)
        self._timer.timeout.connect(self._tick)
        self._front_timer = QTimer(self)
        self._front_timer.setTimerType(Qt.TimerType.CoarseTimer)
        self._front_timer.setInterval(1000)
        self._front_timer.timeout.connect(self._refresh_foreground)
        self._stack = None
        self.last_diag: dict = {}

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
        prev = self._foreground_host
        try:
            self._foreground_host = host_for_exe(foreground_exe())
        except Exception:
            self._foreground_host = None
        # 前台宿主变了必须立刻重算换装：状态文件可能没动（只是切到 DSH / Cursor）
        if self._foreground_host != prev:
            self._last_key = None
            try:
                self._tick()
            except Exception:
                log.debug("前台切换后跟随 tick 失败", exc_info=True)

    def _publish_diag(self, meta: dict) -> None:
        global _last_diag
        self.last_diag = dict(meta)
        _last_diag = dict(meta)

    def _apply_show(self, desired: str, *, urgent: bool, now: float) -> str:
        """对齐 CrossPet ``show(p, urgent)``：最短停留；太快的切换合并成最后一个。"""
        desired = (desired or "idle").strip() or "idle"
        if urgent:
            self._shown_pose = desired
            self._shown_at = now
            self._pending_pose = None
            self._pending_due = 0.0
            return desired
        if desired == self._shown_pose and self._pending_pose is None:
            return self._shown_pose
        wait = self._shown_at + DWELL_SEC - now
        if self._shown_pose and wait > 0:
            # 排队最新目标；到点一次切过去（和 clearTimeout(pending)+重排 一样）
            self._pending_pose = desired
            self._pending_due = self._shown_at + DWELL_SEC
            return self._shown_pose
        self._shown_pose = desired
        self._shown_at = now
        self._pending_pose = None
        self._pending_due = 0.0
        return desired

    def _flush_pending(self, now: float) -> str | None:
        if not self._pending_pose:
            return None
        if now < self._pending_due:
            return None
        pose = self._pending_pose
        self._pending_pose = None
        self._pending_due = 0.0
        self._shown_pose = pose
        self._shown_at = now
        return pose

    def _apply_transient(self, pose: str, *, now: float, state_ts: float = 0.0) -> str:
        """happy/proud 等演够 TRANSIENT 秒后回 idle。"""
        p = (pose or "idle").strip().lower() or "idle"
        dur = TRANSIENT_SEC.get(p)
        if dur is None:
            if p.startswith(("greet_", "fest_")):
                dur = 5.5 if p.startswith("greet_") else 6.5
            else:
                self._transient_pose = ""
                self._transient_until = 0.0
                return p
        # 同一条状态的庆祝已演完 → 直接当 idle（避免清单框随文件刷新反复出现）
        if self._consumed_transient == (p, float(state_ts or 0.0)):
            return "idle"
        if p != self._transient_pose:
            self._transient_pose = p
            self._transient_until = now + float(dur)
            return p
        if now >= self._transient_until:
            self._consumed_transient = (p, float(state_ts or 0.0))
            self._transient_pose = ""
            self._transient_until = 0.0
            self._shown_pose = "idle"
            self._shown_at = now
            self._pending_pose = None
            return "idle"
        return p

    def _stamp_paths(self, paths: list[Path], patterns: tuple[str, ...], seen: set[str]) -> bool:
        changed = False
        for folder in paths:
            if not folder.is_dir():
                continue
            for pattern in patterns:
                for path in folder.glob(pattern):
                    key = str(path)
                    seen.add(key)
                    try:
                        st = path.stat()
                        stamp = f"{st.st_mtime_ns}:{st.st_size}"
                    except OSError:
                        continue
                    if self._state_stamps.get(key) != stamp:
                        self._state_stamps[key] = stamp
                        changed = True
        return changed

    def _inputs_changed(self, state_dirs: list[Path], agent_dirs: list[Path]) -> bool:
        """对齐 CrossPet Poll 的文件戳：没变就只走 pending / 多会话翻转。"""
        seen: set[str] = set()
        changed = self._stamp_paths(
            state_dirs, ("*-state.json", "*-sessions.json", "*-host.json"), seen
        )
        changed = self._stamp_paths(agent_dirs, ("*.jsonl",), seen) or changed
        for key in list(self._state_stamps):
            if key not in seen:
                del self._state_stamps[key]
                changed = True
        return changed

    def _tick(self) -> None:
        if self._stack is None or self._bus is None:
            return
        if not self._enabled():
            key = ("", "idle", "off")
            if self._last_key != key:
                self._last_key = key
                self.costume_changed.emit("", "idle", None, {})
                self._publish_diag({"character": "", "pose": "idle", "enabled": False})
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
        show_gpt_quota = bool(cfg.get("crosspet_show_gpt_quota", False))
        manual = str(cfg.get("crosspet_character") or "auto").strip()
        now = time.time()
        try:
            state_dirs = crosspet_state_dirs()
            agent_dirs = dsh_agent_event_dirs()
        except Exception:
            log.debug("CrossPet 状态目录解析失败", exc_info=True)
            return
        files_changed = self._inputs_changed(state_dirs, agent_dirs)
        pending_ready = bool(self._pending_pose and now >= self._pending_due)
        flip_due = self._last_sessions >= 2 and now >= self._busy_flip_at
        transient_due = bool(self._transient_pose and now >= self._transient_until)
        setting_changed = getattr(self, "_last_show_gpt_quota", None) != show_gpt_quota
        self._last_show_gpt_quota = show_gpt_quota
        # 无新状态、也没有到期的排队/翻转/短暂姿态：跳过（仍允许首帧）
        if (
            not files_changed
            and not pending_ready
            and not flip_due
            and not transient_due
            and not setting_changed
            and self._last_key is not None
        ):
            return
        try:
            snap = self._bus.snapshot(
                state_dirs=state_dirs,
                agent_dirs=agent_dirs,
                now=now,
                manual=None if manual in ("", "auto") else manual,
                foreground_host=self._foreground_host,
                follow_apps=follow_apps,
                follow_events=follow_events,
                known=set(self._characters),
                previous=self._last_character or None,
            )
        except Exception:
            log.debug("CrossPet 跟随快照失败", exc_info=True)
            return
        cid = str(snap.character or "")
        if cid and cid != "current":
            self._last_character = cid
        raw_pose = str(snap.pose or "idle")
        tool = str(getattr(snap, "tool", "") or "")
        event = str(getattr(snap, "event", "") or "")
        after = str(getattr(snap, "after", "") or "")
        after_ts = float(getattr(snap, "after_ts", 0) or 0)
        desired = resolve_display_pose(raw_pose, tool=tool, event=event)
        # 干活中角色尚未解析（current / 空）：沿用上次角色，避免闪回肥鱼
        fish_ids = self._fish_ids()
        if (
            desired not in ("idle", "sleeping", "tired", "")
            and (not cid or cid == "current" or cid in fish_ids)
            and self._last_character
            and self._last_character not in fish_ids
            and self._last_character != "current"
        ):
            cid = self._last_character
        urgent = False
        # 对齐 CrossPet applyCharState：新 after → show(after, true); show(pose)
        if after and after not in ("", "idle") and after_ts and after_ts != self._seen_after_ts:
            self._seen_after_ts = after_ts
            desired = after
            urgent = True
            # 跟原版一样：after 之后排队文件里的 pose（通常是 thinking），
            # 不要再用 tool 名当 follow_up（PostTool 时 tool 仍是 reading/writing）
            follow_up = raw_pose if raw_pose not in ("", after) else "thinking"
            if follow_up in ("", after):
                follow_up = "thinking"
            pose = self._apply_show(desired, urgent=True, now=now)
            self._apply_show(follow_up, urgent=False, now=now)
        else:
            # after 已演过：文件里 after/tool 常还在，显示跟 raw_pose，避免把排队思考盖回工具姿
            if after_ts and after_ts == self._seen_after_ts:
                ev_l = event.lower()
                if any(k in ev_l for k in ("posttool", "aftertool", "subagentstop")) or raw_pose in (
                    "thinking",
                    "listening",
                ):
                    desired = raw_pose if raw_pose not in ("",) else "thinking"
            ev = event.lower()
            if any(k in ev for k in ("pretool", "beforetool", "userprompt", "beforeagent")):
                if desired not in ("idle", "sleeping", "thinking", ""):
                    urgent = True
            pose = self._apply_show(desired, urgent=urgent, now=now)
            flushed = self._flush_pending(now)
            if flushed:
                pose = flushed
        # 短暂姿态（happy/proud…）演完回 idle——对齐 CrossPet TRANSIENT，去掉残留清单框
        pose = self._apply_transient(
            pose, now=now, state_ts=float(getattr(snap, "ts", 0) or 0)
        )
        # 状态文件过久未刷新：当闲着（原版换角时也是 ts<60 才算 busy）
        age = max(0.0, now - float(getattr(snap, "ts", 0) or 0)) if getattr(snap, "ts", 0) else 1e9
        base = pose.split("_", 1)[0] if pose.startswith(("busy_", "swamped_")) else pose
        if base in WORK_POSES and age > BUSY_FRESH_SEC:
            pose = "idle"
            self._pending_pose = None
            self._shown_pose = "idle"
            self._shown_at = now
        # 特效跟「干活姿态」；idle 时强制清空，避免 fx 残留旧工具态还画小窗
        fx_pose = pose
        if urgent and after and after not in ("", "idle") and pose not in ("idle", "sleeping"):
            fx_pose = after
        if pose in ("idle", "sleeping", "tired"):
            fx_pose = pose
        sessions = int(getattr(snap, "sessions", 0) or 0)
        self._last_sessions = sessions
        # 动态调整轮询间隔：有活跃 AI 会话或过渡姿态时 350ms，完全空闲时退避到 1200ms。
        active = bool(sessions > 0 or self._pending_pose or self._transient_pose)
        target_ms = POLL_MS if active else IDLE_POLL_MS
        if self._timer.interval() != target_ms:
            self._timer.setInterval(target_ms)
        session_poses: list[str] = []
        fish = fish_ids
        raw_quota = str(getattr(snap, "quota", "") or "")
        raw_low = bool(getattr(snap, "low_quota", False))
        # show_gpt_quota 已在 tick 入口读过
        is_gpt = bool(cid) and (
            cid == "gpt" or cid.startswith("gpt-") or cid.startswith("gpt_")
        )
        if show_gpt_quota and is_gpt and raw_quota.strip():
            quota, low_quota = raw_quota, raw_low
        else:
            quota, low_quota = "", False
        age = max(0.0, now - float(getattr(snap, "ts", 0) or 0)) if getattr(snap, "ts", 0) else None
        # 空闲 → 肥鱼；有 AI 活动 → CrossPet 立绘（aaa.txt）
        use_fish = _idle_shows_fish(pose) or (not cid) or (cid in fish) or (cid == "current")
        base_meta = {
            "tool": tool,
            "event": event,
            "source": str(getattr(snap, "source", "") or ""),
            "ts": float(getattr(snap, "ts", 0) or 0),
            "age_sec": age,
            "quota": quota,
            "low_quota": low_quota,
            "show_gpt_quota": show_gpt_quota,
            "fx_pose": fx_pose if not use_fish else pose,
            "sessions": sessions,
            "raw_pose": raw_pose,
            "after": after,
            "after_ts": after_ts,
            "foreground_host": self._foreground_host or "",
            "enabled": True,
        }
        if use_fish:
            image = None
            idle_fish = _idle_shows_fish(pose)
            # 不画脚下名牌；空闲/鱼路径一律清空 caption 字样
            meta = {
                **base_meta,
                "name": "",
                "session_poses": [],
                "fish": True,
                "character": cid or "fish",
                "pose": pose,
                "idle_fish": idle_fish,
            }
            token = (
                "fish",
                cid or "",
                pose,
                "idle" if idle_fish else fx_pose,
                "fish",
                "" if idle_fish else tool,
                0 if idle_fish else sessions,
            )
        else:
            char = self._characters.get(cid)
            root = char.root if char is not None else None
            # 多会话：对齐 CrossPet multiPose —— busy/swamped + 左右翻转
            if sessions >= 2 and pose not in ("idle", "sleeping", "asking"):
                if now >= self._busy_flip_at:
                    self._busy_side = "right" if self._busy_side == "left" else "left"
                    self._busy_flip_at = now + SESSION_FLIP_SEC
                level = "swamped" if sessions >= 3 else "busy"
                pose = f"{level}_{self._busy_side}"
                try:
                    session_poses = load_session_poses(state_dirs, cid, now)
                except Exception:
                    session_poses = []
            image = load_pose_image(root, pose)
            meta = {
                **base_meta,
                "name": "",  # 只换装，不显示脚下角色名
                "sessions": sessions,
                "session_poses": list(session_poses),
                "fx_pose": fx_pose,
                "fish": False,
                "character": cid,
                "pose": pose,
                "idle_fish": False,
            }
            token = (
                cid,
                pose,
                fx_pose,
                str(root) if root else "",
                bool(image),
                tool,
                sessions,
                self._busy_side if sessions >= 2 else "",
                tuple(session_poses),
                quota,
                low_quota,
                show_gpt_quota,
            )
        self._publish_diag(meta)
        if token == self._last_key:
            return
        self._last_key = token
        if pose not in ("idle", "sleeping", "") and (tool or fx_pose != raw_pose):
            log.info(
                "CrossPet 跟随 %s pose=%s fx=%s tool=%s quota=%s",
                cid or "fish",
                pose,
                fx_pose,
                tool or "-",
                (quota[:40] + "…") if len(quota) > 40 else (quota or "-"),
            )
        self.costume_changed.emit(cid, pose, image, meta)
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
    """启动跟随；``on_costume(character, pose, image, meta=None)`` / ``on_speech(name, line)`` 在 GUI 线程回调。

    ``meta`` 为 dict（name / sessions / session_poses / quota）；旧版 3 参回调仍可用
    （Qt 多余参数会被忽略不了——这里用薄包装兼容 3/4 参）。
    """
    global _follow
    from PySide6.QtWidgets import QApplication
    import inspect

    app = QApplication.instance()
    reusing = _follow is not None
    if _follow is None:
        _follow = CrossPetFollow(config, parent=app)
    else:
        _follow.config = config
    if on_costume is not None:
        if reusing:
            try:
                _follow.costume_changed.disconnect()
            except (TypeError, RuntimeError):
                pass

        def _costume_wrap(character, pose, image, meta=None, _cb=on_costume):
            try:
                n = len(inspect.signature(_cb).parameters)
            except (TypeError, ValueError):
                n = 4
            if n <= 3:
                _cb(character, pose, image)
            else:
                _cb(character, pose, image, meta or {})

        _follow.costume_changed.connect(_costume_wrap)
    if on_speech is not None:
        if reusing:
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
