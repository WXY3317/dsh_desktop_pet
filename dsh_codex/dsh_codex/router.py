"""按模型名选角色。规则与 CrossPet 钩子里的 character_for_model 对齐。"""

from __future__ import annotations

HOST_DEFAULT_MODEL = {"zcode": "glm", "qwen": "qwen"}


def character_for_model(model: str | None) -> str | None:
    if not model:
        return None
    m = str(model).lower()
    if any(k in m for k in ("glm", "zhipu", "chatglm", "z.ai", "zai-")):
        return "glm"
    if any(k in m for k in ("qwen", "dashscope", "bailian", "tongyi")) or m == "coder-model":
        return "qwen"
    if "kimi" in m or "moonshot" in m:
        return "kimi"
    if "grok" in m:
        return "grok"
    if "deepseek" in m:
        return "deepseek"
    if "claude" in m or "anthropic" in m:
        return "claude"
    if "gemini" in m:
        return "gemini"
    if m.startswith(("gpt", "o1", "o3", "o4", "codex", "chatgpt")) or "openai" in m:
        return "gpt"
    return None


def character_for_url(url: str | None) -> str | None:
    u = (url or "").lower()
    if "deepseek.com" in u:
        return "deepseek"
    if "bigmodel.cn" in u or "z.ai" in u or "zhipu" in u:
        return "glm"
    if "moonshot" in u or "kimi" in u:
        return "kimi"
    if "x.ai" in u:
        return "grok"
    return None
