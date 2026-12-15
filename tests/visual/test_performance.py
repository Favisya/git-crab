import unittest

from performance import summarize
from performance_summary import stack


class Percentiles(unittest.TestCase):
    def test_failures_do_not_become_fast_samples(self):
        def row(value):
            return {k: value for k in ['ready_ms', 'ttfb_ms', 'dcl_ms', 'transfer_bytes_at_read']}
        results = summarize([row(value) for value in range(1, 21)] + [{'failure': 'readiness-timeout'}])
        self.assertEqual((results['attempted'], results['completed'], results['failed']), (21, 20, 1))
        self.assertEqual(results['ready_ms'], {'p50': 10.5, 'p95': 19})
        self.assertNotIn('ready_ms', summarize([{'failure': 'http-error'}]))

    def test_cpu_and_rss_include_all_service_containers(self):
        def services(cpu, rss):
            return {'cpu_seconds': cpu, 'rss_sum_mib': rss}
        points = [{'containers': {'app': services(12, 10), 'db': services(4, 8)}},
                  {'containers': {'app': services(15, 20), 'db': services(6, 7)}}]
        result = stack(points, ['app', 'db'])
        self.assertEqual(result['cpu_seconds_over_entire_run'], 5)
        self.assertEqual(result['summed_rss_mib'], {'p50': 22.5, 'p95': 27, 'peak_sample': 27})


if __name__ == '__main__':
    unittest.main()
