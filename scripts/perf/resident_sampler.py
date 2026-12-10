"""Resident pages of a Linux process by kind, sampled from /proc/PID/status.

VmRSS counts the pages of mapped files, such as the GPU driver's library,
beside the process's own anonymous memory, and how many file pages a launch
maps depends on what the page cache and the other processes of the host
hold. The sampler keeps the highest anonymous RSS of the samples and the
kinds of the sample with the highest total.
"""

from __future__ import annotations

from pathlib import Path
import threading

FIELDS = ("VmRSS", "RssAnon", "RssFile", "RssShmem")
INTERVAL_S = 0.002


def read_resident(pid: int) -> dict[str, int] | None:
    """The resident bytes of `pid` by field of FIELDS, None once it is gone."""
    try:
        text = Path(f"/proc/{pid}/status").read_text()
    except OSError:
        return None
    values: dict[str, int] = {}
    for line in text.splitlines():
        key, _, rest = line.partition(":")
        if key in FIELDS:
            values[key] = int(rest.split()[0]) * 1024
    return values if len(values) == len(FIELDS) else None


class ResidentSampler:
    """Samples the resident pages of `pid` every INTERVAL_S until `stop`."""

    def __init__(self, pid: int) -> None:
        self._pid = pid
        self._done = threading.Event()
        self._peak_anon = 0
        self._at_peak_total: dict[str, int] | None = None
        self._samples = 0
        self._thread = threading.Thread(target=self._run, daemon=True)

    def start(self) -> ResidentSampler:
        self._thread.start()
        return self

    def _run(self) -> None:
        while not self._done.is_set():
            values = read_resident(self._pid)
            if values is None:
                return
            self._samples += 1
            self._peak_anon = max(self._peak_anon, values["RssAnon"])
            if self._at_peak_total is None or values["VmRSS"] > self._at_peak_total["VmRSS"]:
                self._at_peak_total = values
            self._done.wait(INTERVAL_S)

    def stop(self) -> dict[str, int]:
        """The report fields of the samples, and of one read of the pages at rest."""
        self._done.set()
        self._thread.join(timeout=5)
        fields: dict[str, int] = {"resident_samples": self._samples}
        if self._at_peak_total is not None:
            fields["peak_anon_bytes"] = self._peak_anon
            fields["peak_sample_rss_bytes"] = self._at_peak_total["VmRSS"]
            fields["peak_sample_anon_bytes"] = self._at_peak_total["RssAnon"]
            fields["peak_sample_file_bytes"] = self._at_peak_total["RssFile"]
            fields["peak_sample_shmem_bytes"] = self._at_peak_total["RssShmem"]
        rest = read_resident(self._pid)
        if rest is not None:
            fields["resting_anon_bytes"] = rest["RssAnon"]
            fields["resting_file_bytes"] = rest["RssFile"]
            fields["resting_shmem_bytes"] = rest["RssShmem"]
        return fields
