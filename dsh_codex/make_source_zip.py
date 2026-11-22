"""生成干净的桌宠源码部署包（排除本机状态）。"""
from __future__ import annotations

import os
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent
OUT = ROOT.parent / 'dsh_codex_source.zip'

EXCLUDE_DIRS = {'.venv', '.git', '__pycache__', '.pytest_cache',
                'build-onedir', 'dist-onedir', '.idea', '.vscode'}
EXCLUDE_EXTS = {'.pyc', '.pyo'}
EXCLUDE_FILES = {'.deps-ok', '.deps-hash'}

count = 0
total = 0
with zipfile.ZipFile(OUT, 'w', zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
    for dirpath, dirnames, filenames in os.walk(ROOT):
        rel = Path(dirpath).relative_to(ROOT)
        # 剪掉排除目录
        dirnames[:] = [d for d in dirnames if d not in EXCLUDE_DIRS and not str(rel / d).startswith('dist-onedir')]
        if any(part in EXCLUDE_DIRS for part in rel.parts):
            continue
        for name in filenames:
            if name in EXCLUDE_FILES or Path(name).suffix in EXCLUDE_EXTS:
                continue
            src = Path(dirpath) / name
            arc = rel / name
            zf.write(src, arc)
            count += 1
            total += src.stat().st_size

size_mb = OUT.stat().st_size / 1024 / 1024
print(f'Created: {OUT}')
print(f'Files: {count}, Raw: {total/1024/1024:.1f} MB, Zip: {size_mb:.1f} MB')
