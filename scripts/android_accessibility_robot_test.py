import unittest

from android_accessibility_robot import completed_tests

RAN = ('INSTRUMENTATION_STATUS: class=demo.PageTest\nINSTRUMENTATION_STATUS_CODE: 1\n'
       'INSTRUMENTATION_STATUS: class=demo.PageTest\nINSTRUMENTATION_STATUS_CODE: 0\n')


class InstrumentationResultTest(unittest.TestCase):
    def test_accepts_completed_robot_tests(self):
        output = RAN + 'Time: 2.5\nOK (2 tests)\nINSTRUMENTATION_CODE: -1\n'
        self.assertEqual(completed_tests(output, ['demo.PageTest']), 2)

    def test_names_the_class_of_which_no_test_ran(self):
        with self.assertRaisesRegex(RuntimeError, 'demo.OtherTest'):
            completed_tests(RAN + 'OK (1 test)\n', ['demo.PageTest', 'demo.OtherTest'])

    def test_rejects_empty_failed_and_incomplete_instrumentation(self):
        for result in ['OK (0 tests)\n', 'INSTRUMENTATION_CODE: -1\n',
                       'FAILURES!!!\nTests run: 1,  Failures: 1\n',
                       'OK (1 test)\nINSTRUMENTATION_FAILED: runner crashed\n',
                       'OK (1 test)\nOK (1 test)\n',
                       'INSTRUMENTATION_STATUS_CODE: -3\nOK (1 test)\n',
                       'INSTRUMENTATION_STATUS_CODE: -4\nOK (1 test)\n']:
            with self.subTest(result=result), self.assertRaises(RuntimeError):
                completed_tests(RAN + result, ['demo.PageTest'])


if __name__ == '__main__':
    unittest.main()
