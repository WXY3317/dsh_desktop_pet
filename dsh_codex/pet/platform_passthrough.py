# -*- coding: utf-8 -*-
"""非 Windows 逐像素输入穿透 —— Qt 属性 + 原生输入穿透标志的轮询实现。

背景（发布阻断级）：新架构默认拓扑是全屏 overlay（``pet/overlay_window.py``：
一个全屏透明窗承载全部 sprite）。逐像素穿透此前只有 Windows 实现
（``pet/platform_win.py`` 的 ``WindowsPerPixelInputController``：WS_EX_TRANSPARENT
扩展样式位 + 光标轮询）；Linux/macOS 上整屏 overlay 就是一个整屏输入区，桌面
点击被整块吞掉。本模块把**同一套轮询协议**落到非 Windows 平台：

- **轮询档位**与 Windows 控制器逐值相同（盒内 10ms / 盒外 50ms / 拖拽 100ms）；
- **判定输入**相同（``window.mouse_through``、``window._press_global``、
  ``isVisible()``、``mapFromGlobal`` + ``window._is_transparent_at(local)``）；
- **落点**不同：Windows 写扩展样式位，这里写 Qt 窗口的
  ``WA_TransparentForMouseEvents`` 属性 + ``Qt::WindowTransparentForInput`` 标志。

为什么两处都要写（Qt 6.8 源码证据 + 本机 offscreen 实测）：

1. ``QWidget::setAttribute(WA_TransparentForMouseEvents)`` 只翻 QWidget 自己的
   属性位（qwidget.cpp:11516 的 case 是空实现）。属性转成窗口标志的
   ``QWidgetPrivate::adjustFlags``（qwidget.cpp:933）只在**窗口创建**时
   （``QWidgetPrivate::init``，qwidget.cpp:995）与 ``setWindowFlags``
   （qwidget.cpp:11020）各跑一次——窗口已创建后再设属性**不会**下发到平台层
   （本机 offscreen 实测：``windowHandle().flags()`` 不变）；属性本身只保证
   应用内事件不再投给该窗口（qapplication.cpp:744-760 ``pickMouseReceiver``）。
2. 跨应用穿透由平台层执行，入口都是窗口标志 ``Qt::WindowTransparentForInput``：
   X11 在 ``QXcbWindow::create`` / ``setWindowFlags`` 里翻成 XFixes 输入形状
   （qxcbwindow.cpp:978、943、1278），macOS 在 ``QCocoaWindow::setWindowFlags``
   里翻成 ``[NSWindow setIgnoresMouseEvents:]``（qcocoawindow.mm:733-742）。
   两条路径都支持 ``QWindow::setFlag`` **原地更新**（qwindow.cpp:979-988 →
   ``platformWindow->setWindowFlags``），不重建原生窗口——这正是 10ms 级切换
   能用的原因（``QWidget::setWindowFlag`` 走 ``setParent`` 会重建原生窗口，
   全屏 overlay 上必然频闪）。

分层：**该不该穿透**是纯函数 ``passthrough_decision``（离线可穷举），Qt 层只
负责把窗口事实摊平喂进去、把结论落到窗口上。

**显示契约**（三拍，少一拍就会有一段「状态读起来对、平台侧其实没生效」）：

1. ``showEvent`` 里 ``resume()`` 同步收敛一次——``show()`` 返回时穿透态已经正确，
   不必等 10ms 首拍定时器；
2. ``resume()`` 同时排一次延迟对账 ``_reconcile_after_show``（``singleShot(0)``）：
   X11 上置顶标志触发的原生重建发生在 ``QXcbWindow::show()``，**晚于** showEvent；
   新窗口沿用旧的 ``m_transparent`` 缓存会让 ``setTransparentForMouseEvents(True)``
   早退、空输入区域不重建，而属性/标志/句柄可能全都读起来「已一致」。对账因此不看
   缓存，直接对当前目标态做一次**先清再立**的真重放；
3. 之后轮询表按光标位置 10/50ms 接管常规收敛。

未在本机验证（诚实登记）：X11/macOS 的真实跨应用穿透行为本机（Windows）无法
执行。已知边界：X11 缺 XFixes 扩展时 ``QXcbWindow::setTransparentForMouseEvents``
会静默早退（qxcbwindow.cpp:1279-1281）；Wayland 原生会话（非 XWayland）下
Qt 是否处理该标志未验证。见交付报告「未实测项」。
"""

from __future__ import annotations

import ctypes
import logging
import os
import sys
from typing import TYPE_CHECKING

from PySide6.QtCore import QPoint, QRect, QTimer, Qt
from PySide6.QtGui import QCursor, QGuiApplication

if TYPE_CHECKING:
    from .overlay_window import OverlayWindow

_TRANSPARENT_ATTR = Qt.WidgetAttribute.WA_TransparentForMouseEvents
_TRANSPARENT_FLAG = Qt.WindowType.WindowTransparentForInput

#: macOS 专用落窗短路开关（issue #314；模块级常量便于测试替换）。
_IS_MACOS = sys.platform == "darwin"


def passthrough_decision(*, mouse_through: bool, press_active: bool,
                         visible: bool, inside_bounds: bool,
                         transparent_pixel: bool) -> bool:
    """该不该把窗口设成输入穿透（纯函数：与 Windows 控制器同一真值表）。

    分支顺序即语义，与 ``platform_win.WindowsPerPixelInputController.
    should_click_through`` 逐条对应：

    1. ``mouse_through``（用户手动穿透开关）→ 恒穿透；
    2. 拖拽中（``_press_global`` 非 None）或窗口不可见 → 恒不穿透
       （拖拽期必须持续收到鼠标事件；隐藏窗口不收事件）；
    3. 光标在窗口包围盒外 → 不穿透（那里的样式没有意义，且盒内判定要付
       逐像素命中查询的钱）；
    4. 否则看逐像素命中：光标处没有任何 sprite 的不透明像素 = 穿透到下层应用。
    """
    if mouse_through:
        return True
    if press_active or not visible:
        return False
    if not inside_bounds:
        return False
    return bool(transparent_pixel)


class QtPerPixelInputController:
    """非 Windows 逐像素输入穿透：Qt 属性 + 原生输入穿透标志 + 光标轮询。

    单独成类而不是改 ``WindowsPerPixelInputController``：Windows 侧已经生产
    验证（扩展样式位、句柄变化重放、低频校正都有实机依据），两边真正共用的只有
    「轮询档位 + 判定真值表」，抽公共基类要动它，风险大于收益。跨平台一致性由
    测试钉住（``tests/test_platform_passthrough.py`` 的真值表对齐用例）。
    """

    #: 显示后延迟对账的延迟拍数：0 = 下一事件循环拍，此时平台显示（X11 的
    #: ``QXcbWindow::show()`` 里可能还有一次置顶标志触发的原生重建）已完成。
    RECONCILE_DELAY_MS = 0
    NORMAL_POLL_INTERVAL_MS = 10
    #: 光标在窗口包围盒外：逐像素判定必然「无命中 → 穿透」，低频空转即可
    #: （overlay 铺满整屏时，盒内判定还要每 tick 走一遍全部 sprite 的 alpha 查询）。
    IDLE_POLL_INTERVAL_MS = 50
    DRAG_POLL_INTERVAL_MS = 100

    # 类级默认值：测试可以 ``object.__new__`` 绕过 __init__ 拼控制器（同
    # platform_win 惯例）。记的是上一次真写时用的**原生窗口句柄**（见
    # ``_handle_win_id``）：None = 还没写过，句柄变化 = 平台重建过原生窗口，
    # 两种情况都必须真重放（不能信「属性/标志读起来已一致」）。
    _applied_win_id: int | None = None
    #: 上一次真写的**目标态**（macOS 专用短路，见 ``_apply_through``）。
    _applied_state: bool | None = None

    def __init__(self, window: "OverlayWindow") -> None:
        self._window = window
        self._timer = QTimer(window)
        self._timer.setInterval(self.NORMAL_POLL_INTERVAL_MS)
        self._timer.timeout.connect(self.refresh)
        self._timer.start()

    # ---------------------------------------------------------------- 判定（协议入口）
    def should_click_through(self, global_pos: QPoint) -> bool:
        win = self._window
        mouse_through = bool(getattr(win, "mouse_through", False))
        press_active = getattr(win, "_press_global", None) is not None
        visible = bool(win.isVisible())
        # 廉价事实先短路：命中判定要遍历全部 sprite 的粗筛+alpha 查询，只在
        # 前三条都不短路时才算（顺序与 platform_win 相同）。
        inside_bounds = False
        transparent_pixel = False
        if not mouse_through and not press_active and visible:
            local = win.mapFromGlobal(global_pos)
            inside_bounds = QRect(0, 0, win.width(), win.height()).contains(local)
            if inside_bounds:
                transparent_pixel = bool(win._is_transparent_at(local))
        return passthrough_decision(
            mouse_through=mouse_through, press_active=press_active,
            visible=visible, inside_bounds=inside_bounds,
            transparent_pixel=transparent_pixel)

    def _cursor_inside_window(self, global_pos: QPoint) -> bool:
        """光标是否落在窗口包围盒内（两段式轮询的定档判据）。"""
        win = self._window
        local = win.mapFromGlobal(global_pos)
        return QRect(0, 0, win.width(), win.height()).contains(local)

    def _sync_poll_interval(self, inside: bool) -> None:
        """按光标位置切档：盒内 10ms（逐像素跟手），盒外 50ms（低频）。

        拖拽中（``_press_global`` 非 None）不参与定档：100ms 档由
        ``set_drag_active`` 独占（拖拽期判定恒 False，轮询只是保活）。
        """
        if getattr(self._window, "_press_global", None) is not None:
            return
        target = (self.NORMAL_POLL_INTERVAL_MS if inside
                  else self.IDLE_POLL_INTERVAL_MS)
        if self._timer.interval() != target:
            self._timer.setInterval(target)

    def refresh(self) -> None:
        try:
            pos = QCursor.pos()
            self._sync_poll_interval(self._cursor_inside_window(pos))
            self._apply_through(self.should_click_through(pos))
        except (AttributeError, OSError, RuntimeError):
            logging.debug("更新 Qt 逐像素鼠标穿透失败", exc_info=True)

    # ---------------------------------------------------------------- 落点（薄 Qt 层）
    @staticmethod
    def _handle_win_id(win, handle) -> int:
        """当前原生窗口句柄：优先 QWindow 的 winId（活读），退到 QWidget 的值。

        ``QWidget::winId()`` 返回 widget 侧缓存；平台在 ``QXcbWindow::show()`` 里
        重建原生窗口时它不会更新，用它判「句柄是否变化」会漏检——漏掉的正好是
        X11 置顶重建这一类。``QWindow::winId()`` 是 ``platformWindow->winId()``
        的活读，重建后立刻是新值（X11 上是新 XID）。
        """
        if handle is not None:
            return int(handle.winId())
        return int(win.winId())

    def _apply_through(self, enabled: bool, *, force: bool = False) -> bool:
        """把目标穿透态落到窗口：Qt 属性 + 原生输入穿透标志。

        状态已是目标态时直接跳过（返回 False）——10ms 档下这必须是纯内存比较，
        否则每 tick 都要改一次窗口。跳过条件三条同时成立：属性是目标态、原生
        标志是目标态、**原生窗口句柄未变**（判据见 ``_handle_win_id``）。

        「真重放」（先清再立：``False`` 写一次再写目标值）在两种情况下必须做：

        1. ``force=True``——show 之后的延迟对账（见 ``_reconcile_after_show``）：
            X11 上置顶标志触发的原生重建发生在 ``QXcbWindow::show()``，晚于
            ``QWidget::showEvent`` 的第一次收敛；重建后的新窗口沿用旧的
            ``m_transparent`` 缓存，``setTransparentForMouseEvents(True)`` 早退、
            **空输入区域不重建**，而属性/标志/句柄可能全都读起来「已一致」，正常
            轮询于是永久跳过。只有真写一遍（先清缓存再立）才能把状态压回平台。
        2. 检测到原生窗口重建（句柄变化）——同款平台缓存风险（``platform_win``
           对扩展样式位有同款防御）。

        读属性/读标志都是纯 Qt 内存读（无系统调用），所以不需要 Windows 侧那种
        「每 N 次 refresh 才校正一次」的低频窗口：属性被外部改写会在一个 tick
        内被收敛回来。
        """
        win = self._window
        handle = win.windowHandle()
        win_id = self._handle_win_id(win, handle)
        recreated = self._applied_win_id is not None and self._applied_win_id != win_id
        if not force:
            # macOS 专用短路（issue #314）：QCocoaWindow 读不回
            # ``WindowTransparentForInput``（下面的 ``flag_ok`` 在 macOS 恒为
            # False），于是每个轮询 tick 都重设窗口 flags——而
            # ``QCocoaWindow::setWindowFlags`` 伴随原生窗口重建并把本 App
            # **激活**，用户的前台窗口被踢成失活。macOS 上以本控制器自记的
            # 落窗状态为准：已是目标态且句柄未变就什么也不做。
            # 但属性侧（``WA_TransparentForMouseEvents``）在 macOS 同样可读
            # （纯 Qt 内存读），外部改写属性仍然走读回收敛——自记状态只替
            # 读不回的标志侧背书，不替读得回的属性侧背书。
            if _IS_MACOS and not recreated:
                if (self._applied_state is not None
                        and bool(self._applied_state) == enabled
                        and bool(win.testAttribute(_TRANSPARENT_ATTR)) == enabled):
                    return False
            attribute_ok = bool(win.testAttribute(_TRANSPARENT_ATTR)) == enabled
            flag_ok = (handle is None
                       or bool(handle.flags() & _TRANSPARENT_FLAG) == enabled)
            if attribute_ok and flag_ok and not recreated:
                return False
        pair = force or recreated
        if pair:
            # 先清：同名写入会被 QWidget::setAttribute / QWindow::setFlag 早退吃掉，
            # 而平台侧缓存可能仍认为「已是目标态」。
            win.setAttribute(_TRANSPARENT_ATTR, False)
        win.setAttribute(_TRANSPARENT_ATTR, enabled)
        if handle is not None:
            if pair:
                handle.setFlag(_TRANSPARENT_FLAG, False)
            handle.setFlag(_TRANSPARENT_FLAG, enabled)
        self._applied_win_id = win_id
        self._applied_state = enabled
        return True

    def resume(self) -> None:
        """隐藏后恢复（与 ``stop()`` 对称）：同步收敛一次、重开轮询表、排一次对账。

        「显示即立刻写正确穿透态」是硬要求：显示后不能有一段时间按陈旧状态吞掉
        点击。所以先作废缓存、同步 refresh 一次，再开表；最后排一次延迟对账兜住
        「平台显示阶段又重建了原生窗口」（Major：X11 置顶标志的重建晚于 showEvent）。
        """
        self._applied_win_id = None
        self._applied_state = None
        self.refresh()
        self._timer.start()
        QTimer.singleShot(self.RECONCILE_DELAY_MS, self._window,
                          self._reconcile_after_show)

    def _reconcile_after_show(self) -> None:
        """显示完成后的强制对账：不看缓存，把当前目标态真重放一遍（见 ``_apply_through``）。

        已经隐藏/关闭（``stop()`` 停过表）时早退：那条路径刚把穿透态清掉，迟到的
        对账不能又写回去。整个体包 try：这是异步投递（singleShot），投递方不知道
        窗口/控制器是否已被销毁，死包装器上的 Qt 调用会以 RuntimeError 冒成
        unraisable（同 overlay_window._alive 的处置口径）。
        """
        try:
            if not self._timer.isActive():
                return
            pos = QCursor.pos()
            self._apply_through(self.should_click_through(pos), force=True)
        except (AttributeError, OSError, RuntimeError):
            logging.debug("显示后对账 Qt 逐像素穿透失败", exc_info=True)

    def set_drag_active(self, active: bool) -> None:
        """拖拽按下/松手时切换轮询频率。

        拖拽（``_press_global`` 非 None）期间判定恒 False，每 10ms 轮询纯属空转：
        降频到 100ms。松手后立即按光标位置重新定档（盒内 10ms / 盒外 50ms）并
        强制刷新一次穿透态；非拖拽状态重复调用是 no-op。
        """
        if active:
            if self._timer.interval() != self.DRAG_POLL_INTERVAL_MS:
                self._timer.setInterval(self.DRAG_POLL_INTERVAL_MS)
            return
        if self._timer.interval() == self.NORMAL_POLL_INTERVAL_MS:
            return
        self._timer.setInterval(self.NORMAL_POLL_INTERVAL_MS)
        self.refresh()

    def stop(self) -> None:
        """停表（隐藏/关闭），并清掉穿透态（``mouse_through`` 除外）。

        缓存作废的理由同 Windows 侧：停表期间窗口可能被外部改写/重建，下次
        refresh 必须重新读一遍真实状态。清穿透态是让「未显示」与「未穿透」对齐：
        隐藏窗口留着穿透位没有意义，重新显示时由 ``resume``（同步收敛）与延迟对账
        重新建立正确状态；用户手动穿透开关（``mouse_through``）是用户意愿，保留。
        """
        self._timer.stop()
        self._applied_win_id = None
        self._applied_state = None
        if not bool(getattr(self._window, "mouse_through", False)):
            try:
                self._apply_through(False)
            except (AttributeError, OSError, RuntimeError):
                pass


# ---------------------------------------------------------------- Linux X11 / XWayland ShapeInput 控制器
# 背景（Linux Wayland / XWayland / WSLg 实机根因）：
# 上面的 ``QtPerPixelInputController`` 靠 ``QCursor.pos()`` 轮询决定何时切回
# ``WindowTransparentForInput=False``。但 XWayland（Ubuntu 22/24 GNOME Wayland 与
# Windows WSLg 均走 XWayland）出于安全隔离，光标不在任何可收输入的 X11 窗上时
# 不会向 XQueryPointer 推送真实坐标——一旦全屏 overlay 在首拍被设成整窗穿透，
# 光标永远进不来、``QCursor.pos()`` 永远冻结，桌宠彻底点不动也拖不动。
#
# 解法：在 X11/xcb 后端直接用 XShape 扩展的 ``ShapeInput``（只裁输入区，不动
# ``ShapeBounding``，透明抗锯齿边缘完全保留），把可点击输入区精确设成各可见
# sprite 的身体矩形并集；其余桌面区域由 X11/XWayland 原生穿透给下层应用，
# 不依赖全局光标轮询；拖拽/瞄准期间临时放开为整窗，保证快速拖拽不脱手。

_X11_SHAPE_BOUNDING = 0
_X11_SHAPE_SET = 0
_X11_SHAPE_INPUT = 2
_X11_UNSORTED = 0


def _is_wslg() -> bool:
    return bool(os.environ.get("WSL_INTEROP") or os.environ.get("WSL_DISTRO_NAME"))


class _XRectangle(ctypes.Structure):
    _fields_ = [
        ("x", ctypes.c_short),
        ("y", ctypes.c_short),
        ("width", ctypes.c_ushort),
        ("height", ctypes.c_ushort),
    ]


_X11_SHAPE_API: tuple | None | bool = False


def _load_x11_shape_api():
    """惰性加载 libX11 + libXext 的 XShapeCombineRectangles（失败缓存 None）。"""
    global _X11_SHAPE_API
    if _X11_SHAPE_API is not False:
        return _X11_SHAPE_API
    if not sys.platform.startswith("linux"):
        _X11_SHAPE_API = None
        return None
    try:
        libx11 = ctypes.CDLL("libX11.so.6")
        libxext = ctypes.CDLL("libXext.so.6")
        libx11.XOpenDisplay.argtypes = [ctypes.c_char_p]
        libx11.XOpenDisplay.restype = ctypes.c_void_p
        libx11.XCloseDisplay.argtypes = [ctypes.c_void_p]
        libx11.XFlush.argtypes = [ctypes.c_void_p]
        libx11.XFree.argtypes = [ctypes.c_void_p]
        libx11.XQueryTree.argtypes = [
            ctypes.c_void_p,
            ctypes.c_ulong,
            ctypes.POINTER(ctypes.c_ulong),
            ctypes.POINTER(ctypes.c_ulong),
            ctypes.POINTER(ctypes.c_void_p),
            ctypes.POINTER(ctypes.c_uint),
        ]
        libx11.XGetGeometry.argtypes = [
            ctypes.c_void_p,
            ctypes.c_ulong,
            ctypes.POINTER(ctypes.c_ulong),
            ctypes.POINTER(ctypes.c_int),
            ctypes.POINTER(ctypes.c_int),
            ctypes.POINTER(ctypes.c_uint),
            ctypes.POINTER(ctypes.c_uint),
            ctypes.POINTER(ctypes.c_uint),
            ctypes.POINTER(ctypes.c_uint),
        ]
        libxext.XShapeCombineRectangles.argtypes = [
            ctypes.c_void_p,
            ctypes.c_ulong,
            ctypes.c_int,
            ctypes.c_int,
            ctypes.c_int,
            ctypes.POINTER(_XRectangle),
            ctypes.c_int,
            ctypes.c_int,
            ctypes.c_int,
        ]
        _X11_SHAPE_API = (libx11, libxext)
    except Exception:
        logging.debug("加载 X11 XShape API 失败，回退 Qt 轮询穿透", exc_info=True)
        _X11_SHAPE_API = None
    return _X11_SHAPE_API


def _x11_shape_input_available() -> bool:
    if not sys.platform.startswith("linux"):
        return False
    try:
        platform = str(QGuiApplication.platformName() or "").lower()
    except Exception:
        platform = ""
    if platform != "xcb":
        return False
    return _load_x11_shape_api() is not None


class X11ShapeInputController:
    """Linux X11 / XWayland 专用输入形状控制器：用 XShape 同步裁剪客户窗与 WM 装饰父窗。"""

    POLL_INTERVAL_MS = 33
    RECONCILE_DELAY_MS = 120
    _HIT_PAD_PX = 4

    def __init__(self, window: "OverlayWindow") -> None:
        self._window = window
        self._display = None
        self._applied_key: tuple | None = None
        self._timer = QTimer(window)
        self._timer.setInterval(self.POLL_INTERVAL_MS)
        self._timer.timeout.connect(self.refresh)

    def _ensure_display(self):
        api = _load_x11_shape_api()
        if api is None:
            return None, None, None
        libx11, libxext = api
        if not self._display:
            self._display = libx11.XOpenDisplay(None)
        if not self._display:
            return None, None, None
        return libx11, libxext, self._display

    def _close_display(self) -> None:
        if not self._display:
            return
        api = _load_x11_shape_api()
        try:
            if api is not None:
                api[0].XCloseDisplay(self._display)
        except Exception:
            pass
        self._display = None

    @staticmethod
    def _wm_parent_frame(libx11, dpy, win_id: int) -> tuple[int, int, int]:
        """若窗口被 WM（如 WSLg Weston XWM）套了父框，返回 (parent_id, offset_x, offset_y)。"""
        root = ctypes.c_ulong(0)
        parent = ctypes.c_ulong(0)
        children = ctypes.c_void_p(0)
        nchildren = ctypes.c_uint(0)
        if not libx11.XQueryTree(
            dpy, win_id, ctypes.byref(root), ctypes.byref(parent),
            ctypes.byref(children), ctypes.byref(nchildren),
        ):
            return 0, 0, 0
        if children.value:
            libx11.XFree(children)
        if not parent.value or parent.value == root.value:
            return 0, 0, 0
        rx = ctypes.c_int(0)
        ry = ctypes.c_int(0)
        rw = ctypes.c_uint(0)
        rh = ctypes.c_uint(0)
        rbw = ctypes.c_uint(0)
        rdepth = ctypes.c_uint(0)
        groot = ctypes.c_ulong(0)
        if libx11.XGetGeometry(
            dpy, win_id, ctypes.byref(groot),
            ctypes.byref(rx), ctypes.byref(ry),
            ctypes.byref(rw), ctypes.byref(rh),
            ctypes.byref(rbw), ctypes.byref(rdepth),
        ):
            return int(parent.value), int(rx.value), int(ry.value)
        return int(parent.value), 0, 0

    @staticmethod
    def _apply_shape_rects(libxext, dpy, target_win: int, shape_kind: int,
                           rects: tuple[tuple[int, int, int, int], ...],
                           ox: int = 0, oy: int = 0) -> None:
        if rects:
            arr = (_XRectangle * len(rects))(
                *(_XRectangle(x + ox, y + oy, w, h) for x, y, w, h in rects)
            )
            libxext.XShapeCombineRectangles(
                dpy, target_win, shape_kind, 0, 0, arr, len(rects),
                _X11_SHAPE_SET, _X11_UNSORTED,
            )
        else:
            libxext.XShapeCombineRectangles(
                dpy, target_win, shape_kind, 0, 0, None, 0,
                _X11_SHAPE_SET, _X11_UNSORTED,
            )

    def _compute_rects(self) -> tuple[
        tuple[tuple[int, int, int, int], ...],
        tuple[tuple[int, int, int, int], ...],
    ]:
        """返回 (input_rects, bounding_rects)，均为物理像素窗口局部坐标。"""
        win = self._window
        if not bool(win.isVisible()):
            return (), ()
        dpr = max(1.0, float(getattr(win, "devicePixelRatioF", lambda: 1.0)() or 1.0))
        lw = max(1, int(win.width()))
        lh = max(1, int(win.height()))
        pw = max(1, int(round(lw * dpr)))
        ph = max(1, int(round(lh * dpr)))

        bounds = QRect(0, 0, lw, lh)
        pad = self._HIT_PAD_PX
        mouse_through = bool(getattr(win, "mouse_through", False))
        press_active = getattr(win, "_press_global", None) is not None
        aiming = bool(getattr(getattr(win, "slingshot", None), "aiming", False))

        if press_active or aiming:
            full = ((0, 0, pw, ph),)
            return (() if mouse_through else full), full

        input_rects: list[tuple[int, int, int, int]] = []
        bound_rects: list[tuple[int, int, int, int]] = []
        for sprite in getattr(win, "sprites", ()):
            if not getattr(sprite, "visible", True):
                continue
            # 视觉外框用 paint_bounds()（不裁动画道具/光晕）
            pb = (
                QRect(sprite.paint_bounds())
                if callable(getattr(sprite, "paint_bounds", None))
                else QRect(sprite.rect())
            ).adjusted(-pad, -pad, pad, pad).intersected(bounds)
            if not pb.isEmpty() and pb.width() > 0 and pb.height() > 0:
                bx = max(0, int(round(pb.x() * dpr)))
                by = max(0, int(round(pb.y() * dpr)))
                bw = max(1, min(pw - bx, int(round(pb.width() * dpr))))
                bh = max(1, min(ph - by, int(round(pb.height() * dpr))))
                if bw > 0 and bh > 0:
                    bound_rects.append((bx, by, bw, bh))

            if mouse_through:
                continue
            rotated = bool(getattr(sprite, "probe_active", False)) or (
                abs(float(getattr(sprite, "throw_rotation", 0.0) or 0.0)) >= 1e-6
            )
            if rotated and callable(getattr(sprite, "paint_bounds", None)):
                r = QRect(sprite.paint_bounds())
            elif callable(getattr(sprite, "body_rect", None)):
                r = QRect(sprite.body_rect())
            else:
                r = QRect(sprite.rect())
            r = r.adjusted(-pad, -pad, pad, pad).intersected(bounds)
            if r.isEmpty() or r.width() <= 0 or r.height() <= 0:
                continue
            x = max(0, int(round(r.x() * dpr)))
            y = max(0, int(round(r.y() * dpr)))
            w = max(1, min(pw - x, int(round(r.width() * dpr))))
            h = max(1, min(ph - y, int(round(r.height() * dpr))))
            if w > 0 and h > 0:
                input_rects.append((x, y, w, h))

        return tuple(input_rects), tuple(bound_rects)

    def _compute_input_rects(self) -> tuple[tuple[int, int, int, int], ...]:
        return self._compute_rects()[0]

    def _clear_qt_transparent_flags(self) -> None:
        win = self._window
        try:
            if win.testAttribute(_TRANSPARENT_ATTR):
                win.setAttribute(_TRANSPARENT_ATTR, False)
            handle = win.windowHandle()
            if handle is not None and bool(handle.flags() & _TRANSPARENT_FLAG):
                handle.setFlag(_TRANSPARENT_FLAG, False)
        except Exception:
            pass

    def refresh(self, *, force: bool = False, check_stale: bool = True) -> None:
        try:
            win = self._window
            if not getattr(win, "_alive", lambda: True)():
                return
            if check_stale:
                check = getattr(win, "_check_stale_press", None)
                if callable(check):
                    check()
            self._clear_qt_transparent_flags()
            handle = win.windowHandle()
            win_id = QtPerPixelInputController._handle_win_id(win, handle)
            libx11, libxext, dpy = self._ensure_display()
            if dpy is None:
                return
            parent_id, ox, oy = self._wm_parent_frame(libx11, dpy, win_id)
            input_rects, bound_rects = self._compute_rects()
            key = (win_id, parent_id, ox, oy, input_rects, bound_rects)
            if not force and key == self._applied_key:
                return
            # 1) 裁剪 Qt 客户窗的输入形状（WSLg 下同时收紧视觉 Bounding 到 sprite 矩形，
            #    让 Weston RDP RAIL 只为桌宠区域生成 Windows RAIL HRGN，其余桌面彻底穿透）
            self._apply_shape_rects(libxext, dpy, win_id, _X11_SHAPE_INPUT, input_rects)
            if _is_wslg():
                self._apply_shape_rects(libxext, dpy, win_id, _X11_SHAPE_BOUNDING, bound_rects)
            # 2) 若 WM 套了父框（如 WSLg Weston XWM 的 +32,+32 装饰框），同步裁剪父框
            if parent_id:
                self._apply_shape_rects(
                    libxext, dpy, parent_id, _X11_SHAPE_INPUT, input_rects, ox, oy,
                )
                if _is_wslg():
                    self._apply_shape_rects(
                        libxext, dpy, parent_id, _X11_SHAPE_BOUNDING, bound_rects, ox, oy,
                    )
            libx11.XFlush(dpy)
            self._applied_key = key
        except (AttributeError, OSError, RuntimeError):
            logging.debug("更新 X11 ShapeInput 穿透区域失败", exc_info=True)

    def resume(self) -> None:
        self._applied_key = None
        self._clear_qt_transparent_flags()
        self.refresh(force=True)
        self._timer.start()
        QTimer.singleShot(0, self._window, self._reconcile_after_show)
        QTimer.singleShot(self.RECONCILE_DELAY_MS, self._window, self._reconcile_after_show)

    def _reconcile_after_show(self) -> None:
        try:
            if not self._timer.isActive():
                return
            self.refresh(force=True)
        except (AttributeError, OSError, RuntimeError):
            logging.debug("显示后对账 X11 ShapeInput 失败", exc_info=True)

    def set_drag_active(self, active: bool) -> None:
        # 按下立刻放开整窗输入（此时跳过 stale 检查避免与按下竞态），松手立刻收紧回桌宠身体矩形
        self.refresh(force=True, check_stale=not active)

    def stop(self) -> None:
        self._timer.stop()
        self._applied_key = None
        self._close_display()


def create_non_win_input_controller(window: "OverlayWindow"):
    """按运行平台选择非 Windows 输入穿透控制器（Linux xcb 优先 XShape ShapeInput）。"""
    if _x11_shape_input_available():
        return X11ShapeInputController(window)
    return QtPerPixelInputController(window)
