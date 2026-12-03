#!/usr/bin/env python3
"""Run one command and measure it (Phase 37, BASE-01).

usage: maxrss.py CMD [ARGS...]

The command gets stdin from /dev/null. Its stdout and stderr stay the
stdout and stderr of this wrapper. When the command ends, the wrapper
prints one last stdout line:

  MAXRSS wall_s=<f> cpu_s=<f> cpu_user_s=<f> cpu_sys_s=<f> maxrss_bytes=<n>
         blocks_in_count=<n> blocks_out_count=<n> rc=<n>

(all on one line). The exit status is the status of the command, or
128 + the signal number when a signal ended it. The numbers come from
getrusage(RUSAGE_CHILDREN), so they cover the command and every process
that it started and waited for. ru_maxrss is in bytes on macOS and in KiB
on Linux.

The command runs in its own process group. When this wrapper gets SIGTERM
or SIGINT, it sends the same signal to that group, waits for the command,
prints the line and exits with 128 + the signal number. Only the group of
this one command is signalled.
"""

import os
import resource
import signal
import subprocess
import sys
import time


def main(argv):
    if not argv:
        print("usage: maxrss.py CMD [ARGS...]", file=sys.stderr)
        return 2
    start = time.monotonic()
    try:
        child = subprocess.Popen(argv, stdin=subprocess.DEVNULL,
                                 start_new_session=True)
    except OSError as err:
        print("maxrss.py: cannot run %s: %s" % (argv[0], err), file=sys.stderr)
        return 127
    stopped_by = []

    def forward(signum, _frame):
        stopped_by.append(signum)
        try:
            os.killpg(child.pid, signum)
        except OSError:
            pass

    signal.signal(signal.SIGTERM, forward)
    signal.signal(signal.SIGINT, forward)
    while True:
        try:
            status = child.wait()
            break
        except KeyboardInterrupt:
            continue
    wall = time.monotonic() - start
    if status < 0:
        rc = 128 + (-status)
    else:
        rc = status
    if stopped_by and rc == 0:
        rc = 128 + stopped_by[0]
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    unit = 1 if sys.platform == "darwin" else 1024
    sys.stdout.flush()
    print("MAXRSS wall_s=%.3f cpu_s=%.3f cpu_user_s=%.3f cpu_sys_s=%.3f "
          "maxrss_bytes=%d blocks_in_count=%d blocks_out_count=%d rc=%d"
          % (wall, usage.ru_utime + usage.ru_stime, usage.ru_utime,
             usage.ru_stime, usage.ru_maxrss * unit, usage.ru_inblock,
             usage.ru_oublock, rc))
    sys.stdout.flush()
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
