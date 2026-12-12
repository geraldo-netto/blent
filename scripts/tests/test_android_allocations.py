"""T589: missing/reset ART counters cannot become claimed zero allocation/GC."""
from copy import deepcopy
import importlib.util
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'benchmarks'))
SPEC = importlib.util.spec_from_file_location('allocations', Path(__file__).resolve().parents[1] / 'benchmarks/android-allocations.py')
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class AllocationCountersTests(unittest.TestCase):
    def test_t589_counter_differences_preserve_unknown_and_reset_states(self):
        self.assertEqual(MODULE.difference({'bytes': '100'}, {'bytes': '123'}, 'bytes'), 23)
        self.assertEqual(MODULE.difference({'bytes': '100'}, {'bytes': '100'}, 'bytes'), 0)
        for before, after in [({}, {}), ({'bytes': '5'}, {'bytes': '4'}),
                              ({'bytes': ''}, {'bytes': '4'}), ({'bytes': '-1'}, {'bytes': '4'})]:
            self.assertIsNone(MODULE.difference(before, after, 'bytes'))


def connection_fixture(pid=101):
    return dict(
        pid=pid, process_started_ms=200 + pid, source='a' * 64 + ':profile',
        workload=dict(
            name='connection-management-rejection', native_transport_retired=True,
            peer_thread_retired=True, packets=11, elapsed_ns=17, startup_ns=18,
            retirement_ns=19, before={}, after={}, settled_after={},
            counts=dict(MODULE.CONNECTION_COUNTS, sent_wire_frames=5, received_wire_frames=6),
            memory_settled=dict(java_heap_used_bytes=10, native_heap_allocated_bytes=20,
                                rss_kib=30, rss_high_water_kib=None),
        ),
    )


class ConnectionWorkloadTests(unittest.TestCase):
    def test_t2102_rejects_mismatched_identity_counts_and_retirement(self):
        sample = connection_fixture()
        with self.assertRaisesRegex(RuntimeError, 'different process'):
            MODULE.connection_summary(sample, 102)
        for key, value in [('native_transport_retired', False), ('peer_thread_retired', False),
                           ('packets', 12), ('counts', dict(sample['workload']['counts'], offers=255))]:
            invalid = deepcopy(sample)
            invalid['workload'][key] = value
            with self.assertRaisesRegex(RuntimeError, 'retirement|counts'):
                MODULE.connection_summary(invalid, 101)

    def test_t2102_source_identity_requires_the_profile_variant(self):
        sample = connection_fixture()
        self.assertEqual(MODULE.connection_summary(sample, 101)['source'], sample['source'])
        for variant in ('', ':optimized', ':debug'):
            sample['source'] = 'a' * 64 + variant
            with self.assertRaisesRegex(RuntimeError, 'source identity'):
                MODULE.connection_summary(sample, 101)

    def test_t2102_comparison_requires_matched_distinct_trials_and_reports_unknown(self):
        first = MODULE.connection_summary(connection_fixture(), 101)
        second = MODULE.connection_summary(connection_fixture(102), 102)
        summary = MODULE.connection_comparison([first, second])
        self.assertEqual(summary['matched_counts']['retired_events'], 256)
        self.assertEqual(summary['metrics']['retained_rss_kib']['median'], 30)
        self.assertIsNone(summary['metrics']['peak_rss_kib'])
        with self.assertRaisesRegex(RuntimeError, 'reused'):
            MODULE.connection_comparison([first, first])
        second['counts']['offers'] = 1
        with self.assertRaisesRegex(RuntimeError, 'workload counts'):
            MODULE.connection_comparison([first, second])


    def test_t1527_requires_matched_pressure_and_original_native_cancellation(self):
        sample = connection_fixture()
        row = dict(sample.pop('workload'), **MODULE.FLOW_COUNTS, cancellation_retired=True, wait_calls=40)
        sample['flow'] = row
        report = MODULE.flow_summary(sample, 101)
        self.assertEqual(report['counts'], MODULE.FLOW_COUNTS)
        self.assertTrue(report['native_transport_retired'])
        for key, wrong in [('cancellation_retired', False), ('native_reads', 256),
                           ('refusals', 511), ('accepted_bytes', 339903), ('wait_calls', 0)]:
            invalid = deepcopy(sample)
            invalid['flow'][key] = wrong
            with self.assertRaisesRegex(RuntimeError, 'retire|domain'):
                MODULE.flow_summary(invalid, 101)


if __name__ == '__main__':
    unittest.main()
