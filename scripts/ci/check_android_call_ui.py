"""Compile the optional Android call UI with the activity that hosts it."""

import os
from pathlib import Path
import re
import subprocess
import tempfile


def platform_jar() -> Path:
    sdk = Path(os.environ.get("ANDROID_SDK_ROOT") or os.environ["ANDROID_HOME"])
    platforms = {}
    for jar in (sdk / "platforms").glob("android-*/android.jar"):
        version = re.fullmatch(r"android-(\d+(?:\.\d+)*)", jar.parent.name)
        if version:
            platforms[tuple(map(int, version[1].split(".")))] = jar
    if not platforms:
        raise SystemExit(f"No Android SDK platform installed in {sdk}")
    return platforms[max(platforms)]


def main() -> None:
    android = Path(__file__).resolve().parents[2] / "crates/cranpose/android"
    sources = []
    for folder in ("java", "java-webview", "java-call-ui"):
        files = sorted((android / folder).rglob("*.java"))
        if not files:
            raise SystemExit(f"Missing Android sources in {folder}")
        sources.extend(files)
    with tempfile.TemporaryDirectory() as classes:
        subprocess.run(
            ["javac", "-classpath", platform_jar(), "-d", classes, *sources],
            check=True,
        )


if __name__ == "__main__":
    main()
