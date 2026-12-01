import os
import unittest
from types import SimpleNamespace
from unittest.mock import patch

import run_matrix


class DefaultsEnvironmentTest(unittest.TestCase):
    def test_truncated_probe_mode_does_not_leak_into_defaults_query(self):
        args = SimpleNamespace(visit_budget=200, root_rebuild_nodes=None, root_rebuild_ms=None)
        with patch.dict(os.environ, {"RT_TRUNCATED_PROBES": "prefix"}), patch.object(
            run_matrix.subprocess, "run",
            return_value=SimpleNamespace(stdout="DEFAULTS\troot_rebuild_nodes=50000\troot_rebuild_ms_cap=-1\n"),
        ) as run:
            self.assertEqual(run_matrix.query_effective_rrb(args), ("50000", "-1"))
            self.assertNotIn("RT_TRUNCATED_PROBES", run.call_args.kwargs["env"])
            self.assertEqual(run.call_args.kwargs["env"]["RT_BENCH_PRINT_DEFAULTS"], "1")


if __name__ == "__main__":
    unittest.main()
