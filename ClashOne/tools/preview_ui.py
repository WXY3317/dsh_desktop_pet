"""Offline Qt UI preview; no actual network or settings changes."""

import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1] / "src"))
from fluent_ui import main

if __name__ == "__main__":
    sys.argv.append("--preview")
    main()
