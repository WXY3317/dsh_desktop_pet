"""Tests for Tier 1 & Tier 2 CPU optimization changes."""

from types import SimpleNamespace

from PySide6.QtCore import QPoint, QPointF, QRect, Qt
from PySide6.QtGui import QColor, QImage
from PySide6.QtWidgets import QApplication, QWidget

from pet import overlay_peripherals, platform_win, tick_driver, tick_governor
from pet.config import Config
from pet.pet_sprite import PetSprite


def test_per_pixel_controller_uses_sprite_bounds_for_overlay_polling():
    app = QApplication.instance() or QApplication([])
    ctrl = object.__new__(platform_win.WindowsPerPixelInputController)
    sprite = SimpleNamespace(visible=True, paint_bounds=lambda: QRect(100, 100, 120, 120))
    win = SimpleNamespace(
        width=lambda: 1920,
        height=lambda: 1080,
        mapFromGlobal=lambda p: p,
        sprites=[sprite],
    )
    ctrl._window = win

    # Far from sprite on a full-screen overlay -> idle 120ms tier.
    assert ctrl._cursor_inside_window(QPoint(1500, 800)) is False
    # Inside sprite (or within 24px margin) -> active 25ms tier.
    assert ctrl._cursor_inside_window(QPoint(150, 150)) is True
    assert ctrl._cursor_inside_window(QPoint(85, 110)) is True
    assert ctrl.NORMAL_POLL_INTERVAL_MS == 25
    assert ctrl.IDLE_POLL_INTERVAL_MS == 120

    # Also verify real __init__ sets CoarseTimer without NameError.
    real_win = QWidget()
    real_ctrl = platform_win.WindowsPerPixelInputController(real_win)
    try:
        assert real_ctrl._timer.timerType() == Qt.TimerType.CoarseTimer
        assert real_ctrl._timer.interval() == real_ctrl.IDLE_POLL_INTERVAL_MS
    finally:
        real_ctrl._timer.stop()
        real_win.close()
    app.processEvents()


def test_peripheral_and_tick_defaults_are_low_cpu(tmp_path):
    assert overlay_peripherals._CURSOR_POLL_MS == 200
    assert overlay_peripherals._FULLSCREEN_POLL_MS == 2000
    assert tick_governor.TIER_INTERVAL_MS[tick_governor.TIER_IDLE_STILL] == 500
    cfg = Config(base=tmp_path)
    assert cfg.get("idle_low_fps_enabled") is True
    assert cfg.get("idle_low_fps_threshold") == 15.0


def test_pet_sprite_prescaled_lru_cache_avoids_repeat_scaling():
    app = QApplication.instance() or QApplication([])
    calls = {"count": 0}
    img0 = QImage(64, 64, QImage.Format.Format_ARGB32_Premultiplied)
    img0.fill(QColor(255, 0, 0, 255))
    img1 = QImage(64, 64, QImage.Format.Format_ARGB32_Premultiplied)
    img1.fill(QColor(0, 255, 0, 255))

    class StubClip:
        def __init__(self):
            self.frame = 0

        def currentFrameNumber(self):
            return self.frame

        def currentImage(self):
            calls["count"] += 1
            return img0 if self.frame == 0 else img1

    class StubLibrary:
        no_mirror = set()

        def get(self, _name):
            return None

    clip = StubClip()
    sprite = PetSprite(StubLibrary(), pos=QPointF(0, 0), scale=1.0)
    try:
        sprite._clip = clip
        # First pass builds & caches frame 0 and frame 1.
        assert sprite._rebuild_pixmap() is True
        assert calls["count"] == 1
        clip.frame = 1
        assert sprite._rebuild_pixmap() is True
        assert calls["count"] == 2

        # Looping back to frame 0 hits the LRU cache -> zero clip_current_image/scaling calls!
        clip.frame = 0
        assert sprite._rebuild_pixmap() is True
        assert calls["count"] == 2

        # Changing scale clears the cache cleanly.
        sprite.scale = 1.5
        assert len(sprite._frame_cache) <= 1
    finally:
        sprite.close()
        assert len(sprite._frame_cache) == 0
        app.processEvents()
