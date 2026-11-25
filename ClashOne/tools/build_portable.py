"""Build a relocatable Windows x64 folder and ZIP. --personal includes saved sources."""

import argparse
from datetime import datetime
import hashlib
import importlib.metadata
import json
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
import core
from countries import normalize_priority


def export_settings(destination, personal=False):
    saved = core.load_settings() if personal else core.DEFAULT_SETTINGS
    settings = {
        "sources": [],
        "hidden_source_names": list(saved.get("hidden_source_names", [])),
        "discover_verge": bool(personal),
        "source": None,
        "autostart": False,
        "direct_cn": bool(saved.get("direct_cn", True)),
        "pet_auto_hide": bool(saved.get("pet_auto_hide", False)),
        "country_priority": normalize_priority(saved.get("country_priority")),
    }
    for index, source in enumerate(core.normalize_sources(saved) if personal else []):
        item = {key: source[key] for key in ("type", "label", "url") if key in source}
        if source["type"] == "file":
            relative = Path("subscriptions") / f"subscription-{index + 1}.yaml"
            target = destination / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(source["path"], target)
            item["path"] = relative.as_posix()
            address = core.subscription_url(source)
            if address:
                item["url"] = address
        settings["sources"].append(item)
    (destination / "settings.json").write_text(
        json.dumps(settings, ensure_ascii=False, indent=2), encoding="utf-8"
    )
    return len(settings["sources"])


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--personal", action="store_true")
    args = parser.parse_args()
    release = ROOT / "release" / datetime.now().strftime("%Y%m%d-%H%M%S")
    release.mkdir(parents=True, exist_ok=False)
    command = [
        sys.executable,
        "-m",
        "PyInstaller",
        "--noconfirm",
        "--windowed",
        "--onedir",
        "--name",
        "ClashOne",
        "--icon",
        str(ROOT / "assets/app-blue.ico"),
        "--paths",
        str(ROOT / "src"),
        "--distpath",
        str(release),
        "--workpath",
        str(ROOT / ".build/pyinstaller"),
        "--specpath",
        str(ROOT / ".build"),
        "--noupx",
        "--exclude-module",
        "tkinter",
        str(ROOT / "src/portable_entry.py"),
    ]
    subprocess.run(command, check=True, cwd=ROOT)
    destination = release / "ClashOne"
    for relative in (
        "core/verge-mihomo.exe",
        "assets/app-blue.ico",
        "assets/app-blue.png",
        "data/geoip.dat",
        "data/geosite.dat",
    ):
        target = destination / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / relative, target)
    count = export_settings(destination, args.personal)
    notices = destination / "licenses"
    notices.mkdir()
    for name in ("PySide6_Essentials", "shiboken6"):
        dist = importlib.metadata.distribution(name)
        for file in dist.files or []:
            if "licenses" in file.parts or file.name.lower().startswith(("license", "copying")):
                original = Path(dist.locate_file(file))
                if original.is_file():
                    target = notices / name / Path(*file.parts[1:])
                    target.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copy2(original, target)
    python_license = Path(sys.base_prefix) / "LICENSE.txt"
    if python_license.is_file():
        shutil.copy2(python_license, notices / "Python-LICENSE.txt")
    (notices / "ThirdParty.txt").write_text(
        "Python: https://www.python.org/\nQt / PySide6 (LGPLv3): https://www.qt.io/licensing/\n"
        "Qt source: https://download.qt.io/official_releases/qt/\n"
        "PyInstaller: https://pyinstaller.org/\nMihomo (GPLv3): https://github.com/MetaCubeX/mihomo\n",
        encoding="utf-8",
    )
    (destination / "使用说明.txt").write_text(
        "ClashOne Windows 便携版（64 位 Windows 10/11）\n\n"
        "1. 将整个 ClashOne 文件夹解压到本地磁盘。\n"
        "2. 双击 ClashOne.exe，允许管理员权限，桌宠会出现在屏幕边缘。\n"
        "3. 单击桌宠连接；右键可切换国家、设置优先级、管理订阅或退出。\n\n"
        "不需要安装 Python、Qt 或 Clash Verge。必须保留 _internal、core、data 等配套文件夹。\n"
        "开机自启需要在新电脑的「订阅与设置」中重新勾选；移动文件夹后请关闭再开启此选项。\n"
        "退出软件或正常关机会关闭连接。开机启动不会自动连接。\n"
        + (
            f"本包包含当前选中的 {count} 份订阅与国家优先级，属于个人迁移包，请勿公开分享。\n"
            if args.personal
            else "首次使用请在「订阅与设置」中添加订阅。\n"
        ),
        encoding="utf-8-sig",
    )
    label = "ClashOne-Windows-x64-" + ("Personal" if args.personal else "Portable")
    archive = Path(
        shutil.make_archive(str(release / label), "zip", root_dir=release, base_dir="ClashOne")
    )
    digest = hashlib.file_digest(archive.open("rb"), "sha256").hexdigest()
    (release / (label + ".sha256")).write_text(
        digest + "  " + archive.name + "\n", encoding="ascii"
    )
    print(
        json.dumps(
            {
                "archive": str(archive),
                "bytes": archive.stat().st_size,
                "subscriptions": count,
                "sha256": digest,
            },
            ensure_ascii=False,
        )
    )


if __name__ == "__main__":
    main()
