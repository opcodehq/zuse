"""The fixture provider's running-time reports, encoded in its gRPC-Web wire format."""

from pathlib import Path
import time


def varint(value):
    encoded = bytearray()
    while value >= 128:
        encoded.append((value & 127) | 128)
        value >>= 7
    encoded.append(value)
    return bytes(encoded)


def field(tag, value):
    if isinstance(value, str):
        value = value.encode()
    if isinstance(value, bytes):
        return varint(tag << 3 | 2) + varint(len(value)) + value
    return varint(tag << 3) + varint(value)


def take_varint(data, offset):
    value = 0
    for shift in range(0, 64, 7):
        byte = data[offset]
        offset += 1
        value |= (byte & 127) << shift
        if byte < 128:
            return value, offset
    raise ValueError("Invalid provider integer")


def read_message(frame):
    if len(frame) < 5 or frame[0] != 0 or int.from_bytes(frame[1:5], "big") != len(frame) - 5:
        raise ValueError("Invalid provider request frame")
    fields = {}
    offset = 5
    while offset < len(frame):
        key, offset = take_varint(frame, offset)
        item, offset = take_varint(frame, offset)
        if key & 7 == 2:
            end = offset + item
            if end > len(frame):
                raise ValueError("Truncated provider string")
            item = frame[offset:end].decode()
            offset = end
        elif key & 7 != 0:
            raise ValueError("Invalid provider request field")
        fields[key >> 3] = item
    return fields


def running_machine(pid, directory):
    try:
        args = Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
    except OSError:
        return False
    return str(directory / "data").encode() in args


def sample_machine(log, sampled_at):
    intervals = []
    start = None
    complete = True
    for line in log.read_text().splitlines():
        event, raw_at, *args = line.split()
        at = int(raw_at)
        if at > sampled_at:
            break
        if event == "start":
            start, pid = at, int(args[0])
        elif start is not None:
            if event == "stop":
                intervals.append((start, at))
            else:
                complete = False
            start = None
    if start is not None:
        if running_machine(pid, log.parent):
            intervals.append((start, sampled_at))
        else:
            complete = False
    return intervals, complete


class UsageReports:
    def __init__(self, computers):
        self.computers = computers
        self.snapshot = {}

    def freeze(self):
        sampled_at = time.time_ns() // 1_000_000
        self.snapshot = {path.parent.name: sample_machine(path, sampled_at)
                         for path in self.computers.glob("zr-*/usage.log")}
        return sampled_at

    def machine(self, machine_id, start, end):
        intervals, complete = self.snapshot[machine_id]
        seconds = sum(max(0, min(end * 1000, stop) - max(start * 1000, began))
                      for began, stop in intervals) // 1000
        return b"".join((field(1, machine_id), field(7, 2), field(8, 2048 * 1024 * 1024),
                         field(10, field(1, seconds)), field(15, complete)))

    def rpc(self, method, frame):
        request = read_message(frame)
        start, end = request[2], request[3]
        if not isinstance(start, int) or not isinstance(end, int) or start <= 0 or end <= start:
            raise ValueError("Invalid provider usage period")
        if method == "GetOrgUsage":
            if request[1] != "team-live":
                raise ValueError("Unknown provider account")
            message = b"".join((field(1, "team-live"), field(2, "team-live"),
                                field(3, start), field(4, end), field(5, "usd"), field(9, True)))
            message += b"".join(field(8, self.machine(machine, start, end))
                                for machine in sorted(self.snapshot))
        elif method == "GetVmUsage":
            if request[4] != "team-live":
                raise ValueError("Unknown provider account")
            message = b"".join((field(1, start), field(2, end), field(3, "usd"),
                                field(5, self.machine(request[1], start, end))))
        else:
            raise ValueError("Unknown provider usage method")
        trailer = b"grpc-status: 0\r\n"
        return b"\0" + len(message).to_bytes(4, "big") + message + b"\x80" + len(trailer).to_bytes(4, "big") + trailer
