"""System under test of the emergency stop example, see estop.intent.

ESTOP_DEMO_BUGGY=1 injects a defect: the device obeys whatever arrives last
instead of whatever was sent last. No single operation shows it when requests
arrive in order; `intent replay` does.
"""

import os


class Console:
    def __init__(self, target, seq, wants_stop):
        self.target = target
        self.seq = seq
        self.wants_stop = wants_stop


class ControlMessage:
    def __init__(self, device, command, seq):
        self.device = device
        self.command = command
        self.seq = seq


class Device:
    def __init__(self, id, stopped, last_seq):
        self.id = id
        self.stopped = stopped
        self.last_seq = last_seq


class Stale(Exception):
    """The request is older than one already obeyed."""


def press(console, message, command):
    console.seq += 1
    console.wants_stop = command == "Stop"
    message.device = console.target
    message.command = command
    message.seq = console.seq


def apply_control(device, message):
    buggy = os.environ.get("ESTOP_DEMO_BUGGY") == "1"
    if message.seq <= device.last_seq and not buggy:
        raise Stale(message.seq)
    device.stopped = message.command == "Stop"
    device.last_seq = message.seq
