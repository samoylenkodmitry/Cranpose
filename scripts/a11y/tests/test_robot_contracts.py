import contextlib
import copy
import io
import json
import os
from pathlib import Path
import plistlib
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import Mock, patch

import ios_robot
import web_ime_robot
import web_robot
from desktop_access import LinuxAdapter, MacAdapter, NativeAdapter, WindowsAdapter
from desktop_robot import run_checks, wait_for
from ios_robot import verify_recovery_log, verify_summary

TOUCH = ios_robot.SUITES['touch']
POINTER = ios_robot.SUITES['pointer']


class FixtureAdapter(NativeAdapter):
    def __init__(self):
        self.count = 0
        self.overlap_count = 0
        self.volume = 30
        self.text = 'initial'
        self.extra = []
        self.disabled_enabled = False
        self.progress_role = 'progress'
        self.modal = 0
        self.increase_id = 'increase-button'

    def nodes(self):
        if self.modal:
            names = ['Close confirmation'] if self.modal == 2 else ['Close preferences', 'Open confirmation']
            return [{'name': name, 'enabled': True} for name in names]
        names = ['Accessibility robot', 'Account, Account', 'Remove', 'Decrease',
                 'Rear action', 'Front action', f'Overlap count: {self.overlap_count}',
                 'Open preferences', f'Action count: {self.count}', f'Volume value: {self.volume}', f'Edited: {self.text}']
        return ([{'name': name, 'enabled': True} for name in names] + self.extra
                + [{'name': 'Increase', 'id': self.increase_id, 'enabled': True}]
                + [{'name': 'Disabled action', 'enabled': self.disabled_enabled},
                   {'name': 'Loading', 'role': self.progress_role, 'value': 40},
                   {'name': 'Volume', 'role': 'slider', 'value': self.volume},
                   {'name': 'Notes', 'value': self.text}])

    def activate(self, node):
        if node['name'] in ['Rear action', 'Front action']:
            self.overlap_count += 1 if node['name'] == 'Rear action' else 10
            return True
        modal = {'Open preferences': 1, 'Open confirmation': 2, 'Close confirmation': 1, 'Close preferences': 0}
        if node['name'] in modal:
            self.modal = modal[node['name']]
            return True
        delta = {'Increase': 1, 'Remove': 1, 'Decrease': -1}.get(node['name'])
        if delta is None:
            return False
        self.count += delta
        return True

    def set_value(self, node, value):
        if node['name'] == 'Notes':
            self.text = value
        elif node['name'] == 'Volume':
            self.volume = value
        else:
            return False
        return True


class DesktopContractTests(unittest.TestCase):
    def test_linux_retries_only_transient_removed_nodes(self):
        for message, recover, attempts in [
                ("Unknown object '/org/a11y/atspi/accessible/removed'", True, 2),
                ("Unknown object '/org/a11y/atspi/accessible/removed'", False, 3),
                ('Permission denied', False, 1)]:
            with self.subTest(message=message, recover=recover):
                adapter = LinuxAdapter.__new__(LinuxAdapter)
                adapter.api = Mock()
                adapter.pid = 42
                adapter.error_type = RuntimeError
                error = RuntimeError(message)
                error.message = message
                error.domain = 'atspi_error'
                error.code = 1
                desktop = Mock()
                desktop.get_child_count.return_value = 0
                adapter.api.get_desktop.side_effect = [error, desktop] if recover else error
                if recover:
                    self.assertEqual(adapter.nodes(), [])
                else:
                    with self.assertRaises(RuntimeError):
                        adapter.nodes()
                self.assertEqual(adapter.api.get_desktop.call_count, attempts)

    def test_macos_queries_have_a_configurable_timeout(self):
        api = Mock()
        api.AXIsProcessTrusted.return_value = True
        api.AXUIElementSetMessagingTimeout.return_value = 0
        with patch.dict('sys.modules', {'ApplicationServices': api}):
            MacAdapter(42, timeout=2.0)
            api.AXUIElementSetMessagingTimeout.assert_called_once_with(
                api.AXUIElementCreateSystemWide.return_value, 2.0)
            api.AXUIElementSetMessagingTimeout.return_value = -1
            with self.assertRaisesRegex(RuntimeError, 'accessibility timeout: -1'):
                MacAdapter(42)

    def test_windows_queries_use_a_configurable_timeout(self):
        with patch('desktop_access.subprocess.check_output', return_value='[]') as check_output:
            self.assertEqual(WindowsAdapter(42).nodes(), [])
            self.assertEqual(check_output.call_args.kwargs['timeout'], 60)
            WindowsAdapter(42, timeout=90).nodes()
            self.assertEqual(check_output.call_args.kwargs['timeout'], 90)

    def test_all_native_scenarios_must_execute(self):
        report = {'passed': []}
        run_checks(FixtureAdapter(), report)
        self.assertEqual(len(report['passed']), 8)

    def test_rejects_sensitive_text_disabled_actions_and_wrong_roles(self):
        for attribute, value, message in [
                ('extra', [{'name': 'robot-secret-value'}], 'private text'),
                ('extra', [{'name': 'Decorative secret'}], 'private text'),
                ('disabled_enabled', True, 'reported enabled'),
                ('progress_role', 'slider', 'passive progress role'),
                ('increase_id', '', 'test tag is not the native identifier')]:
            with self.subTest(attribute=attribute, value=value):
                adapter = FixtureAdapter()
                setattr(adapter, attribute, value)
                with self.assertRaisesRegex(AssertionError, message):
                    run_checks(adapter, {'passed': []})

    def test_missing_native_nodes_fail_with_a_deadline(self):
        with self.assertRaisesRegex(AssertionError, 'Timed out'):
            wait_for(lambda: None, 'missing node', timeout=0)

    def test_rejects_modal_background_controls(self):
        adapter = FixtureAdapter()
        nodes = adapter.nodes
        adapter.nodes = lambda: nodes() + ([{'name': 'Increase'}] if adapter.modal else [])
        with self.assertRaisesRegex(AssertionError, 'modal exposes background control Increase'):
            run_checks(adapter, {'passed': []})

    def test_every_desktop_platform_rejects_a_disabled_control_reported_enabled(self):
        for platform in ['linux', 'darwin', 'win32']:
            with self.subTest(platform=platform):
                adapter = FixtureAdapter()
                adapter.disabled_enabled = True
                with self.assertRaisesRegex(AssertionError, 'reported enabled'):
                    run_checks(adapter, {'platform': platform, 'passed': []})

    def test_every_desktop_platform_passes_a_disabled_control_reported_disabled(self):
        for platform in ['linux', 'darwin', 'win32']:
            with self.subTest(platform=platform):
                report = {'platform': platform, 'passed': []}
                run_checks(FixtureAdapter(), report)
                self.assertEqual(len(report['passed']), 8)

    def test_rejects_a_disabled_action_that_claims_success(self):
        adapter = FixtureAdapter()
        activate = adapter.activate
        adapter.activate = lambda node: node['name'] == 'Disabled action' or activate(node)
        with self.assertRaisesRegex(AssertionError, 'accepted activation'):
            run_checks(adapter, {'passed': []})

    def test_rejects_missing_native_setters(self):
        adapter = FixtureAdapter()
        adapter.set_value = lambda node, value: False
        with self.assertRaisesRegex(AssertionError, 'range adjustment failed'):
            run_checks(adapter, {'passed': []})


class IosContractTests(unittest.TestCase):
    def test_accepts_complete_run(self):
        verify_summary(self.summary(), TOUCH.tests)

    def test_rejects_partial_skipped_failed_or_expected_failures(self):
        for key, value in [('passedTests', 2), ('failedTests', 1), ('skippedTests', 1),
                           ('expectedFailures', 1), ('totalTestCount', 0), ('result', 'Failed')]:
            with self.subTest(key=key):
                summary = copy.copy(self.summary())
                summary[key] = value
                with self.assertRaises(AssertionError):
                    verify_summary(summary, TOUCH.tests)
        with self.assertRaises(AssertionError):
            verify_summary({}, TOUCH.tests)

    @staticmethod
    def summary(suite=TOUCH):
        return {'passedTests': suite.tests, 'failedTests': 0, 'skippedTests': 0,
                'expectedFailures': 0, 'totalTestCount': suite.tests, 'result': 'Passed'}

    @staticmethod
    def valid_recovery_log(pid=42, recoveries=6):
        lines = [
            f'2026-12-08 06:00:0{i}.000 Df LiquidReference[{pid}:1] {ios_robot.RECOVERY_LINE}'
            for i in range(recoveries)
        ]
        lines.append(f'2026-12-08 06:00:09.000 E  LiquidReference[{pid}:1] {ios_robot.LIMIT_ABORT_LINE}')
        return '\n'.join(lines)

    def test_accepts_recovery_log_with_full_limit_sequence(self):
        verify_recovery_log(self.valid_recovery_log())

    def test_rejects_early_termination_or_crash_in_recovery_log(self):
        with self.assertRaisesRegex(AssertionError, 'recovery-limit termination'):
            verify_recovery_log('')
        with self.assertRaisesRegex(AssertionError, 'at least 6 GPU recoveries'):
            verify_recovery_log(self.valid_recovery_log(recoveries=3))
        other_pid = '\n'.join([
            f'2026-12-08 06:00:0{i}.000 Df LiquidReference[11:1] {ios_robot.RECOVERY_LINE}'
            for i in range(6)
        ])
        with self.assertRaisesRegex(AssertionError, 'at least 6 GPU recoveries'):
            verify_recovery_log(f'{other_pid}\n{self.valid_recovery_log(pid=22, recoveries=3)}')


class IosRepeatTests(unittest.TestCase):
    """The robot's main() against a stand-in `xcrun` that records its calls, with each xcodebuild run
    replaced by a canned result."""

    FAILURE = {'failureText': 'Failed to launch io.cranpose.demo: Timed out attempting to launch app.'}
    # An Xcode whose packages wait for an administrator says so before each answer.
    XCRUN = """#!/bin/sh
echo "$*" >> "$0.calls"
echo 'Install Failed: Authorisation is required to install the packages.' >&2
case "$*" in
    *'list runtimes'*) cat "$0.runtimes" ;;
    *'list devices'*) echo '{"devices": {"iOS": [{"udid": "OWN", "state": "Booted"}]}}' ;;
    *' create '*) echo OWN ;;
    *'log show'*) cat "$0.log" ;;
esac
"""
    ROBOT_DEVICES = [{'identifier': TOUCH.device_type}, {'identifier': POINTER.device_type}]
    RUNTIMES = {'runtimes': [
        {'platform': 'iOS', 'version': '26.5', 'identifier': 'ios-26-5', 'supportedDeviceTypes': ROBOT_DEVICES},
        {'platform': 'iOS', 'version': '26.10', 'identifier': 'ios-26-10-one-phone',
         'supportedDeviceTypes': [{'identifier': 'one-phone'}]},
        {'platform': 'iOS', 'version': '26.10', 'identifier': 'ios-26-10', 'supportedDeviceTypes': ROBOT_DEVICES},
        {'platform': 'watchOS', 'version': '27.0', 'identifier': 'watchos-27-0',
         'supportedDeviceTypes': [{'identifier': 'watch'}]}]}

    def failed_summary(self):
        return dict(IosContractTests.summary(), passedTests=6, failedTests=2, result='Failed',
                    testFailures=[self.FAILURE])

    def run_main(self, runs, expected=subprocess.CalledProcessError, options=(), log=None):
        """Runs main() with `runs`, each an (exit status, summary) pair, as xcodebuild's runs in order.
        Returns the report, the number of runs that happened and the error main raised, if any. Keeps
        the calls of `xcrun` in `self.calls`, with the folder of the run as `FOLDER`."""
        with tempfile.TemporaryDirectory() as root:
            app = Path(root) / 'Demo.app'
            app.mkdir()
            (app / 'Info.plist').write_bytes(plistlib.dumps(
                {'CFBundleExecutable': 'Demo', 'CFBundleIdentifier': 'io.cranpose.demo'}))
            (app / 'Demo').write_bytes(b'binary')
            xcrun = Path(root) / 'xcrun'
            xcrun.write_text(self.XCRUN)
            xcrun.chmod(0o755)
            Path(f'{xcrun}.runtimes').write_text(json.dumps(self.RUNTIMES))
            Path(f'{xcrun}.log').write_text(IosContractTests.valid_recovery_log() if log is None else log)
            folder = Path(root) / 'cranpose-ios-robot-mac-1'
            (folder / 'devices').mkdir(parents=True)
            (folder / 'left-by-a-killed-job').touch()
            output = Path(root) / 'out'
            canned = [(subprocess.CompletedProcess([], status), summary) for status, summary in runs]
            argv = ['ios_robot.py', '--app', str(app), '--output', str(output), *options]
            environment = {'PATH': f"{root}:{os.environ['PATH']}", 'RUNNER_NAME': 'mac-1'}
            raised = None
            with patch.object(sys, 'argv', argv), patch.dict(os.environ, environment), \
                    patch.object(ios_robot, 'SCRATCH_ROOT', root), \
                    patch.object(ios_robot, 'run_tests', side_effect=canned) as run_tests, \
                    contextlib.redirect_stdout(io.StringIO()):
                try:
                    ios_robot.main()
                except expected as error:
                    raised = error
            self.assertFalse(folder.exists())
            self.calls = Path(f'{xcrun}.calls').read_text().replace(str(folder), 'FOLDER').splitlines()
            return json.loads((output / 'report.json').read_text()), run_tests.call_count, raised

    def test_a_run_lives_in_a_simulator_of_its_own(self):
        for status in (0, 65):
            with self.subTest(status=status):
                report, _, raised = self.run_main([(status, IosContractTests.summary())] * 2)
                self.assertEqual((raised is None, report['device']), (status == 0, 'OWN'))
                self.assertTrue(all(call.startswith('simctl --set FOLDER/devices ') for call in self.calls))
                verbs = [call.split(' ', 3)[3] for call in self.calls]
                self.assertEqual((verbs[0], verbs[-1]), ('delete all', 'delete all'))
                self.assertIn(f'create Cranpose robot {TOUCH.device_type} ios-26-10', verbs)
                self.assertIn('install OWN FOLDER/Demo.app', verbs)

    def test_the_pointer_suite_runs_on_an_ipad_and_loses_no_gpu(self):
        report, runs, raised = self.run_main(
            [(0, IosContractTests.summary(POINTER))], options=['--suite', 'pointer'], log='')
        self.assertIsNone(raised)
        self.assertEqual((report['status'], runs), ('passed', 1))
        self.assertIn('iPad', POINTER.device_type)
        self.assertTrue(any(f'create Cranpose robot {POINTER.device_type} ' in call for call in self.calls))

    def test_a_passing_run_is_not_repeated(self):
        report, runs, raised = self.run_main([(0, IosContractTests.summary())])
        self.assertIsNone(raised)
        self.assertEqual((report['status'], runs), ('passed', 1))
        self.assertNotIn('earlier_failures', report)

    def test_a_failed_run_is_repeated_once_and_its_failures_are_kept(self):
        report, runs, raised = self.run_main([(65, self.failed_summary()), (0, IosContractTests.summary())])
        self.assertIsNone(raised)
        self.assertEqual((report['status'], runs), ('passed', 2))
        self.assertEqual(report['earlier_failures'], [[self.FAILURE]])

    def test_two_failed_runs_fail_the_robot(self):
        report, runs, raised = self.run_main([(65, self.failed_summary()), (65, self.failed_summary())])
        self.assertIsInstance(raised, subprocess.CalledProcessError)
        self.assertEqual((report['status'], runs), ('failed', 2))

    def test_a_failure_of_the_app_fails_the_robot_at_once(self):
        blank = dict(self.failed_summary(), testFailures=[
            self.FAILURE, {'failureText': 'XCTAssertTrue failed - The app drew no screen in 90 seconds'}])
        skipped = dict(IosContractTests.summary(), passedTests=7, skippedTests=1)
        for status, summary in ((65, blank), (0, skipped)):
            with self.subTest(status=status):
                report, runs, _ = self.run_main([(status, summary), (0, IosContractTests.summary())],
                                                expected=(subprocess.CalledProcessError, AssertionError))
                self.assertEqual((report['status'], runs), ('failed', 1))


class IosPrepareTests(unittest.TestCase):
    """The robot's boot and install with simctl replaced: `hangs` installs time out before one works."""

    @staticmethod
    def simulator():
        simulator = ios_robot.Simulator(Path('own'), TOUCH)
        simulator.device = 'UDID'
        return simulator

    def prepare(self, hangs):
        installs = []

        def simctl(*args, **kwargs):
            if args[4] == 'install':
                installs.append(kwargs.get('timeout'))
                if len(installs) <= hangs:
                    raise subprocess.TimeoutExpired(list(args), kwargs.get('timeout'))
            return ''

        report = {}
        raised = None
        with patch.object(ios_robot, 'boot') as boot, \
                patch.object(ios_robot, 'command', side_effect=simctl), \
                patch.object(ios_robot.subprocess, 'run') as shutdown:
            try:
                ios_robot.prepare(self.simulator(), Path('Demo.app'), report)
            except subprocess.TimeoutExpired as error:
                raised = error
        return report, installs, boot.call_count, shutdown.call_count, raised

    def test_an_install_that_works_at_once_boots_once(self):
        report, installs, boots, shutdowns, raised = self.prepare(hangs=0)
        self.assertIsNone(raised)
        self.assertEqual((report['prepare_attempts'], installs, boots, shutdowns),
                         (1, [ios_robot.STEP_SECONDS], 1, 0))

    def test_a_hung_install_shuts_the_simulator_down_and_boots_it_again(self):
        report, installs, boots, shutdowns, raised = self.prepare(hangs=1)
        self.assertIsNone(raised)
        self.assertEqual((report['prepare_attempts'], len(installs), boots, shutdowns), (2, 2, 2, 1))

    def test_a_hang_in_every_attempt_fails_the_robot(self):
        report, installs, boots, shutdowns, raised = self.prepare(hangs=ios_robot.PREPARE_ATTEMPTS)
        self.assertIsInstance(raised, subprocess.TimeoutExpired)
        self.assertNotIn('prepare_attempts', report)
        self.assertEqual((len(installs), shutdowns), (ios_robot.PREPARE_ATTEMPTS, ios_robot.PREPARE_ATTEMPTS - 1))

    def test_reading_the_app_log_boots_the_simulator_first(self):
        order = []

        def fake_boot(simulator):
            order.append(('boot', simulator.device))

        def fake_command(*args, **kwargs):
            order.append(('command', args))
            return 'log output'

        with patch.object(ios_robot, 'boot', side_effect=fake_boot), \
                patch.object(ios_robot, 'command', side_effect=fake_command):
            result = ios_robot.read_app_log(self.simulator(), 'io.cranpose.demo')
        self.assertEqual(result, 'log output')
        self.assertEqual(order[0], ('boot', 'UDID'))
        self.assertEqual(order[1][0], 'command')
        self.assertEqual(order[1][1][4:6], ('spawn', 'UDID'))

    def test_boot_handles_shutting_down_and_booting_states(self):
        for state, expect_shutdown, expect_boot in [
                ('Booted', False, False),
                ('Booting', False, False),
                ('Shutdown', False, True),
                ('Shutting Down', True, True)]:
            with self.subTest(state=state):
                calls = []

                def fake_command(*args, **kwargs):
                    calls.append(args)
                    if args[4] == 'list':
                        return json.dumps({'devices': {'iOS': [{'udid': 'UDID', 'state': state}]}})
                    return ''

                with patch.object(ios_robot, 'command', side_effect=fake_command), \
                        patch.object(ios_robot.subprocess, 'run') as shutdown:
                    ios_robot.boot(self.simulator())
                self.assertEqual(shutdown.call_count, int(expect_shutdown))
                boot_calls = [c for c in calls if c[4] == 'boot']
                self.assertEqual(len(boot_calls), int(expect_boot))
                self.assertEqual(calls[-1][4:6], ('bootstatus', 'UDID'))


class WebDriverSessionTests(unittest.TestCase):
    TIMEOUT_ERROR = (
        '{"value":{"error":"session not created","message":"Could not create a session: '
        'The session timed out while connecting to a Safari instance."}}'
    )
    PERMANENT_ERROR = (
        '{"value":{"error":"session not created","message":"Allow Remote Automation is disabled."}}'
    )

    def test_retries_only_transient_session_start_timeouts(self):
        session_reply = {'sessionId': 's1', 'capabilities': {'browserName': 'safari'}}
        for message, recover, expected_posts in [
                (self.TIMEOUT_ERROR, True, 2),
                (self.TIMEOUT_ERROR, False, web_ime_robot.SESSION_ATTEMPTS),
                (self.PERMANENT_ERROR, False, 1)]:
            with self.subTest(message=message, recover=recover):
                posts = []

                def fake_call(_self, method, path, payload=None):
                    if method == 'GET' and path == '/status':
                        return {'ready': True}
                    posts.append((method, path, payload))
                    if recover and len(posts) == 2:
                        return session_reply
                    raise RuntimeError(message)

                with patch.object(web_ime_robot.WebDriver, 'call', autospec=True, side_effect=fake_call), \
                        patch.object(web_ime_robot.time, 'sleep') as sleep:
                    if recover:
                        driver = web_ime_robot.WebDriver('http://127.0.0.1:4444', {'browserName': 'safari'})
                        self.assertEqual(driver.session, '/session/s1')
                    else:
                        with self.assertRaises(RuntimeError):
                            web_ime_robot.WebDriver('http://127.0.0.1:4444', {'browserName': 'safari'})
                self.assertEqual(len(posts), expected_posts)
                self.assertEqual(sleep.call_count, expected_posts - 1)


class WebRobotTimeoutTests(unittest.TestCase):
    def test_timeout_prints_browser_log_and_reraises(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            site = root / 'site'
            site.mkdir()
            (site / 'index.html').write_text('<!doctype html>')
            hang = root / 'hang.mjs'
            hang.write_text(
                'console.log("[+0.0s] start step-A");\n'
                'console.log("[+0.1s] start step-B-hung");\n'
                'setInterval(() => {}, 1000);\n'
            )
            out = root / 'out'
            buf = io.StringIO()
            with patch.dict(web_robot.CHECKS, {'timeout-probe': (str(hang), [], 1)}), \
                    patch.object(sys, 'argv', [
                        'web_robot.py', '--check', 'timeout-probe',
                        '--site', str(site), '--output', str(out), '--chrome', '/bin/true',
                    ]), \
                    contextlib.redirect_stdout(buf):
                with self.assertRaises(subprocess.TimeoutExpired):
                    web_robot.main()
            output = buf.getvalue()
            self.assertIn('[+0.0s] start step-A', output)
            self.assertIn('[+0.1s] start step-B-hung', output)

    def test_sigterm_terminates_browser_child_group(self):
        if os.name != 'posix':
            self.skipTest('POSIX signal test')
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            site = root / 'site'
            site.mkdir()
            (site / 'index.html').write_text('<!doctype html>')
            marker = root / 'child.pid'
            out = root / 'out'
            hold = root / 'hold.mjs'
            hold.write_text(
                'import { writeFileSync } from "node:fs";\n'
                f'writeFileSync({str(marker)!r}, String(process.pid));\n'
                'setInterval(() => {}, 1000);\n'
            )
            driver = root / 'driver.py'
            driver.write_text(
                'import sys\n'
                'from unittest.mock import patch\n'
                f'sys.path.insert(0, {str(Path(__file__).resolve().parent.parent)!r})\n'
                'import web_robot\n'
                f'with patch.dict(web_robot.CHECKS, {{"sig-probe": ({str(hold)!r}, [], 60)}}), \\\n'
                f'        patch.object(sys, "argv", ["web_robot.py", "--check", "sig-probe", '
                f'"--site", {str(site)!r}, "--output", {str(out)!r}, "--chrome", "/bin/true"]):\n'
                '    web_robot.main()\n'
            )
            proc = subprocess.Popen([sys.executable, str(driver)],
                                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            try:
                deadline = time.monotonic() + 10.0
                while not marker.exists() and time.monotonic() < deadline:
                    time.sleep(0.05)
                self.assertTrue(marker.exists(), 'web_robot child never started')
                child_pid = int(marker.read_text().strip())
                proc.send_signal(signal.SIGTERM)
                proc.wait(timeout=10)
                deadline = time.monotonic() + 5.0
                alive = True
                while time.monotonic() < deadline:
                    try:
                        os.kill(child_pid, 0)
                    except ProcessLookupError:
                        alive = False
                        break
                    time.sleep(0.05)
                self.assertFalse(alive, f'child process {child_pid} survived web_robot SIGTERM')
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait(timeout=5)
                if proc.stdout is not None:
                    proc.stdout.close()

if __name__ == '__main__':
    unittest.main()
