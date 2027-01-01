#!/usr/bin/env python3
"""Builds an app for a board, flashes it and saves its serial log.

The apps are the Cranpose demo (apps/esp32-demo) and the LVGL and Slint
benchmarks (benchmarks/esp32/lvgl-app, benchmarks/esp32/slint-app). `--component` links an ESP-IDF component into
either, with the settings of its sdkconfig.defaults, such as
scripts/esp32/sampler or benchmarks/esp32/perfstats. The ELF and the
bootloader are copied to the run's own files while the build holds the lock
on ESP-IDF's tools, so a later build, another run's too, cannot replace them:
the board is flashed from those copies. Flashing and reading the board hold
the board's own lock. The ELF is then copied beside the log, so a profile in
the log can be read later.

Run it in the Xtensa Rust environment (`. ~/export-esp-1.100.0.sh`); the LVGL
build takes ESP-IDF from ~/.espressif, where the demo's first build put it.
"""

import argparse
import fcntl
import glob
import json
import os
import pathlib
import pty
import re
import select
import shutil
import signal
import subprocess
import sys
import tempfile
import termios
import time

from sdk_locked import sdk_lock

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from android_robot_device import device_lock  # noqa: E402
DEMO = ROOT / "apps/esp32-demo"
LVGL = ROOT / "benchmarks/esp32/lvgl-app"
SLINT = ROOT / "benchmarks/esp32/slint-app"
ESPRESSIF = pathlib.Path.home() / ".espressif"
IDF_VERSION = "v5.5.5"

# `panel_hz`: how often the panel's controller scans its frame memory onto
# the glass, as the board's start-up bytes set it; a frame drawn faster never
# shows whole. ES3C35P: the ST77922's TIMCTRL (70h) of the board's init, RTN
# 0x1A0 and 480 + 17 + 105 lines, at the 15 MHz the datasheet's table gives
# (V0.1, page 247: RTN 0x20B at 478 lines is 60.00 Hz), 59.90 Hz. E32R35T:
# the ST7796S keeps its reset FRMCTR1 (B1h: A0h 10h) and porches (B5h: 2
# and 2), 10^7 / ((168 + 16 + 32 * 5) * 484) = 60.06 Hz (V1.0, page 213).
BOARDS = {
    "es3c35p": {"mcu": "esp32s3", "console": "usb", "port": "/dev/cu.usbmodem*",
                "linux_port": "/dev/serial/by-id/usb-Espressif_USB_JTAG_serial_debug_unit_*-if00",
                "baud": 921600, "flash_size": "8mb", "partitions": "partitions.csv",
                "panel_hz": 59.90},
    "e32r35t": {"mcu": "esp32", "console": "uart", "port": "/dev/cu.usbserial-*",
                "linux_port": "/dev/serial/by-id/usb-1a86_USB_Serial-if00-port0",
                "baud": 2000000, "flash_size": "4mb", "partitions": "partitions_4mb.csv",
                "panel_hz": 60.06},
}
SUMMARY = re.compile(r"first frame|frames in|PERF|HEAP|SAMPLER total|panic|abort\(\)|memory allocation")


def run(command, cwd, env, log):
    with open(log, "w") as out:
        if subprocess.run(command, cwd=cwd, env=env, stdout=out, stderr=subprocess.STDOUT).returncode:
            sys.exit(f"{' '.join(map(str, command[:3]))} ... failed: see {log}")


def one(pattern, what):
    found = sorted(glob.glob(pattern))
    if len(found) != 1:
        sys.exit(f"{what}: {len(found)} matches for {pattern}; pass it explicitly")
    return found[0]


def serial_port(board):
    """The port `board` hangs on, found by the name its USB chip gives it."""
    pattern = "linux_port" if sys.platform.startswith("linux") else "port"
    return one(BOARDS[board][pattern], f"serial port of {board}")


def board_lock(port):
    """Holds the board on `port` for a whole flash and measurement: another
    run waits rather than flash it meanwhile."""
    return device_lock(str(pathlib.Path(port).resolve()))


def keep(elf, bootloader, stem):
    """Copies a build's ELF and bootloader to `stem`.elf and
    `stem`.bootloader, a run's own files, which the next build in the same
    target directory does not replace."""
    kept = stem.with_suffix(".elf"), stem.with_suffix(".bootloader")
    shutil.copyfile(elf, kept[0])
    shutil.copyfile(bootloader, kept[1])
    return kept


def build_rust(app, binary, board, components, extra_sdkconfig, features, log, stem, demo=DEMO):
    """Builds the Rust app in `app`, with the ESP-IDF settings of the demo in
    `demo` and the ESP-IDF `components` linked in. They replace the app's own
    list in its Cargo.toml, not its dependencies' lists. Returns the ELF and
    the bootloader kept at `stem` and the partition table."""
    config = BOARDS[board]
    target = f"xtensa-{config['mcu']}-espidf"
    defaults = ";".join([str(demo / "sdkconfig.defaults"), str(demo / f"sdkconfig.{board}"),
                         *map(str, extra_sdkconfig)])
    env = dict(os.environ, MCU=config["mcu"], ESP_IDF_SDKCONFIG_DEFAULTS=defaults)
    command = ["cargo", "build", "--release", "--target", target]
    if features:
        command += ["--features", ",".join(features)]
    with sdk_lock():
        if components:
            extra = log.with_suffix(".components.toml")
            dirs = ", ".join(f'"{component}"' for component in components)
            extra.write_text(f'[[extra_components]]\ncomponent_dirs = [{dirs}]\n')
            env["ESP_IDF_SYS_EXTRA_COMPONENTS_FILE"] = str(extra)
        # esp-idf-sys rebuilds its CMake project only when its own inputs
        # change, so a component added or removed since the last build needs
        # a nudge.
        (demo / "sdkconfig.defaults").touch()
        run(command, app, env, log.with_suffix(".build"))
        release = app / "target" / target / "release"
        elf, bootloader = keep(release / binary, built_bootloader(command, app, env), stem)
    return elf, bootloader, demo / config["partitions"]


def built_bootloader(command, cwd, env):
    """The bootloader ESP-IDF built for the build `command` just made. Each
    esp-idf-sys copies it to a place of its own (0.39 beside the ELF, 0.38
    into `release/build`), so this reads it where CMake wrote it, in the out
    directory cargo reports for esp-idf-sys's build script."""
    messages = subprocess.run([*command, "--message-format=json"], cwd=cwd, env=env,
                              capture_output=True, text=True, check=True).stdout
    return bootloader_in(messages)


def bootloader_in(messages):
    """The bootloader in the out directory of esp-idf-sys's build script, as
    cargo's JSON `messages` name it."""
    for line in messages.splitlines():
        if not line.startswith("{"):
            continue
        message = json.loads(line)
        if message.get("reason") == "build-script-executed" and re.search(
                r"(^|#)esp-idf-sys[@ ]", message["package_id"]):
            bootloader = pathlib.Path(message["out_dir"]) / "build" / "bootloader" / "bootloader.bin"
            if not bootloader.exists():
                sys.exit(f"esp-idf-sys built no bootloader at {bootloader}")
            return bootloader
    sys.exit("cargo reported no esp-idf-sys build script")


def idf_environment():
    env = dict(os.environ)
    idf = ESPRESSIF / "esp-idf" / IDF_VERSION
    tools = ESPRESSIF / "tools"
    paths = [
        # ESP-IDF keeps an environment for each Python that installed it:
        # the one of the Python running this script.
        one(str(ESPRESSIF / f"python_env/idf*_py{sys.version_info.major}.{sys.version_info.minor}_env/bin"),
            "ESP-IDF Python"),
        one(str(tools / "xtensa-esp-elf/*/xtensa-esp-elf/bin"), "Xtensa GCC"),
        one(str(tools / "cmake/*/CMake.app/Contents/bin"), "CMake")
        if sys.platform == "darwin" else one(str(tools / "cmake/*/bin"), "CMake"),
        one(str(tools / "ninja/*"), "Ninja"),
    ]
    env.update(IDF_PATH=str(idf), IDF_TOOLS_PATH=str(ESPRESSIF),
               ESP_ROM_ELF_DIR=one(str(tools / "esp-rom-elfs/*"), "ROM ELFs") + "/",
               PATH=os.pathsep.join(paths + [env["PATH"]]))
    return env


def build_lvgl(board, component, extra_sdkconfig, log, stem):
    """Builds the LVGL app; returns its ELF and bootloader kept at `stem` and
    the partition table."""
    config = BOARDS[board]
    mcu = config["mcu"]
    env = idf_environment()
    demo = os.path.relpath(DEMO, LVGL)
    defaults = ";".join([f"sdkconfig.lvgl;{demo}/sdkconfig.defaults;{demo}/sdkconfig.{board}",
                         *map(str, extra_sdkconfig)])
    command = ["python", str(ESPRESSIF / "esp-idf" / IDF_VERSION / "tools/idf.py"),
               "-B", f"build-{mcu}", "-D", f"SDKCONFIG=build-{mcu}/sdkconfig",
               "-D", f"SDKCONFIG_DEFAULTS={defaults}",
               "-D", f"EXTRA_COMPONENT_DIRS={component or ''}"]
    build = LVGL / f"build-{mcu}"
    with sdk_lock():
        if not (build / "CMakeCache.txt").exists():
            command.append(f"-DIDF_TARGET={mcu}")
        # ESP-IDF reads the defaults only into a new sdkconfig, so the build
        # writes its sdkconfig from them every time, as esp-idf-sys does for
        # the demo.
        (build / "sdkconfig").unlink(missing_ok=True)
        run(command + ["build"], LVGL, env, log.with_suffix(".build"))
        elf, bootloader = keep(build / "lvgl_bench.elf", build / "bootloader/bootloader.bin", stem)
    return elf, bootloader, DEMO / config["partitions"]


def flash_command(board, port, bootloader, partitions):
    # The bootloader ESP-IDF built turns QIO on; the header stays DIO, as
    # ESP-IDF writes it for a QIO app.
    return ["espflash", "flash", "--chip", BOARDS[board]["mcu"], "--port", port,
            "--baud", str(BOARDS[board]["baud"]), "--flash-mode", "dio", "--flash-freq", "80mhz",
            "--bootloader", str(bootloader), "--partition-table", str(partitions)]


def flash(board, port, elf, bootloader, partitions, log):
    run([*flash_command(board, port, bootloader, partitions), str(elf)], ROOT, None, log.with_suffix(".flash"))


def capture_uart(port, seconds):
    """Resets a board through the DTR and RTS lines of its USB-UART bridge and
    reads its UART for `seconds`."""
    fd = os.open(port, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
    attrs = termios.tcgetattr(fd)
    attrs[0:4] = [0, 0, termios.CS8 | termios.CREAD | termios.CLOCAL, 0]
    attrs[4] = attrs[5] = termios.B115200
    termios.tcsetattr(fd, termios.TCSANOW, attrs)

    def lines(dtr, rts):
        on = (termios.TIOCM_DTR if dtr else 0) | (termios.TIOCM_RTS if rts else 0)
        off = (termios.TIOCM_DTR | termios.TIOCM_RTS) & ~on
        for request, mask in ((termios.TIOCMBIS, on), (termios.TIOCMBIC, off)):
            if mask:
                fcntl.ioctl(fd, request, mask.to_bytes(4, "little"))

    # EN follows RTS inverted, IO0 follows DTR inverted: hold IO0 high and
    # pulse EN.
    lines(False, True)
    time.sleep(0.2)
    lines(False, False)
    return read_for(fd, seconds, lambda: os.close(fd))


def capture_usb(port, seconds):
    """Reads the USB Serial/JTAG console through `espflash monitor`, which
    resets the chip on Ctrl+R."""
    pid, fd = pty.fork()
    if pid == 0:
        os.execvp("espflash", ["espflash", "monitor", "--port", port])
    # The monitor reads keys once its terminal is raw: a key before that is lost.
    deadline = time.time() + 20
    while termios.tcgetattr(fd)[3] & termios.ICANON and time.time() < deadline:
        time.sleep(0.05)
    os.write(fd, b"\x12")

    def stop():
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)

    return read_for(fd, seconds, stop)


def read_for(fd, seconds, close):
    deadline = time.time() + seconds
    out = bytearray()
    while time.time() < deadline:
        ready, _, _ = select.select([fd], [], [], 0.5)
        if ready:
            try:
                chunk = os.read(fd, 65536)
            except OSError:
                break
            if not chunk:
                break
            out += chunk
    close()
    return out.decode("utf-8", "replace")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--board", choices=BOARDS, required=True)
    parser.add_argument("--app", choices=["demo", "lvgl", "slint"], default="demo")
    parser.add_argument("--component", type=pathlib.Path,
                        help="an ESP-IDF component directory to link in")
    parser.add_argument("--sdkconfig", type=pathlib.Path, action="append", default=[],
                        help="an sdkconfig defaults file to add after the board's")
    parser.add_argument("--feature", action="append", default=[],
                        help="a feature of the demo to build it with, such as text-drawn")
    parser.add_argument("--port", help="the serial port; found by name when omitted")
    parser.add_argument("--seconds", type=float, default=17)
    parser.add_argument("--log", type=pathlib.Path, required=True)
    args = parser.parse_args()

    config = BOARDS[args.board]
    # The builds run in the apps' directories.
    args.log = args.log.resolve()
    port = args.port or serial_port(args.board)
    component = args.component.resolve() if args.component else None
    args.log.parent.mkdir(parents=True, exist_ok=True)
    extra = [path.resolve() for path in args.sdkconfig]
    # A component's own settings, such as the run time counter perfstats
    # reads, come before the ones the command line adds.
    if component and (component / "sdkconfig.defaults").exists():
        extra.insert(0, component / "sdkconfig.defaults")
    if args.feature and args.app != "demo":
        sys.exit("--feature builds the demo; the LVGL app takes its options from --sdkconfig")
    with tempfile.TemporaryDirectory(prefix="board-run-") as work:
        firmware = pathlib.Path(work) / "firmware"
        if args.app == "demo":
            elf, bootloader, partitions = build_rust(
                DEMO, "esp32-demo", args.board, [component] if component else [], extra,
                [args.board, *args.feature], args.log, firmware)
        elif args.app == "slint":
            components = [SLINT.parent / "panel", *([component] if component else [])]
            elf, bootloader, partitions = build_rust(SLINT, "slint-bench", args.board, components,
                                                     [SLINT / "sdkconfig.slint", *extra], [], args.log, firmware)
        else:
            elf, bootloader, partitions = build_lvgl(args.board, component, extra, args.log, firmware)
        capture = capture_usb if config["console"] == "usb" else capture_uart
        with board_lock(port):
            flash(args.board, port, elf, bootloader, partitions, args.log)
            text = capture(port, args.seconds)
        shutil.copy(elf, args.log.with_suffix(".elf"))
    # profile.py names the ROM's functions from the chip.
    args.log.write_text(f"MCU {config['mcu']}\n{text}")
    for line in text.splitlines():
        if SUMMARY.search(line):
            print(line.strip())


if __name__ == "__main__":
    main()
