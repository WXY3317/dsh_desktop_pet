"""CrossPet 贴边：拖到屏幕边缘松手 → 缩半身；AI 干活跑出来，干完缩回去。

对齐 ``crosspet/app/windows/src/Pet.Dock.cs`` + 网页 ``setTucked``，并扩展为
上下左右四边（原版仅左右；本仓库桌宠身体被钳在屏内，中心到达判定永远
触发不了，故改为「身体贴边」判定）：
- 左右缩着：``edge_left`` / ``edge_right``（悬停 ``*_peek``）
- 上下缩着：无 edge 立绘，用 idle，只做半身藏出
- 跑出来：交回跟随换装，钉在对应边上
- 贴边期间 ``sprite.set_dock_side`` 放宽钳制，允许半身出屏

替换旧的「边缘探头」45° 旋转逻辑。
"""

from __future__ import annotations

import logging
import time
from pathlib import Path
from typing import Any, Callable

from PySide6.QtCore import QObject, QPointF, QRectF, Qt, QTimer
from PySide6.QtGui import QCursor, QGuiApplication, QImage

log = logging.getLogger("dsh-pet-standalone.crosspet-dock")

# 身体外缘距工作区边 ≤ 此像素即视为「放到边框」（钳制后中心永远够不着 0.3*宽）
EDGE_TOUCH_PX = 16.0
# 多屏拼缝：邻屏边界距 ≤ 此值则该侧不贴边（对齐 CrossPet Neighbor）
NEIGHBOR_GAP_PX = 4.0
HOVER_ENTER_SEC = 0.15
HOVER_LEAVE_SEC = 0.30
TICK_MS = 200
# 对齐 CrossPet DockBusy；干活新鲜度与 follow.BUSY_FRESH_SEC 一致，避免缩回太慢
ASKING_SEC = 600.0
CELEBRATE_SEC = 10.0
WORK_SEC = 60.0
WORK_POSES = frozenset({
    "thinking", "listening", "asking", "reading", "writing", "running",
    "searching", "delegating", "drawing", "hum", "update", "compact",
    "busy", "busy_left", "busy_right", "swamped", "swamped_left", "swamped_right",
})
CELEBRATE = frozenset({"happy", "proud", "oops", "surprised"})
SIDES = ("left", "right", "top", "bottom")


def _project_root() -> Path:
    return Path(__file__).resolve().parents[1]


def _character_roots() -> list[Path]:
    root = _project_root()
    return [root / "characters"]


def _load_edge_image(character: str, pose: str) -> tuple[QImage | None, bool]:
    """加载贴边立绘。返回 ``(image, is_true_edge_art)``。

    ``is_true_edge_art``：确实读到了 ``edge_*`` 文件（不是 idle 回退）。
    有真贴边立绘时，切口对齐画面外边（整张 edge 图露在屏上）；否则切口在
    身体正中（半身藏出）——对齐网页 ``dockCut``。
    """
    cid = (character or "").strip() or "deepseek"
    for base in _character_roots():
        folder = base / cid
        if not folder.is_dir():
            continue
        names = [pose]
        if pose.endswith("_peek"):
            names.append(pose[: -len("_peek")])
        names.append("idle")
        for name in names:
            for ext in (".webp", ".png"):
                path = folder / f"{name}{ext}"
                if not path.is_file():
                    continue
                img = QImage(str(path))
                if img.isNull():
                    continue
                return img, name.startswith("edge_")
    return None, False


class CrossPetDock(QObject):
    """贴边状态机：side / out / peek → 立绘与位置。"""

    def __init__(
        self,
        config,
        *,
        get_sprite: Callable[[], Any],
        get_work_rect: Callable[[], QRectF],
        apply_costume: Callable[..., None],
        get_global_offset: Callable[[], QPointF] | None = None,
        parent: QObject | None = None,
    ) -> None:
        super().__init__(parent)
        self.config = config
        self._get_sprite = get_sprite
        self._get_work_rect = get_work_rect
        self._get_global_offset = get_global_offset
        self._apply_costume = apply_costume
        self.side: str | None = None  # left / right / top / bottom
        self.out = False
        self.peek = False
        self._docked_at = 0.0
        self._hover_since: float | None = None
        self._leave_since: float | None = None
        self._character = ""  # 贴边时用的角色；空 = 肥鱼
        self._follow_pose = "idle"
        self._follow_meta: dict = {}
        self._last_key: tuple | None = None
        self._using_edge_art = False  # 当前缩着是否用了真 edge_* 立绘
        self._dock_fish = False  # 贴边时若正在显示肥鱼，保持肥鱼，不换 CrossPet
        self._timer = QTimer(self)
        self._timer.setTimerType(Qt.TimerType.CoarseTimer)
        self._timer.setInterval(TICK_MS)
        self._timer.timeout.connect(self._tick)
        self._timer.start()

    # ---- 配置 ----
    def enabled(self) -> bool:
        try:
            return bool(self.config.get("crosspet_edge_dock", True))
        except Exception:
            return True

    def active(self) -> bool:
        return self.side is not None

    def blocks_follow(self) -> bool:
        """缩着时由贴边管立绘；跑出来时跟随可换装。"""
        return self.side is not None and not self.out

    def note_follow(self, character: str, pose: str, meta: dict | None = None) -> None:
        """跟随仍在跑：记下角色/姿态供忙判定与跑出来后换装。"""
        if character and character not in ("", "current", "fish"):
            self._character = str(character)
        self._follow_pose = str(pose or "idle")
        self._follow_meta = dict(meta or {})

    # ---- 事件 ----
    def on_drag_started(self, sprite) -> None:
        if self.side is not None:
            self.undock(reason="drag")

    def on_drag_released(self, sprite) -> None:
        if not self.enabled():
            return
        # 甩出去不贴边（对齐 CrossPet：shook 松手不 CheckDock）
        try:
            if str(getattr(sprite, "interaction_state", "") or "") == "thrown":
                return
        except Exception:
            pass
        self._check_dock(sprite)

    def undock(self, *, reason: str = "") -> None:
        if self.side is None:
            return
        log.info("CrossPet 贴边取消 side=%s reason=%s", self.side, reason or "-")
        self.side = None
        self.out = False
        self.peek = False
        self._hover_since = None
        self._leave_since = None
        self._last_key = None
        self._docked_at = 0.0
        self._using_edge_art = False
        self._dock_fish = False
        sprite = None
        try:
            sprite = self._get_sprite()
        except Exception:
            sprite = None
        if sprite is not None:
            try:
                setter = getattr(sprite, "set_dock_side", None)
                if callable(setter):
                    setter(None)
            except Exception:
                pass
        # 清掉贴边立绘，交回跟随下一帧
        try:
            self._apply_costume("", "idle", None, {})
        except Exception:
            log.debug("贴边 undock 清立绘失败", exc_info=True)

    def set_enabled(self, on: bool) -> None:
        try:
            self.config.set("crosspet_edge_dock", bool(on))
        except Exception:
            pass
        if not on and self.side is not None:
            self.undock(reason="feature_off")

    # ---- 内部 ----
    def _neighbor_blocks(self, work: QRectF, side: str) -> bool:
        """该侧外侧是否还有显示器（拼缝上不贴边）。"""
        try:
            screens = QGuiApplication.screens()
        except Exception:
            return False
        if not screens or len(screens) < 2:
            return False
        try:
            offset = self._get_global_offset() if callable(self._get_global_offset) else QPointF(0.0, 0.0)
            left = work.left() + offset.x()
            right = work.right() + offset.x()
            top = work.top() + offset.y()
            bottom = work.bottom() + offset.y()
        except Exception:
            return False
        for scr in screens:
            try:
                g = scr.geometry()
            except Exception:
                continue
            g_left = float(g.x())
            g_right = float(g.x() + g.width())
            g_top = float(g.y())
            g_bottom = float(g.y() + g.height())
            # 垂直方向有重叠才算左右邻屏；水平重叠才算上下邻屏
            if side == "left":
                if abs(g_right - left) <= NEIGHBOR_GAP_PX and g_top < bottom and g_bottom > top:
                    return True
            elif side == "right":
                if abs(g_left - right) <= NEIGHBOR_GAP_PX and g_top < bottom and g_bottom > top:
                    return True
            elif side == "top":
                if abs(g_bottom - top) <= NEIGHBOR_GAP_PX and g_left < right and g_right > left:
                    return True
            elif side == "bottom":
                if abs(g_top - bottom) <= NEIGHBOR_GAP_PX and g_left < right and g_right > left:
                    return True
        return False

    def _pick_side(self, work: QRectF, body: QRectF) -> str | None:
        """身体外缘已贴到工作区某边 → 该侧贴边；角上取最近的一边。"""
        gaps = {
            "left": body.left() - work.left(),
            "right": work.right() - body.right(),
            "top": body.top() - work.top(),
            "bottom": work.bottom() - body.bottom(),
        }
        # 只在真正贴近边界（[-2*EDGE_TOUCH_PX, EDGE_TOUCH_PX]）时触发，
        # 绝不把跨屏后深度越界的负 gap 误判成"贴边"。
        hit = [
            (side, abs(gap))
            for side, gap in gaps.items()
            if -EDGE_TOUCH_PX * 2 <= gap <= EDGE_TOUCH_PX
            and not self._neighbor_blocks(work, side)
        ]
        if not hit:
            return None
        hit.sort(key=lambda item: item[1])
        return hit[0][0]

    def _check_dock(self, sprite) -> None:
        work = QRectF(self._get_work_rect())
        if work.isNull() or work.width() <= 0 or work.height() <= 0:
            return
        body = self._body(sprite)
        if body.isNull():
            return
        side = self._pick_side(work, body)
        if side is None:
            return
        self.side = side
        self._docked_at = time.time()
        self.out = self._is_busy()
        self.peek = False
        self._hover_since = None
        self._leave_since = None
        self._last_key = None
        # 先放宽钳制，再落位（否则半身出屏会被 set_pos 拉回）
        try:
            setter = getattr(sprite, "set_dock_side", None)
            if callable(setter):
                setter(side)
        except Exception:
            log.debug("贴边 set_dock_side 失败", exc_info=True)
        # 按「当前屏幕上正在显示的」角色贴边：肥鱼就肥鱼，Grok 就 Grok
        self._capture_visible_character(sprite)
        log.info(
            "CrossPet 贴边 → %s out=%s char=%s fish=%s",
            side, self.out, self._character or "-", self._dock_fish,
        )
        self._apply()

    def _capture_visible_character(self, sprite) -> None:
        """以 sprite 当前罩层为准，不要用跟随里上次 Agent 角色顶掉肥鱼。"""
        costume = getattr(sprite, "_crosspet_costume", None)
        token = str(getattr(sprite, "_crosspet_costume_token", "") or "")
        if costume is None or getattr(costume, "isNull", lambda: True)():
            self._dock_fish = True
            # 仍记下跟随角色，忙时跑出来可换装；缩着时不强制换
            try:
                from .crosspet_follow import follow_diagnostics

                d = follow_diagnostics()
                cid = str(d.get("character") or "")
                if cid and cid not in ("", "current", "fish"):
                    self._character = cid
                self._follow_pose = str(d.get("pose") or d.get("fx_pose") or "idle")
            except Exception:
                pass
            return
        self._dock_fish = False
        cid = token.split(":", 1)[0].strip() if token else ""
        if cid and cid not in ("", "current", "fish"):
            self._character = cid
        else:
            try:
                from .crosspet_follow import follow_diagnostics

                d = follow_diagnostics()
                alt = str(d.get("character") or "")
                if alt and alt not in ("", "current", "fish"):
                    self._character = alt
                self._follow_pose = str(d.get("pose") or d.get("fx_pose") or "idle")
            except Exception:
                pass
        pose = ""
        if ":" in token:
            pose = token.split(":", 1)[1].strip()
        if pose:
            self._follow_pose = pose

    def _body(self, sprite) -> QRectF:
        if sprite is None:
            return QRectF()
        try:
            br = sprite.body_rect()
            if br is not None and not br.isNull():
                return QRectF(br)
        except Exception:
            pass
        try:
            r = sprite.rect()
            return QRectF(r) if r is not None else QRectF()
        except Exception:
            return QRectF()

    def _is_busy(self) -> bool:
        try:
            from .crosspet_follow import follow_diagnostics

            d = follow_diagnostics()
        except Exception:
            d = {}
        pose = str(d.get("fx_pose") or d.get("pose") or self._follow_pose or "idle").lower()
        ts = float(d.get("ts") or 0)
        now = time.time()
        if self._docked_at and ts and ts <= self._docked_at:
            return False
        age = float(d.get("age_sec")) if isinstance(d.get("age_sec"), (int, float)) else (
            (now - ts) if ts else 1e9
        )
        base = pose.split("_", 1)[0] if pose.startswith(("busy_", "swamped_")) else pose
        if base == "asking" and age < ASKING_SEC:
            return True
        if base in CELEBRATE and age < CELEBRATE_SEC:
            return True
        if base in ("idle", "sleeping", "tired", ""):
            return False
        if base in WORK_POSES or pose in WORK_POSES:
            return age < WORK_SEC
        return False

    def _tick(self) -> None:
        if not self.enabled():
            if self.side is not None:
                self.undock(reason="feature_off")
            return
        if self.side is None:
            return
        busy = self._is_busy()
        if busy != self.out:
            self.out = busy
            self.peek = False
            self._hover_since = None
            self._leave_since = None
            self._last_key = None
            log.info("CrossPet 贴边 busy→%s", busy)
        if not self.out:
            self._update_hover()
        self._apply()

    def _update_hover(self) -> None:
        sprite = self._get_sprite()
        if sprite is None:
            return
        now = time.time()
        inside = self._cursor_over_sprite(sprite)
        if inside:
            self._leave_since = None
            if self.peek:
                return
            if self._hover_since is None:
                self._hover_since = now
            elif now - self._hover_since >= HOVER_ENTER_SEC:
                self.peek = True
                self._hover_since = None
                self._last_key = None
            return
        self._hover_since = None
        if self.peek:
            if self._leave_since is None:
                self._leave_since = now
            elif now - self._leave_since >= HOVER_LEAVE_SEC:
                self.peek = False
                self._leave_since = None
                self._last_key = None

    def _cursor_over_sprite(self, sprite) -> bool:
        try:
            gp = QCursor.pos()
            # sprite 在 overlay 局部坐标；用 scene/window 映射
            overlay = getattr(sprite, "parent", None)
            # PetSprite 不一定是 QWidget；用宿主 overlay
            host = getattr(sprite, "_host", None) or getattr(sprite, "host", None)
            win = None
            if host is not None:
                win = getattr(host, "overlay", None)
            if win is None:
                win = getattr(sprite, "window", None)
            if win is None or not hasattr(win, "mapFromGlobal"):
                # 退：用屏幕几何粗判
                body = self._body(sprite)
                # 无法映射时不当悬停
                return False
            local = win.mapFromGlobal(gp)
            body = self._body(sprite)
            # body 已是 overlay 局部
            return body.contains(QPointF(local))
        except Exception:
            return False

    def _tuck_pose_name(self) -> str:
        """左右有 edge_*；上下无专用立绘 → idle（半身藏出）。"""
        if self.side in ("left", "right"):
            return f"edge_{self.side}" + ("_peek" if self.peek else "")
        return "idle"

    def _sprite_pos(self, sprite) -> QPointF | None:
        try:
            sp = sprite.pos
            if callable(sp):
                sp = sp()
            return QPointF(sp)
        except Exception:
            return None

    def _costume_art_rect(self, sprite) -> QRectF | None:
        """当前 CrossPet 立绘在 overlay 里的绘制矩形（对齐 rebuild 里居中贴底）。"""
        costume = getattr(sprite, "_crosspet_costume", None)
        if costume is None or costume.isNull():
            return None
        rebuild = getattr(sprite, "_rebuild_pixmap", None)
        if callable(rebuild):
            try:
                rebuild()
            except Exception:
                pass
        try:
            from .crosspet_fx import CROSSPET_ART_BOOST

            w_phys, h_phys = sprite._scaled_size()
            dpr = max(1.0, float(getattr(sprite, "_dpr", 1.0) or 1.0))
            boost = float(CROSSPET_ART_BOOST)
            target_h = max(1, int(round(h_phys * boost)))
            src_w = float(costume.width()) * (target_h / max(1.0, float(costume.height())))
            src_h = float(target_h)
            if src_w > w_phys * 1.35:
                src_w = float(int(w_phys * 1.35))
                src_h = src_w * (float(costume.height()) / max(1.0, float(costume.width())))
            x_phys = max(0.0, (w_phys - src_w) / 2.0)
            canvas_h = max(float(h_phys), src_h)
            y_phys = max(0.0, canvas_h - src_h)
            sp = self._sprite_pos(sprite)
            if sp is None:
                return None
            # 脚底对齐 sprite.pos；pixmap 更高时头顶上探（同 _paint_crosspet_composited）
            extra_logic = max(0.0, (canvas_h - h_phys) / dpr)
            left = sp.x() + x_phys / dpr
            top = sp.y() - extra_logic + y_phys / dpr
            return QRectF(left, top, src_w / dpr, src_h / dpr)
        except Exception:
            return None

    def _dock_cut(self, sprite, *, use_edge_art: bool) -> float:
        """切口在 overlay 坐标（横贴边取 x，竖贴边取 y）。同网页 ``dockCut``。"""
        body = self._body(sprite)
        side = self.side
        if side in ("left", "right"):
            if use_edge_art:
                art = self._costume_art_rect(sprite)
                if art is not None and not art.isNull():
                    return art.left() if side == "left" else art.right()
                r = sprite.rect()
                return float(r.left() if side == "left" else r.right())
            return body.center().x()
        # top / bottom：无 edge 立绘 → 身体中线
        if use_edge_art:
            art = self._costume_art_rect(sprite)
            if art is not None and not art.isNull():
                return art.top() if side == "top" else art.bottom()
        return body.center().y()

    def _apply(self) -> None:
        sprite = self._get_sprite()
        if sprite is None or self.side is None:
            return
        # 钳制侧与贴边状态保持一致（热重载/重启后仍可能丢）
        try:
            setter = getattr(sprite, "set_dock_side", None)
            if callable(setter) and getattr(sprite, "dock_side", None) != self.side:
                setter(self.side)
        except Exception:
            pass
        if self.out:
            # 跑出来：不盖 edge 立绘（跟随管），只钉在边上（整身在屏内）
            self._using_edge_art = False
            key = ("out", self.side, self._character, self._follow_pose)
            self._place(sprite, mode="out")
            if key != self._last_key:
                self._last_key = key
            return
        # 贴边时是肥鱼 → 保持肥鱼半身藏出，绝不换成上次 Agent 的 CrossPet
        if self._dock_fish:
            self._using_edge_art = False
            key = ("tuck-fish", self.side, self.peek)
            if key != self._last_key:
                meta = {
                    "name": "",
                    "quota": "",
                    "dock": True,
                    "dock_fish": True,
                    "dock_side": self.side,
                    "dock_peek": self.peek,
                    "fx_pose": "idle",
                    "character": "fish",
                    "pose": "idle",
                    "fish": True,
                }
                try:
                    self._apply_costume("", "idle", None, meta)
                except TypeError:
                    self._apply_costume("", "idle", None)
                except Exception:
                    log.debug("贴边保持肥鱼失败", exc_info=True)
                self._last_key = key
            self._place(sprite, mode="peek" if self.peek else "tuck")
            return
        pose = self._tuck_pose_name()
        cid = (self._character or "").strip() or "deepseek"
        key = ("tuck", self.side, self.peek, cid, pose)
        if key != self._last_key:
            img, is_edge = _load_edge_image(cid, pose)
            self._using_edge_art = bool(is_edge and self.side in ("left", "right"))
            meta = {
                "name": "",
                "quota": "",
                "dock": True,
                "dock_side": self.side,
                "dock_peek": self.peek,
                "fx_pose": pose,
                "character": cid,
                "pose": pose,
            }
            try:
                self._apply_costume(cid, pose, img, meta)
            except TypeError:
                self._apply_costume(cid, pose, img)
            except Exception:
                log.debug("贴边换装失败", exc_info=True)
            self._last_key = key
        self._place(sprite, mode="peek" if self.peek else "tuck")

    def _place(self, sprite, *, mode: str) -> None:
        """对齐 CrossPet ``ApplyDock`` + 网页 ``dockCut``。

        - 有 ``edge_*``：切口 = 立绘外边 → 整张贴边图露在屏上（不要再藏一半）
        - 无 edge / 上下边：切口 = 身体中线 → 半身藏出
        - out：整身在屏内，身体外缘贴工作区边
        """
        work = QRectF(self._get_work_rect())
        body = self._body(sprite)
        if work.isNull() or body.isNull() or self.side is None:
            return
        sp = self._sprite_pos(sprite)
        if sp is None:
            return
        body_off_x = body.x() - sp.x()
        body_off_y = body.y() - sp.y()
        bw = max(8.0, body.width())
        bh = max(8.0, body.height())
        new_x = sp.x()
        new_y = sp.y()

        if mode == "out":
            # 整窗贴边：身体完全在工作区内，外缘齐边
            if self.side == "left":
                new_x = work.left() - body_off_x
            elif self.side == "right":
                new_x = work.right() - bw - body_off_x
            elif self.side == "top":
                new_y = work.top() - body_off_y
            else:
                new_y = work.bottom() - bh - body_off_y
        else:
            use_edge = bool(self._using_edge_art and self.side in ("left", "right"))
            cut = self._dock_cut(sprite, use_edge_art=use_edge)
            if self.side == "left":
                # cut → work.left；有 edge 时 cut=立绘左边，整图在屏内
                new_x = sp.x() + (work.left() - cut)
            elif self.side == "right":
                new_x = sp.x() + (work.right() - cut)
            elif self.side == "top":
                new_y = sp.y() + (work.top() - cut)
            else:
                new_y = sp.y() + (work.bottom() - cut)
            # 无 edge 的中线切口已经是半身；use_edge 时不再额外藏

        # 非贴边轴仍夹在工作区
        try:
            if self.side in ("left", "right"):
                top = work.top() - body_off_y
                bot = work.bottom() - bh - body_off_y
                new_y = max(top, min(new_y, bot))
            else:
                left = work.left() - body_off_x
                right = work.right() - bw - body_off_x
                new_x = max(left, min(new_x, right))
        except Exception:
            pass
        try:
            setter = getattr(sprite, "set_pos", None)
            if callable(setter):
                setter(QPointF(new_x, new_y))
        except Exception:
            log.debug("贴边落位失败", exc_info=True)


_dock: CrossPetDock | None = None


def get_dock() -> CrossPetDock | None:
    return _dock


def start_dock(
    config,
    *,
    get_sprite: Callable[[], Any],
    get_work_rect: Callable[[], QRectF],
    apply_costume: Callable[..., None],
    get_global_offset: Callable[[], QPointF] | None = None,
    parent: QObject | None = None,
) -> CrossPetDock:
    global _dock
    if _dock is None:
        _dock = CrossPetDock(
            config,
            get_sprite=get_sprite,
            get_work_rect=get_work_rect,
            apply_costume=apply_costume,
            get_global_offset=get_global_offset,
            parent=parent,
        )
    else:
        _dock.config = config
        _dock._get_sprite = get_sprite
        _dock._get_work_rect = get_work_rect
        _dock._get_global_offset = get_global_offset
        _dock._apply_costume = apply_costume
    # 关掉旧边缘探头，避免两套贴边抢
    try:
        if bool(config.get("edge_probe_enabled", False)):
            config.set("edge_probe_enabled", False)
            log.info("已关闭旧「边缘探头」，改用 CrossPet 贴边")
    except Exception:
        pass
    return _dock
