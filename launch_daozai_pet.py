"""Unified entry point: original Daozai island with the DSH desktop pet."""
from __future__ import annotations

import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parent


def main() -> int:
    pet_root = ROOT / "dsh_codex"
    python = pet_root / ".venv" / "Scripts" / "python.exe"
    candidates = (
        Path("G:/daozai-acceptance/xiaotang-daozai/target/release/daozai.exe"),
        ROOT / "xiaotang-daozai" / "target" / "release" / "daozai.exe",
        Path(os.environ.get("LOCALAPPDATA", "")) / "Programs" / "Daozai" / "daozai.exe",
    )
    island = next((path for path in candidates if path.is_file()), None)
    if island is None or not python.is_file():
        raise SystemExit("Missing Daozai executable or dsh_codex Python environment")
    # launch.py owns the pet singleton and reload lifecycle on the user's desktop.
    environment = dict(os.environ, DSH_DAOZAI_HOST="1", DSH_PET_ROOT=str(pet_root))
    subprocess.Popen([str(island)], cwd=str(island.parent), env=environment)
    subprocess.Popen(
        [str(python), str(pet_root / "launch.py")],
        cwd=str(pet_root), env=environment,
        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
