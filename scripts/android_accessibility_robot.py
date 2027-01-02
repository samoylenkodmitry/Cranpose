import argparse
import hashlib
import json
from pathlib import Path
import re

from android_robot_device import locked_device


# CranposeWebViewTabTest loads a page from the network: `just test-webview-android` runs it.
TEST_CLASSES = [f'com.compose_rs.demo.{name}' for name in [
    'CranposeAccessibilityNavigationTest',
    'CranposeAccessibilityAuditTest',
    'CranposeAccessibilityParserTest',
    'CranposeAccessibilityInteractionTest',
    'CranposeActivityKeepScreenOnTest',
    'CranposeNightModeTest',
    'CranposeGpuDeviceLossTest']] + ['dev.cranpose.android.CranposeFirstCompositionTest']


def failure_report(output):
    """The failed tests with the first lines of their stacks, or the end of a run that crashed."""
    failed = []
    for block in re.split(r'^INSTRUMENTATION_STATUS_CODE: .*$', output, flags=re.M):
        fields = dict(re.findall(
            r'^INSTRUMENTATION_STATUS: (class|test|stack)=(.*(?:\n(?!INSTRUMENTATION_).*)*)', block, re.M))
        if 'stack' in fields:
            stack = '\n'.join(fields['stack'].splitlines()[:6])
            failed.append(f"{fields['class'].strip()}#{fields['test'].strip()}: {stack}")
    return '\n'.join(failed) or '\n'.join(output.splitlines()[-20:])


def completed_tests(output, classes):
    results = re.findall(r'^OK \((\d+) tests?\)$', output, re.M)
    if (len(results) != 1 or int(results[0]) < 1 or 'FAILURES!!!' in output
            or 'INSTRUMENTATION_FAILED' in output
            or re.search(r'^INSTRUMENTATION_STATUS_CODE: -(?:[1-4])\s*$', output, re.M)):
        raise RuntimeError(f'Android accessibility robot did not pass:\n{failure_report(output)}')
    ran = set(re.findall(r'^INSTRUMENTATION_STATUS: class=(\S+)', output, re.M))
    missing = [name for name in classes if name not in ran]
    if missing:
        raise RuntimeError(f"No test ran of {', '.join(missing)}")
    return int(results[0])


def main():
    root = Path(__file__).resolve().parents[1]
    apk_root = root / 'apps/android-demo/android/app/build/outputs/apk'
    parser = argparse.ArgumentParser()
    parser.add_argument('--serial', required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--app-apk', type=Path, default=apk_root / 'release/app-release.apk')
    parser.add_argument('--test-apk', type=Path,
                        default=apk_root / 'androidTest/release/app-release-androidTest.apk')
    parser.add_argument('--connected-only', action='store_true')
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    report = {'serial': args.serial, 'status': 'running', 'apks': {}}
    try:
        with locked_device(args.serial) as device:
            for apk in [args.app_apk, args.test_apk]:
                with apk.open('rb') as source:
                    report['apks'][str(apk)] = hashlib.file_digest(source, 'sha256').hexdigest()
                device.wake()
                device.command('install', '-r', '-t', str(apk), timeout=180)
            device.wake()
            navigation, *others = TEST_CLASSES
            if args.connected_only:
                navigation = ','.join(f'{navigation}#{test}' for test in [
                    'connectedAccessibilityTracksPageChangesInBothDirections',
                    'stoppedAndResumedActivityKeepsItsPageAndDraws'])
            output = device.command(
                'shell', 'am', 'instrument', '-w', '-r', '-e', 'class',
                ','.join([navigation, *others]),
                'com.compose_rs.demo.robot.test/androidx.test.runner.AndroidJUnitRunner',
                # A run that hangs ends here. Its 27 tests take 68 to 77 s on most of
                # GitHub's machines and passed 120 s on a slow one.
                timeout=300)
            (args.output / 'instrumentation.log').write_text(output)
            report['tests_passed'] = completed_tests(output, TEST_CLASSES)
            report['reconnect'] = 'not_requested' if args.connected_only else 'included'
            report['status'] = 'passed'
            print(output)
    except BaseException as error:
        report.update(status='failed', error=str(error))
        output = getattr(error, 'output', None)
        if output:
            text = output if isinstance(output, str) else output.decode(errors='replace')
            (args.output / 'command-error.log').write_text(text)
            print(failure_report(text))
        raise
    finally:
        (args.output / 'report.json').write_text(json.dumps(report, indent=2) + '\n')


if __name__ == '__main__':
    main()
