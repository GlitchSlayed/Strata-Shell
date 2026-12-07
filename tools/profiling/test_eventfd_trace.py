from unittest import TestCase
from eventfd_trace import completed_polls, eventfd_writes


class EventfdTraceTests(TestCase):
    def test_successful_signals_only_with_inclusive_nanosecond_bounds(self):
        def line(time, fd="31<anon_inode:[eventfd]>", result="8"):
            return f'{time} write({fd}, "\\1"..., 8) = {result}'
        rows = [line("8.000000099"), line("8.0000001"), line("8.12"), line("8.120000001"),
                line("8.1", result="-1 EAGAIN"), line("8.1", fd="6</tmp/log>")]
        self.assertEqual(eventfd_writes(rows, 8_000_000_100, 8_120_000_000), {"31": 2})

    def test_only_completed_epoll_calls_inside_the_interval(self):
        rows = [
            "10.000001 epoll_wait(9, [{events=EPOLLIN}], 16, -1) = 1",
            "10.000002 epoll_pwait2(9, [], 16, NULL, NULL, 8) = 0",
            "10.000003 epoll_pwait(9,  <detached ...>",
            "10.000002 epoll_wait(9, [], 16, -1) = -1 EINTR",
            "11.000001 epoll_wait(9, [], 16, 2) = 0",
        ]
        self.assertEqual(completed_polls(rows, 10_000_001_000, 11_000_000_000), 2)
