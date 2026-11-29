#!/usr/bin/env python3
"""岛仔高精度本地语音通话桥：SenseVoiceSmall (ONNX) + Silero VAD + Edge-TTS（离线自动回退 SAPI）。

标准输入协议（每行一条命令，UTF-8）：
  RESUME       - 开始/恢复麦克风拾音与语音识别
  PAUSE        - 暂停拾音并清空音频缓冲
  SPEAK:<b64>  - 暂停拾音并语音朗读 UTF-8 Base64 文本
  STOP_SPEAK   - 立即打断当前朗读
  QUIT         - 释放设备并退出

标准输出协议（每行一条事件，UTF-8）：
  READY:<info> - 引擎初始化完毕
  LVL:<0..100> - 麦克风实时音量包络
  HYP:<b64>    - 说话中状态/识别中提示
  TEXT:<b64>   - 最终识别文本（带中文标点与数字规范化）
  SPEAK_DONE   - 当前朗读自然结束（被打断不发送）
  ERR_B64:<b64>- 错误信息
"""

from __future__ import annotations

import asyncio
import base64
import ctypes
import os
import queue
import re
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

import numpy as np
import sherpa_onnx
import sounddevice as sd

try:
    import edge_tts
except Exception:
    edge_tts = None


SAMPLE_RATE = 16000
WINDOW_SIZE = 512  # Silero VAD 标准 32ms 帧
EDGE_VOICE = "zh-CN-XiaoyiNeural"
TAG_RE = re.compile(r"<\|[^|]+?\|>")
PURE_PUNCT_RE = re.compile(r"^[\s，。！？、；：,.!?;:~…\-—'\"()（）【】]+$")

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


class MciPlayer:
    """使用 Windows 内置 winmm.dll (MCI) 播放 MP3。

    注意：Windows MCI 设备别名具有严格线程亲和性，open/play/status/stop/close
    必须全部在同一个播放线程中执行，外部线程仅通过 cancel_ev.set() 毫秒级唤醒并终止。
    """

    def __init__(self) -> None:
        self._winmm = ctypes.windll.winmm
        self._seq = 0
        self._seq_lock = threading.Lock()

    def _mci(self, cmd: str) -> tuple[int, str]:
        buf = ctypes.create_unicode_buffer(256)
        err = self._winmm.mciSendStringW(cmd, buf, len(buf) - 1, 0)
        return err, buf.value

    def play_file(self, path: str, cancel_ev: threading.Event) -> bool:
        """播放音频直到自然结束或被 cancel_ev 唤醒打断。返回 True 表示自然播完。"""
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

            # 用 cancel_ev.wait(0.025) 替代 sleep：一旦外部点击“打断”，本线程 <1ms 立刻唤醒并停止 MCI
            while not cancel_ev.wait(0.025):
                err, mode = self._mci(f"status {alias} mode")
                if err != 0 or mode.strip().lower() != "playing":
                    return not cancel_ev.is_set()
            return False
        finally:
            self._mci(f"stop {alias}")
            self._mci(f"close {alias}")


class TtsSpeaker:
    """优先使用 Edge 神经网络自然音色（Xiaoyi），离线/超时自动回退 Windows SAPI。"""

    def __init__(self) -> None:
        self._player = MciPlayer()
        self._lock = threading.Lock()
        self._cancel = threading.Event()
        self._sapi_proc: subprocess.Popen | None = None
        self._thread: threading.Thread | None = None

    def stop(self) -> None:
        with self._lock:
            self._cancel.set()
            prev_thread = self._thread
            if self._sapi_proc is not None:
                try:
                    self._sapi_proc.kill()
                except Exception:
                    pass
                self._sapi_proc = None
        if prev_thread is not None and prev_thread is not threading.current_thread():
            prev_thread.join(timeout=0.35)

    def speak_async(self, text: str) -> None:
        self.stop()
        cancel = threading.Event()
        with self._lock:
            self._cancel = cancel
            t = threading.Thread(target=self._run, args=(text, cancel), daemon=True)
            self._thread = t
            t.start()

    def _run(self, text: str, cancel: threading.Event) -> None:
        finished_naturally = False
        tmp_path: str | None = None
        try:
            if edge_tts is not None and not cancel.is_set():
                fd, tmp_path = tempfile.mkstemp(prefix="daozai_tts_", suffix=".mp3")
                os.close(fd)
                if self._synth_edge(text, tmp_path, cancel) and not cancel.is_set():
                    if os.path.getsize(tmp_path) > 256:
                        finished_naturally = self._player.play_file(tmp_path, cancel)
                        if cancel.is_set():
                            return

            if not finished_naturally and not cancel.is_set():
                finished_naturally = self._speak_sapi(text, cancel)
        except Exception:
            pass
        finally:
            if tmp_path:
                try:
                    os.remove(tmp_path)
                except Exception:
                    pass
            if not cancel.is_set():
                emit("SPEAK_DONE")

    def _synth_edge(self, text: str, out_path: str, cancel: threading.Event) -> bool:
        async def _do() -> None:
            comm = edge_tts.Communicate(text, EDGE_VOICE, rate="+6%")
            await comm.save(out_path)

        try:
            loop = asyncio.new_event_loop()
            try:
                loop.run_until_complete(asyncio.wait_for(_do(), timeout=6.0))
            finally:
                loop.close()
            return not cancel.is_set()
        except Exception:
            return False

    def _speak_sapi(self, text: str, cancel: threading.Event) -> bool:
        b64 = to_b64(text)
        ps = (
            "$ProgressPreference='SilentlyContinue';"
            "Add-Type -AssemblyName System.Speech;"
            "$s=New-Object System.Speech.Synthesis.SpeechSynthesizer;"
            "$v=$s.GetInstalledVoices()|Where-Object{$_.Enabled -and $_.VoiceInfo.Culture.Name -like 'zh*'}|Select-Object -First 1;"
            "if($v){$s.SelectVoice($v.VoiceInfo.Name)};"
            "$s.Rate=1;"
            f"$t=[System.Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{b64}'));"
            "$s.Speak($t);$s.Dispose()"
        )
        try:
            proc = subprocess.Popen(
                ["powershell.exe", "-NoProfile", "-NonInteractive", "-STA", "-Command", ps],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                creationflags=0x08000000,
            )
            with self._lock:
                if cancel.is_set():
                    proc.kill()
                    return False
                self._sapi_proc = proc
            while proc.poll() is None:
                if cancel.is_set():
                    proc.kill()
                    return False
                time.sleep(0.04)
            return not cancel.is_set()
        except Exception:
            return False
        finally:
            with self._lock:
                if self._sapi_proc is not None and self._sapi_proc.poll() is not None:
                    self._sapi_proc = None


class VoiceBridge:
    def __init__(self, model_dir: Path) -> None:
        self.model_dir = model_dir
        self.audio_q: queue.Queue[np.ndarray] = queue.Queue(maxsize=200)
        self.listening = False
        self.quit_ev = threading.Event()
        self.resume_guard_until = 0.0
        self.state_lock = threading.Lock()
        self.speaker = TtsSpeaker()
        self._last_lvl_ts = 0.0
        self._was_speaking = False

        sv_dir = model_dir / "sense-voice"
        sv_model = sv_dir / "model.int8.onnx"
        if not sv_model.is_file():
            sv_model = sv_dir / "model.onnx"
        sv_tokens = sv_dir / "tokens.txt"
        vad_model = model_dir / "silero_vad.onnx"

        if not sv_model.is_file() or not sv_tokens.is_file() or not vad_model.is_file():
            raise FileNotFoundError(f"语音模型文件不完整：{model_dir}")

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
        vad_cfg.silero_vad.threshold = 0.45
        vad_cfg.silero_vad.min_silence_duration = 0.65
        vad_cfg.silero_vad.min_speech_duration = 0.22
        vad_cfg.silero_vad.max_speech_duration = 20.0
        vad_cfg.silero_vad.window_size = WINDOW_SIZE
        vad_cfg.sample_rate = SAMPLE_RATE
        vad_cfg.num_threads = 1
        vad_cfg.provider = "cpu"
        self.vad = sherpa_onnx.VoiceActivityDetector(vad_cfg, buffer_size_in_seconds=30.0)

    def _clear_buffers(self) -> None:
        while True:
            try:
                self.audio_q.get_nowait()
            except queue.Empty:
                break
        self.vad.reset()
        self._was_speaking = False

    def _audio_cb(self, indata: np.ndarray, frames: int, time_info, status) -> None:
        if not self.listening or self.quit_ev.is_set():
            return
        if time.monotonic() < self.resume_guard_until:
            return
        chunk = np.ascontiguousarray(indata[:, 0], dtype=np.float32)
        now = time.monotonic()
        if now - self._last_lvl_ts >= 0.06:
            self._last_lvl_ts = now
            rms = float(np.sqrt(np.mean(chunk * chunk)))
            lvl = int(min(100.0, (rms ** 0.55) * 185.0))
            emit(f"LVL:{lvl}")
        try:
            self.audio_q.put_nowait(chunk)
        except queue.Full:
            pass

    def _worker_loop(self) -> None:
        buf = np.zeros(0, dtype=np.float32)
        while not self.quit_ev.is_set():
            try:
                chunk = self.audio_q.get(timeout=0.08)
            except queue.Empty:
                continue

            with self.state_lock:
                if not self.listening:
                    buf = np.zeros(0, dtype=np.float32)
                    continue

                buf = np.concatenate((buf, chunk)) if buf.size else chunk
                while buf.size >= WINDOW_SIZE:
                    frame = buf[:WINDOW_SIZE]
                    buf = buf[WINDOW_SIZE:]
                    self.vad.accept_waveform(frame)

                speaking_now = self.vad.is_speech_detected()
                if speaking_now and not self._was_speaking:
                    self._was_speaking = True
                    emit("HYP:" + to_b64("正在聆听你的声音…"))

                while not self.vad.empty():
                    # 必须在 pop() 之前拷贝 samples，避免 sherpa-onnx C++ 对象被释放
                    samples = np.array(self.vad.front.samples, dtype=np.float32, copy=True)
                    self.vad.pop()
                    self._was_speaking = False
                    if samples.size < int(SAMPLE_RATE * 0.22):
                        continue
                    emit("HYP:" + to_b64("正在精准识别…"))
                    stream = self.recognizer.create_stream()
                    stream.accept_waveform(SAMPLE_RATE, samples)
                    self.recognizer.decode_stream(stream)
                    text = clean_asr_text(stream.result.text)
                    if text and self.listening:
                        self.listening = False
                        self._clear_buffers()
                        buf = np.zeros(0, dtype=np.float32)
                        emit("TEXT:" + to_b64(text))
                        break

    def run(self) -> None:
        worker = threading.Thread(target=self._worker_loop, daemon=True)
        worker.start()

        try:
            stream = sd.InputStream(
                samplerate=SAMPLE_RATE,
                channels=1,
                dtype="float32",
                blocksize=WINDOW_SIZE,
                callback=self._audio_cb,
            )
            stream.start()
        except Exception as exc:
            emit("ERR_B64:" + to_b64(f"无法打开麦克风，请检查系统麦克风权限：{exc}"))
            self.quit_ev.set()
            return

        emit("READY:SenseVoice 高精度")

        try:
            while True:
                line = sys.stdin.readline()
                if not line:
                    break
                cmd = line.strip()
                if cmd == "QUIT":
                    break
                elif cmd == "RESUME":
                    with self.state_lock:
                        self._clear_buffers()
                        self.resume_guard_until = time.monotonic() + 0.12
                        self.listening = True
                elif cmd == "PAUSE":
                    with self.state_lock:
                        self.listening = False
                        self._clear_buffers()
                elif cmd.startswith("SPEAK:"):
                    with self.state_lock:
                        self.listening = False
                        self._clear_buffers()
                    txt = from_b64(cmd[6:])
                    self.speaker.speak_async(txt)
                elif cmd == "STOP_SPEAK":
                    self.speaker.stop()
        finally:
            self.quit_ev.set()
            self.listening = False
            self.speaker.stop()
            try:
                stream.stop()
                stream.close()
            except Exception:
                pass


def main() -> None:
    if len(sys.argv) < 2:
        emit("ERR_B64:" + to_b64("缺少语音模型目录参数"))
        return
    try:
        bridge = VoiceBridge(Path(sys.argv[1]))
        bridge.run()
    except Exception as exc:
        emit("ERR_B64:" + to_b64(f"高精度语音引擎初始化失败：{exc}"))


if __name__ == "__main__":
    main()
