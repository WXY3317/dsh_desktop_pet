#!/usr/bin/env python3
"""岛仔全流式语音通话桥（豆包流式 2.0 + 本地 SenseVoice 自动回退）：
- 豆包流式语音识别 2.0（`seed-asr-realtime-2.0`）：
  * 直连 `wss://openspeech.bytedance.com/api/v3/speech-to-text/realtime`（单 `X-Api-Key` 鉴权）
  * 支持自由麦 `server_vad` 自动断句与按住说话 `turn_detection=null` 手动提交
  * 实时流式字幕预览（~180ms 增量刷新）+ 建连期音频预缓冲（不丢首字）
  * 断网/异常时自动无缝回退本地 SenseVoiceSmall + Silero VAD
- 豆包双向流式语音合成 2.0（`seed-tts-2.0`）：
  * 直连 `wss://openspeech.bytedance.com/api/v3/tts/bidirection`（二进制双向协议）
  * 后台预热常驻连接 + 单会话按句流式注入（`StartSession` -> 多句 `TaskRequest` -> `FinishSession`）
  * 服务端 PCM 块边下边播（`sounddevice.OutputStream` 24kHz），首包延迟 ~260ms，毫秒级 `CancelSession` 打断
  * 不可用时自动回退：本地离线 sherpa-onnx TTS -> 流式 Edge-TTS -> 常驻 Windows SAPI

环境变量配置（由宿主进程安全注入，不暴露在命令行参数中）：
  DAOZAI_VOICE_ENGINE   - "doubao" | "local"（默认：有 Key 时为 doubao，否则 local）
  DAOZAI_DOUBAO_API_KEY - 火山引擎 / 豆包语音 API Key
  DAOZAI_DOUBAO_SPEAKER - 豆包 TTS 2.0 音色 ID（默认 zh_female_vv_uranus_bigtts）

标准输入协议（每行一条命令，UTF-8）：
  RESUME            - 开始/恢复自由麦拾音与语音识别
  PAUSE             - 暂停拾音并清空音频缓冲
  MODE:VAD|PTT      - 切换自由麦（VAD）或按住说话（PTT）模式
  PTT_START         - 按住说话开始录音（自动打断当前朗读）
  PTT_END           - 松开结束录音并立即识别发送
  SPEAK_CHUNK:<b64> - 向当前流式朗读队列追加一句文本（首句自动暂停拾音）
  SPEAK_END         - 标记本轮流式朗读文本已全部入队，播完队列后发出 SPEAK_DONE
  SPEAK:<b64>       - 兼容整段朗读（等价于清旧队列 + SPEAK_CHUNK + SPEAK_END）
  STOP_SPEAK        - 毫秒级打断当前朗读并清空待播队列
  QUIT              - 释放设备并退出

标准输出协议（每行一条事件，UTF-8）：
  READY:<info>      - 引擎初始化或重连完毕
  STATUS:<b64>      - 状态提示（如切换引擎或麦克风自动重连）
  LVL:<0..100>      - 麦克风实时音量包络
  HYP:<b64>         - 说话过程中的实时转写预览文本
  TEXT:<b64>        - 最终识别文本（带中文标点与数字规范化）
  SPEAK_DONE        - 本轮朗读队列全部自然播完（被打断不发送）
  ERR_B64:<b64>     - 错误信息
"""

from __future__ import annotations

import asyncio
import base64
import ctypes
import gzip
import io
import json
import os
import queue
import re
import struct
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from dataclasses import dataclass
from enum import IntEnum
from pathlib import Path

import numpy as np
import sounddevice as sd

try:
    import aiohttp
except Exception:
    aiohttp = None

try:
    import sherpa_onnx
except Exception:
    sherpa_onnx = None

try:
    import edge_tts
except Exception:
    edge_tts = None


SAMPLE_RATE = 16000
WINDOW_SIZE = 512  # Silero VAD 标准 32ms 帧
DOUBAO_ASR_URL = "wss://openspeech.bytedance.com/api/v3/speech-to-text/realtime"
DOUBAO_ASR_MODEL = "seed-asr-realtime-2.0"
DOUBAO_TTS_URL = "wss://openspeech.bytedance.com/api/v3/tts/bidirection"
DOUBAO_TTS_RESOURCE_ID = "seed-tts-2.0"
DOUBAO_TTS_SAMPLE_RATE = 24000
DEFAULT_DOUBAO_SPEAKER = "zh_female_vv_uranus_bigtts"
DOUBAO_DUPLEX_URL = "wss://openspeech.bytedance.com/api/v3/duplex/realtime/dialogue"
DOUBAO_DUPLEX_MODEL = "1.2.6.1"
DUPLEX_SPEAKER_MAP = {
    "zh_female_vv_uranus_bigtts": "zh_female_vv_jupiter_bigtts",
    "zh_female_xiaohe_uranus_bigtts": "zh_female_xiaohe_jupiter_bigtts",
    "zh_male_m191_uranus_bigtts": "zh_male_yunzhou_jupiter_bigtts",
    "zh_male_taocheng_uranus_bigtts": "zh_male_xiaotian_jupiter_bigtts",
}

EDGE_VOICE = "zh-CN-XiaoyiNeural"
TAG_RE = re.compile(r"<\|[^|]+?\|>")
PURE_PUNCT_RE = re.compile(r"^[\s，。！？、；：,.!?;:~…\-—'\"()（）【】]+$")
INTERIM_DECODE_INTERVAL = 0.65
MAX_INTERIM_SECONDS = 8.0
MAX_PTT_SECONDS = 30.0

_out_lock = threading.Lock()


def emit(line: str) -> None:
    with _out_lock:
        sys.stdout.write(line + "\n")
        sys.stdout.flush()


def to_b64(text: str) -> str:
    return base64.b64encode(text.encode("utf-8")).decode("ascii")


def from_b64(data: str) -> str:
    return base64.b64decode(data.encode("ascii")).decode("utf-8", errors="replace")


def clean_asr_text(raw: str) -> str:
    txt = TAG_RE.sub("", raw or "").strip()
    if not txt or PURE_PUNCT_RE.match(txt):
        return ""
    return txt


def float32_to_pcm16le(samples: np.ndarray) -> bytes:
    clipped = np.clip(samples, -1.0, 1.0)
    return (clipped * 32767.0).astype("<i2").tobytes()


def detect_windows_http_proxy() -> str | None:
    """读取系统手动 HTTP 代理供 Edge-TTS 使用（支持 Windows 注册表与 Ubuntu/Linux 环境变量及 GNOME gsettings）。"""
    if sys.platform != "win32":
        for key in ("HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"):
            val = os.environ.get(key, "").strip()
            if val:
                return val
        try:
            mode = subprocess.check_output(
                ["gsettings", "get", "org.gnome.system.proxy", "mode"],
                stderr=subprocess.DEVNULL,
                text=True,
                timeout=1.5,
            ).strip().strip("'")
            if mode == "manual":
                host = subprocess.check_output(
                    ["gsettings", "get", "org.gnome.system.proxy.http", "host"],
                    stderr=subprocess.DEVNULL,
                    text=True,
                    timeout=1.5,
                ).strip().strip("'")
                port = subprocess.check_output(
                    ["gsettings", "get", "org.gnome.system.proxy.http", "port"],
                    stderr=subprocess.DEVNULL,
                    text=True,
                    timeout=1.5,
                ).strip()
                if host and port.isdigit() and int(port) > 0:
                    return f"http://{host}:{port}"
        except Exception:
            pass
        return None
    try:
        import winreg

        with winreg.OpenKey(
            winreg.HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Internet Settings",
        ) as key:
            enabled, _ = winreg.QueryValueEx(key, "ProxyEnable")
            if int(enabled) != 1:
                return None
            server, _ = winreg.QueryValueEx(key, "ProxyServer")
            server = str(server).strip()
            if not server:
                return None
            if "=" in server:
                for part in server.split(";"):
                    if "=" in part:
                        k, v = part.split("=", 1)
                        if k.strip().lower() in ("https", "http"):
                            server = v.strip()
                            break
            if not server.startswith(("http://", "https://")):
                server = "http://" + server
            return server
    except Exception:
        return None


# ---------------------------------------------------------------------------
# 豆包双向 WebSocket TTS 2.0 二进制帧协议（与官方 protocols_.py 1:1 对齐）
# ---------------------------------------------------------------------------


class _MsgType(IntEnum):
    Invalid = 0
    FullClientRequest = 0b1
    AudioOnlyClient = 0b10
    FullServerResponse = 0b1001
    AudioOnlyServer = 0b1011
    FrontEndResultServer = 0b1100
    Error = 0b1111


class _MsgFlag(IntEnum):
    NoSeq = 0
    PositiveSeq = 0b1
    LastNoSeq = 0b10
    NegativeSeq = 0b11
    WithEvent = 0b100


class _EventType(IntEnum):
    None_ = 0
    StartConnection = 1
    FinishConnection = 2
    ConnectionStarted = 50
    ConnectionFailed = 51
    ConnectionFinished = 52
    StartSession = 100
    CancelSession = 101
    FinishSession = 102
    SessionStarted = 150
    SessionCanceled = 151
    SessionFinished = 152
    SessionFailed = 153
    UsageResponse = 154
    TaskRequest = 200
    TTSSentenceStart = 350
    TTSSentenceEnd = 351
    TTSResponse = 352
    TTSEnded = 359


@dataclass
class _TtsFrame:
    msg_type: int = _MsgType.Invalid
    flag: int = _MsgFlag.NoSeq
    serialization: int = 1  # JSON
    compression: int = 0
    event: int = _EventType.None_
    session_id: str = ""
    connect_id: str = ""
    sequence: int = 0
    error_code: int = 0
    payload: bytes = b""

    def marshal(self) -> bytes:
        buf = io.BytesIO()
        buf.write(
            bytes(
                [
                    (1 << 4) | 1,  # Version1 | HeaderSize4
                    ((self.msg_type & 0x0F) << 4) | (self.flag & 0x0F),
                    ((self.serialization & 0x0F) << 4) | (self.compression & 0x0F),
                    0,
                ]
            )
        )
        if self.flag == _MsgFlag.WithEvent:
            buf.write(struct.pack(">i", int(self.event)))
            if self.event not in (
                _EventType.StartConnection,
                _EventType.FinishConnection,
                _EventType.ConnectionStarted,
                _EventType.ConnectionFailed,
            ):
                sid_b = self.session_id.encode("utf-8")
                buf.write(struct.pack(">I", len(sid_b)))
                if sid_b:
                    buf.write(sid_b)
        if self.msg_type == _MsgType.Error:
            buf.write(struct.pack(">I", self.error_code))
        elif self.flag in (_MsgFlag.PositiveSeq, _MsgFlag.NegativeSeq):
            buf.write(struct.pack(">i", self.sequence))
        buf.write(struct.pack(">I", len(self.payload)))
        buf.write(self.payload)
        return buf.getvalue()

    @classmethod
    def unmarshal(cls, data: bytes) -> "_TtsFrame":
        if len(data) < 4:
            raise ValueError("TTS binary frame too short")
        buf = io.BytesIO(data)
        b0 = buf.read(1)[0]
        b1 = buf.read(1)[0]
        b2 = buf.read(1)[0]
        header_size = 4 * (b0 & 0x0F)
        if header_size > 3:
            buf.read(header_size - 3)
        frame = cls(
            msg_type=b1 >> 4,
            flag=b1 & 0x0F,
            serialization=b2 >> 4,
            compression=b2 & 0x0F,
        )
        if frame.msg_type == _MsgType.Error:
            raw_err = buf.read(4)
            if len(raw_err) == 4:
                frame.error_code = struct.unpack(">I", raw_err)[0]
        elif frame.flag in (_MsgFlag.PositiveSeq, _MsgFlag.NegativeSeq):
            raw_seq = buf.read(4)
            if len(raw_seq) == 4:
                frame.sequence = struct.unpack(">i", raw_seq)[0]

        if frame.flag == _MsgFlag.WithEvent:
            raw_ev = buf.read(4)
            if len(raw_ev) == 4:
                frame.event = struct.unpack(">i", raw_ev)[0]
            if frame.event not in (
                _EventType.StartConnection,
                _EventType.FinishConnection,
                _EventType.ConnectionStarted,
                _EventType.ConnectionFailed,
                _EventType.ConnectionFinished,
            ):
                raw_len = buf.read(4)
                if len(raw_len) == 4:
                    slen = struct.unpack(">I", raw_len)[0]
                    if slen > 0:
                        frame.session_id = buf.read(slen).decode("utf-8", errors="replace")
            if frame.event in (
                _EventType.ConnectionStarted,
                _EventType.ConnectionFailed,
                _EventType.ConnectionFinished,
            ):
                raw_len = buf.read(4)
                if len(raw_len) == 4:
                    clen = struct.unpack(">I", raw_len)[0]
                    if clen > 0:
                        frame.connect_id = buf.read(clen).decode("utf-8", errors="replace")

        raw_plen = buf.read(4)
        if len(raw_plen) == 4:
            plen = struct.unpack(">I", raw_plen)[0]
            if plen > 0:
                payload = buf.read(plen)
                if frame.compression == 1:
                    try:
                        payload = gzip.decompress(payload)
                    except Exception:
                        pass
                frame.payload = payload
        return frame


class DoubaoBidirectionalTts:
    """豆包双向 WebSocket 流式 TTS 2.0：
    - 后台常驻热连接，同一轮 AI 回复复用单个 Session，句子随到随发 `TaskRequest`；
    - 收到服务端 `AudioOnlyServer` PCM 块立即送入连续 `OutputStream` 播放（~260ms 首音延迟）；
    - `stop()` 立即置位取消事件并向服务端发送 `CancelSession`，<15ms 静音打断；
    - 若网络/服务异常，自动把本轮未播文本转交给本地/Edge 兜底管道，不中断对话。
    """

    def __init__(
        self,
        api_key: str,
        speaker: str,
        fallback_cb,
    ) -> None:
        self._api_key = api_key
        self._speaker = speaker or DEFAULT_DOUBAO_SPEAKER
        self._fallback_cb = fallback_cb
        self._lock = threading.Lock()
        self._gen = 0
        self._cancel = threading.Event()
        self._quit = threading.Event()
        # (gen, kind, text): kind in ("TEXT", "END", "CANCEL")
        self._cmd_q: queue.Queue[tuple[int, str, str]] = queue.Queue()
        # (gen, pcm_bytes | None): None 表示本轮音频流结束
        self._pcm_q: queue.Queue[tuple[int, bytes | None]] = queue.Queue(maxsize=96)
        self._pcm_thread = threading.Thread(target=self._pcm_play_loop, daemon=True)
        self._net_thread = threading.Thread(target=self._net_thread_main, daemon=True)
        self._pcm_thread.start()
        self._net_thread.start()

    def _current(self) -> tuple[int, threading.Event]:
        with self._lock:
            return self._gen, self._cancel

    def _drain_q(self, q: queue.Queue) -> None:
        while True:
            try:
                q.get_nowait()
            except queue.Empty:
                break

    def stop(self) -> None:
        with self._lock:
            self._gen += 1
            gen = self._gen
            self._cancel.set()
            self._cancel = threading.Event()
            self._drain_q(self._cmd_q)
            self._drain_q(self._pcm_q)
        self._cmd_q.put((gen, "CANCEL", ""))

    def enqueue_sentence(self, text: str) -> None:
        clean = text.strip()
        if not clean:
            return
        with self._lock:
            gen = self._gen
        self._cmd_q.put((gen, "TEXT", clean))

    def enqueue_end(self) -> None:
        with self._lock:
            gen = self._gen
        self._cmd_q.put((gen, "END", ""))

    def shutdown(self) -> None:
        self._quit.set()
        self.stop()

    def _pcm_play_loop(self) -> None:
        """持续将 24kHz PCM16LE 字节流分 20ms 小块写入 sounddevice，实现零缝播放与毫秒打断。"""
        slice_bytes = int(DOUBAO_TTS_SAMPLE_RATE * 0.02) * 2  # 20ms = 960 bytes
        while not self._quit.is_set():
            try:
                gen, first_chunk = self._pcm_q.get(timeout=0.1)
            except queue.Empty:
                continue

            cur_gen, cancel_ev = self._current()
            if gen != cur_gen or cancel_ev.is_set():
                continue
            if first_chunk is None:
                if gen == self._current()[0] and not cancel_ev.is_set():
                    emit("SPEAK_DONE")
                continue

            rem = b""
            finished_cleanly = False
            try:
                with sd.RawOutputStream(
                    samplerate=DOUBAO_TTS_SAMPLE_RATE,
                    channels=1,
                    dtype="int16",
                    blocksize=int(DOUBAO_TTS_SAMPLE_RATE * 0.02),
                ) as out:
                    pending: bytes | None = first_chunk
                    while not self._quit.is_set():
                        if gen != self._current()[0] or cancel_ev.is_set():
                            break
                        if pending is None:
                            finished_cleanly = True
                            break
                        data = rem + pending
                        usable = len(data) - (len(data) % 2)
                        rem = data[usable:]
                        pos = 0
                        while pos < usable:
                            if gen != self._current()[0] or cancel_ev.is_set():
                                break
                            part = data[pos : pos + slice_bytes]
                            out.write(part)
                            pos += len(part)
                        if gen != self._current()[0] or cancel_ev.is_set():
                            break
                        # 取下一块 PCM（允许等待网络流下一句到达）
                        while not self._quit.is_set():
                            if gen != self._current()[0] or cancel_ev.is_set():
                                break
                            try:
                                next_gen, next_chunk = self._pcm_q.get(timeout=0.04)
                                if next_gen != gen:
                                    continue
                                pending = next_chunk
                                break
                            except queue.Empty:
                                continue
            except Exception:
                pass

            if finished_cleanly and gen == self._current()[0] and not cancel_ev.is_set():
                emit("SPEAK_DONE")

    def _net_thread_main(self) -> None:
        loop = asyncio.new_event_loop()
        asyncio.set_event_loop(loop)
        try:
            loop.run_until_complete(self._net_loop())
        finally:
            loop.close()

    async def _connect_ws(self, session: "aiohttp.ClientSession"):
        headers = {
            "X-Api-Key": self._api_key,
            "X-Api-Resource-Id": DOUBAO_TTS_RESOURCE_ID,
            "X-Api-Connect-Id": str(uuid.uuid4()),
        }
        ws = await session.ws_connect(
            DOUBAO_TTS_URL,
            headers=headers,
            heartbeat=20.0,
            timeout=12.0,
        )
        start_conn = _TtsFrame(
            msg_type=_MsgType.FullClientRequest,
            flag=_MsgFlag.WithEvent,
            event=_EventType.StartConnection,
            payload=b"{}",
        )
        await ws.send_bytes(start_conn.marshal())
        msg = await asyncio.wait_for(ws.receive(), timeout=8.0)
        if msg.type != aiohttp.WSMsgType.BINARY:
            await ws.close()
            raise RuntimeError(f"Doubao TTS handshake failed: {msg.type}")
        resp = _TtsFrame.unmarshal(msg.data)
        if resp.event != _EventType.ConnectionStarted:
            await ws.close()
            raise RuntimeError(
                f"Doubao TTS StartConnection rejected: event={resp.event} err={resp.error_code} {resp.payload.decode('utf-8','ignore')}"
            )
        return ws

    async def _net_loop(self) -> None:
        if aiohttp is None:
            return
        async with aiohttp.ClientSession(trust_env=False) as http_sess:
            ws = None
            last_used = 0.0

            async def ensure_ws():
                nonlocal ws, last_used
                if ws is not None and not ws.closed and (time.monotonic() - last_used) < 45.0:
                    return ws
                if ws is not None:
                    try:
                        await ws.close()
                    except Exception:
                        pass
                    ws = None
                ws = await self._connect_ws(http_sess)
                last_used = time.monotonic()
                return ws

            # 预热连接，消除首轮朗读握手延迟
            try:
                await ensure_ws()
            except Exception:
                ws = None

            while not self._quit.is_set():
                try:
                    gen, kind, text = self._cmd_q.get_nowait()
                except queue.Empty:
                    await asyncio.sleep(0.015)
                    continue

                if kind == "CANCEL":
                    continue
                cur_gen, cancel_ev = self._current()
                if gen != cur_gen or cancel_ev.is_set():
                    continue
                if kind == "END":
                    self._pcm_q.put((gen, None))
                    continue

                # 开始一轮双向流式 TTS 会话（首个句子到达即 StartSession，后续句子持续 TaskRequest）
                turn_texts = [text]
                got_audio = False
                session_ok = False
                try:
                    conn = await ensure_ws()
                    sid = str(uuid.uuid4())
                    start_payload = {
                        "user": {"uid": "daozai"},
                        "namespace": "BidirectionalTTS",
                        "event": int(_EventType.StartSession),
                        "req_params": {
                            "speaker": self._speaker,
                            "audio_params": {
                                "format": "pcm",
                                "sample_rate": DOUBAO_TTS_SAMPLE_RATE,
                            },
                        },
                    }
                    await conn.send_bytes(
                        _TtsFrame(
                            msg_type=_MsgType.FullClientRequest,
                            flag=_MsgFlag.WithEvent,
                            event=_EventType.StartSession,
                            session_id=sid,
                            payload=json.dumps(start_payload, ensure_ascii=False).encode("utf-8"),
                        ).marshal()
                    )
                    started_msg = await asyncio.wait_for(conn.receive(), timeout=8.0)
                    if started_msg.type != aiohttp.WSMsgType.BINARY:
                        raise RuntimeError("Doubao TTS StartSession unexpected frame")
                    started = _TtsFrame.unmarshal(started_msg.data)
                    if started.event != _EventType.SessionStarted:
                        raise RuntimeError(
                            f"StartSession failed: {started.event} {started.payload.decode('utf-8','ignore')}"
                        )
                    last_used = time.monotonic()

                    async def send_task(sentence: str) -> None:
                        req = {
                            "user": {"uid": "daozai"},
                            "namespace": "BidirectionalTTS",
                            "event": int(_EventType.TaskRequest),
                            "req_params": {
                                "text": sentence,
                                "speaker": self._speaker,
                                "audio_params": {
                                    "format": "pcm",
                                    "sample_rate": DOUBAO_TTS_SAMPLE_RATE,
                                },
                            },
                        }
                        await conn.send_bytes(
                            _TtsFrame(
                                msg_type=_MsgType.FullClientRequest,
                                flag=_MsgFlag.WithEvent,
                                event=_EventType.TaskRequest,
                                session_id=sid,
                                payload=json.dumps(req, ensure_ascii=False).encode("utf-8"),
                            ).marshal()
                        )

                    await send_task(text)
                    finish_sent = False

                    async def feeder() -> None:
                        nonlocal finish_sent
                        while not self._quit.is_set():
                            if gen != self._current()[0] or cancel_ev.is_set():
                                try:
                                    await conn.send_bytes(
                                        _TtsFrame(
                                            msg_type=_MsgType.FullClientRequest,
                                            flag=_MsgFlag.WithEvent,
                                            event=_EventType.CancelSession,
                                            session_id=sid,
                                            payload=b"{}",
                                        ).marshal()
                                    )
                                except Exception:
                                    pass
                                return
                            try:
                                item_gen, item_kind, item_text = self._cmd_q.get_nowait()
                            except queue.Empty:
                                await asyncio.sleep(0.012)
                                continue
                            if item_kind == "CANCEL" or item_gen != gen:
                                if item_gen == self._current()[0] and item_kind != "CANCEL":
                                    self._cmd_q.put((item_gen, item_kind, item_text))
                                try:
                                    await conn.send_bytes(
                                        _TtsFrame(
                                            msg_type=_MsgType.FullClientRequest,
                                            flag=_MsgFlag.WithEvent,
                                            event=_EventType.CancelSession,
                                            session_id=sid,
                                            payload=b"{}",
                                        ).marshal()
                                    )
                                except Exception:
                                    pass
                                return
                            if item_kind == "TEXT":
                                turn_texts.append(item_text)
                                await send_task(item_text)
                            elif item_kind == "END":
                                finish_sent = True
                                await conn.send_bytes(
                                    _TtsFrame(
                                        msg_type=_MsgType.FullClientRequest,
                                        flag=_MsgFlag.WithEvent,
                                        event=_EventType.FinishSession,
                                        session_id=sid,
                                        payload=b"{}",
                                    ).marshal()
                                )
                                return

                    feed_task = asyncio.create_task(feeder())
                    try:
                        while not self._quit.is_set():
                            try:
                                ws_msg = await asyncio.wait_for(conn.receive(), timeout=0.2)
                            except asyncio.TimeoutError:
                                if gen != self._current()[0] or cancel_ev.is_set():
                                    break
                                continue

                            if ws_msg.type == aiohttp.WSMsgType.BINARY:
                                frame = _TtsFrame.unmarshal(ws_msg.data)
                                last_used = time.monotonic()
                                if frame.msg_type == _MsgType.AudioOnlyServer:
                                    if gen == self._current()[0] and not cancel_ev.is_set():
                                        got_audio = True
                                        # 非阻塞等待放入，同时监听取消
                                        while not self._quit.is_set():
                                            if gen != self._current()[0] or cancel_ev.is_set():
                                                break
                                            try:
                                                self._pcm_q.put_nowait((gen, frame.payload))
                                                break
                                            except queue.Full:
                                                await asyncio.sleep(0.015)
                                elif frame.event == _EventType.SessionFinished:
                                    session_ok = True
                                    break
                                elif frame.event == _EventType.SessionCanceled:
                                    session_ok = True
                                    break
                                elif frame.event in (
                                    _EventType.SessionFailed,
                                    _EventType.ConnectionFailed,
                                ) or frame.msg_type == _MsgType.Error:
                                    raise RuntimeError(
                                        f"Doubao TTS error: ev={frame.event} code={frame.error_code} {frame.payload.decode('utf-8','ignore')}"
                                    )
                            elif ws_msg.type in (
                                aiohttp.WSMsgType.CLOSED,
                                aiohttp.WSMsgType.CLOSE,
                                aiohttp.WSMsgType.ERROR,
                            ):
                                raise RuntimeError(f"Doubao TTS WS closed: {ws_msg.type}")
                    finally:
                        if not feed_task.done():
                            feed_task.cancel()
                            try:
                                await feed_task
                            except Exception:
                                pass

                    if session_ok and gen == self._current()[0] and not cancel_ev.is_set():
                        self._pcm_q.put((gen, None))
                except Exception as exc:
                    # 关闭异常连接，下次重连
                    if ws is not None:
                        try:
                            await ws.close()
                        except Exception:
                            pass
                        ws = None
                    if not got_audio and gen == self._current()[0] and not cancel_ev.is_set():
                        emit("STATUS:" + to_b64(f"豆包语音合成波动，临时回退本地播报"))
                        # 收集本轮已经入队的其余句子一并交给兜底 TTS
                        ended = False
                        while True:
                            try:
                                ig, ik, it = self._cmd_q.get_nowait()
                                if ig != gen:
                                    if ig == self._current()[0] and ik != "CANCEL":
                                        self._cmd_q.put((ig, ik, it))
                                    break
                                if ik == "TEXT":
                                    turn_texts.append(it)
                                elif ik == "END":
                                    ended = True
                                    break
                            except queue.Empty:
                                break
                        self._fallback_cb(turn_texts, ended)
                    elif got_audio and gen == self._current()[0] and not cancel_ev.is_set():
                        self._pcm_q.put((gen, None))
                    _ = exc

            if ws is not None and not ws.closed:
                try:
                    await ws.send_bytes(
                        _TtsFrame(
                            msg_type=_MsgType.FullClientRequest,
                            flag=_MsgFlag.WithEvent,
                            event=_EventType.FinishConnection,
                            payload=b"{}",
                        ).marshal()
                    )
                    await ws.close()
                except Exception:
                    pass


# ---------------------------------------------------------------------------
# 豆包流式语音识别 2.0（seed-asr-realtime-2.0，JSON Realtime WebSocket）
# ---------------------------------------------------------------------------


class DoubaoRealtimeAsr:
    """豆包流式语音识别 2.0 客户端：
    - VAD 模式：使用服务端 `server_vad`（750ms 静音断句）+ 实时增量字幕 `HYP` + 精准定稿 `TEXT`；
    - PTT 模式：使用 `turn_detection=null`，按住期间实时上行并展示字幕，松开发送 `session.close` 提交尾句；
    - 建连期自动缓冲前 1.5s 麦克风音频，不丢开头第一个字；
    - 连续建连失败时回调 `on_fallback()`，无缝切回本地 SenseVoiceSmall。
    """

    def __init__(self, api_key: str, on_text, on_fallback) -> None:
        self._api_key = api_key
        self._on_text = on_text
        self._on_fallback = on_fallback
        self._quit = threading.Event()
        self._lock = threading.Lock()
        self._active = False
        self._mode = "VAD"  # "VAD" | "PTT"
        self._session_seq = 0
        self._commit_seq = 0
        self._pcm_q: queue.Queue[tuple[int, bytes]] = queue.Queue(maxsize=120)
        self._fail_streak = 0
        self._thread = threading.Thread(target=self._run_loop, daemon=True)
        self._thread.start()

    def start_session(self, mode: str) -> None:
        with self._lock:
            self._session_seq += 1
            self._mode = mode
            self._active = True
            self._drain_pcm()

    def pause_session(self) -> None:
        with self._lock:
            self._session_seq += 1
            self._active = False
            self._drain_pcm()

    def commit_ptt(self) -> None:
        with self._lock:
            if self._active and self._mode == "PTT":
                self._commit_seq = self._session_seq
                self._active = False

    def push_audio(self, samples: np.ndarray) -> None:
        with self._lock:
            if not self._active:
                return
            seq = self._session_seq
        pcm = float32_to_pcm16le(samples)
        try:
            self._pcm_q.put_nowait((seq, pcm))
        except queue.Full:
            try:
                self._pcm_q.get_nowait()
                self._pcm_q.put_nowait((seq, pcm))
            except Exception:
                pass

    def shutdown(self) -> None:
        self._quit.set()
        self.pause_session()

    def _drain_pcm(self) -> None:
        while True:
            try:
                self._pcm_q.get_nowait()
            except queue.Empty:
                break

    def _run_loop(self) -> None:
        loop = asyncio.new_event_loop()
        asyncio.set_event_loop(loop)
        try:
            loop.run_until_complete(self._async_main())
        finally:
            loop.close()

    async def _async_main(self) -> None:
        if aiohttp is None:
            self._on_fallback("缺少 aiohttp 依赖")
            return
        async with aiohttp.ClientSession(trust_env=False) as http_sess:
            while not self._quit.is_set():
                with self._lock:
                    active = self._active
                    seq = self._session_seq
                    mode = self._mode
                if not active:
                    await asyncio.sleep(0.025)
                    continue

                try:
                    await self._run_one_session(http_sess, seq, mode)
                    self._fail_streak = 0
                except Exception as exc:
                    self._fail_streak += 1
                    if self._fail_streak >= 2:
                        self._on_fallback(str(exc))
                        return
                    await asyncio.sleep(0.35)

    async def _run_one_session(self, http_sess: "aiohttp.ClientSession", seq: int, mode: str) -> None:
        headers = {"X-Api-Key": self._api_key}
        async with http_sess.ws_connect(
            DOUBAO_ASR_URL,
            headers=headers,
            heartbeat=20.0,
            timeout=10.0,
        ) as ws:
            turn_det = (
                {"type": "server_vad", "silence_duration_ms": 750}
                if mode == "VAD"
                else None
            )
            create_req = {
                "event_id": "evt_" + uuid.uuid4().hex,
                "type": "session.create",
                "session": {
                    "id": str(uuid.uuid4()),
                    "type": "transcription",
                    "audio": {
                        "input": {
                            "format": {"type": "pcm", "rate": SAMPLE_RATE},
                            "transcription": {
                                "model": DOUBAO_ASR_MODEL,
                                "delay": "medium",
                            },
                            "turn_detection": turn_det,
                        }
                    },
                },
                "extension": {"request": {}},
            }
            await ws.send_str(json.dumps(create_req, ensure_ascii=False))

            created = asyncio.Event()
            done_ev = asyncio.Event()
            last_partial = ""
            emitted_final = False
            closing_sent = False

            async def receiver() -> None:
                nonlocal last_partial, emitted_final
                async for msg in ws:
                    if msg.type == aiohttp.WSMsgType.TEXT:
                        try:
                            ev = json.loads(msg.data)
                        except Exception:
                            continue
                        et = ev.get("type")
                        if et == "session.created":
                            created.set()
                        elif et == "input_audio_buffer.speech_started":
                            if self._is_same_or_committing(seq) and not last_partial:
                                emit("HYP:" + to_b64("正在聆听…"))
                        elif et == "conversation.item.input_audio_transcription.partial":
                            pt = clean_asr_text(ev.get("partial_transcript", ""))
                            if pt and self._is_same_or_committing(seq):
                                last_partial = pt
                                emit("HYP:" + to_b64(pt))
                        elif et == "conversation.item.input_audio_transcription.completed":
                            ft = clean_asr_text(ev.get("transcript", ""))
                            if not ft and last_partial:
                                ft = last_partial
                            if ft and self._is_same_or_committing(seq):
                                emitted_final = True
                                self._on_text(ft, mode)
                                done_ev.set()
                                return
                        elif et == "session.failed":
                            raise RuntimeError(f"session.failed: {ev}")
                        elif et == "session.closed":
                            done_ev.set()
                            return
                    elif msg.type in (
                        aiohttp.WSMsgType.CLOSED,
                        aiohttp.WSMsgType.CLOSE,
                        aiohttp.WSMsgType.ERROR,
                    ):
                        done_ev.set()
                        return

            recv_task = asyncio.create_task(receiver())
            try:
                await asyncio.wait_for(created.wait(), timeout=8.0)
                pcm_buf = bytearray()
                chunk_target = SAMPLE_RATE * 2 // 10  # 100ms = 3200 bytes
                last_send = time.monotonic()

                while not self._quit.is_set() and not done_ev.is_set():
                    with self._lock:
                        same_active = self._active and self._session_seq == seq
                        ptt_commit = (mode == "PTT" and self._commit_seq == seq and not self._active)
                        aborted = (self._session_seq != seq) and not ptt_commit

                    if aborted:
                        break

                    # 读取音频队列
                    drained_any = False
                    while True:
                        try:
                            item_seq, pcm_bytes = self._pcm_q.get_nowait()
                        except queue.Empty:
                            break
                        if item_seq == seq:
                            pcm_buf.extend(pcm_bytes)
                            drained_any = True

                    now = time.monotonic()
                    if len(pcm_buf) >= chunk_target or (pcm_buf and (now - last_send) >= 0.10):
                        to_send = bytes(pcm_buf)
                        pcm_buf.clear()
                        last_send = now
                        await ws.send_str(
                            json.dumps(
                                {
                                    "event_id": "evt_" + uuid.uuid4().hex,
                                    "type": "input_audio_buffer.append",
                                    "audio": base64.b64encode(to_send).decode("ascii"),
                                }
                            )
                        )

                    if ptt_commit and not closing_sent:
                        if pcm_buf:
                            to_send = bytes(pcm_buf)
                            pcm_buf.clear()
                            await ws.send_str(
                                json.dumps(
                                    {
                                        "event_id": "evt_" + uuid.uuid4().hex,
                                        "type": "input_audio_buffer.append",
                                        "audio": base64.b64encode(to_send).decode("ascii"),
                                    }
                                )
                            )
                        closing_sent = True
                        emit("HYP:" + to_b64("正在精准识别…"))
                        await ws.send_str(
                            json.dumps(
                                {
                                    "event_id": "evt_" + uuid.uuid4().hex,
                                    "type": "session.close",
                                }
                            )
                        )
                        try:
                            await asyncio.wait_for(recv_task, timeout=6.0)
                        except asyncio.TimeoutError:
                            pass
                        if not emitted_final:
                            if last_partial:
                                self._on_text(last_partial, mode)
                            else:
                                emit("HYP:" + to_b64("未听清，请重试"))
                        break

                    if not same_active and not ptt_commit:
                        break

                    if not drained_any:
                        await asyncio.sleep(0.015)

                if not closing_sent and not ws.closed:
                    try:
                        await ws.send_str(
                            json.dumps(
                                {
                                    "event_id": "evt_" + uuid.uuid4().hex,
                                    "type": "session.close",
                                }
                            )
                        )
                    except Exception:
                        pass
            finally:
                if not recv_task.done():
                    recv_task.cancel()
                    try:
                        await recv_task
                    except Exception:
                        pass

    def _is_same_or_committing(self, seq: int) -> bool:
        with self._lock:
            return (self._active and self._session_seq == seq) or (self._commit_seq == seq)


# ---------------------------------------------------------------------------
# 本地/离线 TTS 与兜底管道（Sherpa-ONNX -> Edge-TTS -> 常驻 SAPI）
# ---------------------------------------------------------------------------


class LocalSherpaTts:
    """自动检测并加载本地离线 sherpa-onnx VITS/Matcha/Kokoro 中文 TTS 模型（零网络依赖）。"""

    def __init__(self, model_dir: Path) -> None:
        self.tts = None
        self.name = ""
        tts_dir = model_dir / "tts"
        if sherpa_onnx is None or not tts_dir.is_dir() or not hasattr(sherpa_onnx, "OfflineTts"):
            return
        try:
            onnx_files = sorted(tts_dir.glob("*.onnx"))
            tokens = tts_dir / "tokens.txt"
            if not onnx_files or not tokens.is_file():
                return
            model_file = onnx_files[0]
            lexicon = tts_dir / "lexicon.txt"
            data_dir = tts_dir / "espeak-ng-data"
            dict_dir = tts_dir / "dict"
            vits_cfg = sherpa_onnx.OfflineTtsVitsModelConfig(
                model=str(model_file),
                lexicon=str(lexicon) if lexicon.is_file() else "",
                tokens=str(tokens),
                data_dir=str(data_dir) if data_dir.is_dir() else "",
                dict_dir=str(dict_dir) if dict_dir.is_dir() else "",
            )
            model_cfg = sherpa_onnx.OfflineTtsModelConfig(
                vits=vits_cfg,
                num_threads=min(4, max(2, os.cpu_count() or 2)),
                provider="cpu",
                debug=False,
            )
            tts_cfg = sherpa_onnx.OfflineTtsConfig(model=model_cfg)
            if tts_cfg.validate():
                self.tts = sherpa_onnx.OfflineTts(tts_cfg)
                self.name = model_file.stem
        except Exception:
            self.tts = None

    def available(self) -> bool:
        return self.tts is not None

    def synthesize(self, text: str) -> tuple[np.ndarray, int] | None:
        if self.tts is None:
            return None
        try:
            audio = self.tts.generate(text, sid=0, speed=1.08)
            samples = np.asarray(audio.samples, dtype=np.float32)
            if samples.size == 0:
                return None
            return samples, int(audio.sample_rate)
        except Exception:
            return None


def play_pcm_interruptible(samples: np.ndarray, sample_rate: int, cancel_ev: threading.Event) -> bool:
    if cancel_ev.is_set() or samples.size == 0:
        return False
    block = max(512, int(sample_rate * 0.03))
    pos = 0
    total = samples.size
    try:
        with sd.OutputStream(samplerate=sample_rate, channels=1, dtype="float32", blocksize=block) as out:
            while pos < total:
                if cancel_ev.is_set():
                    return False
                chunk = samples[pos : pos + block]
                out.write(chunk.reshape(-1, 1))
                pos += chunk.size
        return not cancel_ev.is_set()
    except Exception:
        return False


class MciPlayer:
    """使用 Windows 内置 winmm.dll (MCI) 播放 MP3（线程亲和 + 毫秒级打断）。"""

    def __init__(self) -> None:
        self._winmm = ctypes.windll.winmm if sys.platform == "win32" else None
        self._seq = 0
        self._seq_lock = threading.Lock()

    def _mci(self, cmd: str) -> tuple[int, str]:
        if self._winmm is None:
            return 1, ""
        buf = ctypes.create_unicode_buffer(256)
        err = self._winmm.mciSendStringW(cmd, buf, len(buf) - 1, 0)
        return err, buf.value

    def _play_linux(self, path: str, cancel_ev: threading.Event) -> bool:
        import shutil
        if cancel_ev.is_set():
            return False
        # 优先 ffmpeg 解码到 PCM 后通过 sounddevice 毫秒级可打断播放
        ffmpeg = shutil.which("ffmpeg")
        if ffmpeg:
            try:
                proc = subprocess.Popen(
                    [ffmpeg, "-v", "error", "-i", path, "-f", "s16le", "-ac", "1", "-ar", "24000", "pipe:1"],
                    stdin=subprocess.DEVNULL,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.DEVNULL,
                )
                raw, _ = proc.communicate(timeout=10)
                if proc.returncode == 0 and raw and not cancel_ev.is_set():
                    samples = np.frombuffer(raw, dtype="<i2").astype(np.float32) / 32768.0
                    return play_pcm_interruptible(samples, 24000, cancel_ev)
            except Exception:
                pass
        for cmd in (
            ["ffplay", "-nodisp", "-autoexit", "-loglevel", "quiet", path],
            ["mpg123", "-q", path],
            ["gst-play-1.0", "--quiet", path],
        ):
            if not shutil.which(cmd[0]):
                continue
            try:
                proc = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                while proc.poll() is None:
                    if cancel_ev.wait(0.02):
                        try:
                            proc.terminate()
                            proc.wait(timeout=0.3)
                        except Exception:
                            try:
                                proc.kill()
                            except Exception:
                                pass
                        return False
                return proc.returncode == 0 and not cancel_ev.is_set()
            except Exception:
                continue
        return False

    def play_file(self, path: str, cancel_ev: threading.Event) -> bool:
        if sys.platform != "win32":
            return self._play_linux(path, cancel_ev)
        with self._seq_lock:
            self._seq += 1
            alias = f"daozai_tts_{os.getpid()}_{self._seq}"

        if cancel_ev.is_set():
            return False

        err, _ = self._mci(f'open "{path}" type mpegvideo alias {alias}')
        if err != 0:
            return False

        try:
            if cancel_ev.is_set():
                return False
            err, _ = self._mci(f"play {alias}")
            if err != 0:
                return False

            while not cancel_ev.wait(0.02):
                err, mode = self._mci(f"status {alias} mode")
                if err != 0 or mode.strip().lower() != "playing":
                    return not cancel_ev.is_set()
            return False
        finally:
            self._mci(f"stop {alias}")
            self._mci(f"close {alias}")


class LinuxOfflineSpeaker:
    """Ubuntu / Linux 离线语音兜底（依次尝试 espeak-ng、spd-say，支持毫秒级打断）。"""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._proc: subprocess.Popen | None = None

    def stop_current(self) -> None:
        with self._lock:
            if self._proc is not None and self._proc.poll() is None:
                try:
                    self._proc.terminate()
                except Exception:
                    pass
                try:
                    self._proc.kill()
                except Exception:
                    pass
            self._proc = None

    def speak(self, text: str, cancel_ev: threading.Event) -> bool:
        import shutil
        if cancel_ev.is_set() or not text.strip():
            return False
        cmds = []
        if shutil.which("espeak-ng"):
            cmds.append(["espeak-ng", "-v", "cmn", "-s", "175", text])
        if shutil.which("spd-say"):
            cmds.append(["spd-say", "-w", "-l", "zh", text])
        for cmd in cmds:
            try:
                proc = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            except Exception:
                continue
            with self._lock:
                self._proc = proc
            while proc.poll() is None:
                if cancel_ev.wait(0.03):
                    self.stop_current()
                    return False
            with self._lock:
                if self._proc is proc:
                    self._proc = None
            return not cancel_ev.is_set()
        return False

    def shutdown(self) -> None:
        self.stop_current()


class PersistentSapiSpeaker:
    """常驻单进程 Windows SAPI 离线兜底（避免每句重启 PowerShell 造成卡顿）。"""

    _PS_SCRIPT = (
        "$ErrorActionPreference='SilentlyContinue';"
        "$ProgressPreference='SilentlyContinue';"
        "[Console]::InputEncoding=[System.Text.UTF8Encoding]::new($false);"
        "[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false);"
        "Add-Type -AssemblyName System.Speech;"
        "$s=New-Object System.Speech.Synthesis.SpeechSynthesizer;"
        "$v=$s.GetInstalledVoices()|Where-Object{$_.Enabled -and $_.VoiceInfo.Culture.Name -like 'zh*'}|Select-Object -First 1;"
        "if($v){$s.SelectVoice($v.VoiceInfo.Name)};"
        "$s.Rate=1;"
        "$s.add_SpeakCompleted({param($snd,$e) [Console]::WriteLine('DONE'); [Console]::Out.Flush()});"
        "[Console]::WriteLine('OK'); [Console]::Out.Flush();"
        "while(($line=[Console]::ReadLine()) -ne $null){"
        "  $line=$line.Trim();"
        "  if($line -eq 'QUIT'){break}"
        "  elseif($line -eq 'STOP'){$s.SpeakAsyncCancelAll()}"
        "  elseif($line.StartsWith('SAY:')){"
        "    $s.SpeakAsyncCancelAll();"
        "    $t=[System.Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($line.Substring(4)));"
        "    $null=$s.SpeakAsync($t)"
        "  }"
        "};"
        "$s.SpeakAsyncCancelAll(); $s.Dispose()"
    )

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._proc: subprocess.Popen | None = None
        self._done_ev = threading.Event()
        self._ready = False

    def _ensure_started(self) -> bool:
        with self._lock:
            if self._proc is not None and self._proc.poll() is None and self._ready:
                return True
            self._close_locked()
            try:
                proc = subprocess.Popen(
                    ["powershell.exe", "-NoProfile", "-NonInteractive", "-STA", "-Command", self._PS_SCRIPT],
                    stdin=subprocess.PIPE,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.DEVNULL,
                    text=True,
                    encoding="utf-8",
                    creationflags=0x08000000,
                )
            except Exception:
                return False
            self._proc = proc
            ready_ev = threading.Event()

            def _reader() -> None:
                assert proc.stdout is not None
                for raw in proc.stdout:
                    s = raw.strip()
                    if s == "OK":
                        ready_ev.set()
                    elif s == "DONE":
                        self._done_ev.set()
                ready_ev.set()
                self._done_ev.set()

            threading.Thread(target=_reader, daemon=True).start()
            ready_ev.wait(timeout=4.0)
            self._ready = proc.poll() is None
            return self._ready

    def _close_locked(self) -> None:
        if self._proc is not None:
            try:
                if self._proc.stdin:
                    self._proc.stdin.write("QUIT\n")
                    self._proc.stdin.flush()
            except Exception:
                pass
            try:
                self._proc.kill()
            except Exception:
                pass
            self._proc = None
        self._ready = False

    def stop_current(self) -> None:
        with self._lock:
            if self._proc is not None and self._proc.poll() is None and self._proc.stdin:
                try:
                    self._proc.stdin.write("STOP\n")
                    self._proc.stdin.flush()
                except Exception:
                    pass
        self._done_ev.set()

    def speak(self, text: str, cancel_ev: threading.Event) -> bool:
        if cancel_ev.is_set() or not self._ensure_started():
            return False
        self._done_ev.clear()
        with self._lock:
            if self._proc is None or self._proc.stdin is None or self._proc.poll() is not None:
                return False
            try:
                self._proc.stdin.write("SAY:" + to_b64(text) + "\n")
                self._proc.stdin.flush()
            except Exception:
                self._close_locked()
                return False
        while not self._done_ev.wait(timeout=0.03):
            if cancel_ev.is_set():
                self.stop_current()
                return False
            with self._lock:
                if self._proc is None or self._proc.poll() is not None:
                    return False
        return not cancel_ev.is_set()

    def shutdown(self) -> None:
        with self._lock:
            self._close_locked()


class StreamingTtsPipeline:
    """统一流式 TTS 门面：
    - 优先路由至豆包双向 WebSocket TTS 2.0（若已配置且启用）；
    - 否则或异常时走双线程本地/Edge/SAPI 兜底管道。
    """

    def __init__(self, model_dir: Path, doubao_api_key: str, doubao_speaker: str) -> None:
        self._local_tts = LocalSherpaTts(model_dir)
        self._player = MciPlayer()
        self._sapi = PersistentSapiSpeaker() if sys.platform == "win32" else LinuxOfflineSpeaker()
        self._lock = threading.Lock()
        self._gen = 0
        self._cancel = threading.Event()
        self._quit = threading.Event()
        self._text_q: queue.Queue[tuple[int, str, str]] = queue.Queue()
        self._play_q: queue.Queue[tuple[int, str, object]] = queue.Queue(maxsize=4)
        self._synth_thread = threading.Thread(target=self._synth_loop, daemon=True)
        self._play_thread = threading.Thread(target=self._play_loop, daemon=True)
        self._synth_thread.start()
        self._play_thread.start()

        self._doubao: DoubaoBidirectionalTts | None = None
        if doubao_api_key and aiohttp is not None:
            self._doubao = DoubaoBidirectionalTts(
                api_key=doubao_api_key,
                speaker=doubao_speaker,
                fallback_cb=self._fallback_from_doubao,
            )

    @property
    def engine_label(self) -> str:
        if self._doubao is not None:
            return "豆包 TTS 2.0"
        if self._local_tts.available():
            return f"本地离线 TTS ({self._local_tts.name})"
        if edge_tts is not None:
            return "流式 Edge-TTS"
        return "Windows SAPI" if sys.platform == "win32" else "Linux 离线语音"

    def _fallback_from_doubao(self, sentences: list[str], ended: bool) -> None:
        for s in sentences:
            self._enqueue_local_sentence(s)
        if ended:
            self._enqueue_local_end()

    def _drain_queues(self) -> None:
        for q in (self._text_q, self._play_q):
            while True:
                try:
                    item = q.get_nowait()
                    if isinstance(item, tuple) and len(item) == 3 and item[1] == "MP3":
                        try:
                            os.remove(str(item[2]))
                        except Exception:
                            pass
                except queue.Empty:
                    break

    def stop(self) -> None:
        if self._doubao is not None:
            self._doubao.stop()
        with self._lock:
            self._gen += 1
            self._cancel.set()
            self._cancel = threading.Event()
            self._drain_queues()
        self._sapi.stop_current()

    def enqueue_sentence(self, text: str) -> None:
        clean = text.strip()
        if not clean:
            return
        if self._doubao is not None:
            self._doubao.enqueue_sentence(clean)
        else:
            self._enqueue_local_sentence(clean)

    def enqueue_end(self) -> None:
        if self._doubao is not None:
            self._doubao.enqueue_end()
        else:
            self._enqueue_local_end()

    def _enqueue_local_sentence(self, clean: str) -> None:
        with self._lock:
            gen = self._gen
        self._text_q.put((gen, "TEXT", clean))

    def _enqueue_local_end(self) -> None:
        with self._lock:
            gen = self._gen
        self._text_q.put((gen, "END", ""))

    def speak_single(self, text: str) -> None:
        self.stop()
        self.enqueue_sentence(text)
        self.enqueue_end()

    def shutdown(self) -> None:
        self._quit.set()
        if self._doubao is not None:
            self._doubao.shutdown()
        self.stop()
        self._sapi.shutdown()

    def _current_state(self) -> tuple[int, threading.Event]:
        with self._lock:
            return self._gen, self._cancel

    def _synth_edge(self, text: str, out_path: str, cancel_ev: threading.Event) -> bool:
        if edge_tts is None or cancel_ev.is_set():
            return False
        proxy = detect_windows_http_proxy()

        async def _do() -> None:
            kwargs = {"rate": "+8%"}
            if proxy:
                kwargs["proxy"] = proxy
            try:
                comm = edge_tts.Communicate(text, EDGE_VOICE, **kwargs)
            except TypeError:
                comm = edge_tts.Communicate(text, EDGE_VOICE, rate="+8%")
            await comm.save(out_path)

        for timeout_s in (4.5, 5.5):
            if cancel_ev.is_set():
                return False
            try:
                loop = asyncio.new_event_loop()
                try:
                    loop.run_until_complete(asyncio.wait_for(_do(), timeout=timeout_s))
                finally:
                    loop.close()
                if not cancel_ev.is_set() and os.path.isfile(out_path) and os.path.getsize(out_path) > 256:
                    return True
            except Exception:
                continue
        return False

    def _synth_loop(self) -> None:
        while not self._quit.is_set():
            try:
                gen, kind, text = self._text_q.get(timeout=0.1)
            except queue.Empty:
                continue

            cur_gen, cancel_ev = self._current_state()
            if gen != cur_gen or cancel_ev.is_set():
                continue

            if kind == "END":
                self._put_play_item((gen, "END", None), gen, cancel_ev)
                continue

            if self._local_tts.available():
                res = self._local_tts.synthesize(text)
                if res is not None:
                    self._put_play_item((gen, "PCM", res), gen, cancel_ev)
                    continue

            if edge_tts is not None and not cancel_ev.is_set():
                fd, tmp_path = tempfile.mkstemp(prefix="daozai_tts_", suffix=".mp3")
                os.close(fd)
                if self._synth_edge(text, tmp_path, cancel_ev):
                    if not self._put_play_item((gen, "MP3", tmp_path), gen, cancel_ev):
                        try:
                            os.remove(tmp_path)
                        except Exception:
                            pass
                    continue
                try:
                    os.remove(tmp_path)
                except Exception:
                    pass

            self._put_play_item((gen, "SAPI", text), gen, cancel_ev)

    def _put_play_item(self, item: tuple[int, str, object], gen: int, cancel_ev: threading.Event) -> bool:
        while not self._quit.is_set():
            cur_gen, _ = self._current_state()
            if gen != cur_gen or cancel_ev.is_set():
                return False
            try:
                self._play_q.put(item, timeout=0.05)
                return True
            except queue.Full:
                continue
        return False

    def _play_loop(self) -> None:
        while not self._quit.is_set():
            try:
                gen, kind, payload = self._play_q.get(timeout=0.1)
            except queue.Empty:
                continue

            cur_gen, cancel_ev = self._current_state()
            if gen != cur_gen or cancel_ev.is_set():
                if kind == "MP3":
                    try:
                        os.remove(str(payload))
                    except Exception:
                        pass
                continue

            if kind == "END":
                if gen == self._current_state()[0] and not cancel_ev.is_set():
                    emit("SPEAK_DONE")
                continue

            if kind == "PCM":
                samples, sr = payload  # type: ignore[misc]
                play_pcm_interruptible(samples, sr, cancel_ev)
            elif kind == "MP3":
                path = str(payload)
                try:
                    self._player.play_file(path, cancel_ev)
                finally:
                    try:
                        os.remove(path)
                    except Exception:
                        pass
            elif kind == "SAPI":
                self._sapi.speak(str(payload), cancel_ev)


# ---------------------------------------------------------------------------
# 主语音通话桥（豆包流式 2.0 优先 + 本地 SenseVoice 按需懒加载回退）
# ---------------------------------------------------------------------------


class VoiceBridge:
    def __init__(self, model_dir: Path) -> None:
        self.model_dir = model_dir
        self.audio_q: queue.Queue[np.ndarray] = queue.Queue(maxsize=240)
        self.listening = False
        self.mode = "VAD"  # "VAD" | "PTT"
        self.ptt_active = False
        self.ptt_chunks: list[np.ndarray] = []
        self.ptt_samples_count = 0
        self.quit_ev = threading.Event()
        self.resume_guard_until = 0.0
        self.state_lock = threading.Lock()
        self._last_lvl_ts = 0.0
        self._last_audio_ts = time.monotonic()
        self._stream_error_ev = threading.Event()
        self._was_speaking = False
        self._interim_chunks: list[np.ndarray] = []
        self._interim_samples = 0
        self._last_interim_ts = 0.0
        self._ambient_rms = 0.008

        # 读取宿主注入的豆包 2.0 配置
        engine_pref = os.environ.get("DAOZAI_VOICE_ENGINE", "").strip().lower()
        doubao_key = os.environ.get("DAOZAI_DOUBAO_API_KEY", "").strip()
        doubao_speaker = os.environ.get("DAOZAI_DOUBAO_SPEAKER", DEFAULT_DOUBAO_SPEAKER).strip() or DEFAULT_DOUBAO_SPEAKER

        use_doubao = bool(doubao_key and aiohttp is not None and engine_pref != "local")
        self.use_doubao_asr = use_doubao
        self.speaker = StreamingTtsPipeline(
            model_dir=model_dir,
            doubao_api_key=doubao_key if use_doubao else "",
            doubao_speaker=doubao_speaker,
        )

        self.doubao_asr: DoubaoRealtimeAsr | None = None
        self.recognizer = None
        self.vad = None
        self._local_lock = threading.Lock()

        if use_doubao:
            self.doubao_asr = DoubaoRealtimeAsr(
                api_key=doubao_key,
                on_text=self._on_doubao_text,
                on_fallback=self._fallback_to_local_asr,
            )
        else:
            self._ensure_local_asr_loaded()

    def _ensure_local_asr_loaded(self) -> bool:
        with self._local_lock:
            if self.recognizer is not None and self.vad is not None:
                return True
            if sherpa_onnx is None:
                return False
            sv_dir = self.model_dir / "sense-voice"
            sv_model = sv_dir / "model.int8.onnx"
            if not sv_model.is_file():
                sv_model = sv_dir / "model.onnx"
            sv_tokens = sv_dir / "tokens.txt"
            vad_model = self.model_dir / "silero_vad.onnx"
            if not sv_model.is_file() or not sv_tokens.is_file() or not vad_model.is_file():
                return False

            self.recognizer = sherpa_onnx.OfflineRecognizer.from_sense_voice(
                model=str(sv_model),
                tokens=str(sv_tokens),
                language="zh",
                use_itn=True,
                num_threads=min(4, max(2, os.cpu_count() or 2)),
                provider="cpu",
                debug=False,
            )
            vad_cfg = sherpa_onnx.VadModelConfig()
            vad_cfg.silero_vad.model = str(vad_model)
            vad_cfg.silero_vad.threshold = 0.42
            vad_cfg.silero_vad.min_silence_duration = 0.85
            vad_cfg.silero_vad.min_speech_duration = 0.20
            vad_cfg.silero_vad.max_speech_duration = 25.0
            vad_cfg.silero_vad.window_size = WINDOW_SIZE
            vad_cfg.sample_rate = SAMPLE_RATE
            vad_cfg.num_threads = 1
            vad_cfg.provider = "cpu"
            self.vad = sherpa_onnx.VoiceActivityDetector(vad_cfg, buffer_size_in_seconds=30.0)
            return True

    def _on_doubao_text(self, text: str, mode: str) -> None:
        with self.state_lock:
            if mode == "VAD" and not self.listening:
                return
            self.listening = False
            self.ptt_active = False
            self._clear_buffers()
        if self.doubao_asr is not None:
            self.doubao_asr.pause_session()
        emit("TEXT:" + to_b64(text))

    def _fallback_to_local_asr(self, reason: str) -> None:
        if not self.use_doubao_asr:
            return
        self.use_doubao_asr = False
        emit("STATUS:" + to_b64("豆包识别连接异常，正在切换本地 SenseVoice…"))
        if self._ensure_local_asr_loaded():
            emit("STATUS:" + to_b64(f"SenseVoice · {self.speaker.engine_label}"))
        else:
            emit("ERR_B64:" + to_b64(f"豆包识别失败且本地模型不可用：{reason}"))

    def _clear_buffers(self) -> None:
        while True:
            try:
                self.audio_q.get_nowait()
            except queue.Empty:
                break
        if self.vad is not None:
            self.vad.reset()
        self._was_speaking = False
        self._interim_chunks.clear()
        self._interim_samples = 0
        self.ptt_chunks.clear()
        self.ptt_samples_count = 0

    def _decode_samples(self, samples: np.ndarray) -> str:
        if self.recognizer is None or samples.size < int(SAMPLE_RATE * 0.18):
            return ""
        stream = self.recognizer.create_stream()
        stream.accept_waveform(SAMPLE_RATE, samples)
        self.recognizer.decode_stream(stream)
        return clean_asr_text(stream.result.text)

    def _audio_cb(self, indata: np.ndarray, frames: int, time_info, status) -> None:
        self._last_audio_ts = time.monotonic()
        if self.quit_ev.is_set():
            return
        active = self.ptt_active if self.mode == "PTT" else self.listening
        if not active:
            return
        if time.monotonic() < self.resume_guard_until:
            return
        chunk = np.ascontiguousarray(indata[:, 0], dtype=np.float32)
        rms = float(np.sqrt(np.mean(chunk * chunk)))
        now = time.monotonic()
        if now - self._last_lvl_ts >= 0.055:
            self._last_lvl_ts = now
            lvl = int(min(100.0, (rms ** 0.55) * 185.0))
            emit(f"LVL:{lvl}")

        if self.use_doubao_asr and self.doubao_asr is not None:
            self.doubao_asr.push_audio(chunk)
            return

        try:
            self.audio_q.put_nowait(chunk)
        except queue.Full:
            try:
                self.audio_q.get_nowait()
                self.audio_q.put_nowait(chunk)
            except Exception:
                pass

    def _append_interim(self, chunk: np.ndarray) -> None:
        self._interim_chunks.append(chunk)
        self._interim_samples += chunk.size
        max_samples = int(SAMPLE_RATE * MAX_INTERIM_SECONDS)
        while self._interim_samples > max_samples and len(self._interim_chunks) > 1:
            removed = self._interim_chunks.pop(0)
            self._interim_samples -= removed.size

    def _worker_loop(self) -> None:
        buf = np.zeros(0, dtype=np.float32)
        while not self.quit_ev.is_set():
            try:
                chunk = self.audio_q.get(timeout=0.06)
            except queue.Empty:
                continue

            if self.use_doubao_asr:
                continue
            if self.vad is None or self.recognizer is None:
                continue

            with self.state_lock:
                if self.mode == "PTT":
                    if not self.ptt_active:
                        buf = np.zeros(0, dtype=np.float32)
                        continue
                    max_ptt = int(SAMPLE_RATE * MAX_PTT_SECONDS)
                    if self.ptt_samples_count < max_ptt:
                        self.ptt_chunks.append(chunk)
                        self.ptt_samples_count += chunk.size
                        self._append_interim(chunk)
                    now = time.monotonic()
                    if (
                        self._interim_samples >= int(SAMPLE_RATE * 0.45)
                        and now - self._last_interim_ts >= INTERIM_DECODE_INTERVAL
                    ):
                        self._last_interim_ts = now
                        snap = np.concatenate(self._interim_chunks)
                        txt = self._decode_samples(snap)
                        if txt:
                            emit("HYP:" + to_b64(txt))
                    continue

                if not self.listening:
                    buf = np.zeros(0, dtype=np.float32)
                    continue

                rms = float(np.sqrt(np.mean(chunk * chunk)))
                if not self._was_speaking:
                    self._ambient_rms = self._ambient_rms * 0.96 + min(rms, 0.05) * 0.04

                buf = np.concatenate((buf, chunk)) if buf.size else chunk
                while buf.size >= WINDOW_SIZE:
                    frame = buf[:WINDOW_SIZE]
                    buf = buf[WINDOW_SIZE:]
                    self.vad.accept_waveform(frame)

                speaking_now = self.vad.is_speech_detected()
                if speaking_now:
                    if not self._was_speaking:
                        self._was_speaking = True
                        self._interim_chunks.clear()
                        self._interim_samples = 0
                        self._last_interim_ts = time.monotonic()
                        emit("HYP:" + to_b64("正在聆听…"))
                    self._append_interim(chunk)
                    now = time.monotonic()
                    if (
                        self._interim_samples >= int(SAMPLE_RATE * 0.55)
                        and now - self._last_interim_ts >= INTERIM_DECODE_INTERVAL
                    ):
                        self._last_interim_ts = now
                        snap = np.concatenate(self._interim_chunks)
                        preview = self._decode_samples(snap)
                        if preview:
                            emit("HYP:" + to_b64(preview))

                while not self.vad.empty():
                    samples = np.array(self.vad.front.samples, dtype=np.float32, copy=True)
                    self.vad.pop()
                    self._was_speaking = False
                    self._interim_chunks.clear()
                    self._interim_samples = 0
                    if samples.size < int(SAMPLE_RATE * 0.20):
                        continue
                    seg_rms = float(np.sqrt(np.mean(samples * samples)))
                    if seg_rms < max(0.004, self._ambient_rms * 1.15):
                        continue
                    emit("HYP:" + to_b64("正在精准识别…"))
                    text = self._decode_samples(samples)
                    if text and self.listening:
                        self.listening = False
                        self._clear_buffers()
                        buf = np.zeros(0, dtype=np.float32)
                        emit("TEXT:" + to_b64(text))
                        break

    def _finish_ptt(self) -> None:
        if self.use_doubao_asr and self.doubao_asr is not None:
            with self.state_lock:
                self.ptt_active = False
            self.doubao_asr.commit_ptt()
            return
        with self.state_lock:
            self.ptt_active = False
            chunks = self.ptt_chunks[:]
            self._clear_buffers()
        if not chunks:
            emit("HYP:" + to_b64(""))
            return
        samples = np.concatenate(chunks)
        emit("HYP:" + to_b64("正在精准识别…"))
        text = self._decode_samples(samples)
        if text:
            emit("TEXT:" + to_b64(text))
        else:
            emit("HYP:" + to_b64("未听清，请重试"))

    def _ready_label(self) -> str:
        asr_lbl = "豆包 ASR 2.0" if self.use_doubao_asr else "SenseVoice"
        return f"{asr_lbl} · {self.speaker.engine_label}"

    def _mic_watchdog_loop(self) -> None:
        """麦克风热插拔与蓝牙切换自动重连监控线程。"""
        stream: sd.InputStream | None = None
        first_ready = False
        backoff = 0.5

        def _close_stream() -> None:
            nonlocal stream
            if stream is not None:
                try:
                    stream.stop()
                except Exception:
                    pass
                try:
                    stream.close()
                except Exception:
                    pass
                stream = None

        while not self.quit_ev.is_set():
            if stream is None:
                try:
                    stream = sd.InputStream(
                        samplerate=SAMPLE_RATE,
                        channels=1,
                        dtype="float32",
                        blocksize=WINDOW_SIZE,
                        callback=self._audio_cb,
                    )
                    stream.start()
                    self._last_audio_ts = time.monotonic()
                    self._stream_error_ev.clear()
                    backoff = 0.5
                    emit(f"READY:{self._ready_label()}")
                    first_ready = True
                except Exception as exc:
                    _close_stream()
                    if not first_ready:
                        emit("STATUS:" + to_b64(f"等待麦克风就绪：{exc}"))
                    else:
                        emit("STATUS:" + to_b64("麦克风设备已切换，正在自动重连…"))
                    try:
                        sd._terminate()
                        sd._initialize()
                    except Exception:
                        pass
                    self.quit_ev.wait(timeout=backoff)
                    backoff = min(3.0, backoff * 1.6)
                    continue

            self.quit_ev.wait(timeout=0.5)
            if self.quit_ev.is_set():
                break
            stale = (time.monotonic() - self._last_audio_ts) > 2.8
            dead = not stream.active
            if stale or dead or self._stream_error_ev.is_set():
                emit("STATUS:" + to_b64("检测到麦克风中断，正在自动重连…"))
                _close_stream()
                try:
                    sd._terminate()
                    sd._initialize()
                except Exception:
                    pass

        _close_stream()

    def run(self) -> None:
        worker = threading.Thread(target=self._worker_loop, daemon=True)
        worker.start()
        mic_mon = threading.Thread(target=self._mic_watchdog_loop, daemon=True)
        mic_mon.start()

        try:
            while True:
                line = sys.stdin.readline()
                if not line:
                    break
                cmd = line.strip()
                if cmd == "QUIT":
                    break
                elif cmd == "MODE:PTT":
                    with self.state_lock:
                        self.mode = "PTT"
                        self.listening = False
                        self.ptt_active = False
                        self._clear_buffers()
                    if self.doubao_asr is not None:
                        self.doubao_asr.pause_session()
                elif cmd == "MODE:VAD":
                    with self.state_lock:
                        self.mode = "VAD"
                        self.ptt_active = False
                        self._clear_buffers()
                elif cmd == "PTT_START":
                    self.speaker.stop()
                    with self.state_lock:
                        self.mode = "PTT"
                        self.listening = False
                        self._clear_buffers()
                        self.resume_guard_until = 0.0
                        self.ptt_active = True
                    if self.use_doubao_asr and self.doubao_asr is not None:
                        self.doubao_asr.start_session("PTT")
                    emit("HYP:" + to_b64("按住说话中…"))
                elif cmd == "PTT_END":
                    threading.Thread(target=self._finish_ptt, daemon=True).start()
                elif cmd == "RESUME":
                    start_doubao_vad = False
                    with self.state_lock:
                        self._clear_buffers()
                        self.resume_guard_until = time.monotonic() + 0.14
                        if self.mode == "VAD":
                            self.listening = True
                            start_doubao_vad = self.use_doubao_asr
                    if start_doubao_vad and self.doubao_asr is not None:
                        self.doubao_asr.start_session("VAD")
                elif cmd == "PAUSE":
                    with self.state_lock:
                        self.listening = False
                        self.ptt_active = False
                        self._clear_buffers()
                    if self.doubao_asr is not None:
                        self.doubao_asr.pause_session()
                elif cmd.startswith("SPEAK_CHUNK:"):
                    with self.state_lock:
                        self.listening = False
                        self.ptt_active = False
                        self._clear_buffers()
                    if self.doubao_asr is not None:
                        self.doubao_asr.pause_session()
                    txt = from_b64(cmd[12:])
                    self.speaker.enqueue_sentence(txt)
                elif cmd == "SPEAK_END":
                    self.speaker.enqueue_end()
                elif cmd.startswith("SPEAK:"):
                    with self.state_lock:
                        self.listening = False
                        self.ptt_active = False
                        self._clear_buffers()
                    if self.doubao_asr is not None:
                        self.doubao_asr.pause_session()
                    txt = from_b64(cmd[6:])
                    self.speaker.speak_single(txt)
                elif cmd == "STOP_SPEAK":
                    self.speaker.stop()
        finally:
            self.quit_ev.set()
            self.listening = False
            self.ptt_active = False
            if self.doubao_asr is not None:
                self.doubao_asr.shutdown()
            self.speaker.shutdown()
            mic_mon.join(timeout=1.5)


# ---------------------------------------------------------------------------
# 豆包端到端全双工实时语音大模型（方案 B：超低延迟全双工 + Function Calling 委托本机 Agent）
# ---------------------------------------------------------------------------


def resolve_duplex_speaker(speaker: str) -> str:
    sp = (speaker or "").strip()
    if sp.endswith("jupiter_bigtts"):
        return sp
    return DUPLEX_SPEAKER_MAP.get(sp, "zh_female_vv_jupiter_bigtts")


class DoubaoDuplexBridge:
    """豆包端到端全双工实时语音桥（`wss://openspeech.bytedance.com/api/v3/duplex/realtime/dialogue`）：
    - 16kHz PCM16LE 实时上行 + 24kHz PCM16LE 实时下行（~440ms 首音响应、随时自然插话打断）；
    - 内置 `run_desktop_agent` Function Calling：日常闲聊直接端到端流畅回应，涉及读写电脑文件、
      写/改代码、执行命令、深度分析或查看用户上传的图片时自动委托给本机 WorkBuddy / DSH Agent；
    - 支持 `TOOL_RESULT` / `DUPLEX_CONTEXT` / `DUPLEX_SAY` 与宿主聊天窗口双向实时同步上下文。
    """

    def __init__(self, api_key: str, speaker: str, instructions: str) -> None:
        self._api_key = api_key
        self._speaker = resolve_duplex_speaker(speaker)
        self._instructions = instructions.strip() or (
            "你是桌面宠物小助手岛仔，性格友好自然，说话简洁口语化。"
            "日常闲聊和简单问题直接流畅回答；当用户要求操作电脑、查/改本地文件、写代码、运行命令、"
            "深度联网查询，或查看分析刚刚上传的图片/截图时，务必调用 run_desktop_agent 工具交给本机 Agent 处理，"
            "收到工具结果后用自然简洁的口语向用户汇报重点。"
        )
        self.quit_ev = threading.Event()
        self._lock = threading.Lock()
        self.mode = "VAD"  # "VAD" | "PTT"
        self.listening = True
        self.ptt_active = False
        self._last_lvl_ts = 0.0
        self._last_audio_ts = time.monotonic()
        self._mic_q: queue.Queue[bytes] = queue.Queue(maxsize=160)
        self._play_gen = 0
        self._play_q: queue.Queue[tuple[int, bytes | None]] = queue.Queue(maxsize=240)
        self._ctrl_q: queue.Queue[tuple[str, str, str]] = queue.Queue()
        self._exit_pending = False
        self._suppress_until_say = False
        self._evt_seq = 0
        self._initial_connected = threading.Event()
        self._initial_error: str = ""

    def _next_event_id(self) -> str:
        self._evt_seq += 1
        return f"evt_{self._evt_seq}_{uuid.uuid4().hex[:6]}"

    def _clear_playback(self) -> None:
        with self._lock:
            self._play_gen += 1
        while True:
            try:
                self._play_q.get_nowait()
            except queue.Empty:
                break

    def _cur_play_gen(self) -> int:
        with self._lock:
            return self._play_gen

    def _audio_cb(self, indata: np.ndarray, frames: int, time_info, status) -> None:
        self._last_audio_ts = time.monotonic()
        if self.quit_ev.is_set():
            return
        with self._lock:
            active = self.ptt_active if self.mode == "PTT" else self.listening
        if not active:
            return
        chunk = np.ascontiguousarray(indata[:, 0], dtype=np.float32)
        rms = float(np.sqrt(np.mean(chunk * chunk)))
        now = time.monotonic()
        if now - self._last_lvl_ts >= 0.055:
            self._last_lvl_ts = now
            lvl = int(min(100.0, (rms ** 0.55) * 185.0))
            emit(f"LVL:{lvl}")
        pcm = float32_to_pcm16le(chunk)
        try:
            self._mic_q.put_nowait(pcm)
        except queue.Full:
            try:
                self._mic_q.get_nowait()
                self._mic_q.put_nowait(pcm)
            except Exception:
                pass

    def _play_loop(self) -> None:
        slice_bytes = int(DOUBAO_TTS_SAMPLE_RATE * 0.02) * 2  # 20ms = 960 bytes
        rem = b""
        while not self.quit_ev.is_set():
            try:
                with sd.RawOutputStream(
                    samplerate=DOUBAO_TTS_SAMPLE_RATE,
                    channels=1,
                    dtype="int16",
                    blocksize=int(DOUBAO_TTS_SAMPLE_RATE * 0.02),
                ) as out:
                    while not self.quit_ev.is_set():
                        try:
                            gen, chunk = self._play_q.get(timeout=0.08)
                        except queue.Empty:
                            continue
                        if gen != self._cur_play_gen():
                            rem = b""
                            continue
                        if chunk is None:
                            rem = b""
                            emit("DUPLEX_SPEAK_END")
                            if self._exit_pending:
                                self._exit_pending = False
                                emit("DUPLEX_EXIT")
                            continue
                        data = rem + chunk
                        usable = len(data) - (len(data) % 2)
                        rem = data[usable:]
                        pos = 0
                        while pos < usable:
                            if self.quit_ev.is_set() or gen != self._cur_play_gen():
                                rem = b""
                                break
                            part = data[pos : pos + slice_bytes]
                            out.write(part)
                            pos += len(part)
            except Exception:
                rem = b""
                self.quit_ev.wait(timeout=0.4)

    def _mic_watchdog_loop(self) -> None:
        stream: sd.InputStream | None = None
        backoff = 0.5

        def _close() -> None:
            nonlocal stream
            if stream is not None:
                try:
                    stream.stop()
                except Exception:
                    pass
                try:
                    stream.close()
                except Exception:
                    pass
                stream = None

        while not self.quit_ev.is_set():
            if stream is None:
                try:
                    stream = sd.InputStream(
                        samplerate=SAMPLE_RATE,
                        channels=1,
                        dtype="float32",
                        blocksize=320,  # 20ms 实时帧
                        callback=self._audio_cb,
                    )
                    stream.start()
                    self._last_audio_ts = time.monotonic()
                    backoff = 0.5
                except Exception as exc:
                    _close()
                    emit("STATUS:" + to_b64(f"麦克风重连中：{exc}"))
                    try:
                        sd._terminate()
                        sd._initialize()
                    except Exception:
                        pass
                    self.quit_ev.wait(timeout=backoff)
                    backoff = min(3.0, backoff * 1.6)
                    continue
            self.quit_ev.wait(timeout=0.5)
            if self.quit_ev.is_set():
                break
            if (time.monotonic() - self._last_audio_ts) > 2.8 or not stream.active:
                emit("STATUS:" + to_b64("检测到麦克风中断，正在自动重连…"))
                _close()
                try:
                    sd._terminate()
                    sd._initialize()
                except Exception:
                    pass
        _close()

    def _build_tools(self) -> list[dict]:
        return [
            {
                "type": "function",
                "name": "run_desktop_agent",
                "description": (
                    "当用户要求操作本机电脑、读写或整理本地文件、写代码或修改代码、排查程序报错、"
                    "执行命令、联网检索详细资料，或分析用户刚刚上传/粘贴的图片与截图时，必须调用此工具"
                    "将任务委托给本机 AI Agent（WorkBuddy / DSH）执行。日常闲聊与简单常识问答不要调用。"
                ),
                "parameters": {
                    "type": "object",
                    "properties": {
                        "task": {
                            "type": "string",
                            "description": "要交给本机 Agent 执行的完整清晰任务描述",
                        }
                    },
                    "required": ["task"],
                },
            },
            {
                "type": "function",
                "name": "detect_exit_intent",
                "description": (
                    "仅当用户明确表达挂断语音通话、结束对话、再见、拜拜、退下、不聊了等明确退出意图时调用。"
                    "用户仅切换话题或暂停思考时严禁调用。"
                ),
                "parameters": {
                    "type": "object",
                    "properties": {"reason": {"type": "string"}},
                    "required": ["reason"],
                },
            },
        ]

    def _net_thread_main(self) -> None:
        loop = asyncio.new_event_loop()
        asyncio.set_event_loop(loop)
        try:
            loop.run_until_complete(self._net_loop())
        finally:
            loop.close()

    async def _net_loop(self) -> None:
        if aiohttp is None:
            self._initial_error = "缺少 aiohttp 依赖"
            self._initial_connected.set()
            return

        first_connect = True
        async with aiohttp.ClientSession(trust_env=False) as http_sess:
            while not self.quit_ev.is_set():
                try:
                    await self._run_one_duplex_session(http_sess, first_connect)
                    first_connect = False
                except Exception as exc:
                    if first_connect:
                        self._initial_error = str(exc)
                        self._initial_connected.set()
                        return
                    if not self.quit_ev.is_set():
                        emit("STATUS:" + to_b64("端到端语音连接波动，正在自动重连…"))
                        await asyncio.sleep(0.8)

    async def _run_one_duplex_session(
        self, http_sess: "aiohttp.ClientSession", first_connect: bool
    ) -> None:
        headers = {"X-Api-Key": self._api_key}
        async with http_sess.ws_connect(
            DOUBAO_DUPLEX_URL,
            headers=headers,
            heartbeat=20.0,
            timeout=12.0,
        ) as ws:
            sid = str(uuid.uuid4())
            create_payload = {
                "type": "session.create",
                "event_id": self._next_event_id(),
                "session": {
                    "id": sid,
                    "model": DOUBAO_DUPLEX_MODEL,
                    "instructions": self._instructions,
                    "audio": {
                        "input": {"format": {"type": "pcm", "rate": SAMPLE_RATE}},
                        "output": {
                            "format": {"type": "pcm_s16le", "rate": DOUBAO_TTS_SAMPLE_RATE},
                            "voice": self._speaker,
                        },
                    },
                    "tools": self._build_tools(),
                },
                "extension": {
                    "asr": {"extra": {"end_smooth_window_ms": 500}},
                    "tts": {"extra": {}},
                    "dialog": {
                        "extra": {
                            "enable_loudness_norm": True,
                            "enable_music": False,
                        }
                    },
                },
            }
            await ws.send_str(json.dumps(create_payload, ensure_ascii=False))

            created = asyncio.Event()
            closed = asyncio.Event()
            write_lock = asyncio.Lock()

            async def send_json(obj: dict) -> None:
                async with write_lock:
                    await ws.send_str(json.dumps(obj, ensure_ascii=False, separators=(",", ":")))

            asr_buffers: dict[str, str] = {}
            ai_buffers: dict[str, str] = {}

            async def receiver() -> None:
                async for msg in ws:
                    if self.quit_ev.is_set():
                        return
                    if msg.type != aiohttp.WSMsgType.TEXT:
                        if msg.type in (
                            aiohttp.WSMsgType.CLOSED,
                            aiohttp.WSMsgType.CLOSE,
                            aiohttp.WSMsgType.ERROR,
                        ):
                            closed.set()
                            return
                        continue
                    try:
                        ev = json.loads(msg.data)
                    except Exception:
                        continue
                    et = ev.get("type")
                    if et == "session.created":
                        created.set()
                        if first_connect:
                            self._initial_connected.set()
                        emit("READY:豆包端到端实时语音 · 全双工")
                    elif et == "session.closed":
                        closed.set()
                        return
                    elif et == "conversation.item.input_audio_transcription.started":
                        # 自然全双工打断：用户一开口立刻清空当前播报缓冲
                        self._suppress_until_say = False
                        self._clear_playback()
                        emit("DUPLEX_SPEAK_END")
                        emit("HYP:" + to_b64("正在聆听…"))
                    elif et == "conversation.item.input_audio_transcription.delta":
                        iid = str(ev.get("item_id") or "_")
                        delta = str(ev.get("delta") or "")
                        if delta:
                            acc = asr_buffers.get(iid, "") + delta
                            asr_buffers[iid] = acc
                            emit("HYP:" + to_b64(acc))
                    elif et == "conversation.item.input_audio_transcription.completed":
                        iid = str(ev.get("item_id") or "_")
                        fallback_txt = asr_buffers.pop(iid, "")
                        transcript = clean_asr_text(
                            str(ev.get("transcript") or ev.get("text") or fallback_txt)
                        )
                        emit("HYP:" + to_b64(""))
                        if transcript:
                            emit("DUPLEX_USER:" + to_b64(transcript))
                    elif et == "response.output_text.delta":
                        if self._suppress_until_say:
                            continue
                        rid = str(ev.get("response_id") or "_")
                        delta = str(ev.get("delta") or "")
                        if delta:
                            ai_buffers[rid] = ai_buffers.get(rid, "") + delta
                            emit("DUPLEX_AI_DELTA:" + to_b64(delta))
                    elif et == "response.output_text.done":
                        if self._suppress_until_say:
                            continue
                        rid = str(ev.get("response_id") or "_")
                        acc = ai_buffers.pop(rid, "")
                        full_txt = str(ev.get("text") or acc).strip()
                        if full_txt:
                            emit("DUPLEX_AI_DONE:" + to_b64(full_txt))
                    elif et == "response.output_audio.started":
                        tts_type = str(ev.get("tts_type") or "")
                        if tts_type in ("chat_tts_text", "external_rag"):
                            self._suppress_until_say = False
                        if not self._suppress_until_say:
                            emit("DUPLEX_SPEAK_START")
                    elif et == "response.output_audio.delta":
                        if self._suppress_until_say:
                            continue
                        b64_audio = ev.get("delta") or ""
                        if b64_audio:
                            try:
                                pcm_bytes = base64.b64decode(b64_audio)
                            except Exception:
                                continue
                            gen = self._cur_play_gen()
                            try:
                                self._play_q.put_nowait((gen, pcm_bytes))
                            except queue.Full:
                                try:
                                    self._play_q.get_nowait()
                                    self._play_q.put_nowait((gen, pcm_bytes))
                                except Exception:
                                    pass
                    elif et == "response.output_audio.done":
                        if self._suppress_until_say:
                            continue
                        gen = self._cur_play_gen()
                        self._play_q.put((gen, None))
                    elif et == "response.canceled":
                        self._clear_playback()
                        emit("DUPLEX_SPEAK_END")
                    elif et == "response.function_call_arguments.done":
                        raw_items = ev.get("items") or []
                        for item in raw_items:
                            call_id = str(item.get("call_id") or "")
                            name = str(item.get("name") or "")
                            arguments = str(item.get("arguments") or "{}")
                            if name == "detect_exit_intent":
                                self._exit_pending = True
                                await send_json(
                                    {
                                        "type": "conversation.item.create",
                                        "event_id": self._next_event_id(),
                                        "items": [
                                            {
                                                "type": "message",
                                                "role": "tool",
                                                "call_id": call_id,
                                                "content": [
                                                    {
                                                        "type": "input_text",
                                                        "text": "退出成功，请简短自然地道别。",
                                                    }
                                                ],
                                            }
                                        ],
                                    }
                                )
                            elif name == "run_desktop_agent":
                                try:
                                    args_obj = json.loads(arguments)
                                    task_txt = str(args_obj.get("task") or arguments).strip()
                                except Exception:
                                    task_txt = arguments.strip()
                                emit("STATUS:" + to_b64("已委托桌面 Agent 执行中…"))
                                emit(f"TOOL_CALL:{call_id}:{to_b64(task_txt)}")
                            else:
                                await send_json(
                                    {
                                        "type": "conversation.item.create",
                                        "event_id": self._next_event_id(),
                                        "items": [
                                            {
                                                "type": "message",
                                                "role": "tool",
                                                "call_id": call_id,
                                                "content": [
                                                    {
                                                        "type": "input_text",
                                                        "text": f"工具 {name} 未注册",
                                                    }
                                                ],
                                            }
                                        ],
                                    }
                                )
                    elif et == "error":
                        raise RuntimeError(f"Duplex server error: {ev.get('error') or ev}")

            recv_task = asyncio.create_task(receiver())
            try:
                await asyncio.wait_for(created.wait(), timeout=8.0)
                while not self.quit_ev.is_set() and not closed.is_set():
                    did_work = False

                    # 1) 处理控制命令（工具返回 / 上下文注入 / 主动播报 / PTT 提交）
                    while True:
                        try:
                            ckind, carg1, carg2 = self._ctrl_q.get_nowait()
                        except queue.Empty:
                            break
                        did_work = True
                        if ckind == "TOOL_RESULT":
                            await send_json(
                                {
                                    "type": "conversation.item.create",
                                    "event_id": self._next_event_id(),
                                    "items": [
                                        {
                                            "type": "message",
                                            "role": "tool",
                                            "call_id": carg1,
                                            "content": [{"type": "input_text", "text": carg2}],
                                        }
                                    ],
                                }
                            )
                            emit("STATUS:" + to_b64("豆包端到端实时语音 · 全双工"))
                        elif ckind == "CONTEXT":
                            await send_json(
                                {
                                    "type": "conversation.item.create",
                                    "event_id": self._next_event_id(),
                                    "items": [
                                        {
                                            "type": "message",
                                            "role": "user",
                                            "content": [{"type": "input_text", "text": carg1}],
                                        }
                                    ],
                                }
                            )
                        elif ckind == "SAY":
                            sp_id = str(uuid.uuid4())
                            await send_json(
                                {
                                    "type": "speech_text_buffer.commit",
                                    "event_id": self._next_event_id(),
                                    "speech_id": sp_id,
                                    "text": carg1,
                                }
                            )
                        elif ckind == "COMMIT":
                            await send_json(
                                {
                                    "type": "input_audio_buffer.commit",
                                    "event_id": self._next_event_id(),
                                }
                            )

                    # 2) 推送麦克风 PCM16LE 实时音频帧
                    pcm_batch = bytearray()
                    while len(pcm_batch) < 3200:
                        try:
                            pcm_batch.extend(self._mic_q.get_nowait())
                        except queue.Empty:
                            break
                    if pcm_batch:
                        did_work = True
                        await send_json(
                            {
                                "type": "input_audio_buffer.append",
                                "audio": base64.b64encode(bytes(pcm_batch)).decode("ascii"),
                            }
                        )

                    if not did_work:
                        await asyncio.sleep(0.012)

                if not ws.closed:
                    try:
                        await send_json({"type": "session.close", "event_id": self._next_event_id()})
                    except Exception:
                        pass
            finally:
                if not recv_task.done():
                    recv_task.cancel()
                    try:
                        await recv_task
                    except Exception:
                        pass

    def run(self) -> bool:
        """运行端到端全双工语音桥；若首次建连即失败则返回 False 以便调用方自动回退。"""
        net_t = threading.Thread(target=self._net_thread_main, daemon=True)
        net_t.start()
        self._initial_connected.wait(timeout=10.0)
        if self._initial_error or not self._initial_connected.is_set():
            self.quit_ev.set()
            return False

        play_t = threading.Thread(target=self._play_loop, daemon=True)
        play_t.start()
        mic_t = threading.Thread(target=self._mic_watchdog_loop, daemon=True)
        mic_t.start()

        try:
            while True:
                line = sys.stdin.readline()
                if not line:
                    break
                cmd = line.strip()
                if cmd == "QUIT":
                    break
                elif cmd == "MODE:PTT":
                    with self._lock:
                        self.mode = "PTT"
                        self.listening = False
                        self.ptt_active = False
                elif cmd == "MODE:VAD":
                    with self._lock:
                        self.mode = "VAD"
                        self.ptt_active = False
                        self.listening = True
                elif cmd == "PTT_START":
                    self._clear_playback()
                    emit("DUPLEX_SPEAK_END")
                    with self._lock:
                        self.mode = "PTT"
                        self.ptt_active = True
                    emit("HYP:" + to_b64("按住说话中…"))
                elif cmd == "PTT_END":
                    with self._lock:
                        self.ptt_active = False
                    self._ctrl_q.put(("COMMIT", "", ""))
                elif cmd == "RESUME":
                    with self._lock:
                        if self.mode == "VAD":
                            self.listening = True
                elif cmd == "PAUSE":
                    with self._lock:
                        self.listening = False
                        self.ptt_active = False
                elif cmd == "STOP_SPEAK":
                    self._clear_playback()
                    emit("DUPLEX_SPEAK_END")
                elif cmd == "DUPLEX_SILENCE_TURN":
                    self._suppress_until_say = True
                    self._clear_playback()
                    emit("DUPLEX_SPEAK_END")
                elif cmd.startswith("TOOL_RESULT:"):
                    self._suppress_until_say = False
                    rest = cmd[12:]
                    if ":" in rest:
                        call_id, b64_res = rest.split(":", 1)
                        self._ctrl_q.put(("TOOL_RESULT", call_id, from_b64(b64_res)))
                elif cmd.startswith("DUPLEX_CONTEXT:"):
                    self._ctrl_q.put(("CONTEXT", from_b64(cmd[15:]), ""))
                elif cmd.startswith("DUPLEX_SAY:"):
                    self._suppress_until_say = False
                    self._clear_playback()
                    self._ctrl_q.put(("SAY", from_b64(cmd[11:]), ""))
        finally:
            self.quit_ev.set()
            self._clear_playback()
            mic_t.join(timeout=1.5)
        return True


def main() -> None:
    if len(sys.argv) < 2:
        emit("ERR_B64:" + to_b64("缺少语音模型目录参数"))
        return
    try:
        engine_pref = os.environ.get("DAOZAI_VOICE_ENGINE", "").strip().lower()
        doubao_key = os.environ.get("DAOZAI_DOUBAO_API_KEY", "").strip()
        doubao_speaker = (
            os.environ.get("DAOZAI_DOUBAO_SPEAKER", DEFAULT_DOUBAO_SPEAKER).strip()
            or DEFAULT_DOUBAO_SPEAKER
        )
        duplex_instructions = os.environ.get("DAOZAI_DUPLEX_INSTRUCTIONS", "").strip()

        if engine_pref == "doubao_duplex" and doubao_key and aiohttp is not None:
            duplex = DoubaoDuplexBridge(
                api_key=doubao_key,
                speaker=doubao_speaker,
                instructions=duplex_instructions,
            )
            if duplex.run():
                return
            emit("STATUS:" + to_b64("豆包端到端连接异常，自动回退流式语音…"))

        bridge = VoiceBridge(Path(sys.argv[1]))
        bridge.run()
    except Exception as exc:
        emit("ERR_B64:" + to_b64(f"高精度语音引擎初始化失败：{exc}"))


if __name__ == "__main__":
    main()
