import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
from typing import NamedTuple


# A simulator once left a launch unserviced for 30 seconds while it showed only its home screen
# (nightly 42557380010, 2026-11-09), which fails a test for a reason outside the app. A run whose
# every failure is that one repeats once, with a warning on the job. Any other failure is the app's.
ATTEMPTS = 2
UNSERVICED_LAUNCH = 'Timed out attempting to launch app'
# The first run builds the app and the tests, which took 14.5 minutes of the former 15-minute limit
# on the hosted runner on 2026-11-09. The second run finds them built.
FIRST_RUN_SECONDS = 1500
RERUN_SECONDS = 600


def command(*args, timeout=120):
    """Returns what the command answers on stdout; its notices on stderr come with a failure alone."""
    result = subprocess.run(list(args), text=True, capture_output=True, check=False, timeout=timeout)
    if result.returncode:
        raise subprocess.CalledProcessError(result.returncode, args, output=result.stdout + result.stderr)
    return result.stdout


# The hosted runner's simulator is slow at times. A cold boot took over 120 seconds twice on
# 2026-10-15. On 2026-11-13 (nightly 43360157573) a first boot hung past five minutes; booted
# again, the simulator left the app's install unanswered for 120 seconds. Booting and installing
# therefore wait five minutes each, and a hang shuts the simulator down and starts both again.
PREPARE_ATTEMPTS = 3
STEP_SECONDS = 300


# The run keeps the device set, the app and the build in one folder on the internal volume. On
# macm3 a simulator process that opens a file on the external volume, where the runners work, can
# stop at a privacy dialog of that host.
SCRATCH_ROOT = '/Users/Shared'
TESTS_FOLDER = Path(__file__).resolve().parents[2] / 'apps/liquid-reference/LiquidReferenceTests'


class Suite(NamedTuple):
    """The tests of one class and the device that they run on."""

    test_class: str
    device_type: str
    loses_the_gpu: bool

    @property
    def tests(self):
        """How many tests the class has, so that a run which left one out fails."""
        source = (TESTS_FOLDER / f'{self.test_class}.swift').read_text(encoding='utf-8')
        return len(re.findall(r'^\s*func test\w*\(', source, re.MULTILINE))


SUITES = {
    'touch': Suite('AccessibilityRobotTests',
                   'com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro', loses_the_gpu=True),
    # An iPhone has no pointer.
    'pointer': Suite('PointerRobotTests',
                     'com.apple.CoreSimulator.SimDeviceType.iPad-Pro-13-inch-M5-16GB', loses_the_gpu=False),
}


class Simulator:
    """A new device for `suite` on the newest iOS runtime that has one, in a device set of its own under `folder`."""

    def __init__(self, folder, suite):
        self.folder = folder
        self.suite = suite
        self.device_set = folder / 'devices'
        self.device = None

    def simctl(self, *args, **kwargs):
        return command('xcrun', 'simctl', '--set', str(self.device_set), *args, **kwargs)

    def try_simctl(self, *args):
        with contextlib.suppress(subprocess.TimeoutExpired):
            subprocess.run(['xcrun', 'simctl', '--set', str(self.device_set), *args], check=False, timeout=120)

    def create(self):
        self.device_set.mkdir(parents=True)
        runtimes = json.loads(self.simctl('list', 'runtimes', 'available', '--json'))['runtimes']
        runtime = max((r for r in runtimes if any(
                           device['identifier'] == self.suite.device_type for device in r['supportedDeviceTypes'])),
                      key=lambda r: [int(part) for part in r['version'].split('.')])
        self.device = self.simctl('create', 'Cranpose robot', self.suite.device_type, runtime['identifier']).strip()

    def delete(self):
        if self.folder.exists():
            self.try_simctl('delete', 'all')
            shutil.rmtree(self.folder, ignore_errors=True)


@contextlib.contextmanager
def own_simulator(suite):
    simulator = Simulator(
        Path(SCRATCH_ROOT) / f"cranpose-ios-robot-{os.environ.get('RUNNER_NAME', os.getpid())}", suite)
    # A killed job of this runner leaves its simulator running.
    simulator.delete()
    try:
        simulator.create()
        yield simulator
    finally:
        simulator.delete()


def boot(simulator):
    """Boots the simulator, unless it runs already, and waits until it is ready."""
    devices = json.loads(simulator.simctl('list', 'devices', 'available', '--json'))
    state = next(d['state'] for group in devices['devices'].values() for d in group
                 if d['udid'] == simulator.device)
    if state == 'Shutting Down':
        simulator.try_simctl('shutdown', simulator.device)
        state = 'Shutdown'
    if state not in ('Booted', 'Booting'):
        simulator.simctl('boot', simulator.device)
    simulator.simctl('bootstatus', simulator.device, '-b', timeout=STEP_SECONDS)


def prepare(simulator, app, report):
    """Boots the simulator and installs the app on it."""
    for attempt in range(1, PREPARE_ATTEMPTS + 1):
        try:
            boot(simulator)
            # On iOS 27.2 a new simulator whose look an XCTest changes first stays light for good.
            for appearance in ('dark', 'light'):
                simulator.simctl('ui', simulator.device, 'appearance', appearance)
            simulator.simctl('install', simulator.device, str(app), timeout=STEP_SECONDS)
            report['prepare_attempts'] = attempt
            return
        except subprocess.TimeoutExpired:
            if attempt == PREPARE_ATTEMPTS:
                raise
            simulator.try_simctl('shutdown', simulator.device)


def run_tests(simulator, output, attempt):
    """Runs the XCTest suite once and returns the process result and the test summary."""
    results = output.resolve() / f'results-{attempt}.xcresult'
    with (output / f'xcodebuild-{attempt}.log').open('w') as log:
        result = subprocess.run([
            'xcodebuild', '-project', 'apps/liquid-reference/LiquidReference.xcodeproj',
            '-scheme', 'LiquidReference', '-configuration', 'Release',
            f'-DVTSimulatorSetLocation={simulator.device_set}',
            '-destination', f'platform=iOS Simulator,id={simulator.device}',
            '-derivedDataPath', str(simulator.folder / 'build'),
            '-resultBundlePath', str(results), '-parallel-testing-enabled', 'NO',
            f'-only-testing:LiquidReferenceTests/{simulator.suite.test_class}', 'test'],
            stdout=log, stderr=subprocess.STDOUT, check=False,
            timeout=FIRST_RUN_SECONDS if attempt == 1 else RERUN_SECONDS)
    summary = json.loads(command('xcrun', 'xcresulttool', 'get', 'test-results', 'summary',
                                 '--path', str(results)))
    if not summary.get('totalTestCount'):
        print('no test ran; the end of its log:', (output / f'xcodebuild-{attempt}.log').read_text()[-3000:], sep='\n')
    return result, summary


RECOVERY_LINE = '[gpu-device] opened a new device after the last one was lost'
LIMIT_ABORT_LINE = 'iOS launch error: the GPU device was lost and could not be replaced'
EXPECTED_LIMIT_TEST_RECOVERIES = 6
PID_PATTERN = re.compile(r'\[(\d+):')


def verify_summary(summary, tests):
    if (summary.get('passedTests') != tests or summary.get('failedTests') != 0
            or summary.get('skippedTests') != 0 or summary.get('expectedFailures') != 0
            or summary.get('totalTestCount') != tests or summary.get('result') != 'Passed'):
        raise AssertionError(
            f'{tests} iOS robot tests must execute and pass: {summary}'
        )


def verify_recovery_log(app_log):
    lines = app_log.splitlines()
    abort_indices = [index for index, line in enumerate(lines) if LIMIT_ABORT_LINE in line]
    if not abort_indices:
        raise AssertionError(
            f'app log did not record recovery-limit termination ({LIMIT_ABORT_LINE})'
        )
    abort_index = abort_indices[-1]
    pid_match = PID_PATTERN.search(lines[abort_index])
    start = abort_indices[-2] + 1 if len(abort_indices) >= 2 else 0
    window = lines[start:abort_index]
    if pid_match:
        pid = pid_match.group(1)
        recoveries = sum(
            1 for line in window
            if RECOVERY_LINE in line and (m := PID_PATTERN.search(line)) and m.group(1) == pid
        )
    else:
        recoveries = sum(1 for line in window if RECOVERY_LINE in line)
    if recoveries < EXPECTED_LIMIT_TEST_RECOVERIES:
        raise AssertionError(
            f'expected at least {EXPECTED_LIMIT_TEST_RECOVERIES} GPU recoveries before limit exit, saw {recoveries}'
        )


def read_app_log(simulator, bundle_id):
    # `xcodebuild` can leave the simulator shut down once tests finish; ensure
    # it is booted before reading the persisted unified log store.
    boot(simulator)
    return simulator.simctl(
        'spawn', simulator.device, 'log', 'show', '--last', '1h', '--style', 'compact',
        '--predicate', f'subsystem == "{bundle_id}"')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--app', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--suite', choices=SUITES, default='touch')
    args = parser.parse_args()
    with own_simulator(SUITES[args.suite]) as simulator:
        run_robot(args, simulator)


def run_robot(args, simulator):
    args.output.mkdir(parents=True, exist_ok=False)
    info = plistlib.loads((args.app / 'Info.plist').read_bytes())
    binary = args.app / info['CFBundleExecutable']
    report = {'platform': 'ios-simulator', 'device': simulator.device, 'status': 'running',
              'binary_sha256': hashlib.sha256(binary.read_bytes()).hexdigest()}
    app_log = None
    try:
        app = shutil.copytree(args.app, simulator.folder / args.app.name, symlinks=True)
        prepare(simulator, app, report)
        earlier_failures = []
        for attempt in range(1, ATTEMPTS + 1):
            result, summary = run_tests(simulator, args.output, attempt)
            report['summary'] = summary
            try:
                result.check_returncode()
                verify_summary(summary, simulator.suite.tests)
                app_log = read_app_log(simulator, info['CFBundleIdentifier'])
                if simulator.suite.loses_the_gpu:
                    verify_recovery_log(app_log)
                break
            except (subprocess.CalledProcessError, AssertionError):
                failures = summary.get('testFailures', [])
                unserviced = failures and all(UNSERVICED_LAUNCH in f['failureText'] for f in failures)
                if attempt == ATTEMPTS or not unserviced:
                    raise
                earlier_failures.append(failures)
                report['earlier_failures'] = earlier_failures
                print(f'::warning title=iOS robot::the simulator left {len(failures)} launches unserviced; the run repeats')
        report['status'] = 'passed'
    except BaseException as error:
        report.update(status='failed', error=str(error))
        output = getattr(error, 'output', None)
        if output:
            (args.output / 'command-error.log').write_bytes(output.encode() if isinstance(output, str) else output)
        raise
    finally:
        # The app's own log: its pipeline builds and frames it could not draw.
        try:
            if app_log is None:
                app_log = read_app_log(simulator, info['CFBundleIdentifier'])
            (args.output / 'app.log').write_text(app_log)
        except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
            report['app_log_error'] = str(error)
        (args.output / 'report.json').write_text(json.dumps(report, indent=2) + '\n')
        print(json.dumps(report, indent=2))


if __name__ == '__main__':
    main()
