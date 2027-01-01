"""The cycles and instructions of an app and of all it starts, as the CPU
counts them on Linux.

A time says little of a light screen's work: the CPU picks a low clock for it
in one run and a high one in the next, and the same frames take twice the
time. Their instructions repeat to about 1 %."""

import ctypes
import os
import platform
import struct
import sys
from concurrent.futures import ThreadPoolExecutor

# The number of the system call `perf_event_open` by architecture.
OPEN_CALL = {'x86_64': 298, 'aarch64': 241}
ATTRIBUTES_BYTES = 112
CYCLES, INSTRUCTIONS = 0, 1
# The bits of `perf_event_attr`: the counter waits for the program that a
# child runs, its children inherit it, and it leaves out the kernel, which an
# ordinary user may not count.
WAITS, INHERITED, NO_KERNEL, NO_HYPERVISOR, FROM_EXEC = (1 << bit for bit in (0, 1, 5, 6, 12))
# A reading brings the time a counter was wanted and the time it had a place in
# the CPU beside its value.
WITH_TIMES = 1 | 2


class CpuCounters:
    """Counters that every process started from this thread carries on, and
    this thread does not."""

    def __init__(self):
        self.files = []
        call = OPEN_CALL.get(platform.machine()) if sys.platform == 'linux' else None
        if call is None:
            return
        library = ctypes.CDLL(None, use_errno=True)
        library.syscall.restype = ctypes.c_long
        flags = WAITS | INHERITED | NO_KERNEL | NO_HYPERVISOR | FROM_EXEC
        for event in (CYCLES, INSTRUCTIONS):
            attributes = struct.pack('IIQQQQQ', 0, ATTRIBUTES_BYTES, event, 0, 0, WITH_TIMES, flags)
            file = library.syscall(ctypes.c_long(call), attributes.ljust(ATTRIBUTES_BYTES, b'\0'), 0, -1, -1,
                                   ctypes.c_ulong(0))
            if file < 0:
                self.close()
                return
            self.files.append(file)

    def read(self):
        """The cycles and the instructions so far, or None where the kernel
        lets this user count none."""
        values = []
        for file in self.files:
            value, wanted, ran = struct.unpack('QQQ', os.read(file, 24))
            if not ran:
                return None
            values.append(value * wanted / ran)
        return tuple(values) or None

    def close(self):
        for file in self.files:
            os.close(file)
        self.files = []


def launch(start):
    """What `start()` returns, and the counters of the processes it started.
    It runs on a thread of its own, so that nothing the caller starts later
    is counted too."""
    def counted():
        counters = CpuCounters()
        try:
            return start(), counters
        except BaseException:
            counters.close()
            raise

    with ThreadPoolExecutor(max_workers=1) as thread:
        return thread.submit(counted).result()
