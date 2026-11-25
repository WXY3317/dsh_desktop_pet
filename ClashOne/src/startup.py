"""Current-user elevated logon task. No passwords or startup auto-connect."""

import csv
import io
import os
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = (
    Path(sys.executable).resolve().parent
    if getattr(sys, "frozen", False)
    else Path(__file__).resolve().parents[1]
)
NAMESPACE = "http://schemas.microsoft.com/windows/2004/02/mit/task"
ET.register_namespace("", NAMESPACE)


def _run(args):
    return subprocess.run(
        args,
        capture_output=True,
        text=True,
        encoding="mbcs",
        errors="replace",
        creationflags=0x08000000,
        timeout=20,
    )


def user_sid():
    result = _run(["whoami", "/user", "/fo", "csv", "/nh"])
    if result.returncode:
        raise RuntimeError(result.stderr.strip() or "Cannot identify Windows user")
    rows = list(csv.reader(io.StringIO(result.stdout.strip())))
    sid = rows[0][-1] if rows else ""
    if not sid.startswith("S-1-"):
        raise RuntimeError("Invalid Windows user SID")
    return sid


def task_name(sid):
    return "ClashOne-Autostart-" + sid


def task_xml(sid, executable, script, working_dir):
    def child(parent, name, text=None, **attributes):
        node = ET.SubElement(parent, "{" + NAMESPACE + "}" + name, attributes)
        if text is not None:
            node.text = str(text)
        return node

    root = ET.Element("{" + NAMESPACE + "}Task", {"version": "1.4"})
    info = child(root, "RegistrationInfo")
    child(info, "Description", "ClashOne floating control at user logon")
    triggers = child(root, "Triggers")
    trigger = child(triggers, "LogonTrigger")
    child(trigger, "Enabled", "true")
    child(trigger, "UserId", sid)
    child(trigger, "Delay", "PT8S")
    principals = child(root, "Principals")
    principal = child(principals, "Principal", id="User")
    child(principal, "UserId", sid)
    child(principal, "LogonType", "InteractiveToken")
    child(principal, "RunLevel", "HighestAvailable")
    settings = child(root, "Settings")
    for name, value in [
        ("MultipleInstancesPolicy", "IgnoreNew"),
        ("DisallowStartIfOnBatteries", "false"),
        ("StopIfGoingOnBatteries", "false"),
        ("AllowHardTerminate", "true"),
        ("StartWhenAvailable", "true"),
        ("RunOnlyIfNetworkAvailable", "false"),
        ("AllowStartOnDemand", "true"),
        ("Enabled", "true"),
        ("Hidden", "false"),
        ("RunOnlyIfIdle", "false"),
        ("WakeToRun", "false"),
        ("ExecutionTimeLimit", "PT0S"),
        ("Priority", "7"),
    ]:
        child(settings, name, value)
    actions = child(root, "Actions", Context="User")
    action = child(actions, "Exec")
    child(action, "Command", executable)
    child(
        action,
        "Arguments",
        subprocess.list2cmdline(([str(script)] if script else []) + ["--startup"]),
    )
    child(action, "WorkingDirectory", working_dir)
    return ET.tostring(root, encoding="utf-16", xml_declaration=True)


def query(sid=None):
    sid = sid or user_sid()
    result = _run(["schtasks", "/Query", "/TN", task_name(sid), "/XML"])
    if result.returncode:
        return None
    return ET.fromstring(result.stdout.lstrip("\ufeff"))


def task_enabled(root):
    # Task Scheduler omits Enabled when its schema default (true) applies.
    return (
        root is not None
        and root.findtext("{" + NAMESPACE + "}Settings/{" + NAMESPACE + "}Enabled", default="true")
        == "true"
    )


def set_enabled(enabled):
    if os.name != "nt":
        raise RuntimeError("Windows is required")
    sid = user_sid()
    name = task_name(sid)
    if enabled:
        if getattr(sys, "frozen", False):
            xml = task_xml(sid, sys.executable, None, str(ROOT))
        else:
            pythonw = Path(sys.executable).with_name("pythonw.exe")
            if not pythonw.is_file():
                raise RuntimeError("pythonw.exe not found")
            xml = task_xml(sid, str(pythonw), ROOT / "src/app.py", str(ROOT))
        with tempfile.TemporaryDirectory(prefix="clashone-startup-") as folder:
            path = Path(folder) / "task.xml"
            path.write_bytes(xml)
            result = _run(["schtasks", "/Create", "/TN", name, "/XML", str(path), "/F"])
    else:
        if query(sid) is None:
            return False
        result = _run(["schtasks", "/Change", "/TN", name, "/DISABLE"])
    if result.returncode:
        raise RuntimeError(
            result.stderr.strip() or result.stdout.strip() or "Task registration failed"
        )
    actual = query(sid)
    is_on = task_enabled(actual)
    if is_on != bool(enabled):
        raise RuntimeError("Startup task verification failed")
    return is_on
