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
