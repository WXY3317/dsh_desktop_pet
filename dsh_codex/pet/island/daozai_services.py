# -*- coding: utf-8 -*-
"""岛仔（Daozai）核心功能服务层，供主项目灵动岛（``DynamicIsland``）调用。

包含五个相互独立、可单测的轻量服务：
1. ``MediaControlService``：Windows SMTC 曲目/歌词读取 + 播放/暂停/上/下一曲控制；
2. ``WeatherService``：Open-Meteo 免费天气 + 自动定位/城市搜索 + 本地缓存；
3. ``DailyStore``：待办清单 + 番茄专注计时器 + 饮水打卡（按日自动归零，JSON 持久化）；
4. ``ClipboardShelfStore``：最近 30 条剪贴板文字历史（含置顶）+ 文件置物架（JSON 持久化）；
5. ``QuotaAggregator``：聚合 DeepSeek 余额、WorkBuddy 积分及本机 Codex/Claude/Gemini/GLM 额度。
"""
from __future__ import annotations

import asyncio
import datetime as _dt
import json
import logging
import os
import subprocess
import sys
import time
import urllib.parse
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

logger = logging.getLogger(__name__)

# ---------------------------------------------------------------------------
# 通用 JSON 持久化工具
# ---------------------------------------------------------------------------


def _atomic_write_json(path: Path, data: Any) -> bool:
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
        tmp = path.with_suffix(path.suffix + f".{os.getpid()}.tmp")
        tmp.write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf-8")
        tmp.replace(path)
        return True
    except OSError:
        logger.debug("写入岛仔数据失败: %s", path, exc_info=True)
        return False


def _read_json(path: Path, default: Any) -> Any:
    try:
        if path.is_file():
            return json.loads(path.read_text(encoding="utf-8"))
    except Exception:
        logger.debug("读取岛仔数据失败: %s", path, exc_info=True)
    return default


def _default_data_dir(config=None) -> Path:
    if config is not None:
        cfg_dir = getattr(config, "dir", None)
        if cfg_dir is not None:
            return Path(cfg_dir)
    if os.name == "nt":
        base = Path(os.environ.get("APPDATA") or (Path.home() / "AppData" / "Roaming"))
    else:
        base = Path(os.environ.get("XDG_CONFIG_HOME") or (Path.home() / ".config"))
    return base / "dsh-pet-standalone"


# ---------------------------------------------------------------------------
# 1. 音乐播放与 SMTC 控制
# ---------------------------------------------------------------------------


@dataclass
class MediaSnapshot:
    title: str = ""
    artist: str = ""
    album: str = ""
    playing: bool = False
    position: float | None = None
    duration: float = 0.0
    app_id: str = ""
    lyric_prev: str = ""
    lyric_line: str = ""
    lyric_next: str = ""
    cover_bytes: bytes = b""

    @property
    def active(self) -> bool:
        return bool(self.title.strip())

    def short_text(self) -> str:
        if not self.active:
            return "未播放"
        prefix = "♪ " if self.playing else "⏸ "
        if self.lyric_line.strip():
            return f"{prefix}{self.lyric_line.strip()}"
        if self.artist.strip():
            return f"{prefix}{self.title.strip()} - {self.artist.strip()}"
        return f"{prefix}{self.title.strip()}"


class MediaControlService:
    """直接通过 Windows SMTC 读取曲目/封面/进度 + 歌词同步 + 媒体控制。"""

    def __init__(self) -> None:
        self._last_app_id: str = ""
        self._cover_cache_key: tuple[str, str] = ("", "")
        self._cover_cache_bytes: bytes = b""
        self._lyric_cache_key: tuple[str, str] = ("", "")
        self._lyric_lines: list[tuple[float, str]] = []
        self._lyric_fetched: bool = False
        self._local_track_key: tuple[str, str] = ("", "")
        self._local_pos_anchor: float = 0.0
        self._local_time_anchor: float = 0.0
        self._last_raw_pos: float = -1.0

    def poll(self) -> MediaSnapshot:
        if sys.platform != "win32":
            return MediaSnapshot()
        try:
            snap = asyncio.run(self._winrt_poll())
        except Exception:
            logger.debug("SMTC 采样失败", exc_info=True)
            return MediaSnapshot()
        if not snap.active:
            return snap
        key = (snap.title.strip().lower(), snap.artist.strip().lower())
        # 歌词按曲目缓存，换歌时加载一次（优先读磁盘缓存，不阻塞切歌）
        if key != self._lyric_cache_key:
            self._lyric_cache_key = key
            self._lyric_lines = []
            self._lyric_fetched = False
        if not self._lyric_fetched:
            self._lyric_fetched = True
            # 1. 优先读取汽水音乐本地原生歌词缓存（与岛仔 soda_cache.rs 一致）
            try:
                from .soda_lyrics import read_soda_lyrics

                soda_lines = read_soda_lyrics(snap.title, snap.artist, snap.duration)
                if soda_lines:
                    self._lyric_lines = soda_lines
            except Exception:
                logger.debug("读取汽水本地歌词失败", exc_info=True)
            # 2. 兜底走 QQ 音乐 / lrclib / 网易云三源并发取词
            if not self._lyric_lines:
                try:
                    from ..music import lyric as lyric_mod

                    lrc = lyric_mod.fetch_lyrics(snap.title, snap.artist)
                    if lrc is not None and not getattr(lrc, "instrumental", False):
                        self._lyric_lines = [
                            (float(ln.time), str(ln.text).strip())
                            for ln in (getattr(lrc, "lines", None) or [])
                            if str(getattr(ln, "text", "") or "").strip()
                        ]
                except Exception:
                    logger.debug("获取歌词失败", exc_info=True)

        if self._lyric_lines:
            pos = float(snap.position or 0.0)
            prev_t, cur_t, next_t = self._slice_lyrics(self._lyric_lines, pos)
            snap.lyric_prev = prev_t
            snap.lyric_line = cur_t
            snap.lyric_next = next_t
        return snap

    @staticmethod
    def _slice_lyrics(lines: list[tuple[float, str]], pos: float) -> tuple[str, str, str]:
        if not lines:
            return "", "", ""
        idx = 0
        for i, (t, _txt) in enumerate(lines):
            if t <= pos + 0.35:
                idx = i
            else:
                break
        prev_t = lines[idx - 1][1] if idx > 0 else ""
        cur_t = lines[idx][1]
        next_t = lines[idx + 1][1] if idx + 1 < len(lines) else ""
        return prev_t, cur_t, next_t

    async def _winrt_poll(self) -> MediaSnapshot:
        from winrt.windows.media.control import (
            GlobalSystemMediaTransportControlsSessionManager as Manager,
        )

        mgr = await Manager.request_async()
        sessions = list(mgr.get_sessions() or [])
        if not sessions:
            return MediaSnapshot()

        # 优先正在播放（status == 4）的会话，其次当前默认会话
        chosen = None
        for sess in sessions:
            try:
                if int(sess.get_playback_info().playback_status) == 4:
                    chosen = sess
                    break
            except Exception:
                continue
        if chosen is None:
            chosen = mgr.get_current_session() or sessions[0]

        props = await chosen.try_get_media_properties_async()
        info = chosen.get_playback_info()
        tl = chosen.get_timeline_properties()

        title = str(getattr(props, "title", "") or "").strip()
        artist = str(getattr(props, "artist", "") or "").strip()
        album = str(getattr(props, "album_title", "") or "").strip()
        playing = int(getattr(info, "playback_status", 0)) == 4
        app_id = str(getattr(chosen, "source_app_user_model_id", "") or "")
        self._last_app_id = app_id

        raw_pos = float(tl.position.total_seconds()) if tl and tl.position is not None else 0.0
        duration = float(tl.end_time.total_seconds()) if tl and tl.end_time is not None else 0.0

        # 进度补偿：部分播放器（如汽水音乐/网易云）只在切歌/拖动时上报一次 timeline，
        # 结合 last_updated_time 或本地单调时钟推算平滑进度。
        now_mono = time.monotonic()
        track_key = (title.lower(), artist.lower())
        if track_key != self._local_track_key or abs(raw_pos - self._last_raw_pos) > 1.2:
            self._local_track_key = track_key
            self._last_raw_pos = raw_pos
            extra = 0.0
            if playing and tl is not None and getattr(tl, "last_updated_time", None) is not None:
                try:
                    lu = tl.last_updated_time
                    now_utc = _dt.datetime.now(_dt.timezone.utc)
                    delta = (now_utc - lu).total_seconds()
                    if 0.0 < delta < max(duration, 600.0):
                        extra = delta
                except Exception:
                    extra = 0.0
            self._local_pos_anchor = raw_pos + extra
            self._local_time_anchor = now_mono
            pos = self._local_pos_anchor
        else:
            if playing:
                pos = self._local_pos_anchor + max(0.0, now_mono - self._local_time_anchor)
            else:
                pos = self._local_pos_anchor
        if duration > 0.0:
            pos = max(0.0, min(pos, duration))

        # 读取专辑封面（按曲目缓存一次）
        if track_key != self._cover_cache_key:
            self._cover_cache_key = track_key
            self._cover_cache_bytes = b""
            thumb = getattr(props, "thumbnail", None)
            if thumb is not None:
                try:
                    from winrt.windows.storage.streams import DataReader

                    stream = await thumb.open_read_async()
                    size = int(stream.size)
                    if 0 < size <= 4 * 1024 * 1024:
                        reader = DataReader(stream)
                        await reader.load_async(size)
                        buf = bytearray(size)
                        reader.read_bytes(buf)
                        self._cover_cache_bytes = bytes(buf)
                except Exception:
                    logger.debug("读取专辑封面失败", exc_info=True)

        return MediaSnapshot(
            title=title,
            artist=artist,
            album=album,
            playing=playing,
            position=pos,
            duration=duration,
            app_id=app_id,
            cover_bytes=self._cover_cache_bytes,
        )

    def send_command(self, action: str) -> bool:
        """发送 SMTC 控制命令：``toggle`` / ``next`` / ``prev``。"""
        if sys.platform != "win32":
            return False
        action = str(action or "").strip().lower()
        if action not in {"toggle", "next", "prev"}:
            return False
        try:
            return bool(asyncio.run(self._winrt_command(action, self._last_app_id)))
        except Exception:
            logger.debug("SMTC 控制命令失败: %s", action, exc_info=True)
            return False

    @staticmethod
    async def _winrt_command(action: str, preferred_app_id: str) -> bool:
        from winrt.windows.media.control import (
            GlobalSystemMediaTransportControlsSessionManager as Manager,
        )

        mgr = await Manager.request_async()
        sessions = list(mgr.get_sessions() or [])
        target = None
        if preferred_app_id:
            pref = preferred_app_id.lower()
            for sess in sessions:
                if str(getattr(sess, "source_app_user_model_id", "") or "").lower() == pref:
                    target = sess
                    break
        if target is None:
            target = mgr.get_current_session()
        if target is None and sessions:
            target = sessions[0]
        if target is None:
            return False
        if action == "toggle":
            return bool(await target.try_toggle_play_pause_async())
        if action == "next":
            return bool(await target.try_skip_next_async())
        if action == "prev":
            return bool(await target.try_skip_previous_async())
        return False


# ---------------------------------------------------------------------------
# 2. 天气服务（Open-Meteo 免费接口 + 自动定位 + 本地缓存）
# ---------------------------------------------------------------------------

_WMO_WEATHER: dict[int, tuple[str, str]] = {
    0: ("☀", "晴"),
    1: ("🌤", "大部晴朗"),
    2: ("⛅", "多云"),
    3: ("☁", "阴"),
    45: ("🌫", "雾"),
    48: ("🌫", "冻雾"),
    51: ("🌦", "小毛毛雨"),
    53: ("🌦", "毛毛雨"),
    55: ("🌧", "浓毛毛雨"),
    61: ("🌧", "小雨"),
    63: ("🌧", "中雨"),
    65: ("🌧", "大雨"),
    66: ("🌧", "冻雨"),
    67: ("🌧", "强冻雨"),
    71: ("🌨", "小雪"),
    73: ("🌨", "中雪"),
    75: ("❄", "大雪"),
    77: ("🌨", "米雪"),
    80: ("🌦", "阵雨"),
    81: ("🌧", "中阵雨"),
    82: ("⛈", "强阵雨"),
    85: ("🌨", "阵雪"),
    86: ("❄", "强阵雪"),
    95: ("⛈", "雷阵雨"),
    96: ("⛈", "雷雨冰雹"),
    99: ("⛈", "强雷雨冰雹"),
}


def weather_code_info(code: int) -> tuple[str, str]:
    return _WMO_WEATHER.get(int(code), ("🌡", "未知"))


@dataclass
class DayForecast:
    date: str
    icon: str
    desc: str
    temp_min: float
    temp_max: float
    precip_prob: int = 0


@dataclass
class WeatherSnapshot:
    city: str = ""
    temp: float | None = None
    apparent_temp: float | None = None
    humidity: int | None = None
    wind_kmh: float | None = None
    weather_code: int = 0
    icon: str = "🌡"
    desc: str = "未获取"
    updated_at: float = 0.0
    stale: bool = False
    error: str = ""
    daily: list[DayForecast] = field(default_factory=list)

    def capsule_text(self) -> str:
        if self.temp is None:
            return "天气 --"
        return f"{self.icon} {round(self.temp)}°"

    def to_dict(self) -> dict[str, Any]:
        return {
            "city": self.city,
            "temp": self.temp,
            "apparent_temp": self.apparent_temp,
            "humidity": self.humidity,
            "wind_kmh": self.wind_kmh,
            "weather_code": self.weather_code,
            "icon": self.icon,
            "desc": self.desc,
            "updated_at": self.updated_at,
            "daily": [
                {
                    "date": d.date,
                    "icon": d.icon,
                    "desc": d.desc,
                    "temp_min": d.temp_min,
                    "temp_max": d.temp_max,
                    "precip_prob": d.precip_prob,
                }
                for d in self.daily
            ],
        }

    @classmethod
    def from_dict(cls, raw: dict[str, Any], *, stale: bool = False) -> WeatherSnapshot:
        daily = [
            DayForecast(
                date=str(d.get("date") or ""),
                icon=str(d.get("icon") or "🌡"),
                desc=str(d.get("desc") or ""),
                temp_min=float(d.get("temp_min") or 0.0),
                temp_max=float(d.get("temp_max") or 0.0),
                precip_prob=int(d.get("precip_prob") or 0),
            )
            for d in (raw.get("daily") or [])
            if isinstance(d, dict)
        ]
        return cls(
            city=str(raw.get("city") or ""),
            temp=raw.get("temp"),
            apparent_temp=raw.get("apparent_temp"),
            humidity=raw.get("humidity"),
            wind_kmh=raw.get("wind_kmh"),
            weather_code=int(raw.get("weather_code") or 0),
            icon=str(raw.get("icon") or "🌡"),
            desc=str(raw.get("desc") or ""),
            updated_at=float(raw.get("updated_at") or 0.0),
            stale=stale,
            daily=daily,
        )


def _http_get_json(url: str, timeout: float = 8.0) -> dict[str, Any]:
    req = urllib.request.Request(
        url,
        headers={"User-Agent": "dsh-codex-island/1.0"},
    )
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return json.loads(resp.read().decode("utf-8"))


class WeatherService:
    """Open-Meteo 免费天气服务（支持自动定位、手动城市名与断网缓存）。"""

    CACHE_TTL_S = 15 * 60

    def __init__(self, data_dir: Path) -> None:
        self._path = Path(data_dir) / "island_weather_cache.json"
        self._state: dict[str, Any] = _read_json(self._path, {})
        if not isinstance(self._state, dict):
            self._state = {}

    @property
    def configured_city(self) -> str:
        return str(self._state.get("configured_city") or "").strip()

    def set_city(self, city: str) -> None:
        self._state["configured_city"] = str(city or "").strip()[:64]
        _atomic_write_json(self._path, self._state)

    def cached_snapshot(self) -> WeatherSnapshot | None:
        snap = self._state.get("snapshot")
        if not isinstance(snap, dict):
            return None
        age = time.time() - float(snap.get("updated_at") or 0.0)
        return WeatherSnapshot.from_dict(snap, stale=age > self.CACHE_TTL_S)

    def fetch(self, *, force: bool = False, timeout: float = 8.0) -> WeatherSnapshot:
        cached = self.cached_snapshot()
        if not force and cached is not None and not cached.stale:
            return cached
        try:
            city_query = self.configured_city
            if city_query:
                city_name, lat, lon = self._geocode_city(city_query, timeout=timeout)
            else:
                city_name, lat, lon = self._auto_locate(timeout=timeout)
            snap = self._fetch_open_meteo(city_name, lat, lon, timeout=timeout)
            self._state["snapshot"] = snap.to_dict()
            _atomic_write_json(self._path, self._state)
            return snap
        except Exception as exc:
            logger.debug("获取天气失败: %s", exc)
            if cached is not None:
                cached.stale = True
                cached.error = str(exc)
                return cached
            return WeatherSnapshot(error="天气获取失败，请检查网络或手动输入城市")

    @staticmethod
    def _geocode_city(city: str, *, timeout: float) -> tuple[str, float, float]:
        q = urllib.parse.quote(city)
        url = f"https://geocoding-api.open-meteo.com/v1/search?name={q}&count=1&language=zh&format=json"
        data = _http_get_json(url, timeout=timeout)
        results = data.get("results") or []
        if not results:
            raise ValueError(f"未找到城市：{city}")
        hit = results[0]
        name = str(hit.get("name") or city)
        return name, float(hit["latitude"]), float(hit["longitude"])

    @staticmethod
    def _auto_locate(*, timeout: float) -> tuple[str, float, float]:
        for url in ("https://ipwho.is/", "https://freeipapi.com/api/json"):
            try:
                data = _http_get_json(url, timeout=timeout)
                lat = data.get("latitude")
                lon = data.get("longitude")
                if lat is not None and lon is not None:
                    city = str(data.get("city") or data.get("cityName") or data.get("region") or "本地")
                    return city, float(lat), float(lon)
            except Exception:
                continue
        raise RuntimeError("自动定位失败")

    @staticmethod
    def _fetch_open_meteo(city: str, lat: float, lon: float, *, timeout: float) -> WeatherSnapshot:
        url = (
            "https://api.open-meteo.com/v1/forecast"
            f"?latitude={lat:.4f}&longitude={lon:.4f}"
            "&current=temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,wind_speed_10m"
            "&daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max"
            "&forecast_days=5&timezone=auto"
        )
        data = _http_get_json(url, timeout=timeout)
        cur = data.get("current") or {}
        code = int(cur.get("weather_code") or 0)
        icon, desc = weather_code_info(code)
        daily_raw = data.get("daily") or {}
        dates = daily_raw.get("time") or []
        codes = daily_raw.get("weather_code") or []
        tmaxs = daily_raw.get("temperature_2m_max") or []
        tmins = daily_raw.get("temperature_2m_min") or []
        probs = daily_raw.get("precipitation_probability_max") or []
        days: list[DayForecast] = []
        for idx, day_str in enumerate(dates[:5]):
            d_code = int(codes[idx]) if idx < len(codes) else 0
            d_icon, d_desc = weather_code_info(d_code)
            days.append(
                DayForecast(
                    date=str(day_str)[5:],  # MM-DD
                    icon=d_icon,
                    desc=d_desc,
                    temp_min=float(tmins[idx]) if idx < len(tmins) else 0.0,
                    temp_max=float(tmaxs[idx]) if idx < len(tmaxs) else 0.0,
                    precip_prob=int(probs[idx] or 0) if idx < len(probs) else 0,
                )
            )
        return WeatherSnapshot(
            city=city,
            temp=float(cur["temperature_2m"]) if cur.get("temperature_2m") is not None else None,
            apparent_temp=(
                float(cur["apparent_temperature"])
                if cur.get("apparent_temperature") is not None
                else None
            ),
            humidity=(
                int(cur["relative_humidity_2m"])
                if cur.get("relative_humidity_2m") is not None
                else None
            ),
            wind_kmh=(
                float(cur["wind_speed_10m"])
                if cur.get("wind_speed_10m") is not None
                else None
            ),
            weather_code=code,
            icon=icon,
            desc=desc,
            updated_at=time.time(),
            stale=False,
            daily=days,
        )


# ---------------------------------------------------------------------------
# 3. 日常：待办清单 + 番茄专注 + 饮水打卡
# ---------------------------------------------------------------------------


@dataclass
class TodoItem:
    id: str
    text: str
    done: bool = False
    created_at: float = field(default_factory=time.time)


class DailyStore:
    """持久化待办清单与每日饮水记录，并管理番茄专注计时器。"""

    def __init__(self, data_dir: Path) -> None:
        self._path = Path(data_dir) / "island_daily.json"
        self.todos: list[TodoItem] = []
        self.water_goal_ml: int = 2000
        self.water_step_ml: int = 250
        self.water_date: str = self._today()
        self.water_log: list[int] = []
        # 番茄专注运行态（内存态）
        self.pomo_mode: str = "focus"  # focus / break
        self.pomo_focus_min: int = 25
        self.pomo_break_min: int = 5
        self.pomo_running: bool = False
        self.pomo_remaining_s: int = 25 * 60
        self.pomo_completed_today: int = 0
        self._load()

    @staticmethod
    def _today() -> str:
        return _dt.date.today().isoformat()

    def _load(self) -> None:
        raw = _read_json(self._path, {})
        if not isinstance(raw, dict):
            return
        self.todos = [
            TodoItem(
                id=str(item.get("id") or f"t-{i}"),
                text=str(item.get("text") or "").strip(),
                done=bool(item.get("done", False)),
                created_at=float(item.get("created_at") or time.time()),
            )
            for i, item in enumerate(raw.get("todos") or [])
            if isinstance(item, dict) and str(item.get("text") or "").strip()
        ]
        self.water_goal_ml = max(500, min(5000, int(raw.get("water_goal_ml") or 2000)))
        self.water_step_ml = max(50, min(1000, int(raw.get("water_step_ml") or 250)))
        self.water_date = str(raw.get("water_date") or self._today())
        if self.water_date == self._today():
            self.water_log = [int(v) for v in (raw.get("water_log") or []) if int(v) > 0]
            self.pomo_completed_today = int(raw.get("pomo_completed_today") or 0)
        else:
            self.water_date = self._today()
            self.water_log = []
            self.pomo_completed_today = 0

    def save(self) -> None:
        _atomic_write_json(
            self._path,
            {
                "todos": [
                    {"id": t.id, "text": t.text, "done": t.done, "created_at": t.created_at}
                    for t in self.todos
                ],
                "water_goal_ml": self.water_goal_ml,
                "water_step_ml": self.water_step_ml,
                "water_date": self.water_date,
                "water_log": self.water_log,
                "pomo_completed_today": self.pomo_completed_today,
            },
        )

    def _ensure_today(self) -> None:
        today = self._today()
        if self.water_date != today:
            self.water_date = today
            self.water_log = []
            self.pomo_completed_today = 0

    # ---- 待办 ----
    def add_todo(self, text: str) -> TodoItem | None:
        cleaned = str(text or "").strip()[:120]
        if not cleaned:
            return None
        item = TodoItem(id=f"todo-{int(time.time() * 1000)}-{len(self.todos)}", text=cleaned)
        self.todos.insert(0, item)
        self.save()
        return item

    def toggle_todo(self, todo_id: str) -> bool:
        for item in self.todos:
            if item.id == todo_id:
                item.done = not item.done
                self.save()
                return True
        return False

    def remove_todo(self, todo_id: str) -> bool:
        before = len(self.todos)
        self.todos = [item for item in self.todos if item.id != todo_id]
        if len(self.todos) != before:
            self.save()
            return True
        return False

    def pending_count(self) -> int:
        return sum(1 for t in self.todos if not t.done)

    # ---- 饮水 ----
    @property
    def water_total_ml(self) -> int:
        self._ensure_today()
        return sum(self.water_log)

    def drink_water(self, amount_ml: int | None = None) -> int:
        self._ensure_today()
        ml = int(amount_ml or self.water_step_ml)
        if ml > 0:
            self.water_log.append(ml)
            self.save()
        return self.water_total_ml

    def undo_water(self) -> int:
        self._ensure_today()
        if self.water_log:
            self.water_log.pop()
            self.save()
        return self.water_total_ml

    # ---- 番茄专注 ----
    def pomo_toggle(self) -> bool:
        self.pomo_running = not self.pomo_running
        return self.pomo_running

    def pomo_reset(self, mode: str | None = None) -> None:
        if mode in {"focus", "break"}:
            self.pomo_mode = mode
        self.pomo_running = False
        mins = self.pomo_focus_min if self.pomo_mode == "focus" else self.pomo_break_min
        self.pomo_remaining_s = mins * 60

    def pomo_tick(self) -> bool:
        """每秒调用一次；倒计时结束时自动切到下一阶段并返回 True。"""
        if not self.pomo_running:
            return False
        if self.pomo_remaining_s > 0:
            self.pomo_remaining_s -= 1
        if self.pomo_remaining_s <= 0:
            self._ensure_today()
            if self.pomo_mode == "focus":
                self.pomo_completed_today += 1
                self.save()
                self.pomo_mode = "break"
                self.pomo_remaining_s = self.pomo_break_min * 60
            else:
                self.pomo_mode = "focus"
                self.pomo_remaining_s = self.pomo_focus_min * 60
            self.pomo_running = False
            return True
        return False

    def pomo_text(self) -> str:
        mins, secs = divmod(max(0, int(self.pomo_remaining_s)), 60)
        return f"{mins:02d}:{secs:02d}"

    def pomo_capsule_text(self) -> str:
        if not self.pomo_running:
            return ""
        tag = "专注" if self.pomo_mode == "focus" else "休息"
        return f"{tag} {self.pomo_text()}"


# ---------------------------------------------------------------------------
# 4. 置物架 & 剪贴板历史
# ---------------------------------------------------------------------------


@dataclass
class ClipEntry:
    text: str
    pinned: bool = False
    at: float = field(default_factory=time.time)


class ClipboardShelfStore:
    """最近 30 条文字剪贴板历史（支持固定）+ 文件临时置物架。"""

    MAX_CLIPS = 30
    MAX_FILES = 30

    def __init__(self, data_dir: Path) -> None:
        self._path = Path(data_dir) / "island_shelf.json"
        self.max_clips: int = self.MAX_CLIPS
        self.clips: list[ClipEntry] = []
        self.files: list[str] = []
        self._load()

    def _load(self) -> None:
        raw = _read_json(self._path, {})
        if not isinstance(raw, dict):
            return
        self.clips = [
            ClipEntry(
                text=str(item.get("text") or ""),
                pinned=bool(item.get("pinned", False)),
                at=float(item.get("at") or time.time()),
            )
            for item in (raw.get("clips") or [])
            if isinstance(item, dict) and str(item.get("text") or "").strip()
        ][: self.MAX_CLIPS]
        self.files = [
            str(p) for p in (raw.get("files") or []) if isinstance(p, str) and p.strip()
        ][: self.MAX_FILES]

    def save(self) -> None:
        _atomic_write_json(
            self._path,
            {
                "clips": [
                    {"text": c.text, "pinned": c.pinned, "at": c.at} for c in self.clips
                ],
                "files": self.files,
            },
        )

    def record_clip(self, text: str) -> bool:
        cleaned = str(text or "")
        if not cleaned.strip():
            return False
        if len(cleaned) > 4000:
            cleaned = cleaned[:4000]
        # 去重并保留原置顶态
        was_pinned = False
        kept = []
        for c in self.clips:
            if c.text == cleaned:
                was_pinned = was_pinned or c.pinned
            else:
                kept.append(c)
        entry = ClipEntry(text=cleaned, pinned=was_pinned, at=time.time())
        pinned = [c for c in kept if c.pinned]
        normal = [c for c in kept if not c.pinned]
        if entry.pinned:
            pinned.insert(0, entry)
        else:
            normal.insert(0, entry)
        self.clips = (pinned + normal)[: self.max_clips]
        self.save()
        return True

    def set_max_clips(self, limit: int) -> None:
        self.max_clips = max(10, min(100, int(limit)))
        if len(self.clips) > self.max_clips:
            self.clips = self.clips[: self.max_clips]
            self.save()

    def toggle_pin_clip(self, index: int) -> bool:
        if not (0 <= index < len(self.clips)):
            return False
        self.clips[index].pinned = not self.clips[index].pinned
        pinned = [c for c in self.clips if c.pinned]
        normal = [c for c in self.clips if not c.pinned]
        self.clips = pinned + normal
        self.save()
        return True

    def remove_clip(self, index: int) -> bool:
        if not (0 <= index < len(self.clips)):
            return False
        self.clips.pop(index)
        self.save()
        return True

    def add_files(self, paths: list[str]) -> int:
        added = 0
        for raw_p in paths:
            p = str(raw_p or "").strip()
            if not p:
                continue
            norm = os.path.normcase(p)
            if any(os.path.normcase(existing) == norm for existing in self.files):
                continue
            self.files.insert(0, p)
            added += 1
        if added:
            self.files = self.files[: self.MAX_FILES]
            self.save()
        return added

    def remove_file(self, path: str) -> bool:
        norm = os.path.normcase(str(path or ""))
        before = len(self.files)
        self.files = [p for p in self.files if os.path.normcase(p) != norm]
        if len(self.files) != before:
            self.save()
            return True
        return False

    @staticmethod
    def open_file(path: str) -> bool:
        p = Path(path)
        if not p.exists():
            return False
        try:
            if sys.platform == "win32":
                os.startfile(str(p))  # type: ignore[attr-defined]
            elif sys.platform == "darwin":
                subprocess.Popen(["open", str(p)])
            else:
                subprocess.Popen(["xdg-open", str(p)])
            return True
        except Exception:
            return False

    @staticmethod
    def reveal_file(path: str) -> bool:
        p = Path(path)
        if not p.exists():
            return False
        try:
            if sys.platform == "win32":
                subprocess.Popen(["explorer", "/select,", str(p)])
            elif sys.platform == "darwin":
                subprocess.Popen(["open", "-R", str(p)])
            else:
                subprocess.Popen(["xdg-open", str(p.parent)])
            return True
        except Exception:
            return False


# ---------------------------------------------------------------------------
# 5. AI 额度聚合器（DeepSeek / WorkBuddy / Codex / Claude / Gemini / GLM）
# ---------------------------------------------------------------------------


@dataclass
class QuotaItem:
    provider: str
    value: str
    detail: str = ""
    low: bool = False


class QuotaAggregator:
    """读取主项目与本机各 AI 服务额度状态，统一渲染到岛仔额度页。"""

    def __init__(self, config=None) -> None:
        self._config = config

    def collect(self, *, live_probe: bool = False) -> list[QuotaItem]:
        items: list[QuotaItem] = []
        state_dirs = self._state_dirs()

        # 1. DeepSeek 余额
        ds_item = self._read_quota_file(state_dirs, "deepseek", "DeepSeek")
        if live_probe and self._config is not None:
            try:
                from .. import crosspet_quota

                fresh = crosspet_quota.probe_deepseek(self._config)
                if isinstance(fresh, dict) and fresh.get("text"):
                    ds_item = QuotaItem(
                        provider="DeepSeek",
                        value=str(fresh["text"]),
                        detail="实时刷新",
                        low=bool(fresh.get("low", False)),
                    )
            except Exception:
                pass
        items.append(ds_item or QuotaItem("DeepSeek", "未配置 / 未查询", "在 AI 设置填入 Key 后可查询"))

        # 2. WorkBuddy 积分
        wb_item = self._read_workbuddy(live_probe=live_probe)
        items.append(wb_item)

        # 3. Codex / GPT / Claude / Gemini / GLM（读取本地 *-quota.json）
        for key, label in (
            ("gpt", "Codex / GPT"),
            ("claude", "Claude"),
            ("gemini", "Gemini"),
            ("glm", "GLM"),
        ):
            hit = self._read_quota_file(state_dirs, key, label)
            if hit is not None:
                items.append(hit)
        return items

    @staticmethod
    def _state_dirs() -> list[Path]:
        dirs: list[Path] = []
        try:
            from dsh_codex.paths import crosspet_state_dirs, state_dir

            dirs.append(state_dir())
            for d in crosspet_state_dirs():
                if d not in dirs:
                    dirs.append(d)
        except Exception:
            base = os.environ.get("LOCALAPPDATA")
            if base:
                dirs.append(Path(base) / "dsh_codex" / "state")
                dirs.append(Path(base) / "CrossPet" / "state")
        return dirs

    @staticmethod
    def _read_quota_file(dirs: list[Path], key: str, label: str) -> QuotaItem | None:
        best: dict[str, Any] | None = None
        best_at = -1.0
        for folder in dirs:
            path = folder / f"{key}-quota.json"
            data = _read_json(path, None)
            if not isinstance(data, dict):
                continue
            text = str(data.get("text") or "").strip()
            if not text:
                continue
            at = float(data.get("at") or 0.0)
            if at >= best_at:
                best = data
                best_at = at
        if best is None:
            return None
        age_s = max(0, int(time.time() - best_at)) if best_at > 0 else 0
        detail = f"{age_s // 60} 分钟前更新" if age_s >= 60 else ("刚刚更新" if best_at > 0 else "")
        return QuotaItem(
            provider=label,
            value=str(best.get("text") or ""),
            detail=detail,
            low=bool(best.get("low", False)),
        )

    @staticmethod
    def _read_workbuddy(*, live_probe: bool) -> QuotaItem:
        if not live_probe:
            return QuotaItem("WorkBuddy", "点击刷新查询", "读取本机 WorkBuddy 登录积分")
        try:
            from .. import workbuddy_credit

            info = workbuddy_credit.fetch_workbuddy_credit(timeout=6.0)
            if isinstance(info, dict):
                remain = info.get("remaining")
                total = info.get("total")
                if remain is not None and total:
                    return QuotaItem("WorkBuddy", f"{remain} / {total}", "积分剩余", low=float(remain) <= 0)
                if remain is not None:
                    return QuotaItem("WorkBuddy", f"{remain}", "积分剩余", low=float(remain) <= 0)
        except Exception as exc:
            return QuotaItem("WorkBuddy", "未登录或查询失败", str(exc)[:48])
        return QuotaItem("WorkBuddy", "未登录", "请先在本机登录 WorkBuddy")
