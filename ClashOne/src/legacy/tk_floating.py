"""Compact Windows floating control. Networking remains in app.App/core.Core."""
import ctypes
import os
import tkinter as tk
import core

KEY = '#ff00fe'


def system_dark():
    try:
        import winreg
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER,
                r'Software\Microsoft\Windows\CurrentVersion\Themes\Personalize') as key:
            return not winreg.QueryValueEx(key, 'AppsUseLightTheme')[0]
    except OSError:
        return False


class Orb(tk.Canvas):
    def __init__(self, owner):
        super().__init__(owner.root, width=64, height=64, bg=KEY,
                         highlightthickness=0, takefocus=True, cursor='hand2')
        self.owner = owner
        self.on = self.busy = self.hover = self.failed = False
        self.phase = 0
        self.bind('<ButtonPress-1>', owner._press)
        self.bind('<B1-Motion>', owner._drag)
        self.bind('<ButtonRelease-1>', owner._release)
        self.bind('<Button-3>', owner._menu)
        self.bind('<Enter>', owner._enter)
        self.bind('<Leave>', owner._leave)
        self.bind('<space>', lambda e: owner.toggle(not owner.connected))
        self.bind('<Return>', lambda e: owner.toggle(not owner.connected))
        self.bind('<Menu>', owner._menu)
        self.bind('<Shift-F10>', owner._menu)
        self.bind('<FocusIn>', lambda e: self.draw())
        self.bind('<FocusOut>', lambda e: self.draw())
        self.draw()

    def set_state(self, on, animate=True):
        self.on = on
        self.failed = False
        self.draw()

    def set_busy(self, value):
        start = value and not self.busy
        self.busy = value
        if start:
            self.failed = False
            self.tick()
        self.draw()

    def tick(self):
        if self.busy:
            self.phase = (self.phase + 25) % 360
            self.draw()
            self.after(90, self.tick)

    def draw(self):
        self.delete('all')
        dark = self.owner.dark
        face = ('#383838' if self.hover else '#292929') if dark else ('#F0F0F0' if self.hover else '#FAFAFA')
        edge = '#626262' if dark else '#CACACA'
        ink = '#D6D6D6' if dark else '#606060'
        if self.on:
            face, edge, ink = '#0067C0', '#005A9E', '#FFFFFF'
        if self.failed:
            ink = '#FF9999' if dark else '#C42B1C'
        self.create_oval(4, 4, 60, 60, fill=face, outline=edge, width=1)
        if self.focus_get() == self:
            self.create_oval(8, 8, 56, 56, outline=ink, dash=(2, 3))
        if self.busy:
            self.create_arc(20, 20, 44, 44, start=self.phase, extent=250,
                            style='arc', outline=ink, width=2.5)
        else:
            self.create_arc(21, 21, 43, 43, start=135, extent=270,
                            style='arc', outline=ink, width=2.5)
            self.create_line(32, 18, 32, 31, fill=ink, width=2.5, capstyle='round')
            if self.failed:
                self.create_oval(44, 43, 56, 55, fill='#C42B1C', outline=face, width=2)


def floating_app(base):
    class FloatingApp(base):
        def _center(self):
            self.dark = system_dark() if os.name == 'nt' else False
            self._closing = False
            self._hover_job = None
            self._dragged = False
            self._settings_open = False
            self.root.overrideredirect(True)
            self.root.configure(bg=KEY)
            self.root.attributes('-topmost', True)
            if os.name == 'nt':
                self.root.attributes('-transparentcolor', KEY)
                self.root.attributes('-toolwindow', True)
            self._place_saved()

        def _workarea(self, x=None, y=None):
            if os.name == 'nt':
                from ctypes import wintypes
                class MonitorInfo(ctypes.Structure):
                    _fields_ = [('size', wintypes.DWORD), ('monitor', wintypes.RECT),
                                ('work', wintypes.RECT), ('flags', wintypes.DWORD)]
                user32 = ctypes.windll.user32
                user32.MonitorFromPoint.argtypes = [wintypes.POINT, wintypes.DWORD]
                user32.MonitorFromPoint.restype = wintypes.HANDLE
                user32.GetMonitorInfoW.argtypes = [wintypes.HANDLE, ctypes.POINTER(MonitorInfo)]
                point = wintypes.POINT(self.root.winfo_x() if x is None else int(x),
                                      self.root.winfo_y() if y is None else int(y))
                monitor = user32.MonitorFromPoint(point, 2)
                info = MonitorInfo()
                info.size = ctypes.sizeof(info)
                if user32.GetMonitorInfoW(monitor, ctypes.byref(info)):
                    r = info.work
                    return r.left, r.top, r.right, r.bottom
            return 0, 0, self.root.winfo_screenwidth(), self.root.winfo_screenheight()

        def _place_saved(self):
            l, t, r, b = self._workarea()
            pos = self.settings.get('orb_position') or {}
            if not isinstance(pos, dict):
                pos = {}
            try:
                pos = {k: int(v) for k, v in pos.items() if k in ('x', 'y')}
            except (TypeError, ValueError):
                pos = {}
            if 'x' in pos and 'y' in pos:
                l,t,r,b = self._workarea(pos['x'],pos['y'])
            x = max(l, min(r - 64, int(pos.get('x', r - 88))))
            y = max(t, min(b - 64, int(pos.get('y', b // 2))))
            self.root.geometry(f'64x64+{x}+{y}')

        def _bring_front(self):
            self.root.deiconify()
            self.root.attributes('-topmost', True)

        def _build(self):
            self.sw = Orb(self)
            self.sw.pack()
            self.flyout = tk.Toplevel(self.root)
            self.flyout.withdraw()
            self.flyout.title('ClashOne · 连接详情')
            self.flyout.overrideredirect(True)
            self.flyout.attributes('-topmost', True)
            self.flyout.bind('<Escape>', lambda e: self.flyout.withdraw())
            self.flyout.bind('<Button-1>', lambda e: self.flyout.withdraw())
            bg = '#292929' if self.dark else '#F9F9F9'
            fg = '#FFFFFF' if self.dark else '#1A1A1A'
            muted = '#C0C0C0' if self.dark else '#606060'
            self.flyout.configure(bg=bg, highlightbackground='#808080', highlightthickness=1)
            f = tk.Frame(self.flyout, bg=bg, padx=18, pady=16)
            f.pack(fill='both', expand=True)
            tk.Label(f, text='ClashOne', bg=bg, fg=muted,
                     font=('Segoe UI', 10)).pack(anchor='w')
            self.status = tk.Label(f, text='未连接', bg=bg, fg=fg,
                                   font=('Microsoft YaHei UI', 13, 'bold'))
            self.status.pack(anchor='w', pady=(6, 2))
            self.sub = tk.Label(f, text='单击连接，拖动改变位置', bg=bg, fg=muted,
                                font=('Microsoft YaHei UI', 9), wraplength=264, justify='left')
            self.sub.pack(anchor='w')
            grid = tk.Frame(f, bg=bg)
            grid.pack(fill='x', pady=(14, 10))
            grid.columnconfigure(1, weight=1)
            for i, (attr, title) in enumerate((('row_region','线路'), ('row_node','节点'),
                                              ('row_delay','延迟'), ('row_pool','节点池'))):
                tk.Label(grid, text=title, bg=bg, fg=muted,
                         font=('Microsoft YaHei UI', 9)).grid(row=i,column=0,sticky='nw',pady=3,padx=(0,12))
                w = tk.Label(grid,text='—',bg=bg,fg=fg,font=('Microsoft YaHei UI',9),
                             wraplength=216,justify='left',anchor='w')
                w.grid(row=i,column=1,sticky='w',pady=3)
                setattr(self,attr,w)
            self.hint = tk.Label(f,bg=bg,fg=muted,font=('Microsoft YaHei UI',9),
                                 wraplength=264,justify='left')
            self.hint.pack(anchor='w')
            tk.Label(f,text='单击开关  /  拖动移动  /  右键更多',bg=bg,fg=muted,
                     font=('Microsoft YaHei UI',9)).pack(anchor='w',pady=(14,0))
            self._refresh_source_hint()
            self.root.bind('<Escape>', lambda e: self.flyout.withdraw())

        def _show_details(self):
            self._hover_job = None
            if self._dragged or self._settings_open:
                return
            self.flyout.update_idletasks()
            w, h = self.flyout.winfo_reqwidth(), self.flyout.winfo_reqheight()
            l,t,r,b = self._workarea()
            x,y = self.root.winfo_x(),self.root.winfo_y()
            x = x-w-8 if x > (l+r)//2 else x+72
            self.flyout.geometry(f'+{max(l,min(r-w,x))}+{max(t,min(b-h,y))}')
            self.flyout.deiconify()

        def _enter(self, event):
            self.sw.hover = True
            self.sw.draw()
            self._hover_job = self.root.after(550,self._show_details)

        def _leave(self, event=None):
            if self._hover_job:
                self.root.after_cancel(self._hover_job)
                self._hover_job = None
            self.sw.hover = False
            self.sw.draw()
            self.flyout.withdraw()

        def _press(self, event):
            self._leave()
            self._dragged = False
            self._origin = (event.x_root,event.y_root,self.root.winfo_x(),self.root.winfo_y())

        def _drag(self, event):
            px,py,x,y = self._origin
            dx,dy = event.x_root-px,event.y_root-py
            if abs(dx)+abs(dy)>5:
                self._dragged = True
            if self._dragged:
                l,t,r,b = self._workarea(event.x_root,event.y_root)
                self.root.geometry(f'+{max(l,min(r-64,x+dx))}+{max(t,min(b-64,y+dy))}')

        def _release(self, event):
            if self._dragged:
                s = core.load_settings()
                s['orb_position'] = {'x':self.root.winfo_x(),'y':self.root.winfo_y()}
                self.settings['orb_position'] = s['orb_position']
                core.save_settings(s)
            else:
                self.sw.focus_set()
                self.toggle(not self.connected)
            self._dragged = False

        def _menu(self, event=None):
            self._leave()
            if getattr(self, '_context_menu', None):
                self._context_menu.destroy()
            m = self._context_menu = tk.Menu(self.root,tearoff=False,font=('Microsoft YaHei UI',10))
            m.add_command(label='断开连接' if self.connected else '连接代理',
                          state='disabled' if self.busy else 'normal',
                          command=lambda:self.toggle(not self.connected))
            m.add_command(label='连接详情',command=self._show_details)
            m.add_separator()
            m.add_command(label='订阅与设置…',command=self.open_settings)
            m.add_command(label='打开日志',command=lambda:os.startfile(self.core.log_path))
            m.add_separator()
            m.add_command(label='退出 ClashOne',command=self._on_close)
            try:
                m.tk_popup(self.root.winfo_x()+32,self.root.winfo_y()+32)
            finally:
                m.grab_release()

        def open_settings(self):
            self._leave()
            self._settings_open = True
            try:
                return super().open_settings()
            finally:
                self._settings_open = False

        def _set_busy(self,busy,status=None,sub=None):
            super()._set_busy(busy,status,sub)
            self.sw.failed = bool(status and ('失败' in status or '异常' in status))
            self.status.configure(fg=('#FFFFFF' if self.dark else '#1A1A1A'))
            self.sw.draw()

        def _refresh_source_hint(self):
            super()._refresh_source_hint()
            if not core.normalize_sources(self.settings):
                self.hint.configure(text='尚未选择订阅。右键悬浮球，打开「订阅与设置」。')
            self.hint.configure(fg='#C0C0C0' if self.dark else '#606060')

        def _render_state(self,*args):
            super()._render_state(*args)
            self.status.configure(fg=('#FFFFFF' if self.dark else '#1A1A1A'))
            if self.connected:
                self.sub.configure(text='国内直连，其他流量走代理' if self.settings.get('direct_cn') else '代理已开启')

        def _on_close(self):
            if self._closing:
                return
            self._closing = True
            self._leave()
            super()._on_close()

    return FloatingApp
