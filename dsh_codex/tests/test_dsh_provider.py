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
    assert kinds == []
    assert texts == ['已完成']
    provider.shutdown()


def test_dsh_provider_no_user_message(monkeypatch):
    from pet.chat import dsh_provider
    from pet.chat.providers import ProviderError

    provider = dsh_provider.DshProvider()
    config = ProviderConfig.from_dict('dsh-1', {'backend': 'dsh'})
    with pytest.raises(ProviderError):
        list(provider.stream([{'role': 'system', 'content': 'x'}], config, threading.Event()))


def test_dsh_provider_closes_old_harness_on_permission_switch(monkeypatch):
    from pet.chat import dsh_provider

    created: list[object] = []

    class TrackingHarness:
        def __init__(self, **kwargs):
            self.kwargs = kwargs
            self.closed = False
            self.resume_calls = 0
            self.client = MagicMock()
            self.client.next_request.side_effect = RuntimeError('no requests')
            created.append(self)

        def start(self):
            pass

        def resume_session(self, sid):
            self.resume_calls += 1
            if self.resume_calls == 1 and len(created) == 1:
                raise RuntimeError(f'session "{sid}" not found')
            # Second harness can only resume if the first harness was closed first.
            if len(created) > 1 and not created[0].closed:
                raise RuntimeError(f'session "{sid}" is already owned by an active write handle')
            return types.SimpleNamespace(run=lambda _p, on_notification=None: types.SimpleNamespace(final_response='ok'))

        def start_session(self, sid):
            return types.SimpleNamespace(run=lambda _p, on_notification=None: types.SimpleNamespace(final_response='ok'))

        def close(self):
            self.closed = True

    sdk = types.ModuleType('deepseek_harness')
    sdk.DeepSeekHarness = TrackingHarness
    monkeypatch.setattr(dsh_provider, '_load_sdk', lambda path='': sdk)

    provider = dsh_provider.DshProvider()
    cfg1 = ProviderConfig.from_dict('dsh-1', {'backend': 'dsh', 'dsh_permission_mode': 'workspace-write'})
    cfg1.dsh_session_id = 's1'
    assert list(provider.stream([{'role': 'user', 'content': 'hi'}], cfg1, threading.Event())) == ['ok']
    # Same harness second turn should NOT redundantly call resume_session.
    assert list(provider.stream([{'role': 'user', 'content': 'hi2'}], cfg1, threading.Event())) == ['ok']
    assert created[0].resume_calls == 1

    # Switch permission mode: old harness must be closed before new one starts.
    cfg2 = ProviderConfig.from_dict('dsh-1', {'backend': 'dsh', 'dsh_permission_mode': 'danger-full-access'})
    cfg2.dsh_session_id = 's1'
    assert list(provider.stream([{'role': 'user', 'content': 'hi3'}], cfg2, threading.Event())) == ['ok']
    assert created[0].closed is True
    assert len(created) == 2
    provider.shutdown()


def test_dsh_provider_recovers_from_session_conflict(monkeypatch):
    from pet.chat import dsh_provider

    seen_ids: list[str] = []

    class ConflictHarness:
        def __init__(self, **kwargs):
            self.client = MagicMock()
            self.client.next_request.side_effect = RuntimeError('no requests')

        def start(self):
            pass

        def resume_session(self, sid):
            raise RuntimeError(f'session "{sid}" is already owned by an active write handle')

        def start_session(self, sid):
            seen_ids.append(sid)
            return types.SimpleNamespace(run=lambda _p, on_notification=None: types.SimpleNamespace(final_response='recovered'))

        def close(self):
            pass

    sdk = types.ModuleType('deepseek_harness')
    sdk.DeepSeekHarness = ConflictHarness
    monkeypatch.setattr(dsh_provider, '_load_sdk', lambda path='': sdk)

    provider = dsh_provider.DshProvider()
    cfg = ProviderConfig.from_dict('dsh-1', {'backend': 'dsh', 'dsh_permission_mode': 'danger-full-access'})
    cfg.dsh_session_id = 'abc'
    assert list(provider.stream([{'role': 'user', 'content': 'hi'}], cfg, threading.Event())) == ['recovered']
    assert len(seen_ids) == 1 and seen_ids[0].startswith('pet-abc-')
    provider.shutdown()


def test_dsh_provider_passes_multimodal_images(monkeypatch):
    from pet.chat import dsh_provider

    captured: list[object] = []
    harness_models: list[str] = []

    class ImageHarness:
        def __init__(self, **kwargs):
            harness_models.append(kwargs.get('model', ''))
            self.client = MagicMock()
            self.client.next_request.side_effect = RuntimeError('no requests')

        def start(self):
            pass

        def resume_session(self, sid):
            raise RuntimeError('not found')

        def start_session(self, sid):
            def run(inp, on_notification=None):
                captured.append(inp)
                return types.SimpleNamespace(final_response='看到了图片')
            return types.SimpleNamespace(run=run)

        def close(self):
            pass

    sdk = types.ModuleType('deepseek_harness')
    sdk.DeepSeekHarness = ImageHarness
    monkeypatch.setattr(dsh_provider, '_load_sdk', lambda path='': sdk)

    provider = dsh_provider.DshProvider()
    cfg = ProviderConfig.from_dict('dsh-1', {'backend': 'dsh', 'model': 'deepseek-v4-flash'})
    cfg.dsh_session_id = 'img-1'
    msg = {
        'role': 'user',
        'content': [
            {'type': 'text', 'text': '这是什么'},
            {'type': 'image_url', 'image_url': {'url': 'data:image/png;base64,AAAA'}},
        ],
    }
    assert list(provider.stream([msg], cfg, threading.Event())) == ['看到了图片']
    assert harness_models == ['deepseek-flash']
    assert isinstance(captured[0], list)
    assert captured[0][0] == {'type': 'text', 'text': '这是什么'}
    assert captured[0][1] == {'type': 'image', 'data': 'AAAA', 'mimeType': 'image/png'}
    provider.shutdown()
