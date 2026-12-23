#!/usr/bin/env python3
"""Trace one message, conversation or computer across every place that logs it.

Merges, in time order and with secrets removed:
  - the logs of the server containers (over ssh, `docker logs`);
  - the stored records of the message (states and times only, never content);
  - the per-message timeline table, when the server has it;
  - a desktop log file and a computer runtime log file, when supplied.

It only reads: `docker inspect`, `docker logs`, `journalctl`, and SQL inside
a read-only transaction. The one thing it writes is a temporary file holding
the query text on the host (the host's SQL helper takes a file), removed when
the query ends. Standard library only.

What is printed is redacted as well as patterns allow (`redact` below): it is
for an operator's terminal, not for publishing.

  scripts/trace.py --env staging --workspace workspace_c0d2... --since 30m
  scripts/trace.py --env staging --ref 7KQ2M9XA
  scripts/trace.py --env staging --command <id> --from 10:55 --to 11:10
  scripts/trace.py --env staging --message <id> --desktop-log zuse-headed.log
  scripts/trace.py --desktop-log zuse-headed.log --since 2h          (files only)
  scripts/trace.py stuck --env staging
  scripts/trace.py alerts --env staging

Server access comes from the environment, never from this file:
  ZUSE_TRACE_HOST       ssh target, e.g. root@host; `local` when run on the
                        server itself                     (or --host)
  ZUSE_TRACE_SSH_KEY    private key file                  (or --ssh-key)
  ZUSE_TRACE_SQL_HELPER read-only SQL runner on the host  (or --sql-helper;
                        staging default /root/sq.sh, production has no default)
"""

import argparse
import datetime as dt
import hashlib
import json
import os
import re
import shlex
import subprocess
import sys

UTC = dt.timezone.utc
CONTAINERS = ("api", "worker", "auth-worker", "automation-worker", "billing-worker")
SQL_HELPERS = {"staging": "/root/sq.sh"}
LEVELS = {"TRACE": 0, "DEBUG": 1, "INFO": 2, "WARN": 3, "ERROR": 4}
SAFE_ID = re.compile(r"^[A-Za-z0-9_.:@-]{1,512}$")
CROCKFORD = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"

# ---------------------------------------------------------------- reference

def ref_of(message_id):
    """The short reference shown to a person: first 40 bits of SHA-256 in
    Crockford base32 (8 characters). Same function as
    `zuse_message_trace::reference::ref_of`; the shared vectors are in
    crates/message-trace/fixtures/references.json."""
    number = int.from_bytes(hashlib.sha256(message_id.encode()).digest()[:5], "big")
    return "".join(CROCKFORD[(number >> shift) & 31] for shift in range(35, -1, -5))


def ref_hex(ref):
    """The 10 hex characters a reference stands for, or None when it is not one."""
    text = ref.strip().upper().replace("O", "0").replace("I", "1").replace("L", "1")
    if len(text) != 8 or any(c not in CROCKFORD for c in text):
        return None
    number = 0
    for character in text:
        number = number << 5 | CROCKFORD.index(character)
    return f"{number:010x}"

# ---------------------------------------------------------------- redaction

# Printed lines pass through `redact`. It works on patterns, so it is a best
# effort and not a guarantee: it removes what it recognises (listed below and
# in scripts/fixtures/trace-redaction.json) and removes rather than keeps when
# unsure. Free text that carries no label, no quotes and no recognisable shape
# (`user said hello there`) stays. The diagnostics bundle that leaves a
# person's device does not use this: it keeps listed fields only
# (crates/message-trace/src/bundle.rs).

# A field whose name says it holds a secret: any length, any value.
SECRET_KEY = r"[A-Za-z0-9_.-]*(?:key|token|secret|passw(?:or)?d|passphrase|cookie|signature|credential|bearer|ticket|otp|verifier|assertion)[A-Za-z0-9_.-]*"
# A field whose name says it holds a person's content, a file or a place on disk.
CONTENT_KEY = (r"(?:[A-Za-z0-9.-]+[_-])?(?:text|prompt|content|body|input|message|draft|title|name|file|filename|path|dir"
               r"|cwd|folder|stdout|stderr|output|said|query)")
# Fields whose quoted sentences are what a trace is for.
DIAGNOSTIC_KEY = re.compile(r"^(?:error|reason|cause|because|panic|msg|outcome|summary|what|status)$", re.I)
# Names whose long values are digests or ids, not secrets.
HASH_KEY = re.compile(r"(?:sha256|sha|digest|fingerprint|hash|checksum|revision|commit|etag|id|ref|command|queue|launch|turn"
                      r"|session|conversation|workspace|operation|machine|thread|subject|generation|sandbox|incarnation)$", re.I)
# A value: already removed, quoted, parenthesised, or everything up to the next
# `name=` or the end of the line (an unquoted value may have spaces).
VALUE = r'<redacted[^>\n]*>|"(?:[^"\\]|\\.)*"|\'[^\']*\'|\([^)\n]*\)|[^\n]*?(?=[ \t]+[A-Za-z_][\w.-]*=|[ \t]*$)'
FILE_ENDINGS = r"docx?|xlsx?|pptx?|pdf|png|jpe?g|gif|csv|txt|zip|pem|env|mov|mp4|heic|webp|svg|sql|key|p12|pages|numbers"


def _quoted(match):
    if match.group("key") and DIAGNOSTIC_KEY.match(match.group("key")) or not re.search(r"\s", match.group("q")):
        return match.group(0)
    return match.group(0)[: match.start("q") - match.start()] + '"<redacted-content>"'


def _path(match):
    if match.group("key") == "route":
        return match.group(0)
    return match.group(0)[: match.start("path") - match.start()] + "<path>"


REDACTIONS = (
    (re.compile(r"-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*PRIVATE KEY-----|\Z)", re.S), "<redacted-private-key>"),
    # Whatever follows `Authorization`, any scheme, to the end of the line.
    (re.compile(r"(?i)(\bauthorization[\"']?\s*[=:]\s*)[^\n]*"), r"\1<redacted>"),
    (re.compile(r"\b((?:postgres(?:ql)?|mysql|redis|amqps?|mongodb(?:\+srv)?)://)\S+", re.I), r"\1<redacted>"),
    # A URL keeps its host only: the path can name a file, the query can sign.
    (re.compile(r"(?i)\b(?P<origin>https?://)(?:[^/\s@\"'<>]*@)?(?P<host>[^/\s?#\"'<>@]+)(?P<rest>[/?#][^\s\"'<>]*)?"),
     lambda m: m.group("origin") + m.group("host") + ("/[redacted]" if m.group("rest") else "")),
    (re.compile(r"\b(Bearer|Basic|DPoP)\s+[A-Za-z0-9._~+/=-]{8,}", re.I), r"\1 <redacted>"),
    (re.compile(r"\beyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}(?:\.[A-Za-z0-9_-]*)?"), "<redacted-jwt>"),
    (re.compile(r"\b(?:sk|pk|rk)-[A-Za-z0-9_-]{16,}|\bgh[pousr]_[A-Za-z0-9]{20,}|\bgithub_pat_[A-Za-z0-9_]{20,}"
                r"|\bxox[a-z]-[A-Za-z0-9-]{10,}|\bAKIA[0-9A-Z]{16}\b|\bwhsec_[A-Za-z0-9]{16,}"
                r"|\b[a-z]{2,8}_(?:live|test|secret)_[A-Za-z0-9]{16,}"), "<redacted-key>"),
    (re.compile(rf'(?im)([("\']?\b{SECRET_KEY}[)"\']?\s*[=:]\s*)(?:{VALUE})'), r"\1<redacted>"),
    (re.compile(rf'(?im)([("\']?\b{CONTENT_KEY}[)"\']?\s*[=:]\s*)(?:{VALUE})'), r"\1<redacted-content>"),
    (re.compile(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}\b"), "<email>"),
    # A quoted sentence, unless it is the error or the reason of the line.
    (re.compile(r'(?:["\']?(?P<key>[A-Za-z_][\w.]*)["\']?\s*[=:]\s*)?(?P<q>"(?:[^"\\]|\\.)*")'), _quoted),
    # A place on disk (two or more segments), except a route template.
    (re.compile(r"(?:[\"']?(?P<key>[A-Za-z_][\w.]*)[\"']?\s*[=:]\s*[\"']?)?(?P<path>(?<![\w/.<\]~])(?:~|\.{1,2})?/(?:[^\s/\"'<>]+/)+[^\s\"'<>]*)"), _path),
    (re.compile(rf"(?i)[\w.%-]+\.(?:{FILE_ENDINGS})\b"), "<file>"),
)
LONG_OPAQUE = re.compile(r'(?:(?P<key>[A-Za-z0-9_.-]+)\s*[=:]\s*"?)?(?P<value>\b[A-Za-z0-9+/_-]{40,}={0,2})')
HEX = re.compile(r"^[0-9a-fA-F]+$")


def _opaque(match):
    key, value = match.group("key") or "", match.group("value")
    # Digests named as such are how binaries and files are identified; keep them.
    if HASH_KEY.search(key) and (HEX.match(value) or re.match(r"^[A-Za-z0-9_-]+$", value)):
        return match.group(0)
    # Ids are words joined by `_`/`-` (workspace_…, uimg_…): keep those.
    if re.match(r"^[a-z][a-z0-9]{1,24}[_-][0-9A-Za-z_-]+$", value) and len(value) <= 128:
        return match.group(0)
    return match.group(0)[: match.start("value") - match.start()] + "<redacted-opaque>"


KEEP = set()


def redact(text):
    """Remove what looks like a secret, a person's content, a file or a place
    on disk. Removes when unsure: an id that looks like a secret is lost,
    never the other way round. The ids being traced (`KEEP`) are the one
    exception."""
    held = sorted(KEEP, key=len, reverse=True)
    for index, value in enumerate(held):
        text = text.replace(value, f"\x00{index}\x00")
    for pattern, replacement in REDACTIONS:
        text = pattern.sub(replacement, text)
    text = LONG_OPAQUE.sub(_opaque, text)
    for index, value in enumerate(held):
        text = text.replace(f"\x00{index}\x00", value)
    return text

# ---------------------------------------------------------------- time

def parse_time(text, now=None):
    """`2026-12-23T11:06:51Z`, `2026-12-23 11:06`, or `11:06` (today, UTC)."""
    now = now or dt.datetime.now(UTC)
    text = text.strip()
    if re.fullmatch(r"\d{1,2}:\d{2}(:\d{2})?", text):
        parts = [int(p) for p in text.split(":")] + [0]
        return now.replace(hour=parts[0], minute=parts[1], second=parts[2], microsecond=0)
    return parse_timestamp(text.replace(" ", "T") if "T" not in text else text)


def parse_duration(text):
    match = re.fullmatch(r"(\d+)\s*([smhd])", text.strip())
    if not match:
        raise ValueError(f"not a duration (use 90s, 30m, 6h, 2d): {text}")
    return dt.timedelta(seconds=int(match.group(1)) * {"s": 1, "m": 60, "h": 3600, "d": 86400}[match.group(2)])


def parse_timestamp(text):
    """RFC 3339 with any fraction length (docker prints nanoseconds)."""
    match = re.fullmatch(r"(\d{4}-\d{2}-\d{2})T(\d{2}:\d{2}(?::\d{2})?)(?:\.(\d+))?(Z|[+-]\d{2}:?\d{2})?", text)
    if not match:
        raise ValueError(f"not a timestamp: {text}")
    day, clock, fraction, zone = match.groups()
    if len(clock) == 5:
        clock += ":00"
    zone = "+00:00" if zone in (None, "Z") else (zone if ":" in zone else zone[:3] + ":" + zone[3:])
    micro = (fraction or "0")[:6].ljust(6, "0")
    return dt.datetime.fromisoformat(f"{day}T{clock}.{micro}{zone}").astimezone(UTC)


def from_millis(value):
    if value is None:
        return None
    value = int(value)
    # Seconds, milliseconds or microseconds since the epoch.
    seconds = value / (1 if value < 10**11 else 10**3 if value < 10**14 else 10**6)
    return dt.datetime.fromtimestamp(seconds, UTC)


def stamp(moment):
    return moment.strftime("%Y-%m-%dT%H:%M:%S.") + f"{moment.microsecond // 1000:03d}Z"

# ---------------------------------------------------------------- log lines

ANSI = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")
STAMP = r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})"
TEXT_LINE = re.compile(rf"^(?:(?P<outer>{STAMP})\s+)?(?P<ts>{STAMP})\s+(?P<level>TRACE|DEBUG|INFO|WARN|ERROR)\s+(?P<rest>.*)$")
OUTER_ONLY = re.compile(rf"^(?P<outer>{STAMP})\s+(?P<rest>.*)$")
SPAN = re.compile(r"^(?P<name>[A-Za-z_][\w.]*)(?:\{(?P<fields>[^}]*)\})?:\s+(?=\S)")
TARGET = re.compile(r"^(?P<target>[A-Za-z_][\w]*(?:::[\w]+)*):\s+")
FIELD = re.compile(r'(?<![\w.])(?P<key>[A-Za-z_][\w.]*)=(?P<value>"(?:[^"\\]|\\.)*"|[^\s]+)')


class Entry:
    __slots__ = ("at", "component", "level", "target", "message", "fields", "raw", "loose")

    def __init__(self, at, component, level, target, message, fields, raw, loose=False):
        self.at, self.component, self.level, self.target = at, component, level, target
        self.message, self.fields, self.raw, self.loose = message, fields, raw, loose

    def code(self):
        for key in ("code", "error_code", "errorCode", "reason"):
            value = self.fields.get(key)
            if value and value not in ("None", '""'):
                return value.strip('"')
        return None


def fields_of(text):
    return {m.group("key"): m.group("value") for m in FIELD.finditer(text)}


def parse_line(line, component, fallback=None):
    """One log line in any of the shapes in use: tracing text (with or
    without colour, with or without a docker timestamp in front), tracing
    JSON, or the supervisor's `{"event":…}` lines.
    Returns None for a line with no time when no fallback time is given."""
    line = ANSI.sub("", line.rstrip("\r\n"))
    if not line.strip():
        return None
    outer = None
    body = line
    match = OUTER_ONLY.match(line)
    if match and match.group("rest").lstrip().startswith("{"):
        outer, body = parse_timestamp(match.group("outer")), match.group("rest").lstrip()
    if body.startswith("{"):
        try:
            record = json.loads(body)
        except ValueError:
            record = None
        if isinstance(record, dict):
            return _json_entry(record, component, outer or fallback, line)
    match = TEXT_LINE.match(line)
    if not match:
        match = OUTER_ONLY.match(line)
        if match:
            return Entry(parse_timestamp(match.group("outer")), component, "INFO", "", match.group("rest"), {}, line, loose=True)
        return Entry(fallback, component, "INFO", "", line, {}, line, loose=True) if fallback else None
    rest, fields = match.group("rest"), {}
    while True:
        span = SPAN.match(rest)
        if not span:
            break
        after = rest[span.end():]
        # A span without fields looks like a target; it is a span only when
        # something that can be a target still follows it.
        if span.group("fields") is None and not (SPAN.match(after) or TARGET.match(after)):
            break
        fields.update(fields_of(span.group("fields") or ""))
        rest = after
    target = ""
    found = TARGET.match(rest)
    if found:
        target, rest = found.group("target"), rest[found.end():]
    first = FIELD.search(rest)
    message = rest[: first.start()].strip() if first else rest.strip()
    fields.update(fields_of(rest[first.start():] if first else ""))
    return Entry(parse_timestamp(match.group("ts")), component, match.group("level"), target, message, fields, line)


def _json_entry(record, component, fallback, raw):
    when = record.get("timestamp")
    try:
        at = parse_timestamp(when) if isinstance(when, str) else fallback
    except ValueError:
        at = fallback
    if at is None:
        return None
    fields = {}
    inner = record.get("fields") if isinstance(record.get("fields"), dict) else {}
    for scope in list(record.get("spans") or []) + [record.get("span") or {}, inner, record]:
        if isinstance(scope, dict):
            for key, value in scope.items():
                if key in ("timestamp", "level", "target", "fields", "span", "spans", "message", "name"):
                    continue
                fields[key] = value if isinstance(value, str) else json.dumps(value, separators=(",", ":"))
    message = inner.get("message") or record.get("event") or ""
    return Entry(at, component, str(record.get("level") or "INFO").upper(), record.get("target") or "", str(message), fields, raw)


def read_entries(lines, component, since, until, needles, floor="WARN"):
    """Entries inside the window that name one of `needles`. From one
    person's or one computer's file, lines at `floor` or above are kept too
    (marked loose): the cause is often logged without the id. Lines without a
    timestamp (panics, backtraces) take the time of the line above."""
    kept, last = [], None
    for line in lines:
        entry = parse_line(line, component, fallback=last)
        if entry is None:
            continue
        last = entry.at
        if not (since <= entry.at <= until):
            continue
        named = any(needle in entry.raw for needle in needles)
        if needles and not named:
            if floor is None or LEVELS.get(entry.level, 2) < LEVELS[floor] or entry.loose:
                continue
            entry.loose = True
        else:
            entry.loose = False
        kept.append(entry)
    return kept

# ---------------------------------------------------------------- server

class Server:
    def __init__(self, env, host, key, helper):
        self.env, self.host, self.key, self.helper = env, host, key, helper

    def run(self, script, stdin=None, timeout=120):
        if self.host == "local":
            command = ["sh", "-c", script]
        else:
            command = ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15"]
            if self.key:
                command += ["-i", self.key]
            command += [self.host, script]
        try:
            done = subprocess.run(command, input=stdin, capture_output=True, text=True,
                                  errors="replace", timeout=timeout)
        except subprocess.TimeoutExpired:
            # Not the exception's own text: it prints the whole command.
            raise RuntimeError(f"the host did not answer within {timeout} s") from None
        return done.returncode, done.stdout, done.stderr

    def logs(self, since, until, needles, floor, cap):
        """Lines per container. Filtering runs on the host so only matching
        lines cross the wire."""
        if needles:
            keep = "grep -aF " + " ".join("-e " + shlex.quote(n) for n in sorted(needles))
        elif floor:
            wanted = "|".join(name for name, rank in LEVELS.items() if rank >= LEVELS[floor])
            keep = "grep -aE " + shlex.quote(rf"(^|[^A-Za-z])({wanted})([^A-Za-z]|$)")
        else:
            keep = "cat"
        # One decision per container, by how it logs now. A container on
        # the host journal keeps its lines across deploys there; any other
        # is read with `docker logs`, which starts at its last deploy. Asking
        # the journal whether it has lines would be wrong: after a change
        # back to json-file it still holds old ones.
        day = "%Y-%m-%d %H:%M:%S UTC"
        script = "".join(
            f"n=zuse-{self.env}-{name}-1; echo '@@container {name}'; "
            "{ if [ \"$(docker inspect -f '{{.HostConfig.LogConfig.Type}}' $n 2>/dev/null)\" = journald ]; then "
            f"journalctl CONTAINER_NAME=$n --since {shlex.quote(since.strftime(day))} --until {shlex.quote(until.strftime(day))} -o cat -a -q --no-pager 2>/dev/null; "
            f"else docker logs -t --since {shlex.quote(stamp(since))} --until {shlex.quote(stamp(until))} $n 2>&1; fi; }} "
            f"| {keep} | tail -n {int(cap)}; "
            for name in CONTAINERS)
        code, out, err = self.run(script)
        if code not in (0, 1) and not out:
            raise RuntimeError(f"ssh failed ({code}): {redact(err.strip())[:300]}")
        found, current = {}, None
        for line in out.splitlines():
            if line.startswith("@@container "):
                current = line.split(" ", 1)[1]
                found[current] = []
            elif current:
                found[current].append(line)
        return found

    def query(self, statements):
        """Run SQL in a read-only transaction through the host's helper; rows
        come back as JSON objects tagged with the statement's label. The
        helper takes a file, so the query text is written to a private
        temporary file on the host and removed afterwards."""
        if not self.helper:
            return None
        sql = "BEGIN READ ONLY;\nSET LOCAL statement_timeout='20s';\n"
        for label, body in statements:
            sql += f"SELECT 'J|{label}|'||row_to_json(q)::text FROM ({body}) q;\n"
        sql += "ROLLBACK;\n"
        script = ("f=$(mktemp) && cat > \"$f\" && "
                  f"timeout 60 sh {shlex.quote(self.helper)} \"$f\" 2>&1; s=$?; rm -f \"$f\"; exit $s")
        code, out, err = self.run(script, stdin=sql)
        rows = {label: [] for label, _ in statements}
        for line in out.splitlines():
            if line.startswith("J|"):
                _, label, body = line.split("|", 2)
                rows[label].append(json.loads(body))
        if code != 0:
            problem = next((l for l in out.splitlines() if "ERROR" in l), err.strip() or f"exit {code}")
            raise RuntimeError(f"database read failed: {redact(problem)[:300]}")
        return rows


def literal(value):
    if not SAFE_ID.match(value):
        raise ValueError(f"not an id: {value[:40]!r}")
    return "'" + value + "'"


def record_queries(ids, since, until, hex_ref, events_table):
    """Reads of the stored records: ids, states, codes and times. Never an
    envelope, ciphertext or actor."""
    lo, hi = int(since.timestamp() * 1000), int(until.timestamp() * 1000)
    window = lambda column: f"{column} BETWEEN {lo} AND {hi}"
    def where(columns, time_columns):
        clauses = [f"{column} IN ({','.join(literal(v) for v in sorted(values))})"
                   for column, values in columns if values]
        specific = any(values for column, values in columns if column in ("command_id", "message_id", "claimed_command_id"))
        if hex_ref and any(column == "message_id" for column, _ in columns):
            clauses.append(f"left(encode(sha256(convert_to(message_id,'UTF8')),'hex'),10)='{hex_ref}'")
            specific = True
        if not specific:
            clauses.append("(" + " OR ".join(window(c) for c in time_columns) + ")")
        return " AND ".join(clauses) if clauses else "false"
    ws, se, co, me = ids["workspace"], ids["session"], ids["command"], ids["message"]
    out = [
        ("execution", "SELECT workspace_id,session_id,command_id,message_id,state,error_code,turn_id,runtime_generation,created_at,updated_at,usage_started_at "
                      "FROM zuse_rust_task_command_execution WHERE "
                      + where([("workspace_id", ws), ("session_id", se), ("command_id", co), ("message_id", me)], ["created_at", "updated_at"])
                      + " ORDER BY created_at LIMIT 500"),
        ("queue", "SELECT workspace_id,session_id,queue_id,message_id,state,position,hold_for_turn_end,claimed_command_id,created_at,updated_at "
                  "FROM zuse_rust_task_command_queue WHERE "
                  + where([("workspace_id", ws), ("session_id", se), ("claimed_command_id", co), ("message_id", me)], ["created_at", "updated_at"])
                  + " ORDER BY created_at LIMIT 500"),
    ]
    if events_table:
        clauses = [f"{column} IN ({','.join(literal(v) for v in sorted(values))})"
                   for column, values in (("workspace_id", ws), ("session_id", se), ("message_id", me), ("command_id", co)) if values]
        if hex_ref:
            clauses.append(f"ref={literal(ref_of_hex(hex_ref))}")
        if not (me or co or hex_ref):
            clauses.append(window("at"))
        out.append(("event", "SELECT workspace_id,session_id,message_id,ref,at,source,event,code,attempt,command_id,duration_ms,detail "
                             f"FROM zuse_rust_message_events WHERE {' AND '.join(clauses) or 'false'} ORDER BY id LIMIT 2000"))
    return out


def related_queries(ids, since, until):
    """Second pass, once the first has named the workspace and commands:
    the delivery records and the alerts about the same computers."""
    lo, hi = int(since.timestamp() * 1000), int(until.timestamp() * 1000)
    listed = lambda values: ",".join(literal(v) for v in sorted(values))
    ws, co, out = ids["workspace"], ids["command"], []
    if co or ws:
        clause = (f"command_id IN ({listed(co)})" if co else
                  f"(accepted_at BETWEEN {lo} AND {hi} OR updated_at BETWEEN {lo} AND {hi})")
        if ws:
            clause = f"workspace_id IN ({listed(ws)}) AND " + clause
        out.append(("mailbox", "SELECT workspace_id,command_id,workspace_sequence,lane,category,state,ever_leased,lease_deadline,runtime_generation,envelope_bytes,accepted_at,updated_at "
                               f"FROM zuse_rust_mailbox_commands WHERE {clause} ORDER BY accepted_at LIMIT 500"))
    if ws:
        out.append(("alert", "SELECT kind,subject,summary,first_seen_at,last_seen_at,occurrences,resolved_at FROM zuse_rust_operator_alerts "
                             f"WHERE subject IN ({listed(ws)}) AND (resolved_at IS NULL OR last_seen_at BETWEEN {lo} AND {hi}) ORDER BY last_seen_at LIMIT 100"))
    return out


def ref_of_hex(hex_ref):
    number = int(hex_ref, 16)
    return "".join(CROCKFORD[(number >> shift) & 31] for shift in range(35, -1, -5))


TERMINAL = {"completed", "cancelled", "failed", "applied", "rejected", "expired", "deleted"}


def record_entries(rows):
    """Stored rows as timeline entries: one at creation, one at the last change."""
    entries = []
    def add(at, component, level, what, /, **fields):
        moment = from_millis(at)
        if moment:
            shown = {k: str(v) for k, v in fields.items() if v not in (None, "")}
            entries.append(Entry(moment, component, level, "", what, shown, ""))
    for row in rows.get("execution", []):
        ids = dict(workspace=row["workspace_id"], session=row["session_id"], command=row["command_id"], message_id=row["message_id"])
        add(row["created_at"], "db", "INFO", "execution record created", **ids)
        if row.get("usage_started_at"):
            add(row["usage_started_at"], "db", "INFO", "execution usage started", command=row["command_id"])
        level = "WARN" if row["state"] in ("failed", "outcome-unknown") or row.get("error_code") else "INFO"
        add(row["updated_at"], "db", level, f"execution record now {row['state']}", command=row["command_id"],
            message_id=row["message_id"], code=row.get("error_code"), turn=row.get("turn_id"), generation=row.get("runtime_generation"))
    for row in rows.get("queue", []):
        add(row["created_at"], "db", "INFO", "queue record created", workspace=row["workspace_id"], session=row["session_id"],
            message_id=row["message_id"], queue=row["queue_id"])
        add(row["updated_at"], "db", "INFO", f"queue record now {row['state']}", message_id=row["message_id"],
            command=row.get("claimed_command_id"), position=row.get("position"))
    for row in rows.get("mailbox", []):
        add(row["accepted_at"], "db", "INFO", "mailbox command accepted", workspace=row["workspace_id"], command=row["command_id"],
            lane=row["lane"], category=row.get("category"), bytes=row.get("envelope_bytes"))
        level = "WARN" if row["state"] in ("rejected", "expired", "outcome-unknown", "lease-expired-awaiting-fence", "blocked") else "INFO"
        add(row["updated_at"], "db", level, f"mailbox command now {row['state']}", command=row["command_id"],
            ever_leased=row.get("ever_leased"), generation=row.get("runtime_generation"))
    for row in rows.get("alert", []):
        add(row["last_seen_at"], "db", "WARN", f"operator alert {row['kind']}" + (" (resolved)" if row.get("resolved_at") else " (open)"),
            subject=row["subject"], occurrences=row.get("occurrences"), first_seen=stamp(from_millis(row["first_seen_at"])))
    for row in rows.get("event", []):
        detail = row.get("detail") or {}
        add(row["at"], "timeline:" + row["source"], "WARN" if row.get("code") else "INFO", row["event"], workspace=row["workspace_id"],
            session=row["session_id"], message_id=row["message_id"], ref=row["ref"], code=row.get("code"), attempt=row.get("attempt"),
            command=row.get("command_id"), duration_ms=row.get("duration_ms"), **{f"detail.{k}": v for k, v in detail.items()})
    return entries


def widen(ids, rows):
    """Add the ids the stored rows relate to the ones asked for."""
    for row in rows.get("execution", []) + rows.get("queue", []) + rows.get("event", []):
        for key, column in (("workspace", "workspace_id"), ("session", "session_id"), ("message", "message_id"),
                            ("command", "command_id"), ("command", "claimed_command_id")):
            if row.get(column):
                ids[key].add(row[column])
    for row in rows.get("mailbox", []):
        ids["workspace"].add(row["workspace_id"])

# ---------------------------------------------------------------- output

def show(entry, day):
    clock = entry.at.strftime("%H:%M:%S.") + f"{entry.at.microsecond // 1000:03d}"
    if day:
        clock = entry.at.strftime("%m-%d ") + clock
    fields = " ".join(f"{key}={value}" for key, value in entry.fields.items())
    mark = "~" if entry.loose else " "
    target = f" [{entry.target.split('::')[-1]}]" if entry.target else ""
    return redact(f"{clock} {mark}{entry.component:<18} {entry.level:<5}{target} {entry.message} {fields}".rstrip())


def is_problem(entry):
    """A warning or error, or a request the server refused (logged at info)."""
    if LEVELS.get(entry.level, 2) >= LEVELS["WARN"]:
        return True
    status = entry.fields.get("status", "")
    return status.isdigit() and int(status) >= 400


def collapse(entries):
    """Runs of the same line from the same place (a poll, an upload loop)
    become the first one and a count."""
    out = []
    for entry in entries:
        key = (entry.component, entry.target, entry.message, entry.code(), entry.level) + tuple(
            entry.fields.get(name) for name in ("workspace", "session", "message", "command", "command_id", "message_id", "operation", "phase", "status"))
        if out and out[-1][0] == key:
            out[-1][2].append(entry)
        else:
            out.append((key, entry, []))
    return [(first, rest) for _, first, rest in out]


def problems(entries):
    seen = {}
    for entry in entries:
        if not is_problem(entry):
            continue
        key = (entry.code() or entry.message[:60], entry.component)
        first = seen.setdefault(key, [0, entry.at])
        first[0] += 1
    return sorted(seen.items(), key=lambda item: item[1][1])


def gaps(entries, threshold):
    """Silences between consecutive id-matched entries: where a message sat."""
    named = [e for e in entries if not e.loose]
    return [(a, b) for a, b in zip(named, named[1:]) if (b.at - a.at) >= threshold]

# ---------------------------------------------------------------- commands

def server_of(args, needed=True):
    host = args.host or os.environ.get("ZUSE_TRACE_HOST")
    if not args.env or not host:
        if needed:
            raise SystemExit("this needs --env and a host (--host or ZUSE_TRACE_HOST)")
        return None
    helper = args.sql_helper or os.environ.get("ZUSE_TRACE_SQL_HELPER") or SQL_HELPERS.get(args.env)
    return Server(args.env, host, args.ssh_key or os.environ.get("ZUSE_TRACE_SSH_KEY"), None if args.no_db else helper)


def window_of(args, now=None):
    now = now or dt.datetime.now(UTC)
    if args.start:
        since = parse_time(args.start, now)
        until = parse_time(args.to, now) if args.to else min(now, since + dt.timedelta(hours=1))
    else:
        until = parse_time(args.to, now) if args.to else now
        since = until - parse_duration(args.since or "30m")
    if since >= until:
        raise SystemExit("the window is empty: --from must be before --to")
    return since, until


def trace(args, out=sys.stdout):
    since, until = window_of(args)
    ids = {"workspace": set(args.workspace), "session": set(args.conversation), "command": set(args.command), "message": set(args.message)}
    for values in ids.values():
        for value in values:
            literal(value)
    hex_ref = None
    if args.ref:
        hex_ref = ref_hex(args.ref)
        if not hex_ref:
            raise SystemExit(f"not a reference (8 letters and digits): {args.ref}")
    server = server_of(args, needed=False)
    notes, entries, rows = [], [], {}
    if not server and not (args.desktop_log or args.runtime_log):
        raise SystemExit("nothing to read: give --env with a host, or log files")
    if server and server.helper:
        try:
            probe = server.query([("has", "SELECT to_regclass('zuse_rust_message_events') IS NOT NULL AS events")])
            events_table = bool(probe["has"] and probe["has"][0]["events"])
            if any(ids.values()) or hex_ref:
                rows = server.query(record_queries(ids, since, until, hex_ref, events_table))
                widen(ids, rows)
                more = related_queries(ids, since, until)
                if more:
                    rows.update(server.query(more))
                entries += [e for e in record_entries(rows)]
            if not events_table:
                notes.append("per-message timeline table: not on this server yet (stored records shown instead)")
        except (RuntimeError, ValueError) as error:
            notes.append(str(error))
    elif server:
        notes.append(f"database: skipped (no read-only SQL helper for {server.env}; pass --sql-helper)")
    if hex_ref and not ids["message"]:
        notes.append(f"reference {args.ref.upper()}: no stored message matches it" + ("" if server and server.helper else " (database not read)"))
    needles = set().union(*ids.values())
    if args.ref:
        needles.add(args.ref.upper())
    needles |= {ref_of(message) for message in ids["message"]}
    KEEP.clear()
    KEEP.update(needles)
    counts = {}
    if server and not args.no_server and (needles or not hex_ref):
        floor = None if args.all else args.level
        try:
            for name, lines in server.logs(since, until, needles, floor, args.cap).items():
                found = read_entries(lines, name, since, until, needles, floor=None)
                if not needles and floor:
                    found = [e for e in found if LEVELS.get(e.level, 2) >= LEVELS[floor]]
                counts[name] = len(found)
                if len(lines) >= args.cap:
                    notes.append(f"{name}: more than {args.cap} matching lines, oldest dropped (narrow the window or raise --cap)")
                entries += found
        except RuntimeError as error:
            notes.append(f"server logs: {error}")
    files = [(path, "desktop") for path in args.desktop_log] + [(path, "runtime") for path in args.runtime_log]
    for path, component in files:
        with open(path, errors="replace") as handle:
            found = read_entries(handle, component, since, until, needles, floor=None if args.all and not needles else args.level)
        counts[f"{component}:{os.path.basename(path)}"] = len(found)
        entries += found
    entries.sort(key=lambda e: e.at)
    if args.json:
        for e in entries:
            out.write(redact(json.dumps({"ts": stamp(e.at), "component": e.component, "level": e.level, "target": e.target,
                                         "msg": e.message, "matched": not e.loose, **{k: v for k, v in e.fields.items()}})) + "\n")
        return 0
    day = since.date() != until.date()
    print(f"trace     env={args.env or '-'}  window={stamp(since)} .. {stamp(until)}", file=out)
    for key in ("workspace", "session", "message", "command"):
        if ids[key]:
            shown = sorted(ids[key])
            extra = f"  (+{len(shown) - 6} more)" if len(shown) > 6 else ""
            print(f"{key:<10}" + redact("  ".join(shown[:6])) + extra, file=out)
    if ids["message"]:
        print("ref       " + "  ".join(f"{ref_of(m)}" for m in sorted(ids["message"])[:6]), file=out)
    print("sources   " + ("  ".join(f"{name}:{count}" for name, count in counts.items()) or "-")
          + (f"  db:{sum(len(v) for v in rows.values())}" if rows else ""), file=out)
    for note in notes:
        print(f"note      {note}", file=out)
    open_rows = [r for r in rows.get("execution", []) if r["state"] not in TERMINAL]
    if open_rows:
        print(f"open      {len(open_rows)} execution record(s) not finished: "
              + ", ".join(sorted({r['state'] for r in open_rows})), file=out)
    print("", file=out)
    for entry, repeats in ([(e, []) for e in entries] if args.full else collapse(entries)):
        print(show(entry, day), file=out)
        if repeats:
            print(f"{'':>13}  ... {len(repeats)} more like this, last at {repeats[-1].at.strftime('%H:%M:%S')}", file=out)
    if not entries:
        print("(nothing matched in this window)", file=out)
    found = problems(entries)
    if found:
        print("\nproblems (warnings, errors and refusals, first seen first)", file=out)
        for (what, component), (count, first) in found[:30]:
            print(redact(f"  {count:>4}x  {first.strftime('%H:%M:%S')}  {component:<18} {what}"), file=out)
    quiet = gaps(entries, dt.timedelta(seconds=args.gap))
    if quiet and needles:
        print(f"\nsilences of {args.gap}s or more between matched lines", file=out)
        for before, after in quiet[:15]:
            print(redact(f"  {int((after.at - before.at).total_seconds()):>6}s  after {before.at.strftime('%H:%M:%S')} "
                         f"{before.component}: {before.message[:60]}"), file=out)
    if any(e.loose for e in entries):
        print("\n~ = not matched by id: a warning or error from the same file inside the window", file=out)
    return 0


def stuck(args, out=sys.stdout):
    """Work that has sat in a state that should be brief."""
    server = server_of(args)
    if not server.helper:
        raise SystemExit(f"no read-only SQL helper for {server.env}; pass --sql-helper")
    now = int(dt.datetime.now(UTC).timestamp() * 1000)
    old = now - int(parse_duration(args.older_than).total_seconds() * 1000)
    young = now - int(parse_duration(args.within).total_seconds() * 1000)
    rows = server.query([
        ("execution", "SELECT workspace_id,session_id,command_id,message_id,state,error_code,created_at,updated_at FROM zuse_rust_task_command_execution "
                      f"WHERE state IN ('queued','starting','running','outcome-unknown') AND updated_at < {old} AND updated_at > {young} ORDER BY updated_at LIMIT 200"),
        ("mailbox", "SELECT workspace_id,command_id,lane,category,state,ever_leased,accepted_at,updated_at FROM zuse_rust_mailbox_commands "
                    f"WHERE state IN ('accepted','waiting-for-runtime','leased','lease-expired-awaiting-fence','blocked','outcome-unknown') AND updated_at < {old} AND updated_at > {young} ORDER BY updated_at LIMIT 200"),
        ("queue", "SELECT workspace_id,session_id,message_id,state,position,created_at,updated_at FROM zuse_rust_task_command_queue "
                  f"WHERE state='queued' AND updated_at < {old} AND updated_at > {young} ORDER BY updated_at LIMIT 200"),
    ])
    total = 0
    for label, found in rows.items():
        for row in found:
            total += 1
            age = (now - int(row["updated_at"])) // 60000
            ids = " ".join(f"{k}={row[k]}" for k in ("workspace_id", "session_id", "message_id", "command_id") if row.get(k))
            extra = " ".join(f"{k}={row[k]}" for k in ("lane", "category", "error_code") if row.get(k))
            print(redact(f"{label:<9} {row['state']:<28} {age:>6} min  {ids} {extra}".rstrip()), file=out)
    print(f"\n{total} record(s) unchanged for more than {args.older_than} (looked back {args.within}). "
          "Queued and waiting rows can be legitimate (a paused queue, a sleeping computer): trace one to see.", file=out)
    return 0


def alerts(args, out=sys.stdout):
    server = server_of(args)
    if not server.helper:
        raise SystemExit(f"no read-only SQL helper for {server.env}; pass --sql-helper")
    rows = server.query([("alert", "SELECT kind,subject,summary,first_seen_at,last_seen_at,occurrences FROM zuse_rust_operator_alerts "
                                   "WHERE resolved_at IS NULL ORDER BY last_seen_at DESC LIMIT 200")])["alert"]
    for row in rows:
        print(redact(f"{stamp(from_millis(row['last_seen_at']))}  {row['kind']:<34} x{row['occurrences']:<5} {row['subject']}  {row['summary']}"), file=out)
    print(f"\n{len(rows)} open alert(s)", file=out)
    return 0


def parser():
    top = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    top.add_argument("action", nargs="?", choices=("trace", "stuck", "alerts"), default="trace")
    top.add_argument("--env", choices=("staging", "production"))
    top.add_argument("--host")
    top.add_argument("--ssh-key")
    top.add_argument("--sql-helper")
    top.add_argument("--workspace", action="append", default=[])
    top.add_argument("--conversation", "--session", action="append", default=[])
    top.add_argument("--command", action="append", default=[])
    top.add_argument("--message", action="append", default=[])
    top.add_argument("--ref")
    top.add_argument("--since", help="how far back from --to or now: 90s, 30m, 6h, 2d (default 30m)")
    top.add_argument("--from", dest="start", help="window start, UTC: 11:05 or 2026-12-23T11:05:00Z")
    top.add_argument("--to", help="window end, UTC (default: now, or one hour after --from)")
    top.add_argument("--desktop-log", action="append", default=[])
    top.add_argument("--runtime-log", action="append", default=[])
    top.add_argument("--level", choices=("INFO", "WARN", "ERROR"), default="WARN", type=str.upper,
                     help="lowest level kept for lines not matched by id (default WARN)")
    top.add_argument("--all", action="store_true", help="with no id: every line in the window, not only warnings")
    top.add_argument("--full", action="store_true", help="print repeated lines one by one")
    top.add_argument("--no-server", action="store_true")
    top.add_argument("--no-db", action="store_true")
    top.add_argument("--json", action="store_true")
    top.add_argument("--cap", type=int, default=5000, help="most lines kept per container")
    top.add_argument("--gap", type=int, default=30, help="report silences this many seconds long")
    top.add_argument("--older-than", default="15m", help="stuck: unchanged for at least this long")
    top.add_argument("--within", default="7d", help="stuck: ignore records older than this")
    return top


def main(argv=None):
    args = parser().parse_args(argv)
    try:
        return {"trace": trace, "stuck": stuck, "alerts": alerts}[args.action](args)
    except (ValueError, RuntimeError) as error:
        print(f"trace: {error}", file=sys.stderr)
        return 2
    except BrokenPipeError:
        return 0


if __name__ == "__main__":
    sys.exit(main())
