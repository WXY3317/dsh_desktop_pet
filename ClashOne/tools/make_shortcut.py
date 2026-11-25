"""用系统 IShellLink 创建桌面快捷方式（含 IDList，双击即可用）。

路径全部相对本文件推导，整个项目文件夹搬到哪都能跑。
用法：python tools/make_shortcut.py
"""

import ctypes
import ctypes.wintypes as wt
import os
import shutil
import sys
from ctypes import POINTER, byref, c_void_p, c_wchar_p, c_ulong, c_int

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SCRIPT = os.path.join(ROOT, "src", "app.py")
ICON = os.path.join(ROOT, "assets", "app-blue.ico")
OUT = os.path.join(os.path.expanduser("~"), "Desktop", "ClashOne.lnk")

CLSID_ShellLink = "{00021401-0000-0000-C000-000000000046}"
IID_IShellLinkW = "{000214F9-0000-0000-C000-000000000046}"
IID_IPersistFile = "{0000010b-0000-0000-C000-000000000046}"


def find_pythonw():
    """选择本机可用的 pythonw，Qt 依赖由 requirements.txt 安装。"""
    cands = [
        os.path.join(
            os.environ.get("LOCALAPPDATA", ""), "Programs", "Python", "Python311", "pythonw.exe"
        ),
        os.path.join(
            os.environ.get("LOCALAPPDATA", ""), "Programs", "Python", "Python312", "pythonw.exe"
        ),
        os.path.join(
            os.environ.get("LOCALAPPDATA", ""), "Programs", "Python", "Python313", "pythonw.exe"
        ),
        shutil.which("pythonw"),
    ]
    for c in cands:
        if c and os.path.exists(c):
            return c
    # pythonw 不在 PATH 时，用当前解释器同目录的 pythonw
    exe = sys.executable
    pw = os.path.join(os.path.dirname(exe), "pythonw.exe")
    if os.path.exists(pw):
        return pw
    return exe


PYW = find_pythonw()


class GUID(ctypes.Structure):
    _fields_ = [
        ("Data1", c_ulong),
        ("Data2", ctypes.c_ushort),
        ("Data3", ctypes.c_ushort),
        ("Data4", ctypes.c_ubyte * 8),
    ]


def guid(s):
    g = GUID()
    ctypes.windll.ole32.CLSIDFromString(c_wchar_p(s), byref(g))
    return g


class WIN32_FIND_DATAW(ctypes.Structure):
    _fields_ = [
        ("dwFileAttributes", wt.DWORD),
        ("ftCreationTime", wt.FILETIME),
        ("ftLastAccessTime", wt.FILETIME),
        ("ftLastWriteTime", wt.FILETIME),
        ("nFileSizeHigh", wt.DWORD),
        ("nFileSizeLow", wt.DWORD),
        ("dwReserved0", wt.DWORD),
        ("dwReserved1", wt.DWORD),
        ("cFileName", wt.WCHAR * 260),
        ("cAlternateFileName", wt.WCHAR * 14),
    ]


ole32 = ctypes.windll.ole32
ole32.CoInitialize(None)

p = c_void_p()
hr = ole32.CoCreateInstance(
    byref(guid(CLSID_ShellLink)), None, 1, byref(guid(IID_IShellLinkW)), byref(p)
)
if hr != 0:
    raise SystemExit("CoCreateInstance failed: 0x%08X" % (hr & 0xFFFFFFFF))

vt = ctypes.cast(p, POINTER(POINTER(c_void_p))).contents

# ---- IShellLinkW ----
SetPath = ctypes.WINFUNCTYPE(ctypes.c_long, c_void_p, c_wchar_p)(vt[20])
SetDesc = ctypes.WINFUNCTYPE(ctypes.c_long, c_void_p, c_wchar_p)(vt[7])
SetWD = ctypes.WINFUNCTYPE(ctypes.c_long, c_void_p, c_wchar_p)(vt[9])
SetArgs = ctypes.WINFUNCTYPE(ctypes.c_long, c_void_p, c_wchar_p)(vt[11])
SetIcon = ctypes.WINFUNCTYPE(ctypes.c_long, c_void_p, c_wchar_p, c_int)(vt[17])
SetShow = ctypes.WINFUNCTYPE(ctypes.c_long, c_void_p, c_int)(vt[15])

print("目标脚本 :", SCRIPT)
print("解释器   :", PYW)
print("图标     :", ICON, "(存在)" if os.path.exists(ICON) else "(缺失，用默认图标)")
print("SetPath          hr=0x%08X" % (SetPath(p, PYW) & 0xFFFFFFFF))
print(
    "SetDesc          hr=0x%08X"
    % (SetDesc(p, "ClashOne - 一键虚拟网卡代理（新加坡优先）") & 0xFFFFFFFF)
)
print("SetWorkingDir    hr=0x%08X" % (SetWD(p, ROOT) & 0xFFFFFFFF))
print("SetArguments     hr=0x%08X" % (SetArgs(p, '"%s"' % SCRIPT) & 0xFFFFFFFF))
print(
    "SetIconLocation  hr=0x%08X"
    % (SetIcon(p, ICON if os.path.exists(ICON) else PYW, 0) & 0xFFFFFFFF)
)
print("SetShowCmd       hr=0x%08X" % (SetShow(p, 1) & 0xFFFFFFFF))

# ---- IPersistFile::Save ----
pf = c_void_p()
QI = ctypes.WINFUNCTYPE(ctypes.c_long, c_void_p, POINTER(GUID), POINTER(c_void_p))(vt[0])
hr = QI(p, byref(guid(IID_IPersistFile)), byref(pf))
if hr != 0:
    raise SystemExit("QueryInterface failed: 0x%08X" % (hr & 0xFFFFFFFF))

pvt = ctypes.cast(pf, POINTER(POINTER(c_void_p))).contents
Save = ctypes.WINFUNCTYPE(ctypes.c_long, c_void_p, c_wchar_p, c_int)(pvt[6])
hr = Save(pf, OUT, 1)
print("Save             hr=0x%08X -> %s" % (hr & 0xFFFFFFFF, OUT))
print("exists:", os.path.exists(OUT), os.path.getsize(OUT) if os.path.exists(OUT) else 0, "bytes")
