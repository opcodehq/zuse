#!/usr/bin/env python3
"""The database as the stack's API reaches it, counting what it sends.

    database_link.py <port> <database port> <state>

Passes every connection through unchanged and keeps `<state>/database-sent.json`:
all bytes the database sent the API since the stack started, and how many
answers and bytes each statement got. The hosted database bills those bytes, so
flow 27 holds them to a budget and names the statement that broke it
(internal-docs/reliability/database-egress.md, EGRESS-3).
"""
import asyncio
from collections import deque
import json
from pathlib import Path
import sys

HOST = "127.0.0.1"
SENT = "database-sent.json"
# The last reading of it, which the next one is compared with (faults.py).
READ = "database-sent.last.json"


class Messages:
    """Whole protocol messages out of the bytes of one direction."""

    def __init__(self):
        self.held = bytearray()

    def feed(self, data):
        self.held += data
        at = 0
        while len(self.held) - at >= 5:
            size = 1 + int.from_bytes(self.held[at + 1:at + 5], "big")
            if len(self.held) - at < size:
                break
            yield chr(self.held[at]), bytes(self.held[at + 5:at + size]), size
            at += size
        del self.held[:at]


class Connection:
    """Which statement each answer belongs to. Answers come in the order of the
    questions, so the oldest question without its end is the one answered."""

    def __init__(self, count):
        self.count = count
        self.asked, self.answered = Messages(), Messages()
        self.statements, self.portals = {}, {}
        self.waiting = deque()
        self.greeted = False

    def question(self, data):
        if not self.greeted:
            # The start message has no type; what follows it has. The stack
            # connects without TLS, so nothing comes before it.
            data = bytes(self.asked.held) + data
            self.asked.held.clear()
            size = int.from_bytes(data[:4], "big")
            if len(data) < max(size, 4):
                self.asked.held += data
                return
            self.greeted = True
            data = data[size:]
        for kind, body, _ in self.asked.feed(data):
            if kind == "P":
                name, text = body.split(b"\0", 2)[:2]
                self.statements[name] = text.decode(errors="replace")
            elif kind == "B":
                portal, name = body.split(b"\0", 2)[:2]
                self.portals[portal] = self.statements.get(name, "?")
            elif kind == "E":
                self.waiting.append((kind, self.portals.get(body.split(b"\0", 1)[0], "?")))
            elif kind == "Q":
                self.waiting.append((kind, body.rstrip(b"\0").decode(errors="replace")))
            elif kind == "S":
                self.waiting.append((kind, None))

    def answer(self, data):
        for kind, _, size in self.answered.feed(data):
            if kind == "Z":
                # The end of a simple question, or of a group that may have
                # failed half way: what still waits in it gets no answer.
                while self.waiting and self.waiting.popleft()[0] == "E":
                    pass
            elif kind in "DCIs" and self.waiting and self.waiting[0][1]:
                asked, statement = self.waiting[0]
                self.count(statement, kind != "D", size)
                if kind != "D" and asked == "E":
                    self.waiting.popleft()


class Link:
    def __init__(self, database, state):
        self.database = database
        self.path = Path(state) / SENT
        self.bytes = 0
        self.statements = {}
        self.written = None

    def count(self, statement, answers, size):
        seen = self.statements.setdefault(" ".join(statement.split()), [0, 0])
        seen[0] += answers
        seen[1] += size

    async def write(self):
        while True:
            if self.written != self.bytes:
                self.written = self.bytes
                draft = self.path.with_suffix(".new")
                draft.write_text(json.dumps({"bytes": self.bytes, "statements": self.statements}))
                draft.rename(self.path)
            await asyncio.sleep(0.25)

    async def pump(self, reader, writer, seen):
        try:
            while data := await reader.read(65536):
                writer.write(data)
                seen(data)
                await writer.drain()
            writer.write_eof()
        except OSError:
            writer.transport.abort()

    async def serve(self, reader, writer):
        try:
            database_reader, database_writer = await asyncio.open_connection(HOST, self.database)
        except OSError:
            return writer.transport.abort()
        connection = Connection(self.count)

        def answered(data):
            self.bytes += len(data)
            connection.answer(data)

        try:
            await asyncio.gather(self.pump(reader, database_writer, connection.question),
                                 self.pump(database_reader, writer, answered))
        finally:
            writer.close()
            database_writer.close()


def sent(state):
    """What the database has sent, a moment after the last of it."""
    path = Path(state) / SENT
    return json.loads(path.read_text()) if path.exists() else {"bytes": 0, "statements": {}}


def between(before, after, most=8):
    """The bytes sent between two readings, the statements most of them went to
    and those asked most often."""
    rows = []
    for text, (answers, size) in after["statements"].items():
        earlier = before["statements"].get(text, [0, 0])
        if size > earlier[1]:
            rows.append({"bytes": size - earlier[1], "answers": answers - earlier[0], "statement": text[:160]})
    rows.sort(key=lambda row: -row["bytes"])
    return {"bytes": after["bytes"] - before["bytes"],
            "answers": sum(row["answers"] for row in rows), "most": rows[:most],
            "often": sorted(rows, key=lambda row: -row["answers"])[:3 * most]}


async def main(port, database, state):
    link = Link(int(database), state)
    for name in (SENT, READ):
        (Path(state) / name).unlink(missing_ok=True)
    server = await asyncio.start_server(link.serve, HOST, int(port))
    async with server:
        await asyncio.gather(server.serve_forever(), link.write())


if __name__ == "__main__":
    asyncio.run(main(*sys.argv[1:]))
