"""Waiting for a condition, and a free loopback port."""

import socket
import time


def wait(predicate, message, timeout=30, every=0.2):
    """The predicate's first truthy value within `timeout` seconds, checked
    every `every` seconds. `message` may be a callable, so it describes the
    state at the timeout."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(every)
    raise AssertionError(message() if callable(message) else message)


def soon(predicate, timeout, every=0.05):
    """The predicate's first truthy value within `timeout` seconds, else its
    last falsy one: for giving a retried action time to show, without raising."""
    deadline = time.monotonic() + timeout
    while not (result := predicate()) and time.monotonic() < deadline:
        time.sleep(every)
    return result


def free_port():
    """A loopback port nothing listens on now."""
    with socket.socket() as probe:
        probe.bind(('127.0.0.1', 0))
        return probe.getsockname()[1]
