"""DeepSeek 肥鱼的 WebM 片段。只在演 deepseek 且打开动画时使用。"""

from __future__ import annotations

from pathlib import Path

POSE_CLIP = {
    "idle": "videos/idle/待机呼吸休闲.webm",
    "listening": "videos/random/工作状态-思考冒泡.webm",
    "thinking": "videos/random/工作状态-思考冒泡.webm",
    "reading": "videos/random/工作状态-清点归档.webm",
    "writing": "videos/random/写代码.webm",
    "running": "videos/random/工作状态-忙碌点按.webm",
    "searching": "videos/random/工作状态-忙碌点按.webm",
    "drawing": "videos/random/工作状态-忙碌点按.webm",
    "delegating": "videos/random/工作状态-原地踱步张望.webm",
    "asking": "videos/random/工作状态-原地踱步张望.webm",
    "happy": "videos/random/工作状态-雀跃庆祝.webm",
    "proud": "videos/random/工作状态-雀跃庆祝.webm",
    "oops": "videos/random/工作状态-垂头叹气冒汗.webm",
    "surprised": "videos/random/被吓一跳.webm",
    "sleeping": "videos/random/原地小憩沉眠.webm",
    "pat": "videos/click/点击回应-开心跃动.webm",
    "drag": "videos/drag/被鼠标拖拽悬空反馈.webm",
    "compact": "videos/random/工作状态-清点归档.webm",
    "busy": "videos/random/工作状态-忙碌点按.webm",
}

FISH_CHARACTERS = {"deepseek"}


def clip_for(root: Path | None, character: str, pose: str) -> Path | None:
    if root is None or character not in FISH_CHARACTERS:
        return None
    rel = POSE_CLIP.get(pose) or POSE_CLIP["idle"]
    path = root / rel
    return path if path.is_file() else None
