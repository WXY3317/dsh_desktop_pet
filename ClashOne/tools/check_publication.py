"""Check the exact Git index that will be published, never dump secret values."""

from pathlib import PurePosixPath
import re
import subprocess
import sys

FORBIDDEN_ROOTS = {
    "backup",
    "release",
    "logs",
    "data",
    "core",
    ".android-tools",
    ".impeccable",
    ".build",
    ".build-venv",
    ".publish-check",
    ".publish-work",
}
FORBIDDEN_NAMES = {"settings.json", "seed.json", "local.properties", "password.txt", ".env"}
FORBIDDEN_SUFFIXES = {
    ".apk",
    ".aab",
    ".aar",
    ".zip",
    ".exe",
    ".dll",
    ".so",
    ".dat",
    ".db",
    ".log",
    ".jks",
    ".keystore",
    ".pem",
    ".p12",
    ".key",
}


def path_is_private(name):
    path = PurePosixPath(name)
    return (
        path.parts[0] in FORBIDDEN_ROOTS
        or "signing" in path.parts
        or "__pycache__" in path.parts
        or path.name in FORBIDDEN_NAMES
        or path.suffix.lower() in FORBIDDEN_SUFFIXES
        or ".gradle" in path.parts
        or "build" in path.parts
    )


def main():
    names = subprocess.check_output(["git", "ls-files", "-z"]).decode("utf-8").split("\0")
    failures = []
    count = 0
    for name in filter(None, names):
        count += 1
        if path_is_private(name):
            failures.append((name, "private/generated path"))
            continue
        data = subprocess.check_output(["git", "show", ":" + name])
        if PurePosixPath(name).suffix.lower() in (".png", ".ico", ".jar"):
            continue
        text = data.decode("utf-8", errors="replace")
        if re.search(r"-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----", text):
            failures.append((name, "private key"))
        if re.search(r"(?:ghp|github_pat)_[A-Za-z0-9_]{25,}", text):
            failures.append((name, "access token"))
        if re.search(
            r'https?://[^\s"<>]+[?&](?:token|access_token|authkey)=[A-Za-z0-9_-]{12,}', text, re.I
        ):
            failures.append((name, "credential in URL"))
    for name, reason in failures:
        print(f"BLOCKED: {name}: {reason}")
    if failures:
        return 1
    print(
        f"Publication check passed: {count} staged files; runtime data, keys and binaries excluded."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
