"""Owned offline compiler/codec processes; callers own their bounded input/logs.

Supported tools keep children in the original process group and join them on
normal exit. Process exit is not proof of an arbitrary native device fence.
"""
import os
import signal
import subprocess
import time


def start(arguments, **options):
    return subprocess.Popen(arguments, start_new_session=True, **options)


def joined(process):
    """Observe original retirement even if cleanup is interrupted again."""
    while True:
        try:
            return process.wait()
        except (KeyboardInterrupt, InterruptedError):
            continue


def signal_group(process, signum):
    # Only the owning thread reaps. An exited, unreaped leader still pins its group ID.
    if process.returncode is None:
        try:
            os.killpg(process.pid, signum)
        except ProcessLookupError:
            pass


def await_termination(process, grace):
    signal_group(process, signal.SIGTERM)
    deadline = time.monotonic() + grace
    while time.monotonic() < deadline:
        status = os.waitid(os.P_PID, process.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT)
        if status is not None:
            break
        time.sleep(min(.05, max(0, deadline - time.monotonic())))


def stop(process, *, grace=0):
    """Keep the original group identity through escalation, then reap the leader."""
    try:
        if grace and process.returncode is None:
            await_termination(process, grace)
    finally:
        try:
            signal_group(process, signal.SIGKILL)
        finally:
            status = joined(process)
    return status


def wait(process, *, timeout=None, grace=0):
    try:
        return process.wait(timeout=timeout)
    except BaseException:
        stop(process, grace=grace)
        raise


def close_pipes(process):
    for stream in (process.stdin, process.stdout, process.stderr):
        if stream is not None:
            stream.close()


def close(process):
    try:
        stop(process)
    finally:
        close_pipes(process)


def logged(arguments, environment, logfile, cwd):
    with logfile.open('w') as output:
        process = start(arguments, cwd=cwd, env=environment,
                        stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT)
        return wait(process)


def captured(arguments, input=None, cwd=None):
    # Diagnostics inherit the caller's log so compilation/analysis progress is
    # observable. Stdout is owned bounded data for the selected offline tool.
    process = start(arguments, cwd=cwd, stdin=subprocess.PIPE if input is not None else subprocess.DEVNULL,
                    stdout=subprocess.PIPE)
    try:
        output, errors = process.communicate(input)
        return subprocess.CompletedProcess(arguments, process.returncode, output, errors)
    except BaseException:
        stop(process)
        raise
    finally:
        close_pipes(process)


def output(arguments, **options):
    result = captured(arguments, **options)
    result.check_returncode()
    return result.stdout
