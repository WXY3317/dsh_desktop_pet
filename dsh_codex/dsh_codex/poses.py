"""把钩子事件、工具名、dsh 六态，收成同一套姿态。"""

from __future__ import annotations

BIG_JOB_TOOLS = 8

ASKING_TOOLS = ("askuserquestion", "request_user_input", "ask_user_question", "ask_user", "ask_question", "clarify")

AGENT_STATE_POSE = {
    "thinking": "thinking",
    "working": "running",
    "attention": "asking",
    "error": "oops",
    "idle": "idle",
    "sleeping": "sleeping",
}

EVENT_POSE = {
    "sessionstart": "idle",
    "userpromptsubmit": "listening",
    "beforeagent": "listening",
    "pretooluse": None,  # 看工具名
    "beforetool": None,
    "posttooluse": "thinking",
    "aftertool": "thinking",
    "posttoolusefailure": "oops",
    "stop": "happy",
    "afteragent": "happy",
    "stopfailure": "oops",
    "interrupt": "surprised",
    "stopcancelled": "surprised",
    "precompact": "compact",
    "precompress": "compact",
    "subagentstart": "delegating",
    "subagentstop": "thinking",
    "beforemodel": "thinking",
    "preinvocation": "thinking",
    "permissionrequest": "asking",
    "sessionend": "sleeping",
}


def pose_for_tool(tool: str) -> str:
    t = (tool or "").lower()
    if t in ASKING_TOOLS:
        return "asking"
    if any(k in t for k in ("image_gen", "imagegen", "generate_image", "video_gen", "draw", "paint")):
        return "drawing"
    if t in ("search_files", "session_search", "read_terminal", "vision_analyze") or "view_image" in t:
        return "reading"
    if t in ("read_url_content",) or t.startswith("browser"):
        return "searching"
    if any(k in t for k in ("read", "grep", "glob", "list", "view", "cat")):
        return "reading"
    if any(k in t for k in ("write", "edit", "patch", "replace", "create")):
        return "writing"
    if any(k in t for k in ("web", "fetch", "browse", "search", "http")):
        return "searching"
    if any(k in t for k in ("agent", "task", "subagent", "delegate")):
        return "delegating"
    return "running"


def pose_for_event(name: str, tool: str = "", *, failed: bool = False, tool_count: int = 0) -> str | None:
    key = (name or "").lower()
    if key in ("pretooluse", "beforetool"):
        return "oops" if failed else pose_for_tool(tool)
    if key in ("posttooluse", "aftertool"):
        return "oops" if failed else "thinking"
    if key in ("stop", "afteragent"):
        if failed:
            return "oops"
        return "proud" if tool_count >= BIG_JOB_TOOLS else "happy"
    if key == "notification":
        return "asking"
    return EVENT_POSE.get(key)


KNOWN_POSES = set(EVENT_POSE.values()) | set(AGENT_STATE_POSE.values()) | {
    "reading", "writing", "running", "searching", "drawing", "delegating",
    "proud", "happy", "oops", "surprised", "asking", "compact", "pat", "drag", "listening", "thinking",
}

_GENERIC_POSES = frozenset({"thinking", "listening", "busy", "working", ""})


def resolve_display_pose(pose: str, tool: str = "", event: str = "") -> str:
    """把 CrossPet 状态收成真正该画的姿态（干活时优先跟工具名）。

    PostToolUse / AfterTool 时文件里常留下 ``tool=reading`` 且 ``pose=thinking``：
    这时应保持思考，不能再被 tool 名拽回 reading（否则 Follow 的 after 排队
    会被每一 tick 盖掉，看起来反应迟钝、卡在工具姿势上）。
    """
    pose = (pose or "idle").strip() or "idle"
    tool = (tool or "").strip()
    event = (event or "").strip()
    el = event.lower()
    post_tool = any(k in el for k in ("posttool", "aftertool", "subagentstop"))
    if tool and not post_tool:
        mapped = pose_for_tool(tool)
        if mapped and pose in _GENERIC_POSES:
            return mapped
        if mapped and pose == "idle":
            if any(k in el for k in ("pretool", "beforetool", "tooluse", "tool")):
                return mapped
    if post_tool:
        return pose
    if pose in _GENERIC_POSES or pose == "thinking":
        if any(k in el for k in ("read", "grep", "glob", "view")):
            return "reading"
        if any(k in el for k in ("write", "edit", "patch")):
            return "writing"
        if any(k in el for k in ("bash", "shell", "terminal", "run")):
            return "running"
        if any(k in el for k in ("search", "web", "fetch")):
            return "searching"
    return pose


def fish_act_keywords(pose: str) -> tuple[str, ...]:
    """肥鱼模式：细姿态 → acts 关键词。"""
    p = (pose or "").strip().lower()
    table = {
        "thinking": ("思考", "冒泡", "写代码"),
        "listening": ("思考", "冒泡", "张望"),
        "reading": ("清点", "归档", "阅读", "冒泡"),
        "writing": ("写代码", "写", "忙碌"),
        "running": ("忙碌", "点按", "踱步", "跑"),
        "searching": ("忙碌", "点按", "张望"),
        "drawing": ("写代码", "忙碌"),
        "delegating": ("点按", "忙碌", "踱步"),
        "asking": ("踱步", "张望", "冒泡"),
        "compact": ("归档", "清点", "忙碌"),
        "oops": ("叹气", "垂头", "委屈"),
        "surprised": ("吓", "惊", "冒泡"),
        "happy": ("开心", "庆祝", "蹦"),
        "proud": ("庆祝", "得意", "开心"),
    }
    if p in table:
        return table[p]
    if p.startswith(("busy", "swamped")):
        return ("忙碌", "点按", "思考")
    return ("忙碌", "思考", "写代码")


def pose_for_agent_record(record: dict) -> str | None:
    direct = str(record.get("pose") or "")
    if direct in KNOWN_POSES:
        return direct
    state = str(record.get("state") or "").lower()
    if state in AGENT_STATE_POSE:
        return AGENT_STATE_POSE[state]
    if record.get("error"):
        return "oops"
    return pose_for_event(str(record.get("event") or ""), str(record.get("tool") or ""), failed=bool(record.get("error")))
