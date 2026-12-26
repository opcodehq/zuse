#!/usr/bin/env python3
"""Keep what a failed flow stood on, while its conversation still exists.

The desktop gate runs this at the moment a flow fails, before it cleans up:
    evidence.py <folder> <flow> <chat>

It writes, into <folder>:
  flow-<flow>-server.json     the server's rows about the conversation: its
                              saved history's position, its messages' places
                              and its commands, each with its state and times
  flow-<flow>-computers.json  each computer's event journal, as the kinds of
                              its events in order, and what it has still to
                              upload

Only shape is kept there: ids, states, counts and times. No message text, no
encrypted column, nothing a credential could sit in.

A failed flow also keeps everything, on this machine only (CI uploads the
folder above, never this one): the stack's logs, its database and its
computers, in a folder of its own under ZUSE_FAST_FLOWS_RED (default
.context/fast-flows-red). The next run leaves it alone.
"""
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from database import DATABASE, PG, SCHEMA  # noqa: E402
from launch import ROOT, STATE  # noqa: E402

TABLES = (
    "zuse_rust_task_history_sessions",
    "zuse_rust_task_history_messages",
    "api_cloud_transcript_checkpoints",
    "zuse_rust_task_command_sessions",
    "zuse_rust_task_command_queue",
    "zuse_rust_task_command_execution",
    "zuse_rust_task_command_actions",
    "zuse_rust_task_admissions",
)
# A column kept is one whose name says it is an id, a state, a count or a time.
KEPT = re.compile(r"(^|_)(id|state|status|phase|kind|type|mode|reason|class|sequence|version|epoch|generation|count|attempts?|index|cursor|at|bytes)$")
SCALAR = ("text", "character varying", "bigint", "integer", "smallint", "boolean",
          "timestamp with time zone", "timestamp without time zone")
# An event's fields kept from a computer's journal: ids and states, never text.
FIELD = re.compile(r"(id|status|state|kind|resolved|reason)$", re.IGNORECASE)


def sql(query):
    return subprocess.check_output(
        ["psql", *PG, "-XAtq", "-d", DATABASE, "-c", f"SET search_path={SCHEMA}; {query}"],
        text=True, timeout=20)


def server(chat):
    kept = {}
    for table in TABLES:
        try:
            columns = [line.split("|") for line in sql(
                "SELECT column_name, data_type FROM information_schema.columns "
                f"WHERE table_schema='{SCHEMA}' AND table_name='{table}' ORDER BY ordinal_position"
            ).splitlines() if "|" in line]
            names = [name for name, kind in columns if kind in SCALAR and KEPT.search(name)]
            if not names:
                continue
            where = "WHERE session_id=:'chat'" if any(name == "session_id" for name, _ in columns) else ""
            picked = ", ".join(f'left("{name}"::text, 120) AS "{name}"' for name in names)
            rows = subprocess.check_output(
                ["psql", *PG, "-XAtq", "-d", DATABASE, "-v", f"chat={chat}"],
                input=f"SET search_path={SCHEMA};\nSELECT coalesce(jsonb_agg(to_jsonb(r)), '[]') "
                      f"FROM (SELECT {picked} FROM {table} {where} LIMIT 400) r;\n",
                text=True, timeout=20).strip().splitlines()[-1]
            kept[table] = json.loads(rows)
        except (subprocess.SubprocessError, ValueError, IndexError) as error:
            kept[table] = f"not read: {type(error).__name__}"
    return kept


def event(line):
    try:
        entry = json.loads(line)
    except ValueError:
        return "torn line"
    body = entry.get("event")
    if isinstance(body, dict) and len(body) == 1 and isinstance(next(iter(body.values())), dict):
        kind, body = next(iter(body.items()))
    elif isinstance(body, dict):
        kind = body.get("type") or body.get("kind") or "event"
    else:
        kind, body = str(body), {}
    fields = {name: value for name, value in body.items()
              if FIELD.search(name) and isinstance(value, (str, int, bool)) and len(str(value)) <= 120}
    for name in ("questions", "answers"):
        if isinstance(body.get(name), list):
            fields[name] = len(body[name])
    return {"seq": entry.get("seq"), "at": entry.get("at"), "event": kind, **fields}


def outbox(database):
    try:
        with sqlite3.connect(f"file:{database}?mode=ro", uri=True, timeout=2) as db:
            return [
                {"session": row[0], "epoch": row[1], "version": row[2], "next": row[3], "waiting": bool(row[4])}
                for row in db.execute(
                    "SELECT session_id, epoch, version, next_index, uploads IS NOT NULL "
                    "FROM zuse_cloud_projection_outbox")
            ]
    except sqlite3.Error:
        return None


def computers():
    kept = {}
    for computer in sorted((STATE / "computers").glob("*")):
        if not computer.is_dir():
            continue
        journals = {
            journal.stem: [event(line) for line in journal.read_text(errors="replace").splitlines()[-400:]]
            for journal in sorted((computer / "data").rglob("journals/*.jsonl"))
        }
        uploads = [rows for rows in map(outbox, sorted((computer / "data").rglob("docs.sqlite3"))) if rows]
        if journals or uploads:
            kept[computer.name] = {"journals": journals, "uploads": uploads}
    return kept


def red(flow):
    """The folder `keep_all` fills for this stack's running flow."""
    flow = flow.split("-")[0]  # 15-disk is 15 to the app
    marker = STATE / "red" / f"{flow}.path"
    if marker.exists():
        return Path(marker.read_text())
    marker.parent.mkdir(exist_ok=True)
    root = Path(os.environ.get("ZUSE_FAST_FLOWS_RED") or ROOT / ".context/fast-flows-red")
    folder = root / f"{time.strftime('%Y%m%dT%H%M%S', time.gmtime())}-{STATE.name}-flow-{flow}"
    marker.write_text(str(folder))
    return folder


def keep_all(flow):
    """Everything about a failed flow. The database and the computers are
    kept once, as they were when it failed: its clean-up deletes both. The
    logs are kept again, whole, when this is asked a second time."""
    folder = red(flow)
    folder.mkdir(parents=True, exist_ok=True)
    if not (folder / "database.sql").exists():
        with (folder / "database.sql").open("w") as out:
            subprocess.run(["pg_dump", *PG, "--no-owner", "--inserts", "-n", SCHEMA, DATABASE],
                           stdout=out, stderr=subprocess.STDOUT, timeout=60, check=False)
        for computer in (STATE / "computers").glob("*"):
            # Its data folder is a link to a short path (computer.py).
            for name, source in (("", computer), ("data", computer / "data")):
                if source.is_dir():
                    shutil.copytree(source, folder / "computers" / computer.name / name, symlinks=True,
                                    ignore=shutil.ignore_patterns("checkout", "*.sock", *([] if name else ["data"])),
                                    copy_function=copy_readable, dirs_exist_ok=True)
    for log in [*STATE.glob("*.log"), *STATE.glob("launch.out"), *STATE.glob("runtime-logs/*.log")]:
        copy_readable(log, folder / log.name)
    if (STATE / "evidence").is_dir():
        shutil.copytree(STATE / "evidence", folder / "evidence", dirs_exist_ok=True)
    return folder


def copy_readable(source, target):
    """A file that goes away or can't be read is left out."""
    try:
        return shutil.copyfile(source, target)
    except OSError:
        return target


def main():
    folder, flow, chat = Path(sys.argv[1]), sys.argv[2], sys.argv[3]
    if not re.fullmatch(r"[A-Za-z0-9_.:-]*", chat) or not re.fullmatch(r"[0-9]+", flow):
        raise SystemExit("unexpected flow or chat")
    folder.mkdir(parents=True, exist_ok=True)
    for name, collect in (("server", lambda: server(chat)), ("computers", computers)):
        try:
            kept = collect()
        except Exception as error:  # evidence never fails the flow it reports on
            kept = {"not kept": f"{type(error).__name__}: {error}"[:200]}
        (folder / f"flow-{flow}-{name}.json").write_text(json.dumps(kept, indent=1) + "\n")
    keep_all(flow)


if __name__ == "__main__":
    main()
