"""Windows WinINET system proxy control, modeled after clash-verge-rev's sysopt.rs.

Sets and clears the per-user Windows system proxy (HKCU Internet Settings)
without requiring administrator privileges, then notifies WinINET so browsers,
Electron apps, and Python HTTP clients pick up the change immediately.
"""

from __future__ import annotations

import ctypes
import os

INTERNET_SETTINGS_SUBKEY = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings"
INTERNET_OPTION_REFRESH = 37
INTERNET_OPTION_SETTINGS_CHANGED = 39

# Exact Windows default bypass list from clash-verge-rev/src-tauri/src/core/sysopt.rs
DEFAULT_BYPASS = (
    "localhost;127.*;192.168.*;10.*;"
    "172.16.*;172.17.*;172.18.*;172.19.*;172.20.*;172.21.*;172.22.*;172.23.*;"
    "172.24.*;172.25.*;172.26.*;172.27.*;172.28.*;172.29.*;172.30.*;172.31.*;"
    "*.local;<local>"
)


def format_bypass(use_default: bool = True, custom_bypass: str = "") -> str:
    custom = (custom_bypass or "").strip()
    if not custom:
        return DEFAULT_BYPASS
    if use_default:
        return f"{DEFAULT_BYPASS};{custom}"
    return custom


def _notify_wininet() -> None:
    if os.name != "nt":
        return
    try:
        wininet = ctypes.WinDLL("wininet", use_last_error=True)
        wininet.InternetSetOptionW.argtypes = [
            ctypes.c_void_p,
            ctypes.c_ulong,
            ctypes.c_void_p,
            ctypes.c_ulong,
        ]
        wininet.InternetSetOptionW.restype = ctypes.c_int
        wininet.InternetSetOptionW(None, INTERNET_OPTION_SETTINGS_CHANGED, None, 0)
        wininet.InternetSetOptionW(None, INTERNET_OPTION_REFRESH, None, 0)
    except Exception:
        pass


def get_system_proxy() -> dict:
    """Read current Windows WinINET system proxy settings."""
    if os.name != "nt":
        return {"enable": False, "server": "", "bypass": "", "pac_url": ""}
    import winreg

    result = {"enable": False, "server": "", "bypass": "", "pac_url": ""}
    try:
        with winreg.OpenKey(
            winreg.HKEY_CURRENT_USER,
            INTERNET_SETTINGS_SUBKEY,
            0,
            winreg.KEY_READ,
        ) as key:
            for reg_name, field in (
                ("ProxyEnable", "enable"),
                ("ProxyServer", "server"),
                ("ProxyOverride", "bypass"),
                ("AutoConfigURL", "pac_url"),
            ):
                try:
                    value, _ = winreg.QueryValueEx(key, reg_name)
                    result[field] = bool(value) if field == "enable" else str(value or "")
                except FileNotFoundError:
                    pass
    except OSError:
        pass
    return result


def enable_system_proxy(
    host: str = "127.0.0.1",
    port: int = 7891,
    bypass: str | None = None,
) -> None:
    """Enable Windows system proxy pointing at ``host:port`` and clear PAC."""
    if os.name != "nt":
        return
    import winreg

    server = f"{host}:{int(port)}"
    override = DEFAULT_BYPASS if bypass is None else bypass
    with winreg.OpenKey(
        winreg.HKEY_CURRENT_USER,
        INTERNET_SETTINGS_SUBKEY,
        0,
        winreg.KEY_SET_VALUE,
    ) as key:
        # Mirror clash-verge-rev: disable PAC first so it cannot shadow the manual proxy.
        try:
            winreg.DeleteValue(key, "AutoConfigURL")
        except FileNotFoundError:
            pass
        winreg.SetValueEx(key, "ProxyEnable", 0, winreg.REG_DWORD, 1)
        winreg.SetValueEx(key, "ProxyServer", 0, winreg.REG_SZ, server)
        winreg.SetValueEx(key, "ProxyOverride", 0, winreg.REG_SZ, override)
    _notify_wininet()


def disable_system_proxy() -> None:
    """Disable Windows system proxy and clear PAC."""
    if os.name != "nt":
        return
    import winreg

    with winreg.OpenKey(
        winreg.HKEY_CURRENT_USER,
        INTERNET_SETTINGS_SUBKEY,
        0,
        winreg.KEY_SET_VALUE,
    ) as key:
        winreg.SetValueEx(key, "ProxyEnable", 0, winreg.REG_DWORD, 0)
        try:
            winreg.DeleteValue(key, "AutoConfigURL")
        except FileNotFoundError:
            pass
    _notify_wininet()


def is_our_proxy(state: dict, host: str = "127.0.0.1", port: int = 7891) -> bool:
    """Return True if ``state`` points at our local mihomo mixed-port."""
    if not state.get("enable"):
        return False
    target = f"{host}:{int(port)}".lower()
    server = str(state.get("server") or "").strip().lower()
    if server == target:
        return True
    # Also handle scheme-prefixed form like "http=127.0.0.1:7891;https=127.0.0.1:7891".
    parts = [p.strip() for p in server.split(";") if p.strip()]
    return bool(parts) and all(p.split("=", 1)[-1] == target for p in parts)


def cleanup_stale_proxy(host: str = "127.0.0.1", port: int = 7891) -> bool:
    """Clear system proxy only if it was left pointing at our own port."""
    if is_our_proxy(get_system_proxy(), host=host, port=port):
        try:
            disable_system_proxy()
            return True
        except OSError:
            return False
    return False
