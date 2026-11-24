"""WorkBuddy（CodeBuddy CLI）对话后端。

通过本机已安装的 WorkBuddy 内置 CLI（或 PATH 中的 workbuddy / codebuddy / cbc）
以非交互流式模式（`-p --output-format stream-json --include-partial-messages`）
执行对话与本机任务，并把回复实时流式回传给桌宠聊天界面。

设计要点：
- 自动探测本机 WorkBuddy 客户端自带的 Node 与 `codebuddy-lite-wb.mjs`，也支持
  独立安装的 `workbuddy` / `codebuddy` CLI 或在设置中手动指定路径。
- 复用 `~/.workbuddy` 配置目录（MCP、技能、插件与设置）及 WorkBuddy/CodeBuddy 登录态。
- 桌宠的 3 档权限（仅可查看 / 工作区内修改 / 完全权限）分别映射到 WorkBuddy 的
  `plan` / `acceptEdits` / `bypassPermissions`，在聊天输入框中也能直接切换。
- 同一会话的多轮对话通过 `--resume <session_id>` 延续上下文；失败时自动回退新会话。
- 图片附件落盘到临时目录并通过 `--add-dir` 授权给 WorkBuddy 的看图/读文件工具。
"""
from __future__ import annotations

import base64
import json
import logging
import os
import shutil
import subprocess
import sys
import threading
import time
import uuid
from pathlib import Path
from typing import Any, Iterator

from .dsh_provider import _first_system_text, _last_user_images, _last_user_text
from .providers import ProviderError, StreamEvent

log = logging.getLogger(__name__)

_PERMISSION_MAP = {
    'read-only': 'plan',
    'workspace-write': 'acceptEdits',
    'danger-full-access': 'bypassPermissions',
}
_IMAGE_EXT_MAP = {
    'image/png': '.png',
    'image/jpeg': '.jpg',
    'image/jpg': '.jpg',
    'image/webp': '.webp',
    'image/gif': '.gif',
    'image/bmp': '.bmp',
}
_IMAGE_CACHE_DIR = Path.home() / '.dsh-pet' / 'workbuddy-images'
_IMAGE_MAX_AGE_SECONDS = 24 * 3600
_SCRIPT_SUFFIXES = ('.mjs', '.js', '.cjs')


def map_permission_mode(mode: str) -> str:
    """把桌宠统一权限档位映射到 WorkBuddy CLI 的 `--permission-mode` 值。"""
    return _PERMISSION_MAP.get(str(mode or '').strip().lower(), 'acceptEdits')


def _candidate_cli_scripts() -> list[Path]:
    """返回常见平台上 WorkBuddy 客户端内置 CLI 脚本的候选路径。"""
    home = Path.home()
    candidates: list[Path] = []
    if sys.platform == 'win32':
        local_app = os.environ.get('LOCALAPPDATA') or str(home / 'AppData' / 'Local')
        program_files = os.environ.get('ProgramFiles') or r'C:\Program Files'
        candidates.extend([
            Path(local_app) / 'Programs' / 'WorkBuddy' / 'resources' / 'app.asar.unpacked' / 'cli' / 'dist' / 'codebuddy-lite-wb.mjs',
            home / 'AppData' / 'Local' / 'Programs' / 'WorkBuddy' / 'resources' / 'app.asar.unpacked' / 'cli' / 'dist' / 'codebuddy-lite-wb.mjs',
            Path(program_files) / 'WorkBuddy' / 'resources' / 'app.asar.unpacked' / 'cli' / 'dist' / 'codebuddy-lite-wb.mjs',
        ])
    elif sys.platform == 'darwin':
        candidates.extend([
            Path('/Applications/WorkBuddy.app/Contents/Resources/app.asar.unpacked/cli/dist/codebuddy-lite-wb.mjs'),
            home / 'Applications' / 'WorkBuddy.app' / 'Contents' / 'Resources' / 'app.asar.unpacked' / 'cli' / 'dist' / 'codebuddy-lite-wb.mjs',
        ])
    else:
        candidates.extend([
            Path('/opt/WorkBuddy/resources/app.asar.unpacked/cli/dist/codebuddy-lite-wb.mjs'),
            Path('/usr/lib/workbuddy/resources/app.asar.unpacked/cli/dist/codebuddy-lite-wb.mjs'),
            home / '.local' / 'share' / 'WorkBuddy' / 'resources' / 'app.asar.unpacked' / 'cli' / 'dist' / 'codebuddy-lite-wb.mjs',
        ])
    return candidates


def resolve_node_executable(workbuddy_home: Path | None = None) -> str:
    """优先使用 WorkBuddy 自带的 Node.js，找不到时回退系统 PATH 中的 `node`。"""
    wb_home = workbuddy_home or (Path.home() / '.workbuddy')
    versions_dir = wb_home / 'binaries' / 'node' / 'versions'
    exe_names = ('node.exe', 'node') if sys.platform == 'win32' else ('bin/node', 'node')

    if versions_dir.is_dir():
        current_file = versions_dir / 'current'
        if current_file.is_file():
            try:
                version = current_file.read_text(encoding='utf-8', errors='ignore').strip()
            except OSError:
                version = ''
            if version:
                for rel in exe_names:
                    candidate = versions_dir / version / rel
                    if candidate.is_file():
                        return str(candidate)
        for child in sorted(versions_dir.iterdir(), key=lambda p: p.name, reverse=True):
            if not child.is_dir():
                continue
            for rel in exe_names:
                candidate = child / rel
                if candidate.is_file():
                    return str(candidate)

    node = shutil.which('node')
    if node:
        return node
    raise ProviderError('未找到 Node.js 运行时，无法启动 WorkBuddy CLI。请确认已完整安装 WorkBuddy 或 Node.js。')


def resolve_workbuddy_command(custom_bin: str = '') -> list[str]:
    """解析用于启动 WorkBuddy CLI 的命令前缀。"""
    custom = str(custom_bin or '').strip()
    if custom:
        expanded = Path(os.path.expandvars(custom)).expanduser()
        if expanded.is_file():
            if expanded.suffix.lower() in _SCRIPT_SUFFIXES:
                return [resolve_node_executable(), str(expanded)]
            return [str(expanded)]
        found = shutil.which(custom)
        if found:
            found_path = Path(found)
            if found_path.suffix.lower() in _SCRIPT_SUFFIXES:
                return [resolve_node_executable(), str(found_path)]
            return [found]
        raise ProviderError(f'找不到指定的 WorkBuddy CLI 路径：{custom}')

    for script in _candidate_cli_scripts():
        if script.is_file():
            return [resolve_node_executable(), str(script)]

    for name in ('workbuddy', 'codebuddy', 'cbc'):
        found = shutil.which(name)
        if found:
            return [found]

    raise ProviderError(
        '未检测到本机 WorkBuddy / CodeBuddy CLI。'
        '请先安装 WorkBuddy 客户端或 CodeBuddy CLI，或在设置中填写 WorkBuddy CLI 路径。'
    )


def _build_env(config) -> dict[str, str]:
    """构造子进程环境变量：接入 ~/.workbuddy 配置并在显式提供时透传凭据。"""
    env = os.environ.copy()
    wb_dir = Path.home() / '.workbuddy'
    if wb_dir.is_dir():
        env.setdefault('WORKBUDDY_CONFIG_DIR', str(wb_dir))
        env.setdefault('CODEBUDDY_CONFIG_DIR', str(wb_dir))

    api_key = str(getattr(config, 'api_key', '') or '').strip()
    base_url = str(getattr(config, 'base_url', '') or '').strip()
    # 避免用户从 DeepSeek Provider 直接切换下拉框时把 DeepSeek Key/URL 误传给 WorkBuddy SaaS
    is_deepseek_default = 'deepseek.com' in base_url.lower()
    if api_key and not is_deepseek_default:
        env.setdefault('CODEBUDDY_API_KEY', api_key)
        env.setdefault('CODEBUDDY_AUTH_TOKEN', api_key)
    if base_url and not is_deepseek_default:
        env.setdefault('CODEBUDDY_BASE_URL', base_url)
    return env


def _subprocess_creation_flags() -> int:
    if sys.platform == 'win32':
        return int(getattr(subprocess, 'CREATE_NO_WINDOW', 0x08000000))
    return 0


def _cleanup_old_images(directory: Path) -> None:
    try:
        cutoff = time.time() - _IMAGE_MAX_AGE_SECONDS
        for item in directory.iterdir():
            if item.is_file() and item.stat().st_mtime < cutoff:
                item.unlink(missing_ok=True)
    except OSError:
        pass


def _save_temp_images(images: list[dict[str, str]], cache_dir: Path | None = None) -> list[Path]:
    """把多模态图片块写入临时文件，供 WorkBuddy CLI 用图片工具读取。"""
    if not images:
        return []
    target_dir = cache_dir or _IMAGE_CACHE_DIR
    target_dir.mkdir(parents=True, exist_ok=True)
    _cleanup_old_images(target_dir)
    saved: list[Path] = []
    for item in images:
        data = str(item.get('data') or '').strip()
        if not data:
            continue
        mime = str(item.get('mimeType') or 'image/png').strip().lower()
        ext = _IMAGE_EXT_MAP.get(mime, '.png')
        try:
            raw = base64.b64decode(data)
        except Exception:
            continue
        out_path = target_dir / f'wb-{uuid.uuid4().hex[:12]}{ext}'
        out_path.write_bytes(raw)
        saved.append(out_path)
    return saved


def _extract_assistant_text(event: dict[str, Any]) -> str:
    message = event.get('message')
    if not isinstance(message, dict):
        return ''
    content = message.get('content')
    if not isinstance(content, list):
        return ''
    parts: list[str] = []
    for block in content:
        if isinstance(block, dict) and block.get('type') == 'text':
            text = block.get('text')
            if isinstance(text, str) and text:
                parts.append(text)
    return ''.join(parts)


def _format_workbuddy_error(raw_error: str) -> str:
    msg = str(raw_error or '').strip()
    low = msg.lower()
    if 'authentication required' in low or 'authentication failed' in low or '/login' in low:
        return (
            'WorkBuddy 尚未登录或登录已过期。'
            '请在「桌宠设置 → AI 与对话 → WorkBuddy 设置」点击「账号登录…」并在浏览器中完成授权，'
            '或配置有效的 WorkBuddy Auth Token / API Key。'
        )
    return f'WorkBuddy 执行失败：{msg or "未知错误"}'


class _ProcessHandle:
    """放进 response_holder，供 ChatService.cancel_response() 立即终止在飞子进程。"""

    def __init__(self, proc: subprocess.Popen) -> None:
        self._proc = proc
        self._closed = False

    def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        try:
            if self._proc.poll() is None:
                self._proc.terminate()
                try:
                    self._proc.wait(timeout=2.0)
                except subprocess.TimeoutExpired:
                    self._proc.kill()
        except Exception:
            log.debug('Failed to terminate WorkBuddy subprocess', exc_info=True)


WORKBUDDY_AUTH_METHODS = (
    ('internal', '微信登录（国内版，推荐）'),
    ('external', 'Google / GitHub 登录（国际版）'),
    ('iOA', 'iOA 登录'),
    ('selfhosted', '企业私有部署登录'),
)


def authenticate_workbuddy(
    custom_bin: str = '',
    method_id: str = 'internal',
    *,
    timeout: float = 180.0,
    cancel_event: threading.Event | None = None,
) -> tuple[bool, str]:
    """通过 WorkBuddy CLI 的官方 ACP `authenticate` 协议拉起浏览器 OAuth 登录。

    WorkBuddy 客户端内置的 `codebuddy-lite-wb.mjs` 是无 TUI 的 headless 包，直接运行
    不会进入交互终端，但支持 `--serve --acp` 暴露标准 ACP JSON-RPC 认证流程，登录成功
    后会把凭据保存到 `~/.workbuddy`。
    """
    try:
        base_cmd = resolve_workbuddy_command(custom_bin)
    except Exception as exc:
        return False, str(exc)

    env = os.environ.copy()
    wb_dir = Path.home() / '.workbuddy'
    if wb_dir.is_dir():
        env.setdefault('WORKBUDDY_CONFIG_DIR', str(wb_dir))
        env.setdefault('CODEBUDDY_CONFIG_DIR', str(wb_dir))

    try:
        proc = subprocess.Popen(
            [*base_cmd, '--serve', '--acp'],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding='utf-8',
            errors='replace',
            bufsize=1,
            env=env,
            creationflags=_subprocess_creation_flags(),
        )
    except OSError as exc:
        return False, f'无法启动 WorkBuddy 登录服务：{exc}'

    handle = _ProcessHandle(proc)
    lines_queue: list[str] = []
    cond = threading.Condition()
    eof = {'stdout': False}

    def _read_stdout() -> None:
        try:
            assert proc.stdout is not None
            for raw in proc.stdout:
                with cond:
                    lines_queue.append(raw.strip())
                    cond.notify_all()
        except Exception:
            pass
        finally:
            with cond:
                eof['stdout'] = True
                cond.notify_all()

    stderr_lines: list[str] = []

    def _read_stderr() -> None:
        try:
            assert proc.stderr is not None
            for raw in proc.stderr:
                if len(stderr_lines) < 30:
                    stderr_lines.append(raw.rstrip())
        except Exception:
            pass

    threading.Thread(target=_read_stdout, daemon=True, name='wb-acp-auth-out').start()
    threading.Thread(target=_read_stderr, daemon=True, name='wb-acp-auth-err').start()

    def _send(obj: dict[str, Any]) -> None:
        assert proc.stdin is not None
        proc.stdin.write(json.dumps(obj, ensure_ascii=False) + '\n')
        proc.stdin.flush()

    def _next_line(deadline: float) -> str | None:
        with cond:
            while not lines_queue and not eof['stdout']:
                if cancel_event is not None and cancel_event.is_set():
                    return None
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    return None
                cond.wait(timeout=min(0.25, remaining))
            if lines_queue:
                return lines_queue.pop(0)
            return None

    try:
        start = time.monotonic()
        init_deadline = start + min(timeout, 25.0)
        init_sent = False

        # 等待 HTTP+ACP 启动就绪后发送 initialize（若超时 2.5s 未看到横幅也主动发）
        banner_deadline = start + 2.5
        while time.monotonic() < banner_deadline:
            line = _next_line(banner_deadline)
            if line is None:
                break
            if 'Press Ctrl+C' in line or 'Endpoint' in line:
                break

        if cancel_event is not None and cancel_event.is_set():
            return False, '已取消 WorkBuddy 登录。'

        _send({
            'jsonrpc': '2.0',
            'id': 1,
            'method': 'initialize',
            'params': {
                'protocolVersion': 1,
                'clientCapabilities': {},
                'clientInfo': {'name': 'dsh-pet', 'version': '1.0.0'},
            },
        })
        init_sent = True

        # 等待 initialize 响应
        init_ok = False
        while time.monotonic() < init_deadline:
            if cancel_event is not None and cancel_event.is_set():
                return False, '已取消 WorkBuddy 登录。'
            line = _next_line(init_deadline)
            if line is None:
                if eof['stdout']:
                    break
                continue
            if not line.startswith('{'):
                continue
            try:
                msg = json.loads(line)
            except ValueError:
                continue
            if msg.get('id') == 1:
                if msg.get('error'):
                    return False, f"WorkBuddy 初始化登录失败：{msg['error']}"
                init_ok = True
                break

        if not init_ok:
            err = '\n'.join(stderr_lines).strip()[:240]
            return False, f'WorkBuddy 登录服务启动超时：{err or "未收到初始化响应"}'

        # 发送 authenticate 请求（会自动拉起默认浏览器完成登录）
        _send({
            'jsonrpc': '2.0',
            'id': 2,
            'method': 'authenticate',
            'params': {'methodId': method_id or 'internal'},
        })

        auth_deadline = time.monotonic() + timeout
        while time.monotonic() < auth_deadline:
            if cancel_event is not None and cancel_event.is_set():
                return False, '已取消 WorkBuddy 登录。'
            line = _next_line(auth_deadline)
            if line is None:
                if eof['stdout']:
                    break
                continue
            if not line.startswith('{'):
                continue
            try:
                msg = json.loads(line)
            except ValueError:
                continue
            if msg.get('id') == 2:
                if msg.get('error'):
                    err_obj = msg['error']
                    err_msg = err_obj.get('message', str(err_obj)) if isinstance(err_obj, dict) else str(err_obj)
                    return False, f'WorkBuddy 登录失败：{err_msg}'
                result = msg.get('result') or {}
                meta = result.get('_meta') if isinstance(result, dict) else None
                info = meta.get('codebuddy.ai/userinfo') if isinstance(meta, dict) else None
                user_name = ''
                if isinstance(info, dict):
                    user_name = str(info.get('userNickname') or info.get('userName') or info.get('userId') or '').strip()
                suffix = f'（账号：{user_name}）' if user_name else ''
                return True, f'WorkBuddy 登录成功{suffix}，现在可以直接开始对话！'

        if cancel_event is not None and cancel_event.is_set():
            return False, '已取消 WorkBuddy 登录。'
        if not init_sent:
            return False, 'WorkBuddy 登录服务未能就绪。'
        return False, 'WorkBuddy 登录等待超时，请重试并在弹出的浏览器页面里点击确认授权。'
    except OSError as exc:
        return False, f'WorkBuddy 登录通信失败：{exc}'
    finally:
        handle.close()


def launch_workbuddy_login_terminal(custom_bin: str = '') -> None:
    """兼容旧入口：保留名称，优先通过浏览器 ACP 登录，请使用 authenticate_workbuddy()。"""
    ok, msg = authenticate_workbuddy(custom_bin=custom_bin)
    if not ok:
        raise ProviderError(msg)


def probe_workbuddy(config, timeout: float = 20.0) -> tuple[bool, str]:
    """验证本机 WorkBuddy CLI 是否可用以及账号是否已登录。"""
    try:
        base_cmd = resolve_workbuddy_command(getattr(config, 'workbuddy_bin', ''))
    except Exception as exc:
        return False, str(exc)

    env = _build_env(config)
    flags = _subprocess_creation_flags()
    version = ''
    try:
        ver_proc = subprocess.run(
            [*base_cmd, '--version'],
            capture_output=True,
            text=True,
            encoding='utf-8',
            errors='replace',
            timeout=min(timeout, 10.0),
            env=env,
            creationflags=flags,
        )
        version = (ver_proc.stdout or ver_proc.stderr or '').strip().splitlines()[0] if (ver_proc.stdout or ver_proc.stderr or '').strip() else ''
    except Exception as exc:
        return False, f'WorkBuddy CLI 启动失败：{exc}'

    workspace = str(getattr(config, 'workbuddy_workspace', '') or getattr(config, 'dsh_workspace', '') or '').strip()
    cwd = workspace if workspace and Path(workspace).is_dir() else str(Path.home())
    probe_cmd = [*base_cmd, '-p', '--output-format', 'stream-json', '--verbose', '--permission-mode', 'plan']
    wb_model = str(getattr(config, 'workbuddy_model', '') or '').strip()
    if wb_model and wb_model.lower() != 'auto':
        probe_cmd.extend(['--model', wb_model])

    try:
        proc = subprocess.run(
            probe_cmd,
            input='请只回复 OK',
            capture_output=True,
            text=True,
            encoding='utf-8',
            errors='replace',
            timeout=timeout,
            cwd=cwd,
            env=env,
            creationflags=flags,
        )
    except subprocess.TimeoutExpired:
        ver_suffix = f'（v{version}）' if version else ''
        return False, f'WorkBuddy CLI{ver_suffix} 响应超时（>{int(timeout)}s），请检查网络或稍后重试。'
    except Exception as exc:
        return False, f'WorkBuddy CLI 探测失败：{exc}'

    result_error = ''
    got_success = False
    for line in (proc.stdout or '').splitlines():
        line = line.strip()
        if not line.startswith('{'):
            continue
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if event.get('type') == 'result':
            if event.get('is_error'):
                errors = event.get('errors')
                if isinstance(errors, list) and errors:
                    result_error = str(errors[0])
                else:
                    result_error = str(event.get('result') or '未知错误')
            else:
                got_success = True

    ver_suffix = f'（v{version}）' if version else ''
    if got_success:
        return True, f'WorkBuddy 连接成功{ver_suffix}'
    if result_error:
        low = result_error.lower()
        if 'authentication required' in low or 'authentication failed' in low or '/login' in low:
            return False, (
                f'已检测到 WorkBuddy CLI{ver_suffix}，但尚未登录。'
                '请点击下方「账号登录…」在浏览器中完成授权。'
            )
        return False, f'WorkBuddy 连接失败{ver_suffix}：{result_error}'
    if proc.returncode == 0:
        return True, f'WorkBuddy CLI 就绪{ver_suffix}'
    stderr = (proc.stderr or '').strip()[:240]
    return False, f'WorkBuddy CLI 返回异常退出码 {proc.returncode}：{stderr or "无输出"}'


class WorkBuddyProvider:
    """把桌宠对话转交给本机 WorkBuddy（CodeBuddy CLI）执行。"""

    def __init__(self) -> None:
        self._lock = threading.RLock()
        self._session_map: dict[str, str] = {}
        self._active_procs: set[subprocess.Popen] = set()

    def shutdown(self) -> None:
        with self._lock:
            procs = list(self._active_procs)
        for proc in procs:
            _ProcessHandle(proc).close()

    def _build_command(
        self,
        base_cmd: list[str],
        config,
        *,
        resume_id: str = '',
        extra_dirs: list[Path] | None = None,
    ) -> list[str]:
        perm = map_permission_mode(getattr(config, 'dsh_permission_mode', 'workspace-write'))
        cmd = [
            *base_cmd,
            '-p',
            '--output-format', 'stream-json',
            '--verbose',
            '--include-partial-messages',
            '--permission-mode', perm,
        ]
        wb_model = str(getattr(config, 'workbuddy_model', '') or '').strip()
        if wb_model and wb_model.lower() != 'auto':
            cmd.extend(['--model', wb_model])
        if resume_id:
            cmd.extend(['--resume', resume_id])
        for folder in (extra_dirs or ()):
            cmd.extend(['--add-dir', str(folder)])
        return cmd

    def _run_once(
        self,
        cmd: list[str],
        prompt_text: str,
        cwd: str,
        env: dict[str, str],
        cancel_event: threading.Event,
        response_holder: list | None,
    ) -> Iterator[tuple[str, Any]]:
        """运行一次 WorkBuddy CLI，产出 ('session', id) / ('delta', text) / ('reasoning', text) / ('done', None)。"""
        try:
            proc = subprocess.Popen(
                cmd,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                cwd=cwd,
                env=env,
                text=True,
                encoding='utf-8',
                errors='replace',
                bufsize=1,
                creationflags=_subprocess_creation_flags(),
            )
        except OSError as exc:
            raise ProviderError(f'无法启动 WorkBuddy CLI：{exc}') from exc

        handle = _ProcessHandle(proc)
        if response_holder is not None:
            response_holder.append(handle)
        with self._lock:
            self._active_procs.add(proc)

        stderr_lines: list[str] = []

        def _drain_stderr() -> None:
            if proc.stderr is None:
                return
            try:
                for line in proc.stderr:
                    if len(stderr_lines) < 40:
                        stderr_lines.append(line.rstrip())
            except Exception:
                pass

        stderr_thread = threading.Thread(target=_drain_stderr, daemon=True, name='workbuddy-stderr')
        stderr_thread.start()

        emitted_text = False
        fallback_assistant_text = ''
        result_error = ''
        saw_result = False
        try:
            if proc.stdin is not None:
                try:
                    proc.stdin.write(prompt_text)
                    proc.stdin.close()
                except OSError:
                    pass

            assert proc.stdout is not None
            for raw_line in proc.stdout:
                if cancel_event.is_set():
                    handle.close()
                    return
                line = raw_line.strip()
                if not line or not line.startswith('{'):
                    continue
                try:
                    event = json.loads(line)
                except ValueError:
                    continue
                if not isinstance(event, dict):
                    continue

                sid = str(event.get('session_id') or '').strip()
                if sid:
                    yield ('session', sid)

                etype = str(event.get('type') or '')
                if etype == 'stream_event':
                    inner = event.get('event')
                    if isinstance(inner, dict) and inner.get('type') == 'content_block_delta':
                        delta = inner.get('delta')
                        if isinstance(delta, dict):
                            dtype = delta.get('type')
                            if dtype == 'text_delta' and delta.get('text'):
                                emitted_text = True
                                yield ('delta', str(delta['text']))
                            elif dtype == 'thinking_delta' and delta.get('thinking'):
                                yield ('reasoning', str(delta['thinking']))
                    continue

                if etype == 'assistant':
                    text = _extract_assistant_text(event)
                    if text:
                        fallback_assistant_text = text
                    continue

                if etype == 'result':
                    saw_result = True
                    if event.get('is_error'):
                        errors = event.get('errors')
                        if isinstance(errors, list) and errors:
                            result_error = str(errors[0])
                        else:
                            result_error = str(event.get('result') or fallback_assistant_text or '未知错误')
                    elif not emitted_text:
                        final_text = str(event.get('result') or fallback_assistant_text or '')
                        if final_text:
                            emitted_text = True
                            yield ('delta', final_text)
                    continue

            proc.wait()
            stderr_thread.join(timeout=1.0)
        finally:
            handle.close()
            with self._lock:
                self._active_procs.discard(proc)

        if cancel_event.is_set():
            return
        if result_error:
            raise ProviderError(_format_workbuddy_error(result_error))
        if not saw_result and not emitted_text and fallback_assistant_text:
            yield ('delta', fallback_assistant_text)
            emitted_text = True
        if proc.returncode not in (0, None) and not emitted_text:
            err = '\n'.join(stderr_lines).strip()[:300]
            raise ProviderError(f'WorkBuddy CLI 退出异常（code {proc.returncode}）：{err or "无错误详情"}')

    def stream(
        self,
        messages: list[dict[str, Any]],
        config,
        cancel_event: threading.Event,
        response_holder: list | None = None,
    ) -> Iterator[str | StreamEvent]:
        base_cmd = resolve_workbuddy_command(getattr(config, 'workbuddy_bin', ''))
        prompt = _last_user_text(messages)
        images = _last_user_images(messages)
        if not prompt and not images:
            raise ProviderError('WorkBuddy 后端需要一条非空的用户消息。')

        saved_images = _save_temp_images(images)
        extra_dirs = [saved_images[0].parent] if saved_images else []
        if saved_images:
            paths_note = '\n'.join(f'- {p}' for p in saved_images)
            prompt = (
                f'{prompt or "请查看并分析这些图片。"}\n\n'
                f'附带图片本地路径（请用看图/读文件工具查看后结合回答）：\n{paths_note}'
            )

        workspace = str(getattr(config, 'workbuddy_workspace', '') or getattr(config, 'dsh_workspace', '') or '').strip()
        cwd = workspace if workspace and Path(workspace).is_dir() else str(Path.home())
        env = _build_env(config)

        pet_session_id = str(getattr(config, 'dsh_session_id', '') or '').strip()
        with self._lock:
            resume_id = self._session_map.get(pet_session_id, '') if pet_session_id else ''

        system_prompt = _first_system_text(messages)
        full_prompt = prompt
        if system_prompt and not resume_id:
            full_prompt = f'{system_prompt}\n\n---\n\n用户消息：{prompt}'

        def _dispatch(target_resume: str, text_to_send: str) -> Iterator[str | StreamEvent]:
            cmd = self._build_command(base_cmd, config, resume_id=target_resume, extra_dirs=extra_dirs)
            for kind, payload in self._run_once(cmd, text_to_send, cwd, env, cancel_event, response_holder):
                if kind == 'session':
                    if pet_session_id and payload:
                        with self._lock:
                            self._session_map[pet_session_id] = str(payload)
                elif kind == 'delta':
                    yield str(payload)
                elif kind == 'reasoning':
                    yield StreamEvent('reasoning', str(payload))

        try:
            yield from _dispatch(resume_id, full_prompt)
        except ProviderError as exc:
            # 仅当 --resume 旧会话失效（尚未输出正文、且非登录错误）时，清缓存重开一轮新会话
            msg_low = str(exc).lower()
            if resume_id and '尚未登录' not in str(exc) and 'authentication' not in msg_low and not cancel_event.is_set():
                log.warning('WorkBuddy resume session %s failed (%s); retrying fresh session', resume_id, exc)
                if pet_session_id:
                    with self._lock:
                        self._session_map.pop(pet_session_id, None)
                fresh_prompt = f'{system_prompt}\n\n---\n\n用户消息：{prompt}' if system_prompt else prompt
                yield from _dispatch('', fresh_prompt)
            else:
                raise
