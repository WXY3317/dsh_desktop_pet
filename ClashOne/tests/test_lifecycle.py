"""Lifecycle tests never start mihomo or change Windows startup settings."""

import ctypes
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET
from unittest.mock import Mock, patch

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))
import core
import startup


class LifecycleTests(unittest.TestCase):
    def test_shutdown_stops_even_if_controller_is_unreachable(self):
        engine = core.Core(secret="test-only")
        proc = Mock()
        proc.pid = 45678
        proc.poll.return_value = None
        engine.proc = proc
        with tempfile.TemporaryDirectory() as folder:
            path = pathlib.Path(folder) / "pid"
            path.write_text(str(proc.pid))
            with (
                patch.object(core, "PID_PATH", str(path)),
                patch.object(engine, "_api", side_effect=OSError("offline")),
            ):
                engine.shutdown()
            self.assertFalse(path.exists())
        proc.terminate.assert_called_once()
        self.assertIsNone(engine.proc)
        with self.assertRaises(RuntimeError):
            engine.start()
        with self.assertRaises(RuntimeError):
            engine.set_tun(True)

    def test_stop_does_not_remove_another_instances_pid(self):
        engine = core.Core(secret="test-only")
        with tempfile.TemporaryDirectory() as folder:
            path = pathlib.Path(folder) / "pid"
            path.write_text("1234")
            with patch.object(core, "PID_PATH", str(path)):
                engine.stop()
            self.assertEqual(path.read_text(), "1234")

    def test_logon_task_has_interactive_elevation_no_timeout_or_autoconnect(self):
        raw = startup.task_xml(
            "S-1-5-21-123", r"C:\Program Files\Python\pythonw.exe", r"C:\A & B\app.py", r"C:\A & B"
        )
        root = ET.fromstring(raw)
        ns = {"t": startup.NAMESPACE}
        self.assertEqual(
            root.findtext("t:Principals/t:Principal/t:RunLevel", namespaces=ns), "HighestAvailable"
        )
        self.assertEqual(
            root.findtext("t:Principals/t:Principal/t:LogonType", namespaces=ns), "InteractiveToken"
        )
        self.assertEqual(root.findtext("t:Settings/t:ExecutionTimeLimit", namespaces=ns), "PT0S")
        self.assertEqual(
            root.findtext("t:Triggers/t:LogonTrigger/t:UserId", namespaces=ns), "S-1-5-21-123"
        )
        args = root.findtext("t:Actions/t:Exec/t:Arguments", namespaces=ns)
        self.assertIn("--startup", args)
        self.assertNotIn("--on", args)
        self.assertEqual(
            root.findtext("t:Actions/t:Exec/t:WorkingDirectory", namespaces=ns), r"C:\A & B"
        )

    def test_exported_task_enabled_default(self):
        root = ET.fromstring(f'<Task xmlns="{startup.NAMESPACE}"><Settings/></Task>')
        self.assertTrue(startup.task_enabled(root))
        ET.SubElement(
            root.find("{" + startup.NAMESPACE + "}Settings"), "{" + startup.NAMESPACE + "}Enabled"
        ).text = "false"
        self.assertFalse(startup.task_enabled(root))
        self.assertFalse(startup.task_enabled(None))

    @unittest.skipUnless(os.name == "nt", "Windows job objects")
    def test_forced_parent_exit_kills_owned_child(self):
        # Guard is installed inside an isolated parent, never in the test runner.
        script = (
            "import sys,subprocess,time;sys.path.insert(0,sys.argv[1]);"
            "from win_lifecycle import ensure_process_job;ensure_process_job();"
            "p=subprocess.Popen([sys.executable,'-c','import time;time.sleep(60)']);"
            "print(p.pid,flush=True);time.sleep(60)"
        )
        parent = subprocess.Popen(
            [sys.executable, "-c", script, str(ROOT / "src")],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            creationflags=0x08000000,
        )
        handle = None
        kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        kernel.OpenProcess.argtypes = [ctypes.c_ulong, ctypes.c_int, ctypes.c_ulong]
        kernel.OpenProcess.restype = ctypes.c_void_p
        kernel.WaitForSingleObject.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
        kernel.CloseHandle.argtypes = [ctypes.c_void_p]
        kernel.TerminateProcess.argtypes = [ctypes.c_void_p, ctypes.c_uint]
        try:
            line = parent.stdout.readline().strip()
            self.assertTrue(
                line.isdigit(),
                parent.stderr.read() if parent.poll() is not None else "Guard failed",
            )
            handle = kernel.OpenProcess(0x100001, False, int(line))
            self.assertTrue(handle)
            parent.terminate()
            parent.wait(timeout=3)
            self.assertEqual(
                kernel.WaitForSingleObject(handle, 3000), 0, "Owned child survived UI termination"
            )
        finally:
            if parent.poll() is None:
                parent.kill()
                parent.wait(timeout=3)
            if handle:
                if kernel.WaitForSingleObject(handle, 0) != 0:
                    kernel.TerminateProcess(handle, 1)
                kernel.CloseHandle(handle)
            parent.stdout.close()
            parent.stderr.close()


if __name__ == "__main__":
    unittest.main()
