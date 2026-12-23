"""A cached target must rebuild what changed and nothing else, whatever times a
checkout gave to the files."""

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

PROGRAM = Path(__file__).resolve().parents[1] / "content_times.py"
MANIFEST = '[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n[dependencies]\n{dependencies}'
FILES = {
    "Cargo.toml": '[workspace]\nmembers = ["below", "above", "beside"]\nresolver = "2"\n',
    "below/Cargo.toml": MANIFEST.format(name="below", dependencies=""),
    "below/src/lib.rs": "pub fn one() -> u32 { 1 }\n",
    "above/Cargo.toml": MANIFEST.format(name="above", dependencies='below = { path = "../below" }\n'),
    "above/src/lib.rs": "pub fn two() -> u32 { below::one() + 1 }\n",
    "beside/Cargo.toml": MANIFEST.format(name="beside", dependencies=""),
    "beside/src/lib.rs": "pub fn three() -> u32 { 3 }\n",
    ".gitignore": "/target\nCargo.lock\n",
}


class ContentTimesTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.run_in("git", "init", "-q")
        for path, text in FILES.items():
            self.write(path, text)

    def run_in(self, *command):
        environment = {name: value for name, value in os.environ.items()
                       if name not in ("CARGO_TARGET_DIR", "RUSTC_WRAPPER") and not name.startswith("GIT_")}
        environment["CARGO_TERM_COLOR"] = "never"
        return subprocess.run(command, cwd=self.root, capture_output=True, text=True, check=True, env=environment)

    def write(self, path, text):
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text)

    def next_job(self):
        """What the next job does before its build: a checkout, then the times."""
        self.run_in("git", "add", "-A")
        for path in [self.root / name for name in self.run_in("git", "ls-files").stdout.split()]:
            os.utime(path)
            os.utime(path.parent)
        self.run_in(sys.executable, str(PROGRAM), "target/content-times")

    def built(self, *options):
        """The crates that one build compiles."""
        build = self.run_in("cargo", "check", "--offline", *options)
        return {line.split()[1] for line in build.stderr.splitlines() if line.split()[:1] == ["Checking"]}

    def test_only_a_changed_crate_and_those_above_it_build_again(self):
        self.next_job()
        self.assertEqual(self.built(), {"below", "above", "beside"})
        self.next_job()
        self.assertEqual(self.built(), set())
        self.write("below/src/lib.rs", "pub fn one() -> u32 { 1 + 0 }\n")
        self.next_job()
        self.assertEqual(self.built(), {"below", "above"})

    def test_a_changed_crate_that_a_job_did_not_reach_builds_in_the_next_one(self):
        self.next_job()
        self.built()
        self.write("beside/src/lib.rs", "pub fn three() -> u32 { 2 + 1 }\n")
        self.next_job()
        self.assertEqual(self.built("-p", "below"), set())
        self.next_job()
        self.assertEqual(self.built(), {"beside"})

    def test_a_folder_that_gained_a_file_is_new_and_its_neighbors_are_not(self):
        self.next_job()
        before = {name: os.stat(self.root / name).st_mtime_ns for name in ("below/src", "above/src")}
        self.write("below/src/more.txt", "more")
        self.next_job()
        after = {name: os.stat(self.root / name).st_mtime_ns for name in before}
        self.assertGreater(after["below/src"], before["below/src"])
        self.assertEqual(after["above/src"], before["above/src"])


if __name__ == "__main__":
    unittest.main()
