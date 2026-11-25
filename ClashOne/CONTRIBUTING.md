# Development

Keep Windows behavior and Android behavior separate: Windows supports country priorities and a desktop pet; Android automatically chooses the lowest-latency node across all countries.

## Windows checks

```powershell
python -m pip install -r requirements-dev.txt
python -m ruff format --check src tools tests
python -m ruff check src tools tests
python -m unittest discover -s tests -v
```

Run Windows/Qt tests on Windows. Tk code under `src/legacy/` is inactive and only retained for migration regression coverage. Network and proxy control are mocked in unit tests; the lifecycle suite separately verifies a real isolated parent-child process cleanup.

## Android checks

Follow [android/README.md](android/README.md), then run `android/gradlew.bat -p android :app:testReleaseUnitTest`. `android/vpnprobe/` is a separate-UID emulator test utility, not part of the distributed phone app.

## Before publishing

```powershell
git add <reviewed-files>
python tools/check_publication.py
git diff --cached --stat
git diff --cached --check
```

Never force-add runtime settings, subscription files, personal APK/ZIP exports, Android keystores, passwords, local SDK paths or logs. `--personal` build/export options are for local migration, not repository publication. The release signing key must stay outside Git and remain backed up locally for subsequent app updates.
