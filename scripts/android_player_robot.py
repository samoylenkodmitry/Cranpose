"""Run the Android player regression with a silent, partially available MP4.

Run python3 scripts/android_player_robot.py SERIAL from the workspace root.
The host needs cargo-ndk, the Android NDK and FFmpeg with libx264.
"""

import argparse
import json
from pathlib import Path
import secrets
import subprocess
import tempfile

from android_robot_device import locked_device


def build_player():
    build = subprocess.run([
        "cargo", "ndk", "--platform", "24", "-t", "arm64-v8a",
        "test", "--locked", "-p", "cranpose", "--no-default-features",
        "--features", "android,renderer-wgpu,media,video",
        "--test", "android_player", "--no-run", "--message-format=json-render-diagnostics",
    ], stdout=subprocess.PIPE, text=True, check=True)
    for line in build.stdout.splitlines():
        event = json.loads(line)
        if (event.get("target", {}).get("name") == "android_player"
                and event.get("executable")):
            return Path(event["executable"])
    raise RuntimeError("Cargo did not report the Android player test executable")


def exercise(device, binary, clip):
    directory = "/data/local/tmp/cranpose-animation-" + secrets.token_hex(8)
    device.command("shell", "mkdir", directory)
    try:
        device.command("push", str(binary), directory + "/player")
        device.command("push", str(clip), directory + "/motion.mp4")
        device.command("shell", "chmod", "700", directory + "/player")
        subprocess.run(device.adb + [
            "shell", f"cd {directory} && TMPDIR={directory} "
            f"CRANPOSE_ANDROID_ANIMATION={directory}/motion.mp4 ./player",
        ], check=True, timeout=60)
    finally:
        device.command("shell", "rm", "-r", directory)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("serial", help="Android arm64 test device")
    args = parser.parse_args()
    binary = build_player()
    with tempfile.TemporaryDirectory() as work:
        clip = Path(work) / "motion.mp4"
        subprocess.run([
            "ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=s=320x240:r=24",
            "-t", "16", "-an", "-c:v", "libx264", "-movflags", "+faststart", str(clip),
        ], check=True)
        with locked_device(args.serial) as device:
            exercise(device, binary, clip)


if __name__ == "__main__":
    main()
