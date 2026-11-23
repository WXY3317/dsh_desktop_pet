"""Tests for global hotkeys including open_settings and open_chat."""

from __future__ import annotations

import unittest

from pet import hotkey_spec, hotkeys, settings_hotkeys


class _FakeUser32:
    def __init__(self) -> None:
        self.registered: dict[int, tuple[int, int]] = {}
        self.unregistered: list[int] = []

    def RegisterHotKey(self, hwnd, hotkey_id, modifiers, vk):  # noqa: N802
        self.registered[int(hotkey_id)] = (int(modifiers), int(vk))
        return 1

    def UnregisterHotKey(self, hwnd, hotkey_id):  # noqa: N802
        self.unregistered.append(int(hotkey_id))
        self.registered.pop(int(hotkey_id), None)
        return 1


class HotkeysTest(unittest.TestCase):
    def test_actions_include_open_settings_and_open_chat(self):
        self.assertEqual(hotkeys.ACTIONS["open_settings"], "hotkey_open_settings")
        self.assertEqual(hotkeys.ACTIONS["open_chat"], "hotkey_open_chat")
        self.assertEqual(hotkeys.ACTION_LABELS["open_settings"], "打开设置")
        self.assertEqual(hotkeys.ACTION_LABELS["open_chat"], "AI 对话")

    def test_punctuation_chords_roundtrip(self):
        self.assertEqual(hotkey_spec.normalize("ctrl+alt+,"), "Ctrl+Alt+,")
        self.assertEqual(hotkey_spec.normalize("alt+ctrl+s"), "Ctrl+Alt+S")
        seq = settings_hotkeys.text_to_sequence("Ctrl+Alt+,")
        self.assertEqual(settings_hotkeys.chord_to_text(seq), "Ctrl+Alt+,")
        seq2 = settings_hotkeys.text_to_sequence("Ctrl+Shift+A")
        self.assertEqual(settings_hotkeys.chord_to_text(seq2), "Ctrl+Shift+A")

    def test_service_registers_open_settings_and_open_chat(self):
        fake = _FakeUser32()
        svc = hotkeys.GlobalHotkeyService(app=None, user32=fake, install_native_filter=False, supported=True)
        called = []
        failures = svc.apply(
            {"open_settings": "Ctrl+Alt+,", "open_chat": "Ctrl+Alt+A"},
            {
                "open_settings": lambda: called.append("settings"),
                "open_chat": lambda: called.append("chat"),
            },
        )
        self.assertEqual(failures, [])
        self.assertEqual(
            svc.active_bindings(),
            {"open_settings": "Ctrl+Alt+,", "open_chat": "Ctrl+Alt+A"},
        )
        self.assertEqual(len(fake.registered), 2)
        svc.clear()
        self.assertEqual(fake.registered, {})
        self.assertEqual(svc.active_bindings(), {})


if __name__ == "__main__":
    unittest.main()
