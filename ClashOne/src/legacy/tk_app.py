#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
ClashOne —— 一个开关的 TUN 代理
打开开关 = 系统级虚拟网卡（TUN）接管全部流量，策略：新加坡优先 → 韩国 → 美国。
"""
import os
import re
import sys
import threading
import time
import queue
import tkinter as tk
from tkinter import ttk, messagebox, filedialog

import core

# ------------------------------------------------------------------ palette
BG = "#F7F8FA"
CARD = "#FFFFFF"
BORDER = "#E6E9EF"
TEXT = "#14161A"
SUB = "#6B7280"
MUTED = "#9CA3AF"
GREEN = "#16A34A"
GREEN_SOFT = "#ECFDF3"
AMBER = "#D97706"
RED = "#DC2626"
TRACK_OFF = "#DDE1E7"
TRACK_ON = "#22C55E"

FONT = "Microsoft YaHei UI"


def rounded_rect(cv, x1, y1, x2, y2, r, **kw):
    pts = [
        x1 + r, y1, x2 - r, y1, x2, y1, x2, y1 + r,
        x2, y2 - r, x2, y2, x2 - r, y2, x1 + r, y2,
        x1, y2, x1, y2 - r, x1, y1 + r, x1, y1,
    ]
    return cv.create_polygon(pts, smooth=True, **kw)


class Switch(tk.Canvas):
    """自绘开关，带滑块动画。"""

    W, H = 152, 76
    PAD = 6

    def __init__(self, master, command):
        super().__init__(master, width=self.W, height=self.H,
                         bg=CARD, highlightthickness=0, cursor="hand2")
        self.command = command
        self.on = False
        self.anim = 0.0          # 0..1
        self.busy = False
        self.bind("<Button-1>", self._click)
        self._draw()

    def _click(self, _e=None):
        if self.busy:
            return
        self.command(not self.on)

    def set_busy(self, busy):
        self.busy = busy
        self.configure(cursor="watch" if busy else "hand2")
        self._draw()

    def set_state(self, on, animate=True):
        target = 1.0 if on else 0.0
        self.on = on
        if not animate:
            self.anim = target
            self._draw()
            return
        self._animate(target)

    def _animate(self, target):
        step = 0.14 if target > self.anim else -0.14
        self.anim = max(0.0, min(1.0, self.anim + step))
        self._draw()
        if abs(self.anim - target) > 0.01:
            self.after(12, lambda: self._animate(target))

    def _draw(self):
        self.delete("all")
        t = self.anim
        r = self.H / 2
        # 轨道颜色插值
        c1 = self._mix(TRACK_OFF, TRACK_ON, t)
        rounded_rect(self, 2, 2, self.W - 2, self.H - 2, r - 2, fill=c1, outline="")
        # 内阴影（顶部一条半透明感）
        # 滑块
        kr = r - self.PAD
        cx = (r) + t * (self.W - 2 * r)
        cy = self.H / 2
        self.create_oval(cx - kr, cy - kr, cx + kr, cy + kr,
                         fill="#FFFFFF", outline="")
        # 状态文字（放在滑块的另一侧，不与滑块重叠）
        on = t >= 0.5
        label = "开" if on else "关"
        lx = 40 if on else self.W - 40
        self.create_text(lx, cy, text=label,
                         fill="#FFFFFF" if on else "#767D88",
                         font=(FONT, 15, "bold"))

    @staticmethod
    def _mix(a, b, t):
        a = a.lstrip("#")
        b = b.lstrip("#")
        ar, ag, ab = int(a[0:2], 16), int(a[2:4], 16), int(a[4:6], 16)
        br, bg, bb = int(b[0:2], 16), int(b[2:4], 16), int(b[4:6], 16)
        return "#%02X%02X%02X" % (
            int(ar + (br - ar) * t),
            int(ag + (bg - ag) * t),
            int(ab + (bb - ab) * t),
        )


class App:
    def __init__(self, root, autostart=False):
        self.root = root
        self.settings = core.load_settings()
        self.core = core.Core()
        self.settings = core.load_settings()
        self.q = queue.Queue()
        self.connected = False
        self.busy = False
        self._pending_reconnect = False
        self.last = {}
        self._picked = None          # 预热选好的 (地区, 节点, 延迟)
        self._ensure_lock = threading.Lock()
        self._prewarming = False

        root.title("ClashOne")
        root.configure(bg=BG)
        self.WIN_W, self.WIN_H = 440, 482
        root.resizable(False, False)
        try:
            ico = core.ICON_PATH
            if os.path.exists(ico):
                root.iconbitmap(default=ico)
        except Exception:
            pass

        self._center()
        self._build()
        self._pump()
        self._poll_loop()
        root.protocol("WM_DELETE_WINDOW", self._on_close)
        root.after(60, self._bring_front)
        # 后台先把内核起好、节点选好。用户点开关时只剩「开网卡」这一步。
        root.after(500, self._prewarm)
        if autostart:
            self.root.after(300, lambda: self.toggle(True))

    def _center(self):
        """窗口居中偏上，避免落在屏幕边缘或被任务栏挡住。"""
        try:
            self.root.update_idletasks()
            sw = self.root.winfo_screenwidth()
            sh = self.root.winfo_screenheight()
            x = max(0, (sw - self.WIN_W) // 2)
            y = max(0, (sh - self.WIN_H) // 3)
            self.root.geometry("%dx%d+%d+%d" % (self.WIN_W, self.WIN_H, x, y))
        except Exception:
            self.root.geometry("%dx%d" % (self.WIN_W, self.WIN_H))

    def _bring_front(self):
        """确保窗口可见并置前（防止以隐藏/最小化状态被拉起）。"""
        try:
            self.root.deiconify()
            self.root.state("normal")
            self.root.lift()
            self.root.attributes("-topmost", True)
            self.root.after(200, lambda: self.root.attributes("-topmost", False))
            self.root.focus_force()
        except Exception:
            pass

    def _on_close(self):
        # 真正退出才杀内核；平时关开关只是把网卡关掉，内核留着秒开。
        try:
            if self.core.alive():
                self.core.set_tun(False)
        except Exception:
            pass
        finally:
            self.core.stop()
        self.root.destroy()

    # -------------------------------------------------------- single instance
    @staticmethod
    def _acquire_lock():
        """命名互斥体：避免同时开两个实例抢 9091 端口。

        用 Local\ 命名空间（普通账户也能创建）；提权重启时旧进程退出需要时间，
        所以带 6 秒重试。建锁失败则放行，不因为锁问题挡住启动。
        """
        try:
            import ctypes
            k32 = ctypes.windll.kernel32
            for _ in range(30):
                h = k32.CreateMutexW(None, False, "Local\\ClashOneSingleInstance")
                if not h:
                    return True
                if k32.GetLastError() != 183:      # ERROR_ALREADY_EXISTS
                    return h
                k32.CloseHandle(h)
                time.sleep(0.2)
            return None
        except Exception:
            return True

    # ------------------------------------------------------------ UI build
    def _card(self, parent, pad=18):
        f = tk.Frame(parent, bg=CARD, highlightbackground=BORDER, highlightthickness=1)
        return f

    def _build(self):
        root = self.root

        # header
        head = tk.Frame(root, bg=BG)
        head.pack(fill="x", padx=22, pady=(18, 4))
        tk.Label(head, text="ClashOne", bg=BG, fg=TEXT,
                 font=(FONT, 17, "bold")).pack(side="left")
        tk.Label(head, text="TUN 全局代理", bg=BG, fg=MUTED,
                 font=(FONT, 10)).pack(side="left", padx=(8, 0), pady=(4, 0))
        self.gear = tk.Label(head, text="设置", bg=BG, fg=SUB, cursor="hand2",
                             font=(FONT, 10))
        self.gear.pack(side="right", pady=(3, 0))
        self.gear.bind("<Button-1>", lambda e: self.open_settings())

        # 主开关卡片
        card = tk.Frame(root, bg=CARD, highlightbackground=BORDER, highlightthickness=1)
        card.pack(fill="x", padx=22, pady=(10, 0))
        inner = tk.Frame(card, bg=CARD)
        inner.pack(padx=20, pady=18, fill="x")

        self.sw = Switch(inner, self.toggle)
        self.sw.pack()

        self.status = tk.Label(inner, text="未连接", bg=CARD, fg=SUB,
                               font=(FONT, 14, "bold"))
        self.status.pack(pady=(12, 0))
        self.sub = tk.Label(inner, text="打开开关即刻生效",
                            bg=CARD, fg=MUTED, font=(FONT, 9))
        self.sub.pack(pady=(4, 0))

        # 信息卡片
        info = tk.Frame(root, bg=CARD, highlightbackground=BORDER, highlightthickness=1)
        info.pack(fill="x", padx=22, pady=(12, 0))
        grid = tk.Frame(info, bg=CARD)
        grid.pack(padx=20, pady=14, fill="x")
        grid.columnconfigure(0, weight=1)

        self.row_region = self._kv(grid, 0, "当前线路", "—")
        self.row_node = self._kv(grid, 1, "使用节点", "—")
        self.row_delay = self._kv(grid, 2, "延迟", "—")
        self.row_pool = self._kv(grid, 3, "节点池", "—")

        # 底部提示
        self.hint = tk.Label(root, text="", bg=BG, fg=MUTED, font=(FONT, 9),
                             wraplength=380, justify="left")
        self.hint.pack(fill="x", padx=24, pady=(10, 0))

        self._refresh_source_hint()

    def _kv(self, parent, row, key, value):
        lab = tk.Label(parent, text=key, bg=CARD, fg=MUTED, font=(FONT, 9))
        lab.grid(row=row, column=0, sticky="w", pady=3)
        val = tk.Label(parent, text=value, bg=CARD, fg=TEXT, font=(FONT, 10))
        val.grid(row=row, column=1, sticky="e", pady=3)
        return val

    def _refresh_source_hint(self):
        srcs = core.normalize_sources(self.settings)
        if not srcs:
            self.hint.configure(text="尚未选择订阅源 · 点右上角「设置」选择订阅",
                                fg=AMBER)
            return
        names = []
        for s in srcs:
            n = s.get("label") or ("自定义链接" if s.get("type") == "http" else "本地文件")
            n = re.sub(r"^Clash Verge\s*[·:：\-]\s*", "", n).strip()
            names.append(n)
        cn = " · 国内直连" if self.settings.get("direct_cn") else ""
        if len(names) == 1:
            text = f"订阅源：{names[0]}{cn}"
        else:
            text = f"合并 {len(names)} 份订阅：{' + '.join(names)}{cn}"
        self.hint.configure(text=text, fg=MUTED)

    # ------------------------------------------------------------- actions
    def toggle(self, want_on):
        if self.busy:
            return
        if want_on:
            self._connect()
        else:
            self._disconnect()

    def _connect(self):
        if not core.normalize_sources(self.settings):
            if not self.open_settings():
                return
        # 内核已经在跑（预热过或刚关掉开关），说明之前没冲突，不必再扫进程
        if not self.core.alive():
            conflicts = core.running_conflicts()
            if conflicts:
                ok = messagebox.askokcancel(
                    "检测到其它代理在运行",
                    "发现：" + "、".join(conflicts) +
                    "\n\n两者会同时修改路由表和网卡，可能互相打断。\n建议先在托盘退出 Clash Verge 再打开本开关。\n\n仍要继续吗？",
                    parent=self.root)
                if not ok:
                    return

        if not core.is_admin():
            # TUN 需要管理员权限：提权重启自身并自动连接
            if core.elevate_and_run(os.path.abspath(__file__), "--on"):
                self.root.destroy()
                sys.exit(0)
            else:
                messagebox.showerror("需要管理员权限",
                                     "创建虚拟网卡需要管理员权限，已取消。\n请右键「以管理员身份运行」。",
                                     parent=self.root)
                return

        self._set_busy(True, "正在连接…", "打开虚拟网卡")
        threading.Thread(target=self._connect_worker, daemon=True).start()

    def _ensure_core(self):
        """确保内核在跑、节点已选好。预热和正式连接共用，只跑一遍。"""
        with self._ensure_lock:
            if self._picked and self.core.alive():
                return self._picked
            srcs = core.normalize_sources(self.settings)
            if not srcs:
                raise RuntimeError("没有可用的订阅源")
            self.core.write_config(srcs, direct_cn=bool(self.settings.get("direct_cn")))
            if not self.core.alive():
                self.core.start()
            self.core.wait_ready(20)
            # 只等 2.6 秒：实测 1.7 秒就能拿到新加坡节点的真实延迟，
            # 剩下的节点让 provider 自己在后台慢慢测完。
            region, node, delay = self.core.pick_best(budget=2.6)
            if node:
                self.core.select_node(node)
            self._picked = (region, node, delay)
            return self._picked

    def _prewarm(self):
        if not self.settings.get("tun_hot", True):
            return   # 兼容模式要连内核一起重启，预热没意义
        if self._prewarming or self._picked or not core.normalize_sources(self.settings):
            return
        self._prewarming = True
        threading.Thread(target=self._prewarm_worker, daemon=True).start()

    def _prewarm_worker(self):
        try:
            region, node, delay = self._ensure_core()
            self.q.put(("warm", (region, node, delay)))
            threading.Thread(target=self.core.warm_ai, daemon=True).start()
        except Exception:
            pass
        finally:
            self._prewarming = False

    def _connect_worker(self):
        try:
            hot = bool(self.settings.get("tun_hot", True))
            if not hot:
                # 该环境不支持运行中建网卡：内核直接带 TUN 启动
                self._picked = None
                srcs = core.normalize_sources(self.settings)
                self.core.write_config(srcs, direct_cn=bool(self.settings.get("direct_cn")),
                                       tun_on=True)
                if not self.core.alive():
                    self.core.start()
                else:
                    self.core.stop()
                    self.core.start()
                self.core.wait_ready(20)
                region, node, delay = self.core.pick_best(budget=2.6)
                if node:
                    self.core.select_node(node)
                self._picked = (region, node, delay)
            else:
                region, node, delay = self._ensure_core()
                try:
                    self.core.set_tun(True)
                except Exception:
                    # 动态建网卡失败：记下来，下次直接用兼容模式
                    self.settings["tun_hot"] = False
                    try:
                        core.save_settings(self.settings)
                    except Exception:
                        pass
                    self.core.stop()
                    return self._connect_worker()
            self.q.put(("connected", (region, node, delay)))
            threading.Thread(target=self.core.warm_ai, daemon=True).start()
        except Exception as e:
            self.q.put(("error", str(e)))

    def _disconnect(self):
        self._set_busy(True, "正在断开…", "关闭虚拟网卡")
        threading.Thread(target=self._disconnect_worker, daemon=True).start()

    def _disconnect_worker(self):
        try:
            if self.settings.get("tun_hot", True):
                self.core.set_tun(False)   # 只关网卡，内核留着，下次秒开
            else:
                self.core.stop()           # 兼容模式没法热关，只能停内核
                self._picked = None
        except Exception:
            self.core.stop()
            self._picked = None
        finally:
            self.q.put(("disconnected", None))

    def _apply_source_change(self):
        """订阅变动后重启内核（配置变了），已连接则自动重连。"""
        if self.connected and not self.busy:
            self._pending_reconnect = True
            self._set_busy(True, "正在应用新订阅…", "重启内核以加载新的节点池")
        threading.Thread(target=self._reload_worker, daemon=True).start()

    def _reload_worker(self):
        try:
            self.core.set_tun(False)
            self.core.stop()
        except Exception:
            pass
        self._picked = None
        if self._pending_reconnect:
            self.q.put(("disconnected", None))
        else:
            self._prewarming = False
            self._prewarm()

    # --------------------------------------------------------------- pump
    def _pump(self):
        try:
            while True:
                kind, payload = self.q.get_nowait()
                if kind == "connected":
                    region, node, delay = payload
                    self.connected = True
                    self._set_busy(False, "已连接", "全部流量经由代理")
                    self.sw.set_state(True)
                    self._render_state(region, node, delay, None)
                elif kind == "warm":
                    # 预热完毕：界面还是"未连接"，但把提示换成"即刻生效"
                    if not self.connected:
                        self.sub.configure(text="已就绪 · 打开开关即刻生效")
                elif kind == "state":
                    region, node, delay, counts = payload
                    if self.connected:
                        self._render_state(region, node, delay, counts)
                elif kind == "error":
                    self.connected = False
                    self.sw.set_state(False)
                    self._set_busy(False, "连接失败", "查看 logs/core.log")
                    messagebox.showerror("连接失败", payload[:1200], parent=self.root)
                elif kind == "disconnected":
                    self.connected = False
                    self.sw.set_state(False)
                    self._set_busy(False, "未连接", "打开开关即刻生效")
                    for w in (self.row_region, self.row_node, self.row_delay, self.row_pool):
                        w.configure(text="—")
                    if getattr(self, "_pending_reconnect", False):
                        # 订阅刚改过：自动重连，让新节点池立刻生效
                        self._pending_reconnect = False
                        self.root.after(400, lambda: self.toggle(True))
        except queue.Empty:
            pass
        self.root.after(120, self._pump)

    def _poll_loop(self):
        threading.Thread(target=self._poll_worker, daemon=True).start()
        threading.Thread(target=self._monitor_worker, daemon=True).start()

    def _poll_worker(self):
        while True:
            time.sleep(1.6)
            if not self.connected:
                continue
            try:
                region, node, delay, counts, ok = self.core.state()
                self.q.put(("state", (region, node, delay, counts)))
            except Exception:
                pass

    def _monitor_worker(self):
        """线路探活：连续两次不通才换节点，避免在两个节点之间来回跳。"""
        while True:
            time.sleep(45)
            if not self.connected or self.busy:
                continue
            try:
                if core.probe_via_mixed():
                    continue
                time.sleep(4)
                if core.probe_via_mixed():
                    continue
                region, node, delay = self.core.pick_best(budget=4.0)
                if node and self.core.select_node(node):
                    self._picked = (region, node, delay)
                    self.q.put(("state", (region, node, delay, None)))
            except Exception:
                pass

    # -------------------------------------------------------------- render
    def _set_busy(self, busy, status=None, sub=None):
        self.busy = busy
        self.sw.set_busy(busy)
        if status:
            self.status.configure(text=status,
                                  fg=TEXT if not busy else AMBER)
        if sub:
            self.sub.configure(text=sub)

    def _render_state(self, region, node, delay, counts):
        if region:
            self.row_region.configure(text=region)
            self.status.configure(text="已连接", fg=TEXT)
            self.sub.configure(text="全部流量经由代理")
        if node:
            self.row_node.configure(text=node)
        if delay:
            self.row_delay.configure(text=f"{delay} ms")
        if counts:
            pool = " · ".join(f"{k} {v}" for k, v in counts.items() if v)
            self.row_pool.configure(text=pool or "无匹配节点")
            if not pool:
                self.hint.configure(text="订阅里没有匹配到 SG/KR/US 节点，请检查订阅或地区关键词", fg=RED)

    # ------------------------------------------------------------ settings
    def open_settings(self):
        saved = core.normalize_sources(self.settings)
        saved_paths = {os.path.normcase(os.path.abspath(s["path"])): s
                       for s in saved if s.get("type") == "file" and s.get("path")}
        saved_urls = {s["url"].strip(): s for s in saved if s.get("type") == "http" and s.get("url")}

        rows = []          # [(显示名, payload)]
        seen_paths, seen_urls = set(), set()
        for uid, name, url in core.verge_profiles():
            p = core.verge_profile_file(uid)
            if not p:
                continue
            label = f"Clash Verge · {name}"
            rows.append((label, {"type": "file", "path": p, "label": label}))
            seen_paths.add(os.path.normcase(os.path.abspath(p)))
            if url:
                seen_urls.add(url.strip())

        # 已保存过、但不在 Clash Verge 列表里的源（自定义本地文件 / 自定义链接）
        for key, s in saved_paths.items():
            if key in seen_paths:
                continue
            rows.append((s.get("label") or os.path.basename(s["path"]), s))
            seen_paths.add(key)
        for u, s in saved_urls.items():
            if u in seen_urls:
                continue
            rows.append((s.get("label") or f"订阅链接 {u[:18]}…", s))

        rows.append(("本地 YAML 文件…", {"type": "file_pick"}))
        rows.append(("自定义订阅链接…", {"type": "http"}))

        dlg = tk.Toplevel(self.root)
        dlg.title("设置")
        dlg.configure(bg=CARD)
        dlg.geometry("440x%d" % (424 + 26 * max(0, len(rows) - 6)))
        dlg.resizable(False, False)
        dlg.update_idletasks()
        dw, dh = dlg.winfo_width(), dlg.winfo_height()
        dlg.geometry(f"+{max(0,(dlg.winfo_screenwidth()-dw)//2)}+{max(0,(dlg.winfo_screenheight()-dh)//2)}")
        dlg.attributes("-topmost", True)
        dlg.transient(self.root)
        dlg.grab_set()

        tk.Label(dlg, text="订阅源", bg=CARD, fg=TEXT,
                 font=(FONT, 11, "bold")).pack(anchor="w", padx=22, pady=(16, 2))
        tk.Label(dlg, text="可多选 —— 勾中的订阅会合并成同一个节点池，统一选路",
                 bg=CARD, fg=MUTED, font=(FONT, 9)).pack(anchor="w", padx=22, pady=(0, 10))

        frame = tk.Frame(dlg, bg=CARD)
        frame.pack(fill="x", padx=18)
        cks = []
        for label, payload in rows:
            v = tk.BooleanVar(value=False)
            cb = tk.Checkbutton(frame, text=label, variable=v, bg=CARD, fg=TEXT,
                                activebackground=CARD, selectcolor=CARD, font=(FONT, 10),
                                anchor="w", highlightthickness=0)
            cb.pack(fill="x", pady=1)
            cks.append(v)
            # 回填当前已勾选的源
            if payload.get("type") == "file" and payload.get("path"):
                if os.path.normcase(os.path.abspath(payload["path"])) in saved_paths:
                    v.set(True)
            elif payload.get("type") == "http" and payload.get("url"):
                if payload["url"].strip() in saved_urls:
                    v.set(True)

        url_var = tk.StringVar(value=next(iter(saved_urls), ""))
        uf = tk.Frame(dlg, bg=CARD)
        uf.pack(fill="x", padx=22, pady=(10, 0))
        tk.Label(uf, text="链接", bg=CARD, fg=MUTED, font=(FONT, 9)).pack(side="left")
        ent = tk.Entry(uf, textvariable=url_var, font=(FONT, 9), relief="solid",
                       bd=1, highlightthickness=0, bg="#FFFFFF")
        ent.pack(side="left", fill="x", expand=True, padx=(8, 0), ipady=4)

        cn_var = tk.BooleanVar(value=bool(self.settings.get("direct_cn")))
        tk.Checkbutton(dlg, text="国内流量直连（默认全部走代理）", variable=cn_var,
                       bg=CARD, fg=TEXT, activebackground=CARD, selectcolor=CARD,
                       font=(FONT, 10), highlightthickness=0).pack(anchor="w", padx=22, pady=(14, 0))

        def save():
            out = []
            for (label, payload), v in zip(rows, cks):
                if not v.get():
                    continue
                if payload["type"] == "file_pick":
                    path = filedialog.askopenfilename(parent=dlg, title="选择 Clash 配置",
                                                      filetypes=[("YAML", "*.yaml *.yml"), ("All", "*.*")])
                    if not path:
                        continue
                    out.append({"type": "file", "path": path, "label": os.path.basename(path)})
                elif payload["type"] == "http":
                    url = payload.get("url") or url_var.get().strip()
                    if not url.startswith("http"):
                        messagebox.showwarning("链接无效", "请填写 http(s) 开头的订阅链接", parent=dlg)
                        return False
                    out.append({"type": "http", "url": url, "label": "自定义链接"})
                else:
                    if payload.get("type") == "file" and not os.path.exists(payload.get("path") or ""):
                        messagebox.showwarning("无效", f"订阅文件不存在：\n{payload.get('path')}", parent=dlg)
                        return False
                    out.append(dict(payload))
            if not out:
                messagebox.showwarning("未选择", "请至少勾选一份订阅源", parent=dlg)
                return False
            # 去重后保存
            self.settings["sources"] = out
            self.settings["source"] = out[0]      # 兼容旧字段
            self.settings["direct_cn"] = bool(cn_var.get())
            core.save_settings(self.settings)
            self._refresh_source_hint()
            dlg.destroy()
            self._apply_source_change()
            return True

        btns = tk.Frame(dlg, bg=CARD)
        btns.pack(side="bottom", fill="x", padx=22, pady=16)
        ttk.Button(btns, text="取消", command=dlg.destroy, padding=(16, 6)).pack(side="right")
        ttk.Button(btns, text="保存", command=save, padding=(16, 6)).pack(side="right", padx=(0, 8))

        dlg.wait_window()
        return bool(core.normalize_sources(self.settings))
