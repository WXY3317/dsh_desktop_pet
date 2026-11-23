"""DSH Agent 对话端点的单元测试（不依赖真实 DSH SDK/运行时）。"""
from __future__ import annotations

import threading
import types
from dataclasses import dataclass
from pathlib import Path
from unittest.mock import MagicMock

import pytest

from pet.chat.models import ChatSettings, ProviderConfig


def test_dsh_config_roundtrip():
    raw = {
        'providers': {
            'dsh-1': {
                'name': '本机 DSH', 'backend': 'dsh', 'model': 'deepseek-v4-flash',
                'dsh_workspace': 'C:/work', 'dsh_permission_mode': 'workspace-write',
                'dsh_bin': 'C:/dsh.exe', 'dsh_sdk_path': 'C:/sdk',
            }
        },
        'active_provider': 'dsh-1',
    }
    settings = ChatSettings.from_dict(raw)
    p = settings.active_config
    assert p.backend == 'dsh'
    assert p.dsh_workspace == 'C:/work'
    assert p.dsh_permission_mode == 'workspace-write'
    assert p.dsh_bin == 'C:/dsh.exe'
    assert p.dsh_sdk_path == 'C:/sdk'

    dumped = settings.to_dict(include_secrets=False)
    p2 = ProviderConfig.from_dict('dsh-1', dumped['providers']['dsh-1'])
    assert p2.backend == 'dsh'
    assert p2.dsh_workspace == 'C:/work'
    assert 'dsh_session_id' not in dumped['providers']['dsh-1']


def test_dsh_config_defaults_are_dsh():
    p = ProviderConfig.from_dict('x', {'name': 'x'})
    assert p.backend == 'dsh'
    assert p.dsh_permission_mode == 'workspace-write'
    p_openai = ProviderConfig.from_dict('y', {'name': 'y', 'backend': 'openai'})
    assert p_openai.backend == 'openai'


def test_dsh_config_invalid_permission_falls_back():
    p = ProviderConfig.from_dict('x', {'backend': 'dsh', 'dsh_permission_mode': 'root'})
    assert p.dsh_permission_mode == 'workspace-write'


@dataclass
class FakeNotification:
    method: str
    payload: dict


def _fake_sdk():
    """构造最小的假 SDK，覆盖 DshProvider 用到的接口。"""
    sdk = types.ModuleType('deepseek_harness')

    @dataclass
    class ApprovalRequestParams:
        toolName: str
        sessionId: str
        reason: str | None = None

        @classmethod
        def model_validate(cls, payload):
            return cls(payload['toolName'], payload['sessionId'], payload.get('reason'))

    sdk.ApprovalRequestParams = ApprovalRequestParams

    class FakeSession:
        def __init__(self, sid, persona=None):
            self.sid = sid
            self.persona = persona

        def run(self, text, on_notification=None):
            if self.persona is not None:
                return types.SimpleNamespace(final_response='')
            if on_notification:
                on_notification(FakeNotification('session.status', {'status': 'working'}))
                on_notification(FakeNotification('session.event', {
                    'event': {'type': 'tool/call', 'data': {'name': 'bash'}}
                }))
            return types.SimpleNamespace(final_response='已完成')

    class FakeHarness:
        def __init__(self, **kwargs):
            self.kwargs = kwargs
            self.client = MagicMock()
            self.client.next_request.side_effect = RuntimeError('no requests')
            self._persona = None

        def start(self):
            pass

        def resume_session(self, sid):
            raise RuntimeError('not found')

        def start_session(self, sid):
            return FakeSession(sid, self._persona)

        def close(self):
            pass

    sdk.DeepSeekHarness = FakeHarness
    return sdk


def test_dsh_provider_stream(monkeypatch):
    from pet.chat import dsh_provider

    monkeypatch.setattr(dsh_provider, '_load_sdk', lambda path='': _fake_sdk())
    provider = dsh_provider.DshProvider()
    config = ProviderConfig.from_dict('dsh-1', {
        'backend': 'dsh', 'dsh_workspace': str(Path.home()),
    })
    config.api_key = 'sk-test'
    config.dsh_session_id = 'session-A'
    cancel = threading.Event()
    events = list(provider.stream(
        [{'role': 'system', 'content': '你是桌宠'}, {'role': 'user', 'content': '整理桌面'}],
        config, cancel,
    ))
    kinds = [(e.kind, e.text) for e in events if isinstance(e, dsh_provider.StreamEvent)]
    texts = [e for e in events if isinstance(e, str)]
    assert any('bash' in t for _, t in kinds)
    assert texts == ['已完成']
    provider.shutdown()


def test_dsh_provider_no_user_message(monkeypatch):
    from pet.chat import dsh_provider
    from pet.chat.providers import ProviderError

    provider = dsh_provider.DshProvider()
    config = ProviderConfig.from_dict('dsh-1', {'backend': 'dsh'})
    with pytest.raises(ProviderError):
        list(provider.stream([{'role': 'system', 'content': 'x'}], config, threading.Event()))
