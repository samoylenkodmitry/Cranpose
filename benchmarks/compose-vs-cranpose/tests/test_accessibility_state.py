"""Whether an accessibility service is bound, read from `dumpsys accessibility`."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from measure import accessibility_bound

# The lines of the Mate 20 X, whose one service is switched on.
DUMP = """ACCESSIBILITY MANAGER (dumpsys accessibility)

User state[attributes:{{id=0, currentUser=true, touchExplorationEnabled=false}}
     Bound services:{{{bound}}}
     Enabled services:{{{{dev.example.host/dev.example.host.Service}}}}
     Binding services:{{{binding}}}
     Crashed services:{{}}]
"""
SERVICE = '{dev.example.host/dev.example.host.Service}'


class AccessibilityStateTest(unittest.TestCase):
    def test_only_a_bound_service_counts(self):
        bound = DUMP.format(bound='Service[label=Host, feedbackType[FEEDBACK_GENERIC], capabilities=33]', binding='')
        self.assertIs(accessibility_bound(bound), True)
        dead = DUMP.format(bound='', binding=SERVICE)
        self.assertIs(accessibility_bound(dead), False, 'switched on, and its process is dead')

    def test_a_service_bound_for_any_user_counts(self):
        text = DUMP.format(bound='', binding='') + DUMP.format(bound='Service[label=Host]', binding='')
        self.assertIs(accessibility_bound(text), True)

    def test_a_dump_without_the_line_is_not_read_as_unbound(self):
        self.assertIsNone(accessibility_bound("Can't find service: accessibility"))


if __name__ == '__main__':
    unittest.main()
