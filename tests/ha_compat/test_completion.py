"""Exercise incomplete mixed runs that still give pytest a green result."""

import os
import subprocess
import sys
import unittest
from pathlib import Path


class TestCompletion(unittest.TestCase):
    def assert_incomplete(self, options: str, summary: str) -> None:
        result = subprocess.run(
            [sys.executable, str(Path(__file__).with_name("run_tests.py")), "--all"],
            env={**os.environ, "PYTEST_ADDOPTS": options},
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
        )
        self.assertIn(summary, result.stdout)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("Incomplete mixed HA suite", result.stdout)

    def test_partial_success_cannot_satisfy_full_run(self) -> None:
        self.assert_incomplete("-k test_entries_gets_entries", "1 passed, 653 deselected")

    def test_collecting_every_case_is_not_completion(self) -> None:
        self.assert_incomplete("--collect-only", "654 tests collected")
