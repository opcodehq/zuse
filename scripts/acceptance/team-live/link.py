#!/usr/bin/env python3
"""The address the stack's API is reached at, in front of the API itself.

    link.py <port> <api port> <state>

Passes every connection through unchanged, as the deployed API's proxy does.
`flows.py fault drop-connection` writes `<state>/link-cut.json`: until its
time is up, the connections of that one process are cut and its new ones
refused, while the server and the computers go on talking. Linux only: whose
connection it is comes from /proc.
"""
import asyncio
import json
import os
from pathlib import Path
import sys
import time

HOST = "127.0.0.1"


def ports_of(pid):
    """The local TCP ports of the sockets `pid` holds."""
    held = set()
    try:
        for entry in os.scandir(f"/proc/{pid}/fd"):
            try:
                held.add(os.readlink(entry.path))
            except OSError:
                continue
    except OSError:
        return set()
    ports = set()
    for row in Path("/proc/net/tcp").read_text().splitlines()[1:]:
        fields = row.split()
        if f"socket:[{fields[9]}]" in held:
            ports.add(int(fields[1].rpartition(":")[2], 16))
    return ports


class Link:
    def __init__(self, api, state):
        self.api = api
        self.order = Path(state) / "link-cut.json"
        self.cut = {"pid": 0, "until": 0.0}
        self.open = {}

    def is_cut(self, port):
        return time.time() < self.cut["until"] and port in ports_of(self.cut["pid"])

    async def watch(self):
        while True:
            if self.order.exists():
                self.cut = json.loads(self.order.read_text())
                self.order.unlink()
                owned = ports_of(self.cut["pid"])
                dropped = [port for port in list(self.open) if port in owned]
                for port in dropped:
                    for writer in self.open.pop(port):
                        writer.transport.abort()
                print(f"cut {len(dropped)} connections of {self.cut['pid']}", flush=True)
            await asyncio.sleep(0.05)

    @staticmethod
    async def pump(reader, writer):
        try:
            while data := await reader.read(65536):
                writer.write(data)
                await writer.drain()
            writer.write_eof()
        except OSError:
            writer.transport.abort()

    async def serve(self, reader, writer):
        port = writer.get_extra_info("peername")[1]
        if self.is_cut(port):
            return writer.transport.abort()
        try:
            api_reader, api_writer = await asyncio.open_connection(HOST, self.api)
        except OSError:
            return writer.transport.abort()   # the API is down or restarting
        self.open[port] = (writer, api_writer)
        try:
            await asyncio.gather(self.pump(reader, api_writer), self.pump(api_reader, writer))
        finally:
            self.open.pop(port, None)
            writer.close()
            api_writer.close()


async def main(port, api, state):
    link = Link(int(api), state)
    link.order.unlink(missing_ok=True)
    server = await asyncio.start_server(link.serve, HOST, int(port))
    watching = asyncio.create_task(link.watch())
    async with server:
        await asyncio.gather(server.serve_forever(), watching)


if __name__ == "__main__":
    asyncio.run(main(*sys.argv[1:]))
