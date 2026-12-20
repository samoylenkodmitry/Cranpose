#!/usr/bin/env python3
"""Boot an ESP32-S3 or classic ESP32 firmware in Espressif's QEMU and watch
its serial log.

Builds the merged flash image with espflash, starts QEMU headless with the
virtual RGB panel ESP-IDF's `idf.py qemu` uses, and the octal PSRAM on the
ESP32-S3, and streams the serial log. It stops as soon as the log shows
`--until` (success) `--until-count` times, a panic (failure) or the timeout
passes (failure). `--screenshot` saves the virtual panel as PNG at the moment
the run stops. `--window` shows the panel in a window and runs until QEMU
exits.
"""

import argparse
import collections
import os
import pathlib
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import struct
import zlib

PANIC_MARKERS = ("Guru Meditation", "panicked at", "abort() was called", "Backtrace:")
# The panic handler's last line, and the longest it may take to get there.
PANIC_END = "Rebooting..."
PANIC_DUMP_SECONDS = 5.0
# The statistics line with the bytes of the main task's stack it never used.
STACK_UNUSED = re.compile(r"stack (\d+) bytes never used")


def find_qemu(explicit):
    if explicit:
        return explicit
    env = os.environ.get("ESP_QEMU")
    if env:
        return env
    on_path = shutil.which("qemu-system-xtensa")
    if on_path:
        return on_path
    local = pathlib.Path.home() / ".local/esp-qemu/qemu/bin/qemu-system-xtensa"
    if local.exists():
        return str(local)
    sys.exit("qemu-system-xtensa not found: run `just esp32-setup` or set ESP_QEMU")


def flash_image(chip, elf, bootloader, partitions, flash_size, out):
    subprocess.run(
        [
            "espflash", "save-image", "--chip", chip, "--merge",
            "--flash-size", flash_size, "--bootloader", str(bootloader),
            "--partition-table", str(partitions), str(elf), str(out),
        ],
        check=True,
        stdout=subprocess.DEVNULL,
    )


def efuse_image(out):
    """An ESP32-S3 eFuse dump for a calibrated chip of revision v0.3.

    QEMU keeps the blocks back to back: BLOCK0 takes 24 bytes and BLOCK1 24,
    so BLOCK2 starts at byte 48. WAFER_VERSION_MINOR_LO (BLOCK1 bits 114-116)
    is 3 and BLK_VERSION_MAJOR (BLOCK2 bits 128-129) is 1. With version 0
    ESP-IDF calibrates the ADC by itself at startup and waits forever for the
    ADC QEMU does not emulate.
    """
    data = bytearray(1024)
    data[24 + 114 // 8] |= 0b011 << (114 % 8)
    data[48 + 128 // 8] |= 0b01 << (128 % 8)
    out.write_bytes(bytes(data))


def monitor(path, *commands):
    """Runs QEMU monitor commands and returns their replies."""
    replies = b""
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
        sock.connect(str(path))
        sock.settimeout(5.0)

        def read_prompt():
            received = b""
            while not received.endswith(b"(qemu) "):
                data = sock.recv(1 << 16)
                if not data:
                    break
                received += data
            return received

        read_prompt()
        for command in commands:
            sock.sendall(command.encode() + b"\n")
            if command == "quit":
                break
            replies += read_prompt()
    return replies.decode("utf-8", "replace")


def ppm_to_png(ppm, png):
    """Converts QEMU's binary PPM screendump to PNG."""
    data = ppm.read_bytes()
    fields = []
    position = 0
    while len(fields) < 4:
        while data[position:position + 1].isspace():
            position += 1
        if data[position:position + 1] == b"#":
            position = data.index(b"\n", position)
            continue
        end = position
        while not data[end:end + 1].isspace():
            end += 1
        fields.append(data[position:end])
        position = end
    width, height = int(fields[1]), int(fields[2])
    pixels = data[position + 1:]
    stride = width * 3
    raw = b"".join(b"\0" + pixels[row * stride:(row + 1) * stride] for row in range(height))

    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))

    png.parent.mkdir(parents=True, exist_ok=True)
    png.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def pump_display(path, stop, out):
    """Refreshes the display about 30 times a second.

    The virtual panel copies a frame only when a display refreshes, and
    `-display none` never refreshes. Each screendump refreshes it once, and
    the panel driver's draw call waits for that copy.
    """
    while not stop.is_set():
        try:
            monitor(path, f"screendump {out}")
        except OSError:
            pass
        stop.wait(0.03)


def find_addr2line():
    tools = pathlib.Path.home() / ".espressif/tools/xtensa-esp-elf"
    found = sorted(tools.glob("*/xtensa-esp-elf/bin/xtensa-esp-elf-addr2line"))
    return str(found[-1]) if found else shutil.which("xtensa-esp-elf-addr2line")


def addr2line(elf, addresses, flags):
    """Names the code at the addresses with the toolchain's addr2line, or
    returns nothing when there is none."""
    tool = find_addr2line()
    if not tool or not addresses:
        return ""
    return subprocess.run(
        [tool, flags, "-e", str(elf), *addresses], capture_output=True, text=True, check=False,
    ).stdout


def print_backtrace(panic_lines, elf):
    """Names the functions of the panic's backtrace, innermost first."""
    for line in panic_lines:
        if line.startswith("Backtrace:"):
            pcs = re.findall(r"(0x[0-9a-fA-F]+):0x[0-9a-fA-F]+", line)
            for frame in addr2line(elf, pcs, "-pfiaC").splitlines():
                print(f"qemu_run: {frame}", file=sys.stderr)


def print_cpu_samples(path, elf, samples=20):
    """Samples both CPUs' program counters and names the functions they ran."""
    counts = collections.Counter()
    for _ in range(samples):
        replies = monitor(path, "cpu 0", "info registers", "cpu 1", "info registers")
        for cpu, pc in enumerate(re.findall(r"\bPC=([0-9a-fA-F]+)", replies)):
            counts[(cpu, pc)] += 1
    names = {}
    pcs = sorted({pc for _, pc in counts})
    current = None
    for line in addr2line(elf, [f"0x{pc}" for pc in pcs], "-fiaC").splitlines():
        if line.startswith("0x"):
            current = line[2:].lstrip("0") or "0"
        elif current is not None and current not in names:
            names[current] = line
    for (cpu, pc), count in counts.most_common(12):
        name = names.get(pc.lstrip("0") or "0", "?")
        print(f"qemu_run: cpu {cpu} {count:2}x {pc} {name}", file=sys.stderr)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--chip", choices=("esp32s3", "esp32"), default="esp32s3")
    parser.add_argument("--elf", required=True, type=pathlib.Path)
    parser.add_argument("--flash-image", type=pathlib.Path,
                        help="a merged flash image to boot instead of building one from the ELF")
    parser.add_argument("--bootloader", type=pathlib.Path,
                        help="defaults to the bootloader.bin in the build directory beside the ELF")
    parser.add_argument("--partitions", type=pathlib.Path)
    parser.add_argument("--flash-size", default="8mb")
    parser.add_argument("--psram", default="8M")
    parser.add_argument("--qemu")
    parser.add_argument("--until", help="log text that ends the run successfully")
    parser.add_argument("--until-count", type=int, default=1,
                        help="how many lines with the `--until` text end the run")
    parser.add_argument("--stack-floor", type=int, metavar="BYTES",
                        help="fail when the main task leaves fewer bytes of its stack unused, "
                             "or when the run ends before the firmware reports them")
    parser.add_argument("--timeout", type=float, default=60.0)
    parser.add_argument("--screenshot", type=pathlib.Path)
    parser.add_argument("--log", type=pathlib.Path)
    parser.add_argument("--window", action="store_true")
    parser.add_argument("--icount", type=int, metavar="SHIFT",
                        help="run the guest clock on instructions, 2^SHIFT ns each, and skip "
                             "its idle time, so the firmware's timings count instructions, "
                             "ignore host load and repeat from run to run")
    parser.add_argument("--plugin", help="a QEMU TCG plugin with its options, such as "
                                         "libhotblocks.so for guest instruction counts")
    parser.add_argument("--plugin-log", type=pathlib.Path, help="where the plugin writes")
    args = parser.parse_args()

    workdir = pathlib.Path(tempfile.mkdtemp(prefix="esp32-qemu-"))
    image = args.flash_image
    if image is None:
        if args.partitions is None:
            parser.error("--partitions is required to build the flash image")
        image = workdir / "flash.bin"
        bootloader = args.bootloader or args.elf.parent / "build" / "bootloader.bin"
        flash_image(args.chip, args.elf, bootloader, args.partitions, args.flash_size, image)
    monitor_path = workdir / "monitor.sock"
    pump_path = workdir / "pump.sock"
    serial = workdir / "serial.log"
    command = [find_qemu(args.qemu), "-M", args.chip]
    if args.chip == "esp32s3":
        efuse = workdir / "efuse.bin"
        efuse_image(efuse)
        command += [
            "-m", args.psram,
            "-drive", f"file={efuse},if=none,format=raw,id=efuse",
            "-global", "driver=nvram.esp32s3.efuse,property=drive,value=efuse",
            "-global", "driver=ssi_psram,property=is_octal,value=true",
        ]
    command += [
        "-drive", f"file={image},if=mtd,format=raw",
        "-global", f"driver=timer.{args.chip}.timg,property=wdt_disable,value=true",
        "-nic", "user,model=open_eth",
        "-display", "cocoa" if args.window and sys.platform == "darwin" else ("sdl" if args.window else "none"),
        "-serial", f"file:{serial}",
        "-monitor", f"unix:{monitor_path},server,nowait",
    ]
    if not args.window:
        command += ["-monitor", f"unix:{pump_path},server,nowait"]
    if args.icount is not None:
        command += ["-icount", f"shift={args.icount},align=off,sleep=off"]
    if args.plugin:
        command += ["-plugin", args.plugin]
        if args.plugin_log:
            command += ["-d", "plugin", "-D", str(args.plugin_log)]
    if args.log:
        args.log.parent.mkdir(parents=True, exist_ok=True)
    log = args.log.open("w") if args.log else None
    qemu = subprocess.Popen(command, stdin=subprocess.DEVNULL)
    stop_pump = threading.Event()
    pump = None
    if not args.window:
        while not pump_path.exists() and qemu.poll() is None:
            time.sleep(0.05)
        pump = threading.Thread(
            target=pump_display, args=(pump_path, stop_pump, workdir / "refresh.ppm"), daemon=True
        )
        pump.start()
    deadline = None if args.window else time.monotonic() + args.timeout
    outcome = None
    panic_lines = None
    stack_unused = None
    seen = 0
    pending = b""
    offset = 0
    while outcome is None:
        if deadline is not None and time.monotonic() >= deadline:
            outcome = "panic" if panic_lines is not None else "timeout"
            break
        chunk = b""
        if serial.exists():
            with serial.open("rb") as handle:
                handle.seek(offset)
                chunk = handle.read()
            offset += len(chunk)
        if not chunk:
            if qemu.poll() is not None:
                outcome = "panic" if panic_lines is not None else "exited"
            time.sleep(0.1)
            continue
        pending += chunk
        *lines, pending = pending.split(b"\n")
        for raw in lines:
            line = raw.decode("utf-8", "replace").rstrip("\r")
            print(line, flush=True)
            if log:
                log.write(line + "\n")
            if panic_lines is not None:
                panic_lines.append(line)
                if PANIC_END in line:
                    outcome = "panic"
                    break
                continue
            if any(marker in line for marker in PANIC_MARKERS):
                # The panic handler prints the registers and the backtrace
                # after the first marker: read on until it reboots.
                panic_lines = [line]
                deadline = time.monotonic() + PANIC_DUMP_SECONDS
                continue
            if unused := STACK_UNUSED.search(line):
                stack_unused = int(unused[1])
                if args.stack_floor is not None and stack_unused < args.stack_floor:
                    outcome = "stack"
                    break
            if args.until and args.until in line:
                seen += 1
                if seen >= args.until_count:
                    outcome = "done"
    stop_pump.set()
    if pump:
        pump.join()
    if outcome == "timeout" and qemu.poll() is None:
        print_cpu_samples(monitor_path, args.elf)
    if panic_lines is not None:
        print_backtrace(panic_lines, args.elf)
    if args.screenshot and qemu.poll() is None:
        dump = workdir / "screen.ppm"
        monitor(monitor_path, f"screendump {dump}")
        if dump.exists():
            ppm_to_png(dump, args.screenshot)
        else:
            print("qemu_run: the screendump wrote no file", file=sys.stderr)
    if qemu.poll() is None:
        monitor(monitor_path, "quit")
    try:
        qemu.wait(timeout=10)
    except subprocess.TimeoutExpired:
        qemu.kill()
    if log:
        log.close()
    shutil.rmtree(workdir, ignore_errors=True)
    if args.stack_floor is not None and outcome in ("done", "stack"):
        if stack_unused is None:
            outcome = "stack"
            print("qemu_run: the firmware reported no stack before the run ended", file=sys.stderr)
        else:
            print(f"qemu_run: stack {stack_unused} bytes never used, floor {args.stack_floor}",
                  file=sys.stderr)
    print(f"qemu_run: {outcome}", file=sys.stderr)
    success = outcome == "done" or (outcome == "exited" and args.window)
    sys.exit(0 if success else 1)


if __name__ == "__main__":
    main()
