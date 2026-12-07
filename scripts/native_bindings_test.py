import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "native_bindings.py"

RUST = """\
/// A session.
#[derive(uniffi::Object)]
pub struct Session {
    id: u32,
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum SessionError {
    Closed,
}

#[uniffi::export(callback_interface)]
pub trait Listener: Send + Sync {
    fn frame(&self);
}

#[derive(Clone)]
pub struct Internal;
"""

SWIFT_PLATFORM = """\
import Bindings
final class Relay: Listener {
    var session: Session?
    func check() throws { _ = SessionError.closed }
}
"""

KOTLIN_PLATFORM = """\
import uniffi.demo.*
class Relay : Listener {
    var session: Session? = null
    fun check(error: SessionException) {}
}
"""

SWIFT_BINDINGS = """\
open class Session: SessionProtocol {}
public protocol SessionProtocol: AnyObject {}
public enum SessionError: Swift.Error {}
public protocol Listener: AnyObject {}
"""

KOTLIN_BINDINGS = """\
open class Session : SessionInterface {}
interface SessionInterface {}
sealed class SessionException : Exception() {}
public interface Listener {}
"""


class NativeBindingsCheck(unittest.TestCase):
    def run_check(self, swift_bindings, kotlin_bindings, rust=RUST):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            files = {
                "rust/lib.rs": rust,
                "ios/Relay.swift": SWIFT_PLATFORM,
                "android/Relay.kt": KOTLIN_PLATFORM,
                "generated/swift/demo.swift": swift_bindings,
                "generated/kotlin/uniffi/demo/demo.kt": kotlin_bindings,
            }
            for name, text in files.items():
                (root / name).parent.mkdir(parents=True, exist_ok=True)
                (root / name).write_text(text)
            return subprocess.run(
                [sys.executable, str(SCRIPT), str(root / "generated"),
                 "--rust", str(root / "rust"),
                 "--platform", str(root / "ios"), str(root / "android")],
                capture_output=True, text=True,
            )

    def test_complete_bindings_pass(self):
        result = self.run_check(SWIFT_BINDINGS, KOTLIN_BINDINGS)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_bindings_without_the_used_types_fail_and_name_them(self):
        result = self.run_check("open class Unrelated {}\n", KOTLIN_BINDINGS)
        self.assertEqual(result.returncode, 1)
        self.assertIn("swift bindings lack Listener, Session, SessionError", result.stderr)
        self.assertNotIn("kotlin", result.stderr)

    def test_kotlin_names_an_error_type_as_an_exception(self):
        bindings = KOTLIN_BINDINGS.replace("SessionException", "SessionFailure")
        result = self.run_check(SWIFT_BINDINGS, bindings)
        self.assertEqual(result.returncode, 1)
        self.assertIn("kotlin bindings lack SessionException", result.stderr)

    def test_rust_sources_without_uniffi_types_fail(self):
        result = self.run_check(SWIFT_BINDINGS, KOTLIN_BINDINGS, rust="pub struct Plain;\n")
        self.assertEqual(result.returncode, 1)
        self.assertIn("no UniFFI type found", result.stderr)


if __name__ == "__main__":
    unittest.main()
