"""和当前角色说一句。走 OpenAI Chat Completions 兼容接口，密钥只留在本机配置里。"""

from __future__ import annotations

import json
import urllib.error
import urllib.request

from PySide6.QtCore import QThread, Signal
from PySide6.QtWidgets import (
    QDialog,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QPushButton,
    QTextEdit,
    QVBoxLayout,
)

from .config import Settings


class _Ask(QThread):
    finished_ok = Signal(str)
    failed = Signal(str)

    def __init__(self, settings: Settings, messages: list[dict]) -> None:
        super().__init__()
        self.settings = settings
        self.messages = messages

    def run(self) -> None:
        payload = json.dumps({"model": self.settings.chat_model, "messages": self.messages}).encode("utf-8")
        req = urllib.request.Request(
            self.settings.chat_api_url,
            data=payload,
            headers={
                "Authorization": f"Bearer {self.settings.chat_api_key}",
                "Content-Type": "application/json",
            },
            method="POST",
        )
        try:
            with urllib.request.urlopen(req, timeout=60) as resp:
                body = json.loads(resp.read().decode("utf-8"))
            text = body["choices"][0]["message"]["content"]
        except (urllib.error.URLError, KeyError, IndexError, json.JSONDecodeError, TimeoutError, OSError) as exc:
            self.failed.emit(str(exc))
            return
        self.finished_ok.emit(str(text).strip())


class ChatDialog(QDialog):
    def __init__(self, settings: Settings, persona: str, parent=None) -> None:
        super().__init__(parent)
        self.settings = settings
        self.persona = persona
        self.history: list[dict] = []
        self.worker: _Ask | None = None
        self.setWindowTitle("和桌宠说")
        self.resize(420, 480)
        self.transcript = QTextEdit()
        self.transcript.setReadOnly(True)
        self.input = QLineEdit()
        self.input.setPlaceholderText("说点什么…")
        self.input.returnPressed.connect(self._send)
        send = QPushButton("发送")
        send.clicked.connect(self._send)
        row = QHBoxLayout()
        row.addWidget(self.input)
        row.addWidget(send)
        layout = QVBoxLayout(self)
        hint = QLabel("对话只留在这个窗口里，关掉就没了。")
        hint.setWordWrap(True)
        layout.addWidget(hint)
        layout.addWidget(self.transcript)
        layout.addLayout(row)

    def _send(self) -> None:
        text = self.input.text().strip()
        if not text or (self.worker and self.worker.isRunning()):
            return
        if not self.settings.chat_api_key.strip():
            self.transcript.append("还没有 API Key。右键桌宠 → 设置，填好再来。")
            return
        self.input.clear()
        self.transcript.append(f"你：{text}")
        self.history.append({"role": "user", "content": text})
        messages = [{"role": "system", "content": self.persona}, *self.history]
        self.worker = _Ask(self.settings, messages)
        self.worker.finished_ok.connect(self._ok)
        self.worker.failed.connect(self._fail)
        self.worker.start()

    def _ok(self, text: str) -> None:
        self.history.append({"role": "assistant", "content": text})
        self.transcript.append(f"她：{text}\n")

    def _fail(self, message: str) -> None:
        self.transcript.append(f"（没说成：{message}）\n")
