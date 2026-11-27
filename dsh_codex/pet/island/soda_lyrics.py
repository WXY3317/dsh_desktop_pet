# -*- coding: utf-8 -*-
"""只读解析汽水音乐（SodaMusic）本地 LMDB 缓存中的原生歌词（移植自 xiaotang-daozai/src/soda_cache.rs）。

读取 ``%APPDATA%\\SodaMusic\\LunaCacheV2\\entries.db``，解析其 LMDB 主表快照与
MessagePack 内联 record 扩展，提取 KRC / LRC 同步歌词（不读取登录配置或音频）。
"""
from __future__ import annotations

import mmap
import os
import re
import struct
from pathlib import Path
from typing import Any

_KRC_LINE_RE = re.compile(r"^\[(\d+),\d+\](.*)$")
_KRC_TAG_RE = re.compile(r"<[^>]*>")
_LRC_LINE_RE = re.compile(r"\[(\d+):(\d+(?:\.\d+)?)\]")
_NORM_STRIP_RE = re.compile(r"[\s\-_·•/\\|、,，.。!！?？:：'\"`~()（）\[\]【】]+")


def _norm(text: str) -> str:
    return _NORM_STRIP_RE.sub("", str(text or "").strip().lower())


def _le(data: memoryview | bytes, offset: int, n: int) -> int | None:
    if offset < 0 or offset + n > len(data):
        return None
    return int.from_bytes(data[offset : offset + n], "little", signed=False)


def _lmdb_entries(data: memoryview | bytes) -> list[bytes] | None:
    if _le(data, 24, 4) != 0xBEEFC0DE or _le(data, 28, 4) != 2:
        return None
    size = _le(data, 48, 4)
    if not size or (size & (size - 1)) != 0 or not (512 <= size <= 65536):
        return None
    if _le(data, size + 24, 4) != 0xBEEFC0DE or _le(data, size + 28, 4) != 2:
        return None
    tx0 = _le(data, 152, 8)
    tx1 = _le(data, size + 152, 8)
    if tx0 is None or tx1 is None:
        return None
    meta = 0 if tx0 > tx1 else size
    root = _le(data, meta + 136, 8)
    if root is None:
        return None

    pending = [root]
    visited: set[int] = set()
    result: list[bytes] = []
    max_pages = len(data) // size

    while pending:
        page = pending.pop()
        if page in visited or len(visited) >= max_pages:
            return None
        visited.add(page)
        base = page * size
        if base + size > len(data):
            return None
        pbuf = data[base : base + size]
        if _le(pbuf, 0, 8) != page:
            return None
        flags = _le(pbuf, 18, 2)
        if flags not in (1, 2):
            return None
        lower = _le(pbuf, 20, 2)
        if lower is None or lower % 2 != 0 or lower > size - 24:
            return None
        for i in range(lower // 2):
            rel = _le(pbuf, 24 + i * 2, 2)
            if rel is None:
                return None
            node = 24 + rel
            vlen = _le(pbuf, node, 4)
            nflags = _le(pbuf, node + 4, 2)
            ksize = _le(pbuf, node + 6, 2)
            if vlen is None or nflags is None or ksize is None:
                return None
            if flags == 1:
                pending.append(vlen | (nflags << 32))
                continue
            if nflags & 6 != 0:
                continue
            if vlen > 2 * 1024 * 1024:
                continue
            start = node + 8 + ksize
            if nflags == 1:
                ov_page = _le(pbuf, start, 8)
                if ov_page is None:
                    return None
                ov_start = ov_page * size
                if _le(data, ov_start, 8) != ov_page or _le(data, ov_start + 18, 2) != 4:
                    return None
                count = _le(data, ov_start + 20, 4)
                if count is None or vlen > count * size - 24:
                    return None
                val_end = ov_start + 24 + vlen
                if val_end > len(data):
                    return None
                result.append(bytes(data[ov_start + 24 : val_end]))
            elif nflags == 0:
                if start + vlen > size:
                    return None
                result.append(bytes(pbuf[start : start + vlen]))
            else:
                return None
    return result


class _MsgPackDecoder:
    """支持汽水音乐 MessagePack 内联 record 扩展（ext 0x72）的轻量解码器。"""

    def __init__(self, data: bytes) -> None:
        self.data = data
        self.pos = 0
        self.records: dict[int, list[str]] = {}
        self.two: set[int] = set()
        self.budget = 200000

    def _take(self, n: int) -> bytes | None:
        end = self.pos + n
        if end > len(self.data):
            return None
        chunk = self.data[self.pos : end]
        self.pos = end
        return chunk

    def _num(self, n: int) -> int | None:
        chunk = self._take(n)
        if chunk is None:
            return None
        return int.from_bytes(chunk, "big", signed=False)

    def _str(self, n: int) -> str | None:
        chunk = self._take(n)
        if chunk is None:
            return None
        try:
            return chunk.decode("utf-8")
        except UnicodeDecodeError:
            return None

    def _record(self, rec_id: int, depth: int) -> dict[str, Any] | None:
        keys = self.records.get(rec_id)
        if keys is None:
            return None
        out: dict[str, Any] = {}
        for k in keys:
            val = self.value(depth + 1)
            if val is _FAIL:
                return None
            out[k] = val
        return out

    def value(self, depth: int = 0) -> Any:
        if depth > 64 or self.budget <= 0:
            return _FAIL
        self.budget -= 1
        t = self._num(1)
        if t is None:
            return _FAIL
        if 0x40 <= t <= 0x7F and (t - 0x40) in self.records:
            rec_id = t - 0x40
            if rec_id in self.two:
                hi = self._num(1)
                if hi is None:
                    return _FAIL
                rec_id = -((hi << 5) + rec_id) if rec_id < 32 else ((hi << 5) + rec_id)
            res = self._record(rec_id, depth)
            return _FAIL if res is None else res
        if t <= 0x7F:
            return t
        if t >= 0xE0:
            return t - 256
        if t == 0xC0:
            return None
        if t == 0xC2:
            return False
        if t == 0xC3:
            return True
        if 0xA0 <= t <= 0xBF:
            s = self._str(t & 31)
            return _FAIL if s is None else s
        if 0xD9 <= t <= 0xDB:
            n = self._num(1 << (t - 0xD9))
            if n is None:
                return _FAIL
            s = self._str(n)
            return _FAIL if s is None else s
        if 0xCC <= t <= 0xCF:
            v = self._num(1 << (t - 0xCC))
            return _FAIL if v is None else v
        if 0xD0 <= t <= 0xD3:
            n = 1 << (t - 0xD0)
            chunk = self._take(n)
            if chunk is None:
                return _FAIL
            return int.from_bytes(chunk, "big", signed=True)
        if t == 0xCA:
            chunk = self._take(4)
            return _FAIL if chunk is None else struct.unpack(">f", chunk)[0]
        if t == 0xCB:
            chunk = self._take(8)
            return _FAIL if chunk is None else struct.unpack(">d", chunk)[0]
        if (0x90 <= t <= 0x9F) or t in (0xDC, 0xDD):
            n = (t & 15) if t < 0xA0 else self._num(2 if t == 0xDC else 4)
            if n is None or n > self.budget:
                return _FAIL
            arr = []
            for _ in range(n):
                v = self.value(depth + 1)
                if v is _FAIL:
                    return _FAIL
                arr.append(v)
            return arr
        if (0x80 <= t <= 0x8F) or t in (0xDE, 0xDF):
            n = (t & 15) if t < 0x90 else self._num(2 if t == 0xDE else 4)
            if n is None or n > self.budget // 2:
                return _FAIL
            obj: dict[str, Any] = {}
            for _ in range(n):
                k = self.value(depth + 1)
                if not isinstance(k, str):
                    return _FAIL
                v = self.value(depth + 1)
                if v is _FAIL:
                    return _FAIL
                obj[k] = v
            return obj
        if t in (0xD4, 0xD5):
            kind = self._num(1)
            first = self._num(1)
            if kind is None or first is None:
                return _FAIL
            if kind == 0 and t == 0xD4:
                return None
            if kind != 0x72:
                return _FAIL
            first = first & 63
            if t == 0xD5:
                hi = self._num(1)
                if hi is None:
                    return _FAIL
                self.two.add(first)
                rec_id = -((hi << 5) + first) if first < 32 else ((hi << 5) + first)
            else:
                rec_id = first
            keys = self.value(depth + 1)
            if not isinstance(keys, list) or not all(isinstance(x, str) for x in keys):
                return _FAIL
            self.records[rec_id] = keys
            res = self._record(rec_id, depth)
            return _FAIL if res is None else res
        return _FAIL


_FAIL = object()


def _decode_msgpack(data: bytes) -> Any:
    dec = _MsgPackDecoder(data)
    val = dec.value(0)
    if val is _FAIL or dec.pos != len(data):
        return None
    return val


def parse_soda_lyrics(raw: str) -> list[tuple[float, str]]:
    """解析汽水 KRC（``[ms,dur]<...>字``）或 LRC（``[mm:ss.xx]句``）为有序 ``(秒, 歌词)`` 列表。"""
    lines: list[tuple[float, str]] = []
    for raw_line in str(raw or "").splitlines():
        s = raw_line.strip()
        if not s:
            continue
        m = _KRC_LINE_RE.match(s)
        if m:
            t_sec = int(m.group(1)) / 1000.0
            txt = _KRC_TAG_RE.sub("", m.group(2)).strip()
            if txt:
                lines.append((t_sec, txt))
            continue
        stamps = list(_LRC_LINE_RE.finditer(s))
        if stamps:
            txt = _LRC_LINE_RE.sub("", s).strip()
            if txt:
                for st in stamps:
                    t_sec = int(st.group(1)) * 60.0 + float(st.group(2))
                    lines.append((t_sec, txt))
    lines.sort(key=lambda item: item[0])
    return lines


def read_soda_lyrics(title: str, artist: str, duration: float = 0.0) -> list[tuple[float, str]] | None:
    """从本机汽水音乐本地缓存读取匹配曲目的同步歌词。"""
    appdata = os.environ.get("APPDATA", "").strip()
    if not appdata:
        return None
    db_path = Path(appdata) / "SodaMusic" / "LunaCacheV2" / "entries.db"
    if not db_path.is_file():
        return None
    want_title = _norm(title)
    want_artist = _norm(artist)
    if not want_title:
        return None

    # 字节预筛：只解码包含歌名片段的记录
    title_bytes = title.strip()[:4].encode("utf-8", errors="ignore")
    try:
        with db_path.open("rb") as fh:
            size_file = os.fstat(fh.fileno()).st_size
            if size_file <= 0 or size_file > 1024 * 1024 * 1024:
                return None
            with mmap.mmap(fh.fileno(), 0, access=mmap.ACCESS_READ) as mm:
                recs = _lmdb_entries(mm)
                if not recs:
                    return None
                for entry in recs:
                    if len(title_bytes) >= 2 and title_bytes not in entry:
                        continue
                    val = _decode_msgpack(entry)
                    if not isinstance(val, dict):
                        continue
                    detail = (val.get("info") or {}).get("mediaDetail")
                    if not isinstance(detail, dict):
                        continue
                    track = detail.get("playable")
                    lyrics = detail.get("lyrics")
                    if not isinstance(track, dict) or not isinstance(lyrics, dict):
                        continue
                    t_name = _norm(str(track.get("name") or ""))
                    if t_name != want_title and want_title not in t_name:
                        continue
                    artists_raw = track.get("artists") or []
                    a_names = [_norm(str(a.get("name") or "")) for a in artists_raw if isinstance(a, dict)]
                    if want_artist and a_names:
                        joined = "".join(a_names)
                        if want_artist not in joined and not any(a and a in want_artist for a in a_names):
                            continue
                    dur_ms = float(track.get("duration") or 0.0)
                    if duration > 0.0 and dur_ms > 0.0 and abs(dur_ms / 1000.0 - duration) > 3.0:
                        continue
                    if str(lyrics.get("type") or "").lower() not in ("krc", "lrc"):
                        continue
                    content = str(lyrics.get("content") or "")
                    parsed = parse_soda_lyrics(content)
                    if parsed:
                        return parsed
    except Exception:
        return None
    return None
