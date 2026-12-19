"""Exercise the invariant inventory and solver contract with Z3."""

from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class InvariantRunnerTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.suite = Path(tmp.name) / "staged proofs"
        shutil.copytree(Path(__file__).parent, self.suite)
        self.proof = self.suite / "01_shell_guard_heredoc_mask_offsets.smt2"

    def check_suite(self, *, failure=None):
        result = subprocess.run(
            [self.suite / "run_all.sh"], capture_output=True, text=True
        )
        if failure is None:
            self.assertEqual(result.returncode, 0, result.stderr)
        else:
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertIn(failure, result.stderr)

    def test_inventory(self):
        self.check_suite()
        extra = self.suite / "extra proof.smt2"
        extra.write_text("(check-sat)\n")
        self.check_suite(failure=extra.name)
        extra.unlink()
        self.proof.unlink()
        self.check_suite(failure=self.proof.name)
        for proof in self.suite.glob("*.smt2"):
            proof.unlink()
        self.check_suite(failure="no SMT proofs")

    def test_invalid_solver_results(self):
        for source, error in [
            ("(check-sat)", "got sat"),
            ("(assert false) (check-sat) (reset) (check-sat)", "unsat\nsat"),
            ("(assert 1)", "Z3 failed"),
        ]:
            with self.subTest(source=source):
                self.proof.write_text(source + "\n")
                self.check_suite(failure=error)
