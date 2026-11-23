"""DeepSeek Harness (DSH) 对话后端。

与 OpenAICompatibleProvider 的差别：本 Provider 不直接调用 Chat Completions，
而是把用户消息交给本机的 DSH Agent，由它使用自己的工具链（bash / 文件 /
浏览器 / Computer Use）完成任务，再把最终答复回传给桌宠聊天界面。

设计要点：
- DSH Python SDK 是**可选依赖**：没装时给出明确提示，不影响其它 Provider。
- SDK 的 run() 同步阻塞，审批与事件通知分别在独立线程，靠 queue 汇入生成器。
- DSH 自己维护会话历史；桌宠侧仍照常落盘自己的 ChatSession，两边按 session_id 对齐。
- 取消/停止：close() 掉 harness 子进程，使阻塞中的 run() 抛错退出。
"""
from __future__ import annotations

import logging
import queue
import sys
import threading
import uuid
from pathlib import Path
from typing import Any, Iterator

from .providers import ProviderError, StreamEvent

log = logging.getLogger(__name__)

_SENTINEL = object()
_PERMISSION_MODES = ('read-only', 'workspace-write', 'danger-full-access')
_DEFAULT_HOME = str(Path.home() / '.dsh-pet' / 'harness-home')
# DSH runtime 的多模态能力表认官方规范名 deepseek-flash / deepseek-v4-pro；
# 旧别名 deepseek-v4-flash 会被 DSH 判成纯文本模型并把图片替换成 SHA-256 占位。
_DEEPSEEK_OFFICIAL_MODEL_ALIASES = {
    'deepseek-v4-flash': 'deepseek-flash',
    'deepseek-v4-flash-vision-exp': 'deepseek-flash',
}


def _normalize_dsh_model(provider: str, model: str, base_url: str = '') -> str:
    cleaned = str(model or '').strip() or 'deepseek-flash'
    is_official = (provider or '').strip().lower() == 'deepseek-official' and (
        not base_url or 'deepseek.com' in base_url.lower()
    )
    if is_official:
        return _DEEPSEEK_OFFICIAL_MODEL_ALIASES.get(cleaned.lower(), cleaned)
    return cleaned


def _load_sdk(sdk_path: str = ''):
    """按需导入 DSH Python SDK；支持从本地源码目录加载。

    返回模块对象，缺失时抛出带安装指引的 ProviderError。
    """
    if sdk_path:
        src = Path(sdk_path).expanduser()
        if (src / 'src').is_dir():
            src = src / 'src'
        text = str(src.resolve())
        if text not in sys.path:
            sys.path.insert(0, text)
    try:
        import deepseek_harness  # noqa: PLC0415 - 可选依赖，必须延迟导入
    except ImportError as exc:
        raise ProviderError(
            '未安装 DSH Python SDK。请先安装 deepseek-harness-sdk，'
            '或在设置里填写 DSH SDK 源码目录（deepseek-harness/python/sdk）。'
        ) from exc
    return deepseek_harness


def _last_user_text(messages: list[dict[str, Any]]) -> str:
    """取最后一条用户消息的纯文本；多模态消息取 text 块。"""
    for message in reversed(messages):
        if not isinstance(message, dict) or message.get('role') != 'user':
            continue
        content = message.get('content')
        if isinstance(content, str):
            return content.strip()
        if isinstance(content, list):
            parts = []
            for block in content:
                if isinstance(block, dict) and block.get('type') == 'text':
                    parts.append(str(block.get('text') or ''))
            return '\n'.join(parts).strip()
    return ''


def _last_user_images(messages: list[dict[str, Any]]) -> list[dict[str, str]]:
    """提取最后一条用户消息里的图片块，转成 DSH SDK contentBlocks 格式。"""
    for message in reversed(messages):
        if not isinstance(message, dict) or message.get('role') != 'user':
            continue
        content = message.get('content')
        if not isinstance(content, list):
            return []
        images: list[dict[str, str]] = []
        for block in content:
            if not isinstance(block, dict):
                continue
            btype = block.get('type')
            if btype == 'image' and block.get('data'):
                images.append({
                    'type': 'image',
                    'data': str(block['data']),
                    'mimeType': str(block.get('mimeType') or 'image/png'),
                })
                continue
            if btype != 'image_url':
                continue
            img = block.get('image_url')
            url = str(img.get('url') if isinstance(img, dict) else (img or '')).strip()
            if not url.startswith('data:') or ';base64,' not in url:
                continue
            header, encoded = url.split(';base64,', 1)
            mime = header[5:].strip() or 'image/png'
            if encoded:
                images.append({'type': 'image', 'data': encoded, 'mimeType': mime})
        return images
    return []


def _first_system_text(messages: list[dict[str, Any]]) -> str:
    for message in messages:
        if isinstance(message, dict) and message.get('role') == 'system':
            content = message.get('content')
            if isinstance(content, str):
                return content.strip()
            if isinstance(content, list):
                return '\n'.join(
                    str(block.get('text') or '')
                    for block in content
                    if isinstance(block, dict) and block.get('type') == 'text'
                ).strip()
    return ''


def _event_text(event: dict) -> str:
    """从 assistant/message 事件里取出文本（兼容 data.message.content 与 data.content）。"""
    data = event.get('data')
    if not isinstance(data, dict):
        return ''
    message = data.get('message')
    content = message.get('content') if isinstance(message, dict) else data.get('content')
    if not isinstance(content, list):
        return ''
    return ''.join(
        str(block.get('text') or '')
        for block in content
        if isinstance(block, dict) and block.get('type') == 'text'
    )


def _tool_names(event: dict) -> list[str]:
    data = event.get('data')
    if not isinstance(data, dict):
        return []
    message = data.get('message')
    content = message.get('content') if isinstance(message, dict) else data.get('content')
    names = []
    if isinstance(content, list):
        for block in content:
            if isinstance(block, dict) and block.get('type') == 'tool-call' and block.get('name'):
                names.append(str(block['name']))
    if data.get('name') and event.get('type') == 'tool/call':
        names.append(str(data['name']))
    return names


class _DshRuntimeHandle:
    """放进 response_holder，供 ChatService.cancel_response() 中断在飞请求。"""

    def __init__(self, provider: 'DshProvider', key: str) -> None:
        self._provider = provider
        self._key = key
        self._closed = False

    def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        self._provider._dispose(self._key)


class DshProvider:
    """把桌宠对话转交给本机 DSH Agent 执行。"""

    def __init__(self) -> None:
        self._lock = threading.RLock()
        self._harnesses: dict[str, Any] = {}
        self._loaded_sessions: dict[str, set[str]] = {}
        self._session_aliases: dict[str, str] = {}
        self._sdk = None
        self._sdk_path = ''

    # ---------------------------------------------------------------- 配置解析
    @staticmethod
    def _config_value(config, name: str, default: str = '') -> str:
        return str(getattr(config, name, default) or default).strip()

    def _sdk_for(self, config) -> Any:
        path = self._config_value(config, 'dsh_sdk_path')
        with self._lock:
            if self._sdk is None or path != self._sdk_path:
                self._sdk = _load_sdk(path)
                self._sdk_path = path
            return self._sdk

    def _harness_for(self, config, sdk) -> tuple[Any, str]:
        """按连接参数缓存 harness 实例，避免每次对话都重启 Node 运行时。"""
        home = self._config_value(config, 'dsh_home', _DEFAULT_HOME)
        workspace = self._config_value(config, 'dsh_workspace') or str(Path.home())
        provider = self._config_value(config, 'dsh_provider', 'deepseek-official')
        base_url = self._config_value(config, 'base_url')
        model = _normalize_dsh_model(provider, self._config_value(config, 'model', 'deepseek-flash'), base_url)
        bin_path = self._config_value(config, 'dsh_bin')
        mode = self._config_value(config, 'dsh_permission_mode', 'workspace-write')
        if mode not in _PERMISSION_MODES:
            mode = 'workspace-write'
        profile = self._config_value(config, 'dsh_profile', 'sdk-minimal')
        if profile not in ('sdk', 'sdk-minimal'):
            profile = 'sdk-minimal'
        api_key = self._config_value(config, 'api_key')

        key = '\x00'.join((home, workspace, provider, model, bin_path, mode, profile, api_key, base_url))
        with self._lock:
            harness = self._harnesses.get(key)
            if harness is not None:
                return harness, key
            # 切换权限档位 / 模型 / 工作目录时，必须先关闭旧 harness 释放对 dsh_home
            # 会话的写锁（active write handle），否则新 harness resume_session 会撞锁。
            for old_key in list(self._harnesses):
                self._dispose(old_key)
            env = {'DSH_PERMISSION_MODE': mode}
            kwargs: dict[str, Any] = {
                'cwd': workspace,
                'dsh_home': home,
                'provider': provider,
                'model': model,
                'profile': profile,
                'approval_requests': True,
                'env': env,
            }
            if bin_path:
                kwargs['dsh_bin'] = bin_path
            if api_key:
                kwargs['api_key'] = api_key
            # DeepSeek 官方默认地址交给 SDK/环境处理；仅自定义端点才显式传入。
            if base_url and 'deepseek.com' not in base_url.lower():
                kwargs['base_url'] = base_url
            try:
                harness = sdk.DeepSeekHarness(**kwargs)
                harness.start()
            except Exception as exc:
                raise ProviderError(f'启动 DSH 运行时失败：{exc}') from exc
            self._harnesses[key] = harness
            self._loaded_sessions[key] = set()
            return harness, key

    def _dispose(self, key: str) -> None:
        with self._lock:
            harness = self._harnesses.pop(key, None)
            self._loaded_sessions.pop(key, None)
        if harness is None:
            return
        try:
            harness.close()
        except Exception:
            log.debug('Failed to close DSH harness', exc_info=True)

    def shutdown(self) -> None:
        for key in list(self._harnesses):
            self._dispose(key)

    # ---------------------------------------------------------------- 审批
    def _approval_loop(self, harness, config, cancel: threading.Event) -> None:
        """独立线程排空 SDK 的审批请求，桥到桌宠现有的确认弹窗。"""
        client = harness.client
        sdk = self._sdk
        while not cancel.is_set():
            try:
                request = client.next_request()
            except Exception:
                return
            try:
                if request.method != 'approval/request':
                    client.respond_error(request.id, code=-32601, message='Unsupported client request')
                    continue
                approval = sdk.ApprovalRequestParams.model_validate(request.payload)
                title = '允许 DSH 操作电脑？'
                detail = f"工具：{approval.toolName}\n会话：{approval.sessionId}"
                if approval.reason:
                    detail += f"\n原因：{approval.reason}"
                approve = getattr(config, 'host_tool_approval', None)
                allowed = bool(callable(approve) and approve(title, detail))
                client.respond(request.id, {'outcome': 'allowed-once' if allowed else 'rejected'})
            except Exception as exc:
                log.warning('DSH approval handling failed: %s', exc, exc_info=True)
                try:
                    client.respond(request.id, {'outcome': 'rejected'})
                except Exception:
                    return

    # ---------------------------------------------------------------- 主流程
    def stream(
        self,
        messages: list[dict[str, Any]],
        config,
        cancel_event: threading.Event,
        response_holder: list | None = None,
    ) -> Iterator[str | StreamEvent]:
        sdk = self._sdk_for(config)
        prompt = _last_user_text(messages)
        images = _last_user_images(messages)
        if not prompt and not images:
            raise ProviderError('DSH 后端需要一条非空的用户消息。')

        harness, key = self._harness_for(config, sdk)
        if response_holder is not None:
            response_holder.append(_DshRuntimeHandle(self, key))

        session_id = self._config_value(config, 'dsh_session_id') or 'pet-default'
        session_id = f'pet-{session_id}'
        # DSH 的 system prompt 由它的 profile composition 决定；桌宠的人设/场景
        # 作为指令前缀随本轮 prompt 一起送，避免为了注入人设而多跑一次模型请求。
        system_prompt = _first_system_text(messages)
        if system_prompt:
            prompt = f'{system_prompt}\n\n---\n\n用户消息：{prompt or "请查看图片。"}'
        run_input: Any = [{'type': 'text', 'text': prompt}, *images] if images else prompt
        events: queue.Queue = queue.Queue()
        result: dict[str, Any] = {}

        def on_notification(notification) -> None:
            if cancel_event.is_set():
                return
            method = getattr(notification, 'method', '')
            if method == 'session.status':
                status = str((notification.payload or {}).get('status') or '')
                if status:
                    log.debug('DSH session status: %s', status)
                return
            if method != 'session.event':
                return
            payload = notification.payload or {}
            event = payload.get('event')
            if not isinstance(event, dict):
                return
            kind = str(event.get('type') or '')
            if kind in ('assistant/message', 'tool/call'):
                tools = _tool_names(event)
                if tools:
                    log.debug('DSH tool call: %s', ', '.join(tools))

        def _is_session_conflict(exc: BaseException) -> bool:
            msg = str(exc).lower()
            return (
                'already exists' in msg
                or 'active write handle' in msg
                or 'already owned' in msg
                or 'occupied' in msg
            )

        def _open_session(target_id: str):
            with self._lock:
                loaded = self._loaded_sessions.setdefault(key, set())
                already_loaded = target_id in loaded
            if already_loaded:
                return harness.start_session(target_id), target_id
            try:
                sess = harness.resume_session(target_id)
                with self._lock:
                    self._loaded_sessions.setdefault(key, set()).add(target_id)
                return sess, target_id
            except Exception as exc:
                if _is_session_conflict(exc):
                    # 外部或残留进程仍占着写锁：切一个新子会话 ID 继续，避免死锁报错。
                    fresh_id = f'{session_id}-{uuid.uuid4().hex[:8]}'
                    log.info('DSH 会话 %s 正被占用，改用新会话 %s', target_id, fresh_id)
                    with self._lock:
                        self._session_aliases[session_id] = fresh_id
                        self._loaded_sessions.setdefault(key, set()).add(fresh_id)
                    return harness.start_session(fresh_id), fresh_id
                with self._lock:
                    self._loaded_sessions.setdefault(key, set()).add(target_id)
                return harness.start_session(target_id), target_id

        def runner() -> None:
            try:
                with self._lock:
                    active_id = self._session_aliases.get(session_id, session_id)
                session, active_id = _open_session(active_id)
                try:
                    result['value'] = session.run(run_input, on_notification=on_notification)
                except Exception as exc:
                    if not _is_session_conflict(exc):
                        raise
                    fresh_id = f'{session_id}-{uuid.uuid4().hex[:8]}'
                    log.info('DSH 运行期会话冲突 %s，自动重试新会话 %s', active_id, fresh_id)
                    with self._lock:
                        self._session_aliases[session_id] = fresh_id
                        self._loaded_sessions.setdefault(key, set()).add(fresh_id)
                    session = harness.start_session(fresh_id)
                    result['value'] = session.run(run_input, on_notification=on_notification)
            except BaseException as exc:  # 取消时 SDK 可能抛 SystemExit 等
                result['error'] = exc
            finally:
                events.put(_SENTINEL)

        worker = threading.Thread(target=runner, name='dsh-chat-run', daemon=True)
        approver = threading.Thread(
            target=self._approval_loop, args=(harness, config, cancel_event),
            name='dsh-chat-approval', daemon=True,
        )
        worker.start()
        approver.start()

        try:
            while True:
                if cancel_event.is_set():
                    self._dispose(key)
                    break
                try:
                    item = events.get(timeout=0.2)
                except queue.Empty:
                    continue
                if item is _SENTINEL:
                    break
                yield item
        finally:
            if worker.is_alive():
                worker.join(timeout=2)
            if not cancel_event.is_set() and 'error' in result:
                exc = result['error']
                raise ProviderError(f'DSH 执行失败：{exc}') from exc
            value = result.get('value')
            if value is not None and not cancel_event.is_set():
                answer = str(getattr(value, 'final_response', '') or '')
                if answer:
                    yield answer
