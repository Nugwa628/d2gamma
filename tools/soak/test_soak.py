"""The self-test of soak.py, so that tools/dev/check runs it."""
import unittest

import soak


class Soak(unittest.TestCase):
    def test_selftest(self):
        self.assertEqual(soak.selftest(), 0)


if __name__ == "__main__":
    unittest.main()
