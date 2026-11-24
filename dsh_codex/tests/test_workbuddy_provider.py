from __future__ import annotations

import base64
import io
import json
import sys
import threading

import pytest

from pet.chat.models import BACKENDS, ProviderConfig
from pet.chat.providers import ProviderError, StreamEvent
from pet.chat.workbuddy_provider import (
    WorkBuddyProvider,
    _build_env,
    authenticate_workbuddy,
    map_permission_mode,
    resolve_node_executable,
    resolve_workbuddy_command,
)


def test_provider_config_workbuddy_roundtrip():
    assert 'workbuddy' in BACKENDS
    cfg = ProviderConfig.from_dict(
        'wb-1',
        {
            'name': 'WorkBuddy 本地',
            'backend': 'workbuddy',
            'workbuddy_bin': '/custom/codebuddy.mjs',
            'workbuddy_workspace': '/tmp/ws',
            'workbuddy_model': 'glm-5.1',
            'dsh_permission_mode': 'danger-full-access',
        },
    )
    assert cfg.backend == 'workbuddy'
    assert cfg.workbuddy_bin == '/custom/codebuddy.mjs'
    assert cfg.workbuddy_workspace == '/tmp/ws'
    assert cfg.workbuddy_model == 'glm-5.1'
    assert cfg.dsh_permission_mode == 'danger-full-access'

    data = cfg.to_dict()
    assert data['backend'] == 'workbuddy'
    assert data['workbuddy_bin'] == '/custom/codebuddy.mjs'
    assert data['workbuddy_workspace'] == '/tmp/ws'
    assert data['workbuddy_model'] == 'glm-5.1'


def test_permission_mode_mapping():
    assert map_permission_mode('read-only') == 'plan'
    assert map_permission_mode('workspace-write') == 'acceptEdits'
    assert map_permission_mode('danger-full-access') == 'bypassPermissions'
    assert map_permission_mode('unknown') == 'acceptEdits'


def test_resolve_node_executable_prefers_current_version(tmp_path):
    wb_home = tmp_path / '.workbuddy'
    versions = wb_home / 'binaries' / 'node' / 'versions'
    exe_rel = 'node.exe' if sys.platform == 'win32' else 'bin/node'
    v1 = versions / '22.10.0' / exe_rel
    v2 = versions / '22.22.2' / exe_rel
    v1.parent.mkdir(parents=True)
    v2.parent.mkdir(parents=True)
    v1.write_text('stub', encoding='utf-8')
    v2.write_text('stub', encoding='utf-8')
    (versions / 'current').write_text('22.10.0\n', encoding='utf-8')

    assert resolve_node_executable(wb_home) == str(v1)


def test_resolve_workbuddy_command_handles_script_and_missing(tmp_path, monkeypatch):
    script = tmp_path / 'codebuddy-lite-wb.mjs'
    script.write_text('// stub', encoding='utf-8')
    monkeypatch.setattr('pet.chat.workbuddy_provider.resolve_node_executable', lambda *_: '/usr/bin/node')

    assert resolve_workbuddy_command(str(script)) == ['/usr/bin/node', str(script)]

    exe = tmp_path / 'workbuddy.exe'
    exe.write_text('stub', encoding='utf-8')
    assert resolve_workbuddy_command(str(exe)) == [str(exe)]

    with pytest.raises(ProviderError):
        resolve_workbuddy_command(str(tmp_path / 'does-not-exist-cli'))


def test_build_env_skips_deepseek_default_credentials(monkeypatch):
    monkeypatch.delenv('CODEBUDDY_API_KEY', raising=False)
    monkeypatch.delenv('CODEBUDDY_AUTH_TOKEN', raising=False)
    monkeypatch.delenv('CODEBUDDY_BASE_URL', raising=False)

    ds_cfg = ProviderConfig('p1', backend='workbuddy', base_url='https://api.deepseek.com', api_key='sk-deepseek')
    env1 = _build_env(ds_cfg)
    assert 'CODEBUDDY_API_KEY' not in env1
    assert 'CODEBUDDY_BASE_URL' not in env1

    custom_cfg = ProviderConfig('p2', backend='workbuddy', base_url='https://custom.wb.example', api_key='wb-tok-123')
    env2 = _build_env(custom_cfg)
    assert env2['CODEBUDDY_API_KEY'] == 'wb-tok-123'
    assert env2['CODEBUDDY_AUTH_TOKEN'] == 'wb-tok-123'
    assert env2['CODEBUDDY_BASE_URL'] == 'https://custom.wb.example'


class _FakeProc:
    def __init__(self, stdout_lines: list[str], *, returncode: int = 0, stderr_text: str = ''):
        self.stdin = io.StringIO()
        self.stdout = io.StringIO('\n'.join(stdout_lines) + ('\n' if stdout_lines else ''))
        self.stderr = io.StringIO(stderr_text)
        self.returncode = returncode
        self.terminated = False
        self._polled = None

    def poll(self):
        return self._polled

    def wait(self, timeout=None):
        self._polled = self.returncode
        return self.returncode

    def terminate(self):
        self.terminated = True
        self._polled = -15

    def kill(self):
        self.terminated = True
        self._polled = -9


def test_workbuddy_stream_deltas_and_multi_turn_resume(monkeypatch, tmp_path):
    calls: list[dict] = []

    def fake_popen(cmd, **kwargs):
        idx = len(calls)
        if idx == 0:
            lines = [
                json.dumps({'type': 'system', 'subtype': 'init', 'session_id': 'wb-sess-001'}),
                json.dumps({
                    'type': 'stream_event',
                    'session_id': 'wb-sess-001',
                    'event': {'type': 'content_block_delta', 'delta': {'type': 'thinking_delta', 'thinking': '思考中'}},
                }),
                json.dumps({
                    'type': 'stream_event',
                    'session_id': 'wb-sess-001',
                    'event': {'type': 'content_block_delta', 'delta': {'type': 'text_delta', 'text': '你好'}},
                }),
                json.dumps({
                    'type': 'stream_event',
                    'session_id': 'wb-sess-001',
                    'event': {'type': 'content_block_delta', 'delta': {'type': 'text_delta', 'text': '，世界！'}},
                }),
                json.dumps({'type': 'result', 'subtype': 'success', 'is_error': False, 'session_id': 'wb-sess-001', 'result': '你好，世界！'}),
            ]
        else:
            lines = [
                json.dumps({'type': 'system', 'subtype': 'init', 'session_id': 'wb-sess-001'}),
                json.dumps({'type': 'assistant', 'session_id': 'wb-sess-001', 'message': {'content': [{'type': 'text', 'text': '第二轮回复'}]}}),
                json.dumps({'type': 'result', 'subtype': 'success', 'is_error': False, 'session_id': 'wb-sess-001', 'result': '第二轮回复'}),
            ]
        proc = _FakeProc(lines)
        calls.append({'cmd': cmd, 'cwd': kwargs.get('cwd'), 'proc': proc})
        return proc

    monkeypatch.setattr('pet.chat.workbuddy_provider.resolve_workbuddy_command', lambda *_: ['node', 'wb.mjs'])
    monkeypatch.setattr('pet.chat.workbuddy_provider.subprocess.Popen', fake_popen)

    cfg = ProviderConfig(
        'wb',
        backend='workbuddy',
        workbuddy_workspace=str(tmp_path),
        workbuddy_model='glm-5.1',
        dsh_permission_mode='read-only',
    )
    cfg.dsh_session_id = 'pet-sess-42'

    provider = WorkBuddyProvider()
    events1 = list(provider.stream(
        [{'role': 'system', 'content': '你是桌宠'}, {'role': 'user', 'content': '打个招呼'}],
        cfg,
        threading.Event(),
    ))
    assert events1 == [StreamEvent('reasoning', '思考中'), '你好', '，世界！']
    assert '--permission-mode' in calls[0]['cmd']
    assert 'plan' in calls[0]['cmd']
    assert '--model' in calls[0]['cmd']
    assert 'glm-5.1' in calls[0]['cmd']
    assert '--resume' not in calls[0]['cmd']

    events2 = list(provider.stream(
        [{'role': 'system', 'content': '你是桌宠'}, {'role': 'user', 'content': '继续'}],
        cfg,
        threading.Event(),
    ))
    assert events2 == ['第二轮回复']
    assert '--resume' in calls[1]['cmd']
    assert 'wb-sess-001' in calls[1]['cmd']


def test_workbuddy_stream_auth_error_raises_friendly_message(monkeypatch, tmp_path):
    lines = [
        json.dumps({'type': 'system', 'subtype': 'init', 'session_id': 'wb-err-1'}),
        json.dumps({
            'type': 'assistant',
            'session_id': 'wb-err-1',
            'message': {'content': [{'type': 'text', 'text': 'Authentication required. Please use /login command to sign in to your account'}]},
        }),
        json.dumps({
            'type': 'result',
            'subtype': 'error_during_execution',
            'is_error': True,
            'session_id': 'wb-err-1',
            'errors': ['Authentication required. Please use /login command to sign in to your account'],
        }),
    ]
    monkeypatch.setattr('pet.chat.workbuddy_provider.resolve_workbuddy_command', lambda *_: ['node', 'wb.mjs'])
    monkeypatch.setattr('pet.chat.workbuddy_provider.subprocess.Popen', lambda *a, **k: _FakeProc(lines))

    cfg = ProviderConfig('wb', backend='workbuddy', workbuddy_workspace=str(tmp_path))
    provider = WorkBuddyProvider()
    with pytest.raises(ProviderError) as exc_info:
        list(provider.stream([{'role': 'user', 'content': 'hi'}], cfg, threading.Event()))
    assert '尚未登录' in str(exc_info.value)
    assert '账号登录' in str(exc_info.value)


def test_authenticate_workbuddy_acp_handshake(monkeypatch, tmp_path):
    captured_cmd: list[str] = []
    captured_env: dict[str, str] = {}
    sent_requests: list[dict] = []

    class _FakeAcpProc:
        def __init__(self):
            self._lines = [
                '  CodeBuddy Code HTTP Server\n',
                '  Press Ctrl+C to stop the server\n',
            ]
            self._cond = threading.Condition()
            self._closed = False
            self.stderr = io.StringIO('')
            self.stdin = self
            self.stdout = self
            self._polled = None

        def write(self, data: str):
            req = json.loads(data.strip())
            sent_requests.append(req)
            with self._cond:
                if req['method'] == 'initialize':
                    self._lines.append(json.dumps({'jsonrpc': '2.0', 'id': req['id'], 'result': {'protocolVersion': 1}}) + '\n')
                elif req['method'] == 'authenticate':
                    self._lines.append(json.dumps({
                        'jsonrpc': '2.0',
                        'id': req['id'],
                        'result': {'_meta': {'codebuddy.ai/userinfo': {'userNickname': '测试用户'}}},
                    }) + '\n')
                self._cond.notify_all()
            return len(data)

        def flush(self):
            pass

        def __iter__(self):
            return self

        def __next__(self):
            with self._cond:
                while not self._lines and not self._closed:
                    self._cond.wait(timeout=0.5)
                if self._lines:
                    return self._lines.pop(0)
                raise StopIteration

        def poll(self):
            return self._polled

        def terminate(self):
            with self._cond:
                self._closed = True
                self._polled = 0
                self._cond.notify_all()

        def wait(self, timeout=None):
            return 0

        def kill(self):
            self.terminate()

    def fake_popen(cmd, **kwargs):
        captured_cmd.extend(cmd)
        captured_env.update(kwargs.get('env') or {})
        return _FakeAcpProc()

    wb_home = tmp_path / 'wb-home'
    monkeypatch.setattr('pet.chat.workbuddy_provider._WORKBUDDY_HOME', wb_home)
    monkeypatch.setattr('pet.chat.workbuddy_provider.resolve_workbuddy_command', lambda *_: ['node', 'wb.mjs'])
    monkeypatch.setattr('pet.chat.workbuddy_provider.subprocess.Popen', fake_popen)

    ok, msg = authenticate_workbuddy(method_id='internal', timeout=5.0)
    assert ok is True
    assert '测试用户' in msg
    assert captured_cmd == ['node', 'wb.mjs', '--serve', '--acp']
    assert captured_env.get('HOME') == str(wb_home)
    if sys.platform == 'win32':
        assert captured_env.get('USERPROFILE') == str(wb_home)
    assert [r['method'] for r in sent_requests] == ['initialize', 'authenticate']
    assert sent_requests[1]['params'] == {'methodId': 'internal'}
    from pet.chat.workbuddy_provider import read_workbuddy_login_state
    state = read_workbuddy_login_state()
    assert state is not None and state['user_name'] == '测试用户'


def test_workbuddy_stream_saves_images_and_adds_dir(monkeypatch, tmp_path):
    captured: dict = {}

    def fake_popen(cmd, **kwargs):
        proc = _FakeProc([
            json.dumps({'type': 'result', 'subtype': 'success', 'is_error': False, 'result': '看到图片了'}),
        ])
        captured['cmd'] = cmd
        captured['proc'] = proc
        return proc

    img_dir = tmp_path / 'wb-imgs'
    monkeypatch.setattr('pet.chat.workbuddy_provider._IMAGE_CACHE_DIR', img_dir)
    monkeypatch.setattr('pet.chat.workbuddy_provider.resolve_workbuddy_command', lambda *_: ['node', 'wb.mjs'])
    monkeypatch.setattr('pet.chat.workbuddy_provider.subprocess.Popen', fake_popen)

    raw_b64 = base64.b64encode(b'\x89PNG\r\n\x1a\nfake').decode('ascii')
    cfg = ProviderConfig('wb', backend='workbuddy', workbuddy_workspace=str(tmp_path))
    provider = WorkBuddyProvider()
    out = list(provider.stream(
        [{
            'role': 'user',
            'content': [
                {'type': 'text', 'text': '看看图里是什么'},
                {'type': 'image_url', 'image_url': {'url': f'data:image/png;base64,{raw_b64}'}},
            ],
        }],
        cfg,
        threading.Event(),
    ))
    assert out == ['看到图片了']
    assert '--add-dir' in captured['cmd']
    assert str(img_dir) in captured['cmd']
    saved_files = list(img_dir.glob('wb-*.png'))
    assert len(saved_files) == 1


def test_discover_workbuddy_models_reads_live_cache_and_badges(tmp_path):
    from pet.chat.workbuddy_provider import _read_cached_workbuddy_models

    ls_dir = tmp_path / 'local_storage'
    ls_dir.mkdir(parents=True)
    payload = [{
        'userId': 'u1',
        'ts': 123456789,
        'data': {
            'agents': [{'name': 'cli', 'models': ['auto', 'hy4flash-free', 'glm-5.3', 'deepseek-v4.1-flash']}],
            'models': [
                {'id': 'auto', 'name': 'Auto'},
                {'id': 'fast-model', 'name': '快速'},
                {'id': 'balanced-model', 'name': '均衡'},
                {'id': 'deep-model', 'name': '极致'},
                {'id': 'hy4flash-free', 'name': 'Hy4 flash'},
                {'id': 'glm-5.3', 'name': 'GLM-5.3'},
                {'id': 'deepseek-v4.1-flash', 'name': 'DeepSeek-V4.1-Flash'},
            ],
            'modelPromotions': [
                {'enabled': True, 'badge': {'label': '限时免费'}, 'modelIds': ['hy4flash-free']},
                {'enabled': True, 'badge': {'label': '夜间折扣'}, 'modelIds': ['deepseek-v4.1-flash']},
            ],
            'modelTiers': [
                {'enabled': True, 'badge': {'label': '订阅优先'}, 'modelIds': ['glm-5.3']},
            ],
        },
    }]
    (ls_dir / 'entry_cloud.info').write_text(json.dumps(payload, ensure_ascii=False), encoding='utf-8')
    (tmp_path / 'models.json').write_text(
        json.dumps([{'id': 'my-custom-llm', 'name': 'My Custom'}], ensure_ascii=False),
        encoding='utf-8',
    )

    models = _read_cached_workbuddy_models([tmp_path])
    ids = [m['id'] for m in models]
    labels = {m['id']: m['label'] for m in models}
    assert ids == ['', 'fast-model', 'balanced-model', 'deep-model', 'hy4flash-free', 'glm-5.3', 'deepseek-v4.1-flash', 'my-custom-llm']
    assert labels[''] == '自动（Auto）'
    assert labels['fast-model'] == '快速'
    assert labels['hy4flash-free'] == 'Hy4 flash（限时免费）'
    assert labels['glm-5.3'] == 'GLM-5.3（订阅优先）'
    assert labels['deepseek-v4.1-flash'] == 'DeepSeek-V4.1-Flash（夜间折扣）'
    assert labels['my-custom-llm'] == 'My Custom（自定义）'


def test_read_workbuddy_login_state_reads_real_auth_file(tmp_path, monkeypatch):
    from pet.chat import workbuddy_provider as wp

    wb_home = tmp_path / 'wb-home'
    monkeypatch.setattr(wp, '_WORKBUDDY_HOME', wb_home)
    assert wp.read_workbuddy_login_state() is None

    auth_dir = wp._isolated_auth_dir(wb_home)
    auth_dir.mkdir(parents=True)
    (auth_dir / 'workbuddy-desktop.info').write_text(
        json.dumps({'auth': {'accessToken': 'tok'}, 'account': {'uid': 'u-99', 'nickname': '二哈'}}),
        encoding='utf-8',
    )
    state = wp.read_workbuddy_login_state()
    assert state is not None
    assert state['logged_in'] is True
    assert state['user_name'] == '二哈'
